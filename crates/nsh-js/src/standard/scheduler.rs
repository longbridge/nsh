//! Engine-thread bridge for LLRT futures. I/O wakes the engine; idle VMs never poll.
use std::{
    cell::RefCell,
    future::Future,
    pin::pin,
    rc::Rc,
    sync::{Arc, Mutex},
    task::{Context as TaskContext, Poll, Wake, Waker},
};

use rquickjs::{AsyncContext, AsyncRuntime, Ctx};

type WakeCallback = Arc<dyn Fn() + Send + Sync>;
#[derive(Default)]
struct EngineWake(Mutex<Option<WakeCallback>>);
impl Wake for EngineWake {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        // Do not hold the mutex while invoking a host callback.
        let callback = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(callback) = callback {
            callback();
        }
    }
}

nsh_core::__if_websocket!({
    /// The tokio runtime JS's own futures do I/O on (the global
    /// `WebSocket`'s), made when the first such API is: a VM that uses none
    /// starts no I/O thread. (The runtime's Rust modules run on the core's
    /// executor and the engine's tokio runtime instead.)
    #[derive(Default)]
    struct Io(std::cell::OnceCell<tokio::runtime::Runtime>);
    impl Io {
        fn enter(&self) -> Option<tokio::runtime::EnterGuard<'_>> {
            self.0.get().map(tokio::runtime::Runtime::enter)
        }
    }
    impl Drop for Io {
        fn drop(&mut self) {
            if let Some(io) = self.0.take() {
                io.shutdown_background();
            }
        }
    }
    impl Scheduler {
        /// Starts the I/O runtime (once); JS entered after this runs inside it.
        pub(crate) fn start_io(&self) -> std::io::Result<()> {
            if self.io.0.get().is_none() {
                let io = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .thread_name("nsh-js-io")
                    .enable_all()
                    .build()?;
                let _ = self.io.0.set(io);
            }
            Ok(())
        }
    }
} else {
    /// No API of JS's own does I/O in this build.
    #[derive(Default)]
    struct Io;
    impl Io {
        fn enter(&self) {}
    }
});

pub(crate) struct Scheduler {
    wake: Arc<EngineWake>,
    io: Io,
}
impl Scheduler {
    pub(crate) fn new() -> Rc<Self> {
        Rc::new(Self {
            wake: Arc::new(EngineWake::default()),
            io: Default::default(),
        })
    }
    pub(crate) fn set_wake(&self, callback: WakeCallback) {
        *self.wake.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(callback);
    }
    pub(crate) fn disable(&self) {
        *self.wake.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    pub(crate) fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        #[allow(clippy::let_unit_value)] // no runtime in a build without one
        let _guard = self.io.enter();
        f()
    }
    /// Runtime configuration and context closures never await user code. A pending
    /// lock means a host bug (nested entry), not work that can be blocked on.
    pub(crate) fn ready<F: Future>(&self, future: F) -> F::Output {
        self.enter(
            || match pin!(future).poll(&mut TaskContext::from_waker(&self.waker())) {
                Poll::Ready(value) => value,
                Poll::Pending => panic!("nested asynchronous JS runtime entry"),
            },
        )
    }
    fn waker(&self) -> Waker {
        Waker::from(self.wake.clone())
    }
    pub(crate) fn poll_job(&self, runtime: &AsyncRuntime) -> Poll<Result<bool, AsyncContext>> {
        self.enter(|| {
            pin!(runtime.execute_pending_job())
                .poll(&mut TaskContext::from_waker(&self.waker()))
                .map(|result| result.map_err(|err| err.0))
        })
    }
}
impl Drop for Scheduler {
    fn drop(&mut self) {
        self.disable();
    }
}

