//! A large file's bytes without holding them in the process's memory
//! ([`FileCopy`]): what `readFile` returns past the size it reads whole.

use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::{self, Read},
    mem::ManuallyDrop,
    ops::Range,
    path::{Path, PathBuf},
    ptr::NonNull,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::image::ImageData;

/// Where a part of a copy may be mapped from: a multiple of every system's
/// page size, and what Windows asks for.
const STEP: usize = 64 * 1024;

/// A private copy of a file, mapped: writable memory of this process only,
/// that goes back to the system with the last holder.
///
/// Not a mapping of the file itself: when another process shortens that,
/// touching a page past its new end ends this process (`SIGBUS`). The copy
/// has no name (on Windows one that goes with it, and that cannot be
/// opened), so nothing else can open it, and its space on the disk is
/// free once it is dropped or the process ends in whatever way. Its pages
/// are the system's to drop and read again, but for those written to, which
/// are the process's own and never reach the disk.
#[derive(Debug)]
pub struct FileCopy(ManuallyDrop<Map>);

/// A mapped file, unmapped when dropped.
#[derive(Debug)]
struct Map {
    at: NonNull<c_void>,
    len: usize,
    /// What a part is mapped from again.
    #[cfg(target_os = "linux")]
    file: std::sync::Arc<File>,
    #[cfg(windows)]
    file: std::sync::Arc<Section>,
}

// SAFETY: memory of its own, which only its one user reads and writes.
unsafe impl Send for Map {}
// SAFETY: as above; sharing one gives out the address only.
unsafe impl Sync for Map {}

impl FileCopy {
    /// Copies `file` from its start into `directory`, which must be on a disk
    /// (`/tmp` may be memory). `None`: there are no bytes, which nothing maps.
    /// Stops one byte past `limit`, so a copy longer than that is a file
    /// that is too large.
    pub fn of(file: &File, directory: &Path, limit: u64) -> io::Result<Option<Self>> {
        std::fs::create_dir_all(directory)?;
        #[cfg(target_vendor = "apple")]
        if let Some(copy) = apple::clone(file, directory) {
            return map(copy);
        }
        let mut copy = unnamed(directory)?;
        copy_bytes(&mut file.take(limit + 1), &mut copy)?;
        map(copy)
    }

    /// Where the bytes are: valid, and this copy's alone, until it drops.
    pub fn as_ptr(&self) -> *mut u8 {
        self.0.at.as_ptr().cast()
    }

    /// How many bytes there are; never none.
    #[expect(clippy::len_without_is_empty, reason = "a copy is never empty")]
    pub fn len(&self) -> usize {
        self.0.len
    }

    /// The bytes of `range` as they are now, whatever is written to this
    /// copy later. Without reading one: whoever reads them waits for the
    /// disk, on its own thread. Copied here where the system cannot do that
    /// (Android; Linux and Windows once one was written to). `None`: not in
    /// this copy. Called on the thread that writes to it.
    pub fn part(&self, range: Range<usize>) -> Option<ImageData> {
        if range.is_empty() || range.end > self.0.len {
            return None;
        }
        let from = range.start / STEP * STEP;
        Some(match self.0.again(from..range.end) {
            Some(map) => ImageData::new(Part {
                map: Self(ManuallyDrop::new(map)),
                start: range.start - from,
            }),
            // SAFETY: bytes of this copy, which nothing writes to meanwhile.
            None => ImageData::new(unsafe {
                std::slice::from_raw_parts(self.as_ptr().add(range.start), range.len()).to_vec()
            }),
        })
    }
}

/// Some of a copy's bytes, which nothing writes to.
struct Part {
    map: FileCopy,
    start: usize,
}

impl AsRef<[u8]> for Part {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: mapped until this drops, and only ever read.
        let mapped = unsafe { std::slice::from_raw_parts(self.map.as_ptr(), self.map.len()) };
        &mapped[self.start..]
    }
}

#[cfg(unix)]
fn map(file: File) -> io::Result<Option<FileCopy>> {
    let len = usize::try_from(file.metadata()?.len()).map_err(io::Error::other)?;
    if len == 0 {
        return Ok(None);
    }
    let at = map_at(&file, 0, len, libc::PROT_READ | libc::PROT_WRITE)?;
    Ok(Some(FileCopy(ManuallyDrop::new(Map {
        at,
        len,
        #[cfg(target_os = "linux")]
        file: file.into(),
    }))))
}

