//! A running app: what the engine asks of it and tells it.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use nsh_core::{EventKind, EventPayload, NodeId, Op};
use nshs::Vm;

use crate::{Covered, Shared, errors, payload};

/// A running app.
pub struct App {
    pub(crate) vm: Vm,
    pub(crate) shared: Rc<RefCell<Shared>>,
    /// Whether it has waited for something to do ([`App::work_while_idle`]).
    pub(crate) started: bool,
    /// Wakes the engine when work in the background ends.
    pub(crate) waker: std::task::Waker,
}

/// The engine's wake ([`Options::wake`](crate::Options::wake)) for work in the background.
pub(crate) struct Wake(Arc<dyn Fn() + Send + Sync>);

impl std::task::Wake for Wake {
    fn wake(self: Arc<Self>) {
        (self.0)();
    }
}

/// Why an app did not start: its diagnostics or the error it threw.
#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// Told what an app throws and does not catch.
pub type OnError = Rc<dyn Fn(&str)>;

/// After how many calls a function is compiled once the app has started: what
/// it does in every frame then is native within its first moments.
pub(crate) const CALLS_ONCE_STARTED: u32 = 20;

/// The same for functions whose native code is in the app's package: it only
/// has to be put in place, which takes as long as a few calls.
pub(crate) const READY_CALLS_ONCE_STARTED: u32 = 2;

/// From how many views taken out (and a quarter of the app's) the next idle
/// moment frees them ([`App::work_while_idle`]).
pub(crate) const MANY_REMOVED: usize = 256;

/// By how many more elements than were left last time the next idle moment
/// frees those taken out, when they went with few views.
const MANY_MORE: usize = 1024;

/// About what an element takes in the core, with its style and layout: what
/// freeing some is worth, next to marking all the app holds.
const ELEMENT_BYTES: usize = 1500;

impl App {
    /// What ran of the modules of [`Options::coverage`](crate::Options::coverage) by now.
    pub fn coverage(&self) -> Result<Vec<Covered>, String> {
        self.shared.borrow().coverage.covered()
    }
}

impl Drop for App {
    /// What waits for the app's functions is told they are gone.
    fn drop(&mut self) {
        let bridge = self.shared.borrow().bridge.clone();
        bridge.close();
    }
}

/// The name the runtime's handler of event `kind` goes by: its handler
/// prop's, or for the events only the runtime listens to (a page's or a
/// dialog's dismissal, `""` as a prop), its protocol name (`onDismiss`).
pub(crate) fn handler_key(kind: EventKind) -> &'static str {
    match kind.handler_name() {
        "" => kind.prop_name(),
        name => name,
    }
}

/// What the handler of event `kind` gets for `payload`, as JSON the
/// runtime parses ([`payload::event_json`]: nsh-js's values, a press's
/// default event included); empty for `undefined`.
pub(crate) fn payload_json(kind: EventKind, payload: &EventPayload) -> String {
    payload::event_json(kind, payload)
        .map(|v| v.to_string())
        .unwrap_or_default()
}

/// The files the user pasted or dropped with an event, which its handler
/// may read (`fs/promises` at their exact paths): not those of a drag that
/// only entered.
pub(crate) fn brought_files(kind: EventKind, payload: &EventPayload) -> Vec<String> {
    match (kind, payload) {
        (EventKind::Paste, EventPayload::Paste(paste)) => paste.uris.clone(),
        (
            EventKind::FileDrop,
            EventPayload::FileDrop(uris) | EventPayload::FileDropAt { uris, .. },
        ) => uris.clone(),
        (EventKind::FileDrop, EventPayload::FileContents(contents)) => contents.uris.clone(),
        _ => Vec::new(),
    }
}

impl App {
    pub(crate) fn new(vm: Vm, shared: Rc<RefCell<Shared>>) -> App {
        let waker = match shared.borrow().wake.clone() {
            Some(wake) => Arc::new(Wake(wake)).into(),
            None => std::task::Waker::noop().clone(),
        };
        App {
            vm,
            shared,
            started: false,
            waker,
        }
    }

    /// Moves the ops queued since the last call to `out`.
    pub fn take_ops(&mut self, out: &mut Vec<Op>) {
        self.take_ops_in_runs(out, &mut Vec::new());
    }

    /// [`App::take_ops`], and where in `out` each update of a component's
    /// props begins and ends (to `runs`): the core applies one in one batch.
    pub fn take_ops_in_runs(&mut self, out: &mut Vec<Op>, runs: &mut Vec<std::ops::Range<usize>>) {
        let bridge = self.shared.borrow().bridge.clone();
        bridge.sweep();
        let released = {
            let mut s = self.shared.borrow_mut();
            s.runs.take(out.len(), runs);
            // (The caller gives a large buffer's memory back.)
            match out.is_empty() {
                true => std::mem::swap(out, &mut s.ops),
                false => out.append(&mut std::mem::take(&mut s.ops)),
            }
            std::mem::take(&mut *s.released.borrow_mut())
        };
        if released.is_empty() {
            return;
        }
        let forget = {
            let mut s = self.shared.borrow_mut();
            for id in &released {
                s.tags.remove(id);
                s.lists.forget(*id);
            }
            if !s.bound_props.is_empty() {
                s.bound_props.retain(|(id, _), _| !released.contains(id));
            }
            s.kept = s.kept.min(s.tags.len());
            s.forget.take()
        };
        out.extend(released.iter().map(|&id| Op::Release { id }));
        if let Some(forget) = forget {
            let ids = released.iter().map(|&id| f64::from(id)).collect();
            let result = forget.call(&mut self.vm, (ids,));
            self.shared.borrow_mut().forget = Some(forget);
            if let Err(e) = result {
                errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
            }
        }
    }

