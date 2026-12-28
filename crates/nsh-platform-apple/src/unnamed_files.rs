//! Bytes the process keeps in files without a name instead of in its memory.
//!
//! A file is removed from its directory before anything is written to it, so
//! no other process can open it and no backup has it; its space is free again
//! once the process has let go of it, or has ended in whatever way. Mapped,
//! its pages do not count as the process's memory, and the system drops them
//! when memory is short.

use std::{
    cell::RefCell,
    ffi::c_void,
    fs::{File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{FileExt, OpenOptionsExt},
    },
    ptr::{self, NonNull},
    slice,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use block2::{RcBlock, StackBlock};
use dispatch2::{DispatchQoS, DispatchQueue, DispatchRetained, GlobalQueueIdentifier};
use objc2::{AnyThread, rc::Retained, runtime::Bool};
use objc2_foundation::{NSData, NSRange};

/// What a file takes, unless one piece needs more. The pieces share files:
/// each file is a vnode, of which the whole system has a limited number.
const FILE: usize = 1 << 20;

/// Where the next piece goes.
#[derive(Default)]
pub(crate) struct UnnamedFiles {
    last: Option<Last>,
}

struct Last {
    file: File,
    map: Arc<Map>,
    /// Up to where the file is taken.
    used: usize,
}

/// A mapped file: there as long as one of its pieces is.
struct Map {
    at: NonNull<c_void>,
    length: usize,
}

// SAFETY: the mapping is only read, but for the parts no piece has yet.
unsafe impl Send for Map {}
// SAFETY: as above.
unsafe impl Sync for Map {}

impl Drop for Map {
    fn drop(&mut self) {
        // The last piece can go while a response is stored, which would wait
        // for the system to give the file's space back.
        let (at, length) = (self.at.as_ptr() as usize, self.length);
        aside().exec_async(move || {
            // SAFETY: the mapping `open` made; no piece is left.
            unsafe { libc::munmap(at as *mut c_void, length) };
        });
    }
}

impl UnnamedFiles {
    /// Writes `data`, and returns it as it is in the file.
    pub(crate) fn put(&mut self, data: &NSData) -> io::Result<Retained<NSData>> {
        let length = data.length();
        let last = match &mut self.last {
            Some(last) if length <= last.map.length - last.used => last,
            last => last.insert(open(length.max(FILE))?),
        };
        let mut written = Ok(());
        pieces(data, |piece, at| {
            written = last.file.write_all_at(piece, (last.used + at) as u64);
            written.is_ok()
        });
        written?;
        // SAFETY: `used + length` is at most the length of the mapping.
        let at = unsafe { last.map.at.byte_add(last.used) };
        last.used = (last.used + length.next_multiple_of(16)).min(last.map.length);
        let map = last.map.clone();
        let free = RcBlock::new(move |_: NonNull<c_void>, _: usize| {
            // Dropped with the block, which goes with the data.
            let _ = &map;
        });
        // SAFETY: the bytes are written, none of them is again, and they are
        // mapped as long as the block is there.
        Ok(unsafe {
            NSData::initWithBytesNoCopy_length_deallocator(NSData::alloc(), at, length, Some(&free))
        })
    }
}

/// Calls `each` with the pieces `data` is in and where in it they are, until
/// it returns false.
pub(crate) fn pieces(data: &NSData, each: impl FnMut(&[u8], usize) -> bool) {
    let each = RefCell::new(each);
    let block = StackBlock::new(|at: NonNull<c_void>, range: NSRange, stop: NonNull<Bool>| {
        // SAFETY: `range.length` bytes, there for this call.
        let piece = unsafe { slice::from_raw_parts(at.cast().as_ptr(), range.length) };
        if !(each.borrow_mut())(piece, range.location) {
            // SAFETY: the flag to stop with.
            unsafe { stop.write(Bool::YES) };
        }
    });
    data.enumerateByteRangesUsingBlock(&block);
}

/// Where the system does what no one waits for.
pub(crate) fn aside() -> DispatchRetained<DispatchQueue> {
    DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
        DispatchQoS::Utility,
    ))
}

fn open(length: usize) -> io::Result<Last> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "nsh-unnamed-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    #[cfg(target_os = "ios")]
    stay_readable(&file)?;
    file.set_len(length as u64)?;
    // SAFETY: a new mapping of a file only this process has.
    let at = unsafe {
        libc::mmap(
            ptr::null_mut(),
            length,
            libc::PROT_READ,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        )
    };
    let at = match NonNull::new(at) {
        Some(at) if at.as_ptr() != libc::MAP_FAILED => at,
        _ => return Err(io::Error::last_os_error()),
    };
    Ok(Last {
        file,
        map: Arc::new(Map { at, length }),
        used: 0,
    })
}

/// An app can have its files unreadable while the device is locked
/// (`NSFileProtectionComplete`). Reading a mapped one would then end the
/// process, so these are readable from the first unlock on.
#[cfg(target_os = "ios")]
fn stay_readable(file: &File) -> io::Result<()> {
    /// `<sys/fcntl.h>`
    const F_SETPROTECTIONCLASS: libc::c_int = 64;
    /// `NSFileProtectionCompleteUntilFirstUserAuthentication`
    const UNTIL_FIRST_UNLOCK: libc::c_int = 3;
    // SAFETY: a call that takes an open file and a number.
    match unsafe { libc::fcntl(file.as_raw_fd(), F_SETPROTECTIONCLASS, UNTIL_FIRST_UNLOCK) } {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_share_a_file_that_goes_with_the_last_of_them() {
        let mut files = UnnamedFiles::default();
        let small: Vec<_> = (0..10u8).map(|n| vec![n; 3000 + usize::from(n)]).collect();
        let kept: Vec<_> = small
            .iter()
            .map(|b| files.put(&NSData::with_bytes(b)).unwrap())
            .collect();
        let first = Arc::downgrade(&files.last.as_ref().unwrap().map);
        // (The files' own and one of each piece.)
        assert_eq!(first.strong_count(), 11);
        let large = vec![7; FILE + 1];
        assert_eq!(
            files.put(&NSData::with_bytes(&large)).unwrap().to_vec(),
            large
        );
        for (data, bytes) in kept.iter().zip(&small) {
            assert_eq!(&data.to_vec(), bytes);
        }
        drop(kept);
        assert_eq!(first.strong_count(), 0);
        let prefix = format!("nsh-unnamed-{}-", std::process::id());
        let left = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten();
        assert!(
            !left
                .into_iter()
                .any(|file| file.file_name().to_string_lossy().starts_with(&prefix)),
            "a file has a name"
        );
    }
}