/// Maps `len` bytes of `file` at `offset`, a multiple of [`STEP`].
#[cfg(unix)]
fn map_at(
    file: &File,
    offset: usize,
    len: usize,
    protection: libc::c_int,
) -> io::Result<NonNull<c_void>> {
    use std::os::fd::AsRawFd;
    let offset = libc::off_t::try_from(offset).map_err(io::Error::other)?;
    // SAFETY: a new mapping of an open file.
    let at = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            protection,
            libc::MAP_PRIVATE,
            file.as_raw_fd(),
            offset,
        )
    };
    match NonNull::new(at) {
        Some(at) if at.as_ptr() != libc::MAP_FAILED => Ok(at),
        _ => Err(io::Error::last_os_error()),
    }
}

impl Map {
    /// `range` (from a multiple of [`STEP`]) mapped a second time, with the
    /// bytes it has now.
    #[cfg(target_vendor = "apple")]
    fn again(&self, range: Range<usize>) -> Option<Self> {
        // The kernel's own copy of the mapping, what was written included.
        let at = apple::remap(self.at.as_ptr().wrapping_byte_add(range.start), range.len())?;
        Some(Self {
            at,
            len: range.len(),
        })
    }

    #[cfg(target_os = "linux")]
    fn again(&self, range: Range<usize>) -> Option<Self> {
        let from = self.at.as_ptr() as usize + range.start;
        if !linux::unwritten(from, range.len()) {
            return None;
        }
        let at = map_at(&self.file, range.start, range.len(), libc::PROT_READ).ok()?;
        Some(Self {
            at,
            len: range.len(),
            file: self.file.clone(),
        })
    }

    #[cfg(windows)]
    fn again(&self, range: Range<usize>) -> Option<Self> {
        use windows_sys::Win32::System::Memory::FILE_MAP_READ;
        if !self.unwritten(range.clone()) {
            return None;
        }
        let at = self.file.map(range.clone(), FILE_MAP_READ).ok()?;
        Some(Self {
            at,
            len: range.len(),
            file: self.file.clone(),
        })
    }

    /// Android has the kernel's `pagemap` for debuggable apps only: a
    /// released one may not open it, and `smaps` takes 30 ms.
    #[cfg(not(any(windows, target_vendor = "apple", target_os = "linux")))]
    fn again(&self, _: Range<usize>) -> Option<Self> {
        None
    }

    /// Whether `range` still has the file's bytes: the first write to a page
    /// makes it an ordinary one.
    ///
    /// This also goes through the pages in memory after the range (17 ms for
    /// 1 GiB). `QueryWorkingSetEx` would not, but calls a written page shared
    /// again once Windows has combined it with an equal one.
    #[cfg(windows)]
    fn unwritten(&self, range: Range<usize>) -> bool {
        use windows_sys::Win32::System::Memory::{
            MEMORY_BASIC_INFORMATION, PAGE_WRITECOPY, VirtualQuery,
        };
        let base = self.at.as_ptr() as usize;
        let (mut at, end) = (base + range.start, base + range.end);
        while at < end {
            let mut pages = MEMORY_BASIC_INFORMATION::default();
            // SAFETY: a place for the answer about any address.
            let got = unsafe {
                VirtualQuery(
                    at as *const c_void,
                    &mut pages,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            };
            if got == 0 || pages.Protect != PAGE_WRITECOPY {
                return false;
            }
            at = pages.BaseAddress as usize + pages.RegionSize;
        }
        true
    }
}

#[cfg(windows)]
fn map(file: File) -> io::Result<Option<FileCopy>> {
    use windows_sys::Win32::System::Memory::FILE_MAP_COPY;
    let len = usize::try_from(file.metadata()?.len()).map_err(io::Error::other)?;
    if len == 0 {
        return Ok(None);
    }
    let file = Section::of(file)?;
    let at = file.map(0..len, FILE_MAP_COPY)?;
    Ok(Some(FileCopy(ManuallyDrop::new(Map {
        at,
        len,
        file: file.into(),
    }))))
}

/// A file to map from. Made once: making another for each part kept the
/// caller waiting for the disk now and then, for up to seconds.
#[cfg(windows)]
#[derive(Debug)]
struct Section {
    handle: std::os::windows::io::OwnedHandle,
    /// The file goes with its last handle.
    _file: File,
}

#[cfg(windows)]
impl Section {
    fn of(file: File) -> io::Result<Self> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