    /// Whether ops are waiting.
    pub fn has_pending_ops(&self) -> bool {
        !self.shared.borrow().ops.is_empty()
    }

    /// Gives event `kind` on node `id` to its handler.
    pub fn dispatch_event(&mut self, id: NodeId, kind: EventKind, payload: &EventPayload) {
        // The menus' choices and the windows' reports: `nsh/desktop`'s.
        if self.desktop_event(id, kind, payload) {
            return;
        }
        {
            let mut s = self.shared.borrow_mut();
            s.brought = brought_files(kind, payload);
            s.brought_data = payload::files(payload);
        }
        self.dispatch(id, handler_key(kind), payload_json(kind, payload));
        let mut s = self.shared.borrow_mut();
        s.brought.clear();
        s.brought_data.clear();
    }

    /// Ends a call of the runtime: what it threw is reported, and the
    /// microtasks it queued run.
    pub(crate) fn settle(&mut self, result: Result<(), nshs::Error>) {
        if let Err(e) = result {
            errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
        }
        self.run_microtasks();
    }

    /// Runs the microtasks queued.
    pub(crate) fn run_microtasks(&mut self) {
        let recover = {
            let mut s = self.shared.borrow_mut();
            std::mem::take(&mut s.stopped)
                .then(|| s.recover.take())
                .flatten()
        };
        if let Some(recover) = recover {
            self.begin_call();
            let result = recover.call(&mut self.vm, ());
            self.shared.borrow_mut().recover = Some(recover);
            if let Err(e) = result {
                errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
            }
        }
        // Until none is left, nor any work in the background (such as
        // compressing) that ended: what it is for may queue others.
        loop {
            // (One that throws leaves the others queued.)
            while let Err(e) = self.vm.run_jobs() {
                errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
                if e.is_interrupt() {
                    return;
                }
            }
            let mut cx = std::task::Context::from_waker(&self.waker);
            match self.vm.poll_async(&mut cx) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
                    if e.is_interrupt() {
                        return;
                    }
                }
            }
        }
        // Unhandled rejections are logged only, as browsers do: the app's
        // error handler and the overlay get exceptions.
        while let Some(e) = self.vm.unhandled_rejection() {
            if e.is_interrupt() {
                return;
            }
            if !self.shared.borrow().budget.stopping() {
                let message = errors::shown(&e.to_string());
                log::error!(target: "js", "unhandled rejection: {message}");
            }
        }
    }

    /// Gives the handler `name` of node `id` `payload` (JSON).
    pub(crate) fn dispatch(&mut self, id: NodeId, name: &str, payload: String) {
        let Some(dispatcher) = self.shared.borrow_mut().dispatcher.take() else {
            return;
        };
        log::debug!("event {name} on {id}: {payload}");
        let result = dispatcher.call(&mut self.vm, (f64::from(id), name.to_owned(), payload));
        self.shared.borrow_mut().dispatcher = Some(dispatcher);
        self.settle(result);
    }

    /// Whether a long `<Each>` renders the rows past its first ones once the
    /// core asks for them: when it culls what is far from the viewport.
    pub fn set_lazy_rows(&mut self, lazy: bool) {
        self.shared.borrow_mut().lazy_rows = lazy;
    }

    /// The embedding app's event `name` with `data` (`host.on`'s listeners
    /// get it).
    pub fn host_event(&mut self, name: &str, data: nsh_core::JsonValue) {
        let Some(listener) = self.shared.borrow_mut().host_listener.take() else {
            log::warn!(target: "js", "host event `{name}` before the runtime listens");
            return;
        };
        let result = listener.call(&mut self.vm, (name.to_owned(), data.to_string()));
        self.shared.borrow_mut().host_listener = Some(listener);
        self.settle(result);
    }

    /// Moves the URLs of the fonts the app imported since the last call
    /// to `out`, for the engine to load.
    pub fn take_fonts(&mut self, out: &mut Vec<String>) {
        out.append(&mut self.shared.borrow_mut().fonts);
    }

    /// Whether `requestAnimationFrame` callbacks wait for a display frame.
    pub fn wants_frame(&mut self) -> bool {
        let Some(frames) = self.shared.borrow_mut().frames.take() else {
            return false;
        };
        let out = frames.1.call(&mut self.vm, ()).unwrap_or(false);
        self.shared.borrow_mut().frames = Some(frames);
        out
    }

    /// A display frame began `ago` before now: runs the
    /// `requestAnimationFrame` callbacks requested so far, with the
    /// frame's time.
    pub fn run_frame(&mut self, ago: std::time::Duration) {
        let Some((run, wants)) = self.shared.borrow_mut().frames.take() else {
            return;
        };
        if let Err(e) = run.call(&mut self.vm, (ago.as_secs_f64() * 1000.0,)) {
            errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
        }
        self.shared.borrow_mut().frames = Some((run, wants));
        self.run_microtasks();
    }

    /// When the first of the app's timers (`setTimeout`, `setInterval`) is
    /// due; `None` without timers.
    pub fn next_timer(&mut self) -> Option<std::time::Instant> {
        self.vm.next_timer()
    }

    /// Runs the timers due at `now`, with the microtasks they queue.
    pub fn run_timers(&mut self, now: std::time::Instant) {
        // (One that throws leaves those after it due.)
        while let Err(e) = self.vm.run_timers(now) {
            errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
            if e.is_interrupt() {
                break;
            }
        }
        self.run_microtasks();
    }

    /// Does what other threads asked for (the wake of [`Options::wake`](crate::Options::wake)).
    pub fn run_system(&mut self) {
        self.release_menus();
        self.run_extensions();
        self.run_microtasks();
    }

    /// The app's folders are at `base` from now on (`asset:` programs).
    pub fn set_asset_base(&mut self, base: Option<nsh_core::image::AssetBase>) {
        self.shared.borrow().bridge.set_asset_base(base);
    }

    /// A call into the app begins (its time budget counts from here);
    /// `false` once the app was stopped ([`App::fatal`]): nothing of it is
    /// to be called.
    pub fn begin_call(&self) -> bool {
        self.shared.borrow().budget.begin_call()
    }

    /// Whether code of the app was cut off because the engine stops.
    pub fn cut_off(&self) -> bool {
        self.shared.borrow().budget.cut_off()
    }

    /// Why the app was stopped, if it was: over its heap's limit, or a
    /// quota. Its views stay as they are.
    pub fn fatal(&self) -> Option<String> {
        self.shared.borrow().budget.fatal()
    }

    /// Stops the app for `reason` (the core refused an op over a quota).
    pub fn stop(&mut self, reason: String) {
        let budget = self.shared.borrow().budget.clone();
        budget.stop(reason);
    }

    /// How the app's theme file is read from now on.
    pub fn set_theme_tokens(&mut self, theme: nsh_core::element::ThemeTokens) {
        self.shared.borrow_mut().theme = theme;
    }

    /// The bytes of the app's live objects, and their number (a walk of the
    /// heap).
    pub fn heap_usage(&self) -> (u64, u64) {
        let objects = self.vm.heap_dump().iter().map(|t| t.count).sum();
        (self.heap_bytes(), objects)
    }

    /// The bytes of the app's live objects.
    pub fn heap_bytes(&self) -> u64 {
        self.vm.gc_stats().bytes_in_use as u64
    }

    /// The collector's work so far: how many times it held the app up, and
    /// for how long in all and at most.
    pub fn gc_pauses(&self) -> (u64, std::time::Duration, std::time::Duration) {
        let stats = self.vm.gc_stats();
        let time = std::time::Duration::from_nanos;
        (
            stats.pauses,
            time(stats.pause_total_ns),
            time(stats.pause_max_ns),
        )
    }

    /// Collects garbage now.
    pub fn collect_garbage(&mut self) {
        {
            let mut s = self.shared.borrow_mut();
            s.removed = 0;
            s.kept = s.tags.len();
        }
        self.vm.collect_gc();
    }

    /// Does some of what the app would have to stop for soon (a fraction of a
    /// millisecond of collecting garbage, putting compiled code in place),
    /// while it has nothing to do; `false`: there is nothing.
    pub fn work_while_idle(&mut self) -> bool {
        if !std::mem::replace(&mut self.started, true) {
            self.vm
                .compile_after(CALLS_ONCE_STARTED, READY_CALLS_ONCE_STARTED);
        }
        {
            let mut s = self.shared.borrow_mut();
            if s.kept == 0 {
                s.kept = s.tags.len();
            }
            // (Each counts once, whatever is in it: a page that took the place
            // of another shows in how many elements there are.)
            let more = s.tags.len().saturating_sub(s.kept);
            if s.removed >= MANY_REMOVED.max(s.tags.len() / 4)
                || s.removed > 0
                    && more >= MANY_MORE.max(s.kept / 2)
                    && more * ELEMENT_BYTES >= self.vm.gc_stats().bytes_in_use / 4
            {
                s.removed = 0;
                s.kept = s.tags.len();
                self.vm.collect_soon();
            }
        }
        self.vm.work_while_idle()
    }

    /// Whether nodes were collected that the core still has: the next
    /// [`App::take_ops`] releases them.
    pub fn has_released(&self) -> bool {
        !self.shared.borrow().released.borrow().is_empty()
    }

    /// Gives the memory that is free after a collection back to the system:
    /// when the app is idle.
    pub fn trim_memory(&mut self) {
        self.vm.trim_memory();
    }
}
