//! AppKit in the crate's unit tests.
//!
//! AppKit's views and pasteboards are the main thread's, and libtest runs
//! each test on a thread of its own. Two threads are not apart just because
//! they share no object: AppKit keeps state for all of them. The
//! notification a view posts as its frame changes, for one, is a single
//! object for the whole process, which lets go of the view it named before
//! with no lock: two threads at it release a view once too often, and it is
//! gone while in use. So these tests run one at a time, each with [`lock`]
//! held.

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    marker::PhantomData,
    sync::{Mutex, MutexGuard, PoisonError},
};

use objc2::{MainThreadMarker, ffi, rc::Retained};
use objc2_app_kit::NSPasteboard;

static APPKIT: Mutex<()> = Mutex::new(());

thread_local! {
    /// How many [`TestAppKit`] this thread has.
    static DEPTH: Cell<usize> = const { Cell::new(0) };
    static TURN: RefCell<Option<Turn>> = const { RefCell::new(None) };
}

/// This thread may use AppKit until the last of its guards goes.
#[must_use]
pub(crate) struct TestAppKit(PhantomData<*const ()>);

/// A lock, and a pool for what the test autoreleases with it: freed while no
/// other test uses AppKit, not as its thread ends.
struct Turn {
    pool: *mut c_void,
    _lock: MutexGuard<'static, ()>,
}

impl Turn {
    fn wait(lock: &'static Mutex<()>) -> Self {
        Self {
            // A test that failed with it left nothing half done in `()`.
            _lock: lock.lock().unwrap_or_else(PoisonError::into_inner),
            // SAFETY: popped in `drop`, on this thread: a lock's guard, and
            // so a `Turn`, stays on its own.
            pool: unsafe { ffi::objc_autoreleasePoolPush() },
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // The lock goes after this.
        // SAFETY: pushed in `wait`, and popped once.
        unsafe { ffi::objc_autoreleasePoolPop(self.pool) };
    }
}

/// Waits until no other test uses AppKit. A test takes it before its first
/// view or pasteboard, so that they go before it; a thread that has it may take
/// it again.
pub(crate) fn lock() -> TestAppKit {
    if DEPTH.get() == 0 {
        TURN.set(Some(Turn::wait(&APPKIT)));
    }
    DEPTH.set(DEPTH.get() + 1);
    TestAppKit(PhantomData)
}

impl Drop for TestAppKit {
    fn drop(&mut self) {
        if DEPTH.get() == 1 {
            // Out of the cell first: freeing views runs code of theirs.
            let turn = TURN.take();
            drop(turn);
        }
        DEPTH.set(DEPTH.get() - 1);
    }
}

/// Panics unless this thread has [`lock`]. Every [`crate::view::NshView`]
/// a test makes asks, whatever marker it is made with.
#[track_caller]
pub(crate) fn assert_locked() {
    assert!(
        DEPTH.get() > 0,
        "a test uses AppKit without its lock: \
         start it with `let _appkit = crate::test_appkit::lock();`"
    );
}

/// The marker to make detached views with. Panics without [`lock`].
#[track_caller]
pub(crate) fn marker() -> MainThreadMarker {
    assert_locked();
    // SAFETY: no other thread uses AppKit meanwhile, and the tests open no
    // window, start no application and keep each view on its thread.
    unsafe { MainThreadMarker::new_unchecked() }
}

/// An empty pasteboard of the test's own. Panics without [`lock`].
#[track_caller]
pub(crate) fn pasteboard() -> Retained<NSPasteboard> {
    assert_locked();
    let board = NSPasteboard::pasteboardWithUniqueName();
    board.clearContents();
    board
}

mod tests {
    use std::{
        panic::catch_unwind,
        rc::Rc,
        sync::mpsc::{RecvTimeoutError, channel},
        thread,
        time::Duration,
    };

    use objc2::{AnyThread, define_class, msg_send};
    use objc2_foundation::NSObject;

    use super::*;
    use crate::view::NshView;

    #[test]
    fn appkit_is_not_used_without_the_lock() {
        // SAFETY: the view is never made.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let made = || drop(NshView::new(mtm, 1, nsh_core::ViewKind::View));
        assert!(catch_unwind(made).is_err());
        assert!(catch_unwind(marker).is_err());
        assert!(catch_unwind(pasteboard).is_err());
        drop(lock());
        assert!(catch_unwind(marker).is_err(), "nor once it is let go of");
    }

    #[test]
    fn the_lock_is_held_until_its_last_guard_goes() {
        let first = lock();
        let again = lock();
        let (taken, other) = channel();
        let waiting = thread::spawn(move || {
            let _appkit = lock();
            taken.send(()).unwrap();
        });
        let soon = Duration::from_millis(50);
        assert_eq!(other.recv_timeout(soon), Err(RecvTimeoutError::Timeout));
        // Not in the order they were made.
        drop(first);
        marker();
        assert_eq!(other.recv_timeout(soon), Err(RecvTimeoutError::Timeout));
        drop(again);
        other.recv_timeout(Duration::from_secs(60)).unwrap();
        waiting.join().unwrap();
    }

    #[test]
    fn a_test_that_fails_with_the_lock_lets_the_next_have_it() {
        let failed = thread::spawn(|| {
            let _appkit = lock();
            // Not `panic!`: it would print as if a test had failed.
            std::panic::resume_unwind(Box::new(()));
        });
        assert!(failed.join().is_err());
        let _appkit = lock();
        marker();
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "NshTestAppKitFreed"]
        #[ivars = Freed]
        struct Probe;
    );

    /// This test's own, which no other test takes meanwhile.
    static ALONE: Mutex<()> = Mutex::new(());

    /// Whether the lock was still held as it was freed.
    struct Freed(Rc<Cell<Option<bool>>>);

    impl Drop for Freed {
        fn drop(&mut self) {
            self.0.set(Some(ALONE.try_lock().is_err()));
        }
    }

    #[test]
    fn what_a_test_autoreleased_is_freed_before_the_next_test() {
        let locked = Rc::new(Cell::new(None));
        let turn = Turn::wait(&ALONE);
        let probe = Probe::alloc().set_ivars(Freed(locked.clone()));
        // SAFETY: NSObject's initializer.
        let probe: Retained<Probe> = unsafe { msg_send![super(probe), init] };
        let _ = Retained::autorelease_ptr(probe);
        assert_eq!(locked.get(), None);
        drop(turn);
        assert_eq!(locked.get(), Some(true));
    }
}
