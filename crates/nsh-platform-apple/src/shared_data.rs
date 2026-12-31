//! Rust's bytes as `NSData` without a copy.

use std::{ffi::c_void, ptr::NonNull};

use block2::RcBlock;
use objc2::{AllocAnyThread, rc::Retained};
use objc2_foundation::NSData;

/// `bytes` as `NSData`, not copied: the data keeps `bytes` until it is
/// freed, on whichever thread that is. `bytes` always gives the same slice
/// and nothing changes it, as an `Arc<[u8]>` or an [`nsh_core::ImageData`].
pub fn shared_data(bytes: impl AsRef<[u8]> + Send + Sync + 'static) -> Retained<NSData> {
    // Boxed so that moving it into the block moves no byte it gives.
    let bytes = Box::new(bytes);
    let slice = (*bytes).as_ref();
    let (pointer, length) = (NonNull::from(slice).cast::<c_void>(), slice.len());
    let release = RcBlock::new(move |_: NonNull<c_void>, _: usize| {
        // Dropped with the block, which goes with the data.
        let _ = &bytes;
    });
    // SAFETY: `pointer` and `length` are `bytes`', which the deallocator
    // block keeps alive and unchanged until the data no longer needs them.
    unsafe {
        NSData::initWithBytesNoCopy_length_deallocator(
            NSData::alloc(),
            pointer,
            length,
            Some(&release),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use super::shared_data;

    #[test]
    fn data_shares_the_bytes_and_drops_them_with_itself() {
        struct Bytes(Vec<u8>, Arc<AtomicBool>);
        impl AsRef<[u8]> for Bytes {
            fn as_ref(&self) -> &[u8] {
                &self.0
            }
        }
        impl Drop for Bytes {
            fn drop(&mut self) {
                self.1.store(true, Ordering::Relaxed);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let bytes = Bytes(b"clip".to_vec(), dropped.clone());
        let at = bytes.0.as_ptr();
        let data = objc2::rc::autoreleasepool(|_| shared_data(bytes));
        assert_eq!(data.to_vec(), b"clip");
        // SAFETY: the slice is only asked where it is.
        assert_eq!(unsafe { data.as_bytes_unchecked() }.as_ptr(), at);
        assert!(!dropped.load(Ordering::Relaxed));
        drop(data);
        assert!(dropped.load(Ordering::Relaxed));
    }
}
