//! The VM apps run in.

use std::{cell::RefCell, rc::Rc};

use nshs::Vm;

use crate::{
    Error, Shared, animation, canvas, coverage, desktop, extensions, i18n, intl, keymap,
    manifest::Manifest, native, web,
};

/// The clock of the thread's engine: a test's moves by hand.
pub(crate) struct AppClock;

impl nshs::Clock for AppClock {
    fn now(&self) -> std::time::Instant {
        nsh_core::time::now()
    }

    fn unix_ms(&self) -> f64 {
        nsh_core::time::unix_ms()
    }

    fn performance_now(&self) -> Option<f64> {
        nsh_core::time::performance_now()
    }

    // (A timer without a delay is due at once, as in browsers.)
    fn least_delay(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
}

/// The most bytes a call of `zlib` makes of compressed ones, as on QuickJS
/// (`nsh-js`'s `standard/zlib.rs`).
pub(crate) const MAX_OUTPUT: u64 = 64 << 20;

/// The VM apps run in, with the host modules. To compile one it needs the
/// runtime's modules too, and to know the project ([`crate::sources::add`]).
pub(crate) fn new(shared: &Rc<RefCell<Shared>>, manifest: &Manifest) -> Result<Vm, Error> {
    let budget = shared.borrow().budget.clone();
    let heap = budget.max_heap().map_or(u64::MAX, |heap| heap as u64);
    nshs::modules::zlib::limit_output(heap.min(MAX_OUTPUT));
    let mut vm = Vm::with_config(nshs::VmConfig {
        interruptible: true,
        // (What a promise rejects as the app starts is no reason not to.)
        host_runs_jobs: true,
        // (While it starts, an app runs most of its functions a few times, and
        // a small one that then waits for the user need not load the code
        // generator, some megabytes. Later: `CALLS_ONCE_STARTED`.)
        jit_tier_calls: 200,
        jit_ready_calls: 200,
        // (Until its first frame is there: compiling takes the machine from
        // that. One that computes for long goes on in native code.)
        jit_hold: std::time::Duration::from_millis(50),
        max_heap: budget.max_heap(),
        // (An app on the screen makes little garbage, and all the time: it is
        // not worth megabytes.)
        gc: nshs::GcConfig {
            min_heap: 512 << 10,
            // (But what it makes while it starts is there to stay.)
            start_heap: 4 << 20,
            ..Default::default()
        },
        ..Default::default()
    });
    // (The engine puts the code in place while it waits: `work_while_idle`.)
    if let Some(wake) = shared.borrow().wake.clone() {
        vm.on_compiled(move || wake());
    }
    vm.set_clock(AppClock);
    let watched = Rc::downgrade(shared);
    vm.set_watch(move || {
        let ops = watched
            .upgrade()
            .and_then(|s| s.try_borrow().map(|s| s.ops.len()).ok());
        budget.why_stop(ops.unwrap_or(0))
    });
    // nshs's `path`, `crypto` and `zlib` (nsh's `fs/promises`, `os`,
    // `process` come from its registries below).
    vm.register_extension(nshs::modules::path::entry)
        .map_err(|e| Error(e.to_string()))?;
    vm.register_extension(nshs::modules::crypto::entry)
        .map_err(|e| Error(e.to_string()))?;
    vm.register_extension(nshs::modules::zlib::entry)
        .map_err(|e| Error(e.to_string()))?;
    vm.set_console(|error, line| {
        if error {
            log::error!(target: "js", "{line}");
        } else {
            log::info!(target: "js", "{line}");
        }
    });
    vm.register_module(native::module(shared))
        .map_err(|e| Error(e.to_string()))?;
    vm.register_module(desktop::module(shared))
        .map_err(|e| Error(e.to_string()))?;
    vm.register_module(canvas::module(shared))
        .map_err(|e| Error(e.to_string()))?;
    vm.register_module(animation::module(shared))
        .map_err(|e| Error(e.to_string()))?;
    vm.register_module(keymap::module(shared))
        .map_err(|e| Error(e.to_string()))?;
    vm.register_module(extensions::module(shared))
        .map_err(|e| Error(e.to_string()))?;
    vm.register_module(i18n::module(shared))
        .map_err(|e| Error(e.to_string()))?;
    if manifest.coverage.is_some() {
        vm.register_module(coverage::module(shared))
            .map_err(|e| Error(e.to_string()))?;
    }
    vm.set_intl(intl::AppIntl(Rc::downgrade(shared)));
    vm.register_module(web::module(shared))
        .map_err(|e| Error(e.to_string()))?;
    Ok(vm)
}
