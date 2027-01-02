//! Bytes in pieces ([`Pieces`]): some in memory, some still in a file, which
//! are read a part at a time by whoever uses them. What `readFile` gives for
//! a large file, and the bodies, blobs and writes made from parts of it.

use std::{io, ops::Range, sync::Arc};

use crate::ImageData;

/// The most bytes one read takes from a file, and so what sending or writing
/// any length of it needs in memory.
pub const PART: usize = 256 * 1024;

/// A file open for reading, as it was when it was opened: once it changed,
/// every read fails, so no one gets bytes of two versions of it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct SourceFile {
    file: std::fs::File,
    len: u64,
    modified: Option<std::time::SystemTime>,
    name: String,
    /// Its place among the files its app has open, which counts the clones.
    _place: Arc<()>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SourceFile {
    /// `file`, as it is now; `name` is what errors call it. Blocks for a
    /// moment when the file was written to just now (up to 2 seconds on a
    /// drive that keeps times in whole seconds). `place` is dropped when the
    /// file is closed.
    ///
    /// On Windows only NTFS shows a write in the time while the writer keeps
    /// the file open. On any other drive no one else can write to the file as
    /// long as this is there, and it fails when someone has it open to write.
    pub fn new(file: std::fs::File, name: String, place: Arc<()>) -> io::Result<Self> {
        #[cfg(windows)]
        let file = match shows_writes(&file) {
            true => file,
            false => without_writers(&file)?,
        };
        /// How long to wait for a file that is written to all the time; the
        /// wait for a drive with coarse times may end later.
        const MOST: std::time::Duration = std::time::Duration::from_millis(200);
        let mut waited = std::time::Duration::ZERO;
        loop {
            let now = file.metadata()?;
            let modified = now.modified().ok();
            // A write right after this one would not show in the time.
            let wait = modified.and_then(until_a_write_shows);
            if let Some(wait) = wait
                && waited < MOST
            {
                waited += wait;
                std::thread::sleep(wait);
                continue;
            }
            return Ok(Self {
                len: now.len(),
                file,
                modified,
                name,
                _place: place,
            });
        }
    }

    /// Its length in bytes.
    #[expect(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Fills `into` with the bytes at `at`, which are within the length.
    pub fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
        let mut done = 0;
        while done < into.len() {
            let (from, rest) = (at + done as u64, &mut into[done..]);
            #[cfg(unix)]
            let read = std::os::unix::fs::FileExt::read_at(&self.file, rest, from);
            #[cfg(windows)]
            let read = std::os::windows::fs::FileExt::seek_read(&self.file, rest, from);
            match read {
                Ok(0) => return Err(self.changed()),
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(io::Error::new(e.kind(), format!("`{}`: {e}", self.name))),
            }
        }
        // After the read: a write before it, or during it, shows by now.
        let now = self.file.metadata()?;
        if now.len() != self.len || now.modified().ok() != self.modified {
            return Err(self.changed());
        }
        Ok(())
    }

    fn changed(&self) -> io::Error {
        io::Error::other(Changed(self.name.clone()))
    }
}

/// How long until a write shows in the time of a file last written at
/// `modified`: as long as it can be that another one leaves the same time.
/// `None`: it does already.
#[cfg(not(target_arch = "wasm32"))]
fn until_a_write_shows(modified: std::time::SystemTime) -> Option<std::time::Duration> {
    use std::time::{Duration, UNIX_EPOCH};
    /// Longer than a tick of the kernel's clock on Linux.
    const TICK: Duration = Duration::from_millis(20);
    /// FAT32 keeps the time in steps of 2 seconds, HFS+ and others of one.
    const COARSE: Duration = Duration::from_secs(2);
    let whole = (modified.duration_since(UNIX_EPOCH)).is_ok_and(|at| at.subsec_nanos() == 0);
    // A time to come (another computer's clock) says nothing of the age.
    let age = modified.elapsed().ok()?;
    let step = if whole { COARSE } else { TICK };
    step.checked_sub(age).filter(|rest| !rest.is_zero())
}