/// Synchronous NSH entry surface backed by the async runtime's local context.
/// The JS values and their futures remain on the owning engine thread.
pub(crate) struct Context {
    inner: RefCell<Option<AsyncContext>>,
    scheduler: Rc<Scheduler>,
}
impl Context {
    pub(crate) fn full(runtime: &AsyncRuntime, scheduler: Rc<Scheduler>) -> rquickjs::Result<Self> {
        let inner = scheduler.ready(AsyncContext::full(runtime))?;
        Ok(Self {
            inner: RefCell::new(Some(inner)),
            scheduler,
        })
    }
    pub(crate) fn is_live(&self) -> bool {
        self.inner.borrow().is_some()
    }
    pub(crate) fn retire(&self) {
        self.inner.borrow_mut().take();
    }
    pub(crate) fn with<F, R>(&self, f: F) -> R
    where
        F: for<'js> FnOnce(Ctx<'js>) -> R,
    {
        let inner = self.inner.borrow();
        let inner = inner.as_ref().expect("live JS context");
        // SAFETY: `ready` polls the call once, here: `f` runs and its result
        // comes back, or both are dropped, before this function returns.
        let f = unsafe { VmThread::new(f) };
        let call = sendable(move |cx| {
            let result = f.into_inner()(cx);
            // SAFETY: as above.
            unsafe { VmThread::new(result) }
        });
        self.scheduler.ready(inner.with(call)).into_inner()
    }
}

/// Checks that `f` can be handed to [`AsyncContext::with`] in every build:
/// the bounds are the ones it has with `quickjs-jit`'s `parallel` feature.
fn sendable<F, R>(f: F) -> F
where
    F: for<'js> FnOnce(Ctx<'js>) -> R + Send,
    R: Send,
{
    f
}

/// A value of the VM's thread, handed to QuickJS where it may ask for a
/// `Send` one. It does with `quickjs-jit`'s `parallel` feature, which NSH does
/// not use but any other crate of the same build can turn on.
///
/// The runtime and its context never leave that thread: only `Host` has them,
/// it gives neither out, and it is `!Send`. QuickJS calls what is set on the
/// runtime while it runs JS, and drops it when it is replaced or the runtime
/// is freed, so on that thread too.
///
/// Reach the value through the methods: a closure that names the field
/// captures the field alone, without this type.
pub(crate) struct VmThread<T> {
    // Dropped first, so it checks the thread before the value is dropped.
    thread: MadeOn,
    value: T,
}

// SAFETY: `VmThread::new`'s caller keeps the value on the thread it was made on.
unsafe impl<T> Send for VmThread<T> {}

impl<T> VmThread<T> {
    /// # Safety
    ///
    /// The value is used and dropped on the current thread only.
    pub(crate) unsafe fn new(value: T) -> Self {
        Self {
            thread: MadeOn::here(),
            value,
        }
    }
    pub(crate) fn get(&self) -> &T {
        self.thread.check();
        &self.value
    }
    fn into_inner(self) -> T {
        self.value
    }
}

/// The thread a [`VmThread`] was made on, checked in debug builds; release
/// builds keep nothing.
struct MadeOn(#[cfg(debug_assertions)] std::thread::ThreadId);

impl MadeOn {
    fn here() -> Self {
        Self(
            #[cfg(debug_assertions)]
            std::thread::current().id(),
        )
    }
    fn check(&self) {
        #[cfg(debug_assertions)]
        assert_eq!(
            self.0,
            std::thread::current().id(),
            "a value of the VM's thread on another one"
        );
    }
}

#[cfg(debug_assertions)]
impl Drop for MadeOn {
    fn drop(&mut self) {
        // A second panic would abort and hide the first.
        if !std::thread::panicking() {
            self.check();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(debug_assertions)]
    #[test]
    fn a_value_of_the_vm_thread_is_refused_on_another() {
        // SAFETY: not kept, to see the check; an integer is `Send` anyway.
        let read = unsafe { VmThread::new(1) };
        let read = std::thread::spawn(move || *read.get());
        assert!(read.join().is_err());
        // SAFETY: as above.
        let dropped = unsafe { VmThread::new(1) };
        assert!(std::thread::spawn(move || drop(dropped)).join().is_err());
    }
}