        use windows_sys::Win32::System::Memory::{CreateFileMappingW, PAGE_READONLY};
        // SAFETY: an open file, and no name or attributes.
        let handle = unsafe {
            CreateFileMappingW(
                file.as_raw_handle(),
                std::ptr::null(),
                PAGE_READONLY,
                0,
                0,
                std::ptr::null(),
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            // SAFETY: a new handle, no one else's.
            handle: unsafe { OwnedHandle::from_raw_handle(handle) },
            _file: file,
        })
    }

    /// Maps `range`, from a multiple of [`STEP`].
    fn map(&self, range: Range<usize>, access: u32) -> io::Result<NonNull<c_void>> {
        use std::os::windows::io::AsRawHandle;

        use windows_sys::Win32::System::Memory::MapViewOfFile;
        let from = range.start as u64;
        // SAFETY: an open mapping, bytes the file has.
        let view = unsafe {
            MapViewOfFile(
                self.handle.as_raw_handle(),
                access,
                (from >> 32) as u32,
                from as u32,
                range.len(),
            )
        };
        NonNull::new(view.Value).ok_or_else(io::Error::last_os_error)
    }
}

impl Drop for FileCopy {
    fn drop(&mut self) {
        // SAFETY: taken once, here.
        let map = unsafe { ManuallyDrop::take(&mut self.0) };
        // The last holder is the app's thread, and giving back what a large
        // file took lasts for frames (17 ms for 1 GiB on an M-series Mac).
        // Without a thread the closure drops it here.
        let _ = std::thread::Builder::new()
            .name("nsh-files".into())
            .spawn(move || drop(map));
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: the mapping `map` made; no one uses it any more.
        #[cfg(unix)]
        unsafe {
            libc::munmap(self.at.as_ptr(), self.len);
        }
        // SAFETY: as above.
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.at.as_ptr(),
            });
        }
    }
}

/// Copies `from` to `to`. Linux and Android do it in the kernel, which
/// shares the blocks where the file system can (Btrfs, XFS).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn copy_bytes(from: &mut io::Take<&File>, to: &mut File) -> io::Result<()> {
    io::copy(from, to).map(drop)
}

/// Copies `from` to `to`, more at a time than `io::copy`'s 8 KiB.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn copy_bytes(from: &mut io::Take<&File>, to: &mut File) -> io::Result<()> {
    use std::io::Write;
    let mut piece = vec![0; 1024 * 1024];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return Ok(()),
            Ok(n) => to.write_all(&piece[..n])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Where a file is until its name is removed.