/// Whether a write to `file` is in its modification time at once. FAT32, exFAT
/// and network drives change it when the writer closes the file; a drive that
/// was not tried counts as one of them.
#[cfg(windows)]
fn shows_writes(file: &std::fs::File) -> bool {
    use std::{os::windows::io::AsRawHandle, ptr::null_mut};

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_REMOTE_PROTOCOL_INFO, FileRemoteProtocolInfo, GetFileInformationByHandleEx,
        GetVolumeInformationByHandleW,
    };
    let handle = file.as_raw_handle();
    // A share says NTFS too. Only a file on one has a protocol.
    // SAFETY: a plain struct, filled by the call.
    let mut remote: FILE_REMOTE_PROTOCOL_INFO = unsafe { std::mem::zeroed() };
    let size = size_of_val(&remote) as u32;
    // SAFETY: the file's live handle and a struct of `size` to write to.
    let is_remote = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileRemoteProtocolInfo,
            (&raw mut remote).cast(),
            size,
        )
    } != 0;
    let mut system = [0u16; 32];
    // SAFETY: the file's live handle and a buffer of the length given; what is
    // null is not asked for.
    let known = unsafe {
        GetVolumeInformationByHandleW(
            handle,
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            system.as_mut_ptr(),
            system.len() as u32,
        )
    } != 0;
    !is_remote && known && system.starts_with(&[b'N', b'T', b'F', b'S', 0].map(u16::from))
}

/// `file` opened once more, so that no one can open it to write until this is
/// closed. Renaming and removing it stay possible. Fails with a sharing
/// violation when someone has it open to write.
#[cfg(windows)]
fn without_writers(file: &std::fs::File) -> io::Result<std::fs::File> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};

    use windows_sys::Win32::{
        Foundation::{GENERIC_READ, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ, ReOpenFile},
    };
    // SAFETY: the file's live handle.
    let handle = unsafe {
        ReOpenFile(
            file.as_raw_handle(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_DELETE,
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle, which nothing else owns.
    Ok(unsafe { std::fs::File::from_raw_handle(handle) })
}

/// Why a read of a [`SourceFile`] failed that changed.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
struct Changed(String);

#[cfg(not(target_arch = "wasm32"))]
impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "`{}` changed after it was read with readFile", self.0)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::error::Error for Changed {}

/// The `error.code` of a failed read.
pub fn error_code(error: &io::Error) -> &'static str {
    #[cfg(not(target_arch = "wasm32"))]
    if error.get_ref().is_some_and(|e| e.is::<Changed>()) {
        return "ERR_NSH_FILE_CHANGED";
    }
    let _ = error;
    "EIO"
}

/// One of [`Pieces`]: where its first byte is.
#[derive(Clone)]
enum Piece {
    Memory(ImageData, usize),
    #[cfg(not(target_arch = "wasm32"))]
    File(Arc<SourceFile>, u64),
}

/// Bytes in a row that are in several places. Cloning copies none.
#[derive(Clone, Default)]
pub struct Pieces {
    /// Each piece, not empty, with where it ends in the whole.
    list: Arc<[(u64, Piece)]>,
}

impl Pieces {
    /// `bytes`, which are in memory.
    pub fn memory(bytes: ImageData) -> Self {
        let len = bytes.len();
        Self::one(len as u64, Piece::Memory(bytes, 0))
    }

    /// The bytes `range` of `file`, within its length.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn file(file: Arc<SourceFile>, range: Range<u64>) -> Self {
        debug_assert!(range.end <= file.len);
        Self::one(range.end - range.start, Piece::File(file, range.start))
    }

    fn one(len: u64, piece: Piece) -> Self {
        Self {
            list: match len {
                0 => Arc::default(),
                len => Arc::new([(len, piece)]),
            },
        }
    }

    /// All of `parts`, one after the other.
    pub fn joined(parts: impl IntoIterator<Item = Pieces>) -> Self {
        let mut end = 0;
        let mut list = Vec::new();
        for part in parts {
            let mut at = 0;
            for (piece_end, piece) in part.list.iter() {
                end += piece_end - at;
                at = *piece_end;
                list.push((end, piece.clone()));
            }
        }
        Self { list: list.into() }
    }

    /// How many bytes there are.
    pub fn len(&self) -> u64 {
        self.list.last().map_or(0, |(end, _)| *end)
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The bytes `range`, within the length.
    pub fn slice(&self, range: Range<u64>) -> Self {
        let (mut start, mut list) = (0, Vec::new());
        for (end, piece) in self.list.iter() {
            let (from, to) = (range.start.max(start), range.end.min(*end));
            if from < to {
                let skip = from - start;
                let piece = match piece {
                    Piece::Memory(bytes, at) => Piece::Memory(bytes.clone(), at + skip as usize),
                    #[cfg(not(target_arch = "wasm32"))]
                    Piece::File(file, at) => Piece::File(file.clone(), at + skip),
                };
                list.push((to - range.start, piece));
            }
            start = *end;
        }
        Self { list: list.into() }
    }

    /// The piece byte `at` is in, how far into it, and how much follows there.
    fn piece_at(&self, at: u64) -> Option<(&Piece, u64, u64)> {
        let index = self.list.partition_point(|(end, _)| *end <= at);
        let (end, piece) = self.list.get(index)?;
        let start = index.checked_sub(1).map_or(0, |i| self.list[i].0);
        Some((piece, at - start, end - at))
    }

    /// The bytes from `at` that are in one place, when that is memory.
    pub fn memory_at(&self, at: u64) -> Option<&[u8]> {
        match self.piece_at(at)? {
            (Piece::Memory(bytes, from), skip, rest) => {
                let from = from + skip as usize;
                Some(&bytes[from..from + rest as usize])
            }
            #[cfg(not(target_arch = "wasm32"))]
            (Piece::File(..), ..) => None,
        }
    }

    /// Reads bytes from `at` into `into`: as many as fit and are in one
    /// place; 0 only at the end, or when none fit. May wait for the disk.
    pub fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<usize> {
        let Some((piece, skip, rest)) = self.piece_at(at) else {
            return Ok(0);
        };
        let n = into.len().min(rest.min(usize::MAX as u64) as usize);
        let into = &mut into[..n];
        match piece {
            Piece::Memory(bytes, from) => {
                let from = from + skip as usize;
                into.copy_from_slice(&bytes[from..from + n]);
            }
            #[cfg(not(target_arch = "wasm32"))]
            Piece::File(file, from) => file.read_at(from + skip, into)?,
        }
        Ok(n)
    }

    /// A reader of all of them, from the first.
    pub fn reader(&self) -> PiecesReader {
        PiecesReader {
            pieces: self.clone(),
            at: 0,
        }
    }

    /// Whether any of them are in `file`, by whatever path it was opened.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn are_in(&self, file: &std::fs::File) -> io::Result<bool> {
        let written = identity(file)?;
        for (_, piece) in self.list.iter() {
            if let Piece::File(source, _) = piece
                && identity(&source.file)? == written
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// What tells `file` from every other: its volume and its number there.
#[cfg(unix)]
fn identity(file: &std::fs::File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    file.metadata().map(|now| (now.dev(), now.ino()))
}

#[cfg(windows)]
fn identity(file: &std::fs::File) -> io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    // SAFETY: a plain struct, filled by the call.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the file's live handle and a struct to write to.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((u64::from(info.dwVolumeSerialNumber), index))
}

/// Two are equal when they are the same ones (no byte is compared).
impl PartialEq for Pieces {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.list, &other.list)
    }
}