fn unnamed_path(directory: &Path) -> PathBuf {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    directory.join(format!(
        ".nsh-read-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ))
}

/// A new file in `directory` that no other process can open.
#[cfg(unix)]
fn unnamed(directory: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.read(true).write(true).mode(0o600);
    // Never named, where the file system can.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Ok(file) = options
        .clone()
        .custom_flags(libc::O_TMPFILE)
        .open(directory)
    {
        return Ok(file);
    }
    let path = unnamed_path(directory);
    let file = options.create_new(true).open(&path)?;
    std::fs::remove_file(&path)?;
    #[cfg(target_os = "ios")]
    apple::stay_readable(&file)?;
    Ok(file)
}

/// A new file in `directory` that no other process can open, and that the
/// system removes with its last handle.
#[cfg(windows)]
fn unnamed(directory: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(unnamed_path(directory))
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{fs::File, os::unix::fs::FileExt};

    /// Whether the pages of a private mapping of a file, `len` bytes from
    /// `from`, still are the file's: the first write to one makes it the
    /// process's own. `false` where the kernel does not say.
    pub(super) fn unwritten(from: usize, len: usize) -> bool {
        /// What `/proc/self/pagemap` has for a page (`pagemap.rst`): it is in
        /// memory, is swapped out, or is a file's.
        const PRESENT: u64 = 1 << 63;
        const SWAPPED: u64 = 1 << 62;
        const OF_FILE: u64 = 1 << 61;
        // SAFETY: asks for a number.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let (Ok(page), Ok(map)) = (usize::try_from(page), File::open("/proc/self/pagemap")) else {
            return false;
        };
        let (mut at, end) = (from / page, (from + len).div_ceil(page));
        let mut entries = vec![0; (end - at).min(8 * 1024) * 8];
        while at < end {
            let some = (end - at) * 8;
            let entries = match entries.len() {
                all if all <= some => &mut entries[..],
                _ => &mut entries[..some],
            };
            if map.read_exact_at(entries, at as u64 * 8).is_err() {
                return false;
            }
            let files = entries.as_chunks::<8>().0.iter().all(|entry| {
                let entry = u64::from_ne_bytes(*entry);
                // Neither: never used, or the kernel took a file's back.
                entry & SWAPPED == 0 && (entry & PRESENT == 0 || entry & OF_FILE != 0)
            });
            if !files {
                return false;
            }
            at += entries.len() / 8;
        }
        true
    }
}

#[cfg(target_vendor = "apple")]
mod apple {
    use std::{
        ffi::{CString, c_int, c_void},
        fs::File,
        os::{
            fd::AsRawFd,
            unix::{ffi::OsStrExt, fs::PermissionsExt},
        },
        path::Path,
        ptr::NonNull,
    };

    // `<mach/vm_map.h>`
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn vm_remap(
            target: u32,
            at: *mut usize,
            size: usize,
            mask: usize,
            flags: c_int,
            source: u32,
            from: usize,
            copy: u32,
            protection: *mut c_int,
            most: *mut c_int,
            inheritance: u32,
        ) -> c_int;
    }

    /// `len` mapped bytes at `from` (the start of a page) mapped again, each
    /// page shared until one of the two is written to.
    pub(super) fn remap(from: *mut c_void, len: usize) -> Option<NonNull<c_void>> {
        const VM_FLAGS_ANYWHERE: c_int = 1;
        const VM_INHERIT_NONE: u32 = 2;
        let (mut at, mut protection, mut most) = (0, 0, 0);
        // SAFETY: a new mapping, of memory of this process, which the system
        // checks, and places for the answers.
        let failed = unsafe {
            let task = mach_task_self_;
            vm_remap(
                task,
                &mut at,
                len,
                0,
                VM_FLAGS_ANYWHERE,
                task,
                from as usize,
                1,
                &mut protection,
                &mut most,
                VM_INHERIT_NONE,
            )
        };
        if failed != 0 {
            return None;
        }
        NonNull::new(at as *mut c_void)
    }

    /// `<sys/stat.h>`
    pub(super) const UF_COMPRESSED: u32 = 0x20;

    /// `file`'s clone in `directory`, its name removed: it shares the file's
    /// blocks, so it takes neither time nor space. `None` where that cannot
    /// be: another volume, or a file system other than APFS.
    pub(super) fn clone(file: &File, directory: &Path) -> Option<File> {
        let path = super::unnamed_path(directory);
        let name = CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: an open file and a path ending in NUL.
        if unsafe { libc::fclonefileat(file.as_raw_fd(), libc::AT_FDCWD, name.as_ptr(), 0) } != 0 {
            return None;
        }
        // The clone has the file's flags and permissions: a locked file's
        // could not be removed, and one may be only the group's to read.
        // A file the system compressed is empty without the flag that says so.
        // SAFETY: a path ending in NUL and a place for the answer.
        unsafe {
            let mut stat = std::mem::zeroed::<libc::stat>();
            if libc::lstat(name.as_ptr(), &mut stat) == 0 {
                libc::chflags(name.as_ptr(), stat.st_flags & UF_COMPRESSED);
            }
        }
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        let clone = File::open(&path);
        std::fs::remove_file(&path).ok()?;
        let clone = clone.ok()?;
        #[cfg(target_os = "ios")]
        stay_readable(&clone).ok()?;
        Some(clone)
    }

    /// An app can have its files unreadable while the device is locked
    /// (`NSFileProtectionComplete`). Reading a mapped one would then end the
    /// process, so a copy is readable from the first unlock on.
    #[cfg(target_os = "ios")]
    pub(super) fn stay_readable(file: &File) -> std::io::Result<()> {
        /// `<sys/fcntl.h>`
        const F_SETPROTECTIONCLASS: libc::c_int = 64;
        /// `NSFileProtectionCompleteUntilFirstUserAuthentication`
        const UNTIL_FIRST_UNLOCK: libc::c_int = 3;
        // SAFETY: a call that takes an open file and a number.
        match unsafe { libc::fcntl(file.as_raw_fd(), F_SETPROTECTIONCLASS, UNTIL_FIRST_UNLOCK) } {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nsh-file-copy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[expect(clippy::mut_from_ref, reason = "a copy gives out its address only")]
    fn bytes(copy: &FileCopy) -> &mut [u8] {
        // SAFETY: the copy's bytes, which only this test uses.
        unsafe { std::slice::from_raw_parts_mut(copy.as_ptr(), copy.len()) }
    }

    /// A dropped copy goes on a thread of its own.
    fn until(done: impl Fn() -> bool) {
        for _ in 0..1000 {
            if done() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the copy is still there");
    }

    #[test]
    fn a_copy_is_its_own_and_has_no_name() {
        let dir = scratch("own");
        let (path, copies) = (dir.join("file"), dir.join("copies"));
        let content: Vec<u8> = (0..300_000u32).map(|n| (n / 7) as u8).collect();
        std::fs::write(&path, &content).unwrap();
        let of = |limit| FileCopy::of(&File::open(&path).unwrap(), &copies, limit).unwrap();
        let copy = of(u64::MAX - 1).unwrap();
        bytes(&copy)[1] = 99;
        assert_eq!(std::fs::read(&path).unwrap(), content);
        // Shortened in place, as another process may.
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(0)
            .unwrap();
        assert!(of(10).is_none(), "nothing to map");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(bytes(&copy)[1], 99);
        assert_eq!(bytes(&copy)[2..], content[2..]);
        #[cfg(unix)]
        assert_eq!(std::fs::read_dir(&copies).unwrap().count(), 0);
        drop(copy);
        // On Windows the name goes with the copy.
        until(|| std::fs::read_dir(&copies).unwrap().count() == 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A part has the bytes of when it was made, and outlives the copy.
    #[test]
    fn a_part_is_what_the_copy_was() {
        let dir = scratch("part");
        let (path, copies) = (dir.join("file"), dir.join("copies"));
        let mut content: Vec<u8> = (0..1_000_003u32).map(|n| (n / 7) as u8).collect();
        std::fs::write(&path, &content).unwrap();
        let copy = FileCopy::of(&File::open(&path).unwrap(), &copies, 1 << 30);
        let copy = copy.unwrap().unwrap();
        for range in [0..1, 0..content.len(), 65_536..131_072, 70_001..1_000_003] {
            let part = copy.part(range.clone()).unwrap();
            assert!(part.bytes() == &content[range.clone()], "{range:?}");
        }
        assert!(copy.part(5..5).is_none());
        assert!(copy.part(5..content.len() + 1).is_none());

        // Written to after, and before: never the file's old byte.
        let range = 300_000..700_000;
        let before = copy.part(range.clone()).unwrap();
        bytes(&copy)[500_000] ^= 0xff;
        assert!(before.bytes() == &content[range.clone()]);
        let old = content.clone();
        content[500_000] ^= 0xff;
        let after = copy.part(range.clone()).unwrap();
        bytes(&copy)[500_000] ^= 0x0f;
        assert!(after.bytes() == &content[range.clone()]);

        // Which of them are mapped, so not read.
        let maps = cfg!(any(windows, target_vendor = "apple", target_os = "linux"));
        let mapped = |range| copy.0.again(range).is_some();
        assert_eq!(mapped(0..300_000), maps);
        assert_eq!(mapped(0..700_000), cfg!(target_vendor = "apple"));

        drop(copy);
        std::fs::remove_file(&path).unwrap();
        assert!(before.bytes() == &old[range.clone()]);
        assert!(after.bytes() == &content[range]);
        drop((before, after));
        until(|| std::fs::read_dir(&copies).unwrap().count() == 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Without a clone: the bytes themselves, one past the limit at most.
    #[test]
    fn a_plain_copy_stops_past_the_limit() {
        let dir = scratch("limit");
        let path = dir.join("file");
        std::fs::write(&path, vec![7; 100_000]).unwrap();
        let file = File::open(&path).unwrap();
        let mut copy = unnamed(&dir).unwrap();
        copy_bytes(&mut (&file).take(4_001), &mut copy).unwrap();
        let copy = map(copy).unwrap().unwrap();
        assert_eq!(bytes(&copy), [7; 4_001]);
        drop(copy);
        until(|| std::fs::read_dir(&dir).unwrap().count() == 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A file that cannot be removed or read by its owner: its clone can.
    #[cfg(target_vendor = "apple")]
    #[test]
    fn a_locked_file_leaves_no_clone_behind() {
        use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
        let dir = scratch("locked");
        let (path, copies) = (dir.join("file"), dir.join("copies"));
        std::fs::write(&path, b"locked").unwrap();
        let file = File::open(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let flag = |flags| {
            // SAFETY: a path ending in NUL.
            assert_eq!(unsafe { libc::chflags(name.as_ptr(), flags) }, 0);
        };
        flag(libc::UF_IMMUTABLE);
        let copy = FileCopy::of(&file, &copies, 100).unwrap().unwrap();
        assert_eq!(bytes(&copy), b"locked");
        assert_eq!(std::fs::read_dir(&copies).unwrap().count(), 0);
        flag(0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The system keeps some files compressed in an attribute, which a flag
    /// tells it to read.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_compressed_file_is_read_whole() {
        use std::os::unix::ffi::OsStrExt;
        let dir = scratch("compressed");
        let path = dir.join("file");
        File::create_new(&path).unwrap();
        // Its header (kind 3: in the attribute), then a block stored as it is.
        let content = b"compressed";
        let mut attribute = b"fpmc\x03\0\0\0".to_vec();
        attribute.extend((content.len() as u64).to_le_bytes());
        attribute.push(0xff);
        attribute.extend(content);
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: strings ending in NUL and the attribute's bytes.
        unsafe {
            let set = libc::setxattr(
                name.as_ptr(),
                c"com.apple.decmpfs".as_ptr(),
                attribute.as_ptr().cast(),
                attribute.len(),
                0,
                libc::XATTR_SHOWCOMPRESSION,
            );
            assert_eq!(set, 0);
            assert_eq!(libc::chflags(name.as_ptr(), apple::UF_COMPRESSED), 0);
        }
        assert_eq!(std::fs::read(&path).unwrap(), content);
        let copy = FileCopy::of(&File::open(&path).unwrap(), &dir.join("copies"), 100);
        assert_eq!(bytes(&copy.unwrap().unwrap()), content);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// On a small volume of its own, to which no file can be cloned.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_full_disk_fails_and_a_dropped_copy_gives_its_space_back() {
        use std::process::Command;

        struct Volume(PathBuf);
        impl Drop for Volume {
            fn drop(&mut self) {
                let _ = Command::new("hdiutil")
                    .args(["detach", "-force", "-quiet"])
                    .arg(&self.0)
                    .status();
            }
        }
        let run = |command: &mut Command| assert!(command.status().unwrap().success());
        let dir = scratch("full");
        let (image, mount) = (dir.join("small.dmg"), dir.join("small"));
        run(Command::new("hdiutil")
            .args(["create", "-quiet", "-size", "24m", "-fs", "HFS+"])
            .arg(&image));
        run(Command::new("hdiutil")
            .args(["attach", "-quiet", "-nobrowse", "-mountpoint"])
            .arg(&mount)
            .arg(&image));
        let volume = Volume(mount.clone());
        let free = || {
            use std::os::unix::ffi::OsStrExt;
            let path = std::ffi::CString::new(mount.as_os_str().as_bytes()).unwrap();
            // SAFETY: a path ending in NUL and a place for the answer.
            let stat = unsafe {
                let mut stat = std::mem::zeroed::<libc::statfs>();
                assert_eq!(libc::statfs(path.as_ptr(), &mut stat), 0);
                stat
            };
            stat.f_bavail * u64::from(stat.f_bsize)
        };
        let path = dir.join("file");
        let file = File::create_new(&path).unwrap();
        file.set_len(64 << 20).unwrap();
        let file = File::open(&path).unwrap();
        let before = free();
        let error = FileCopy::of(&file, &mount, u64::MAX - 1).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(free(), before, "nothing is left of a copy that failed");

        let file = File::open(&path).unwrap();
        let copy = FileCopy::of(&file, &mount, 8 << 20).unwrap().unwrap();
        assert_eq!(copy.len(), (8 << 20) + 1);
        assert!(free() <= before - (8 << 20));
        drop(copy);
        until(|| free() == before);
        drop(volume);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