impl Eq for Pieces {}

impl std::fmt::Debug for Pieces {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pieces({} bytes in {})", self.len(), self.list.len())
    }
}

/// Reads [`Pieces`] in order.
#[derive(Debug, Clone)]
pub struct PiecesReader {
    pieces: Pieces,
    at: u64,
}

impl io::Read for PiecesReader {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let most = into.len().min(PART);
        let n = self.pieces.read_at(self.at, &mut into[..most])?;
        self.at += n as u64;
        Ok(n)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    fn source(name: &str, content: &[u8]) -> (std::path::PathBuf, Arc<SourceFile>) {
        let path = std::env::temp_dir().join(format!("nsh-pieces-{name}-{}", std::process::id()));
        std::fs::write(&path, content).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let file = SourceFile::new(file, name.to_owned(), Arc::default()).unwrap();
        (path, Arc::new(file))
    }

    fn all(pieces: &Pieces) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        pieces.reader().read_to_end(&mut out).map(|_| out)
    }

    #[test]
    fn pieces_read_as_one_run_of_bytes() {
        let content: Vec<u8> = (0..700_000u32).map(|n| (n / 7) as u8).collect();
        let (path, file) = source("run", &content);
        let whole = Pieces::file(file, 0..700_000);
        assert_eq!(all(&whole).unwrap(), content);
        let mixed = Pieces::joined([
            Pieces::memory(ImageData::new(b"head".to_vec())),
            whole.slice(5..300_005),
            Pieces::default(),
            Pieces::memory(ImageData::new(b"middle".to_vec())),
            whole.slice(600_000..700_000),
        ]);
        let expected = [
            b"head",
            &content[5..300_005],
            b"middle",
            &content[600_000..],
        ]
        .concat();
        assert_eq!(mixed.len(), expected.len() as u64);
        assert_eq!(all(&mixed).unwrap(), expected);
        for range in [
            0..0,
            0..4,
            2..9,
            4..5,
            300_003..300_012,
            7..399_000,
            400_010..400_010,
        ] {
            let part = mixed.slice(range.start as u64..range.end as u64);
            assert_eq!(part.len(), range.len() as u64);
            assert_eq!(all(&part).unwrap(), expected[range.clone()], "{range:?}");
            // A part of a part.
            if range.len() > 3 {
                let inner = part.slice(1..range.len() as u64 - 1);
                assert_eq!(
                    all(&inner).unwrap(),
                    expected[range.start + 1..range.end - 1]
                );
            }
        }
        assert_eq!(mixed.read_at(mixed.len(), &mut [0; 4]).unwrap(), 0);
        assert_eq!(mixed.memory_at(1), Some(&b"ead"[..]));
        assert_eq!(mixed.memory_at(4), None);
        assert_eq!(mixed.memory_at(mixed.len()), None);
        std::fs::remove_file(path).unwrap();
    }

    /// A file written to, shortened or grown since fails every read; one
    /// that is only gone or renamed is still the one that was opened.
    #[test]
    fn a_changed_file_fails_and_a_removed_one_does_not() {
        let change = |name: &str, change: &dyn Fn(&std::path::Path)| {
            let (path, file) = source(name, &[7; 100_000]);
            let pieces = Pieces::file(file, 0..100_000);
            let mut reader = pieces.reader();
            reader.read_exact(&mut [0; 10]).unwrap();
            change(&path);
            let result = reader.read(&mut [0; 10]);
            let _ = std::fs::remove_file(&path);
            result
                .map(|_| ())
                .map_err(|e| (error_code(&e), e.to_string()))
        };
        let write = |path: &std::path::Path| {
            let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
            file.write_all(b"x").unwrap();
        };
        let length = |len: u64| {
            move |path: &std::path::Path| {
                let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
                file.set_len(len).unwrap();
            }
        };
        for (name, result) in [
            ("written", change("written", &write)),
            ("shortened", change("shortened", &length(5))),
            ("grown", change("grown", &length(200_000))),
        ] {
            let (code, message) = result.unwrap_err();
            assert_eq!(code, "ERR_NSH_FILE_CHANGED", "{message}");
            assert!(message.contains(name), "{message}");
        }
        change("removed", &|path| std::fs::remove_file(path).unwrap()).unwrap();
    }

    /// A writer that keeps the file open: each of its writes shows, also when
    /// it had the file open, and had written to it, before.
    #[test]
    fn a_write_shows_while_its_writer_keeps_the_file_open() {
        use std::io::{Seek, SeekFrom};
        let (path, file) = source("held", &[7; 100_000]);
        // Where writers are kept out, there is nothing to see.
        #[cfg(windows)]
        if !shows_writes(&file.file) {
            return std::fs::remove_file(path).unwrap();
        }
        drop(file);
        let mut writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        for round in 0..5 {
            let file = std::fs::File::open(&path).unwrap();
            let file = SourceFile::new(file, "held".to_owned(), Arc::default()).unwrap();
            file.read_at(0, &mut [0; 10]).unwrap();
            writer.seek(SeekFrom::Start(500)).unwrap();
            writer.write_all(&[round]).unwrap();
            let error = file.read_at(0, &mut [0; 10]).unwrap_err();
            assert_eq!(error_code(&error), "ERR_NSH_FILE_CHANGED", "{round}");
        }
        std::fs::remove_file(path).unwrap();
    }

    /// A drive that keeps whole seconds needs more time until a write shows.
    #[test]
    fn a_file_just_written_waits_as_long_as_its_time_is_coarse() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        let now = SystemTime::now();
        let second = Duration::from_secs(now.duration_since(UNIX_EPOCH).unwrap().as_secs());
        let whole = until_a_write_shows(UNIX_EPOCH + second).unwrap();
        assert!(whole > Duration::from_millis(500), "{whole:?}");
        let fine = UNIX_EPOCH + second - Duration::from_micros(1);
        assert_eq!(until_a_write_shows(fine - Duration::from_secs(1)), None);
        let just = SystemTime::now() - Duration::from_nanos(1_001);
        assert!(until_a_write_shows(just).is_none_or(|rest| rest < Duration::from_millis(20)));
        let old = UNIX_EPOCH + second - Duration::from_secs(3);
        assert_eq!(until_a_write_shows(old), None);
        let to_come = UNIX_EPOCH + second + Duration::from_secs(60);
        assert_eq!(until_a_write_shows(to_come), None);
    }

    /// What drives get whose times do not show a write.
    #[cfg(windows)]
    #[test]
    fn writers_are_kept_out_while_a_file_is_read() {
        use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
        let (path, _) = source("alone", &[7; 1000]);
        let busy = Some(ERROR_SHARING_VIOLATION as i32);
        let read = || std::fs::File::open(&path).unwrap();
        let write = || std::fs::OpenOptions::new().write(true).open(&path);
        let writer = write().unwrap();
        assert_eq!(without_writers(&read()).unwrap_err().raw_os_error(), busy);
        drop(writer);
        let alone = without_writers(&read()).unwrap();
        assert_eq!(write().unwrap_err().raw_os_error(), busy);
        // Others may read it, and several may keep writers out.
        drop(without_writers(&read()).unwrap());
        let moved = path.with_extension("moved");
        std::fs::rename(&path, &moved).unwrap();
        std::fs::remove_file(moved).unwrap();
        drop(alone);
    }
}
