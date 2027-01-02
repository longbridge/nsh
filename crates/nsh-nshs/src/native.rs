//! `native:nsh`: what the runtime (`runtime/rt.ts`) tells the core.

use std::{cell::RefCell, rc::Rc};

use nsh_core::{NodeId, Op};
use nshs::{HostModule, Root, TsFunc};

use crate::{
    Shared, calls, command, environment, errors, list, redraw,
    shared::{Dispatcher, Held, HostListener},
    tree,
};

/// The module, with the functions of the parts of the runtime.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = command::natives(HostModule::new("native:nsh"), shared);
    let module = list::natives(module, shared);
    let module = calls::natives(module, shared);
    let module = tree::natives(module, shared);
    let module = redraw::natives(module, shared);
    let module = environment::natives(module, shared);
    // (Constructed for each node made: the core frees it with the object.)
    let released = shared.borrow().released.clone();
    let module = module.class(nshs::HostClass::<Held>::new("Held").constructor(
        move |id: f64, count: f64| Held {
            ids: id as NodeId..(id + 2.0 * count) as NodeId,
            released: released.clone(),
        },
    ));
    let module = module.func("setForget", {
        let s = shared.clone();
        move |cx: &mut nshs::HostCx, f: TsFunc<(Vec<f64>,), ()>| {
            s.borrow_mut().forget = Some(Root::new(cx, &f));
        }
    });
    let s = shared.clone();
    let module = module.func("hostAvailable", move || {
        let s = s.borrow();
        s.env.host || s.host.as_ref().is_some_and(|h| h.available())
    });
    let s = shared.clone();
    let module = module.func("hostParams", move || {
        s.borrow()
            .host
            .as_ref()
            .map_or_else(|| "{}".to_owned(), |h| h.params().to_string())
    });
    // The global `console` (`runtime/globals.ts`): whether a line of `level`
    // (`log::Level`'s number) is wanted, and one.
    let module = module.func(
        "logs",
        |level: f64| log::log_enabled!(target: "js", log_level(level)),
    );
    let module = module.func("log", |level: f64, line: String| {
        log::log!(target: "js", log_level(level), "{}", errors::shown(&line));
    });
    // What one of several listeners threw, the others still running.
    let s = shared.clone();
    let module = module.func("reportUncaught", move |message: String| {
        errors::failed(&s, false, &message);
    });
    // Debug builds: a signal the app writes in an effect is reported, once
    // for each place (`runtime/nsh.ts`), as by `nsh_core::reactive`.
    let module = module.func("reportsWrites", || cfg!(debug_assertions));
    let module = module.func("reportWrite", |_stack: String| {
        #[cfg(debug_assertions)]
        nsh_core::reactive::report_write("an effect", app_frame(&_stack), "");
    });
    let s = shared.clone();
    let module = module.func(
        "setHostListener",
        move |cx: &mut nshs::HostCx, f: HostListener| {
            s.borrow_mut().host_listener = Some(Root::new(cx, &f));
        },
    );
    // `import.meta.url` of the app's module `path`.
    let s = shared.clone();
    let module = module.func("metaUrl", move |path: String| {
        s.borrow().bridge.module_url(&path)
    });
    let s = shared.clone();
    let module = module.func("addFont", move |url: String| {
        s.borrow_mut().fonts.push(url);
    });
    // The touch responder (`runtime/rt.ts`'s, nsh-js's `touch.rs`): node
    // `id` takes the gesture's touches (`block`: native scroll views and
    // pans around it may not take them over; `moved`: taken by a move,
    // which ends the presses in it), or none does.
    let s = shared.clone();
    let module = module.func(
        "setJsResponder",
        move |id: f64, block: bool, moved: bool| {
            let id = id as NodeId;
            let ops = &mut s.borrow_mut().ops;
            if moved {
                ops.push(Op::Command {
                    id,
                    command: nsh_core::Command::EndPresses,
                });
            }
            ops.push(Op::Command {
                id,
                command: nsh_core::Command::SetJsResponder { block },
            });
        },
    );
    // The event being dispatched has a handler: the app may read the files
    // the user pasted or dropped with it. The handles of those it brings
    // whole (`NativeBlob`).
    let s = shared.clone();
    let module = module.func("deliversFiles", move || {
        let (bridge, uris) = {
            let mut s = s.borrow_mut();
            (s.bridge.clone(), std::mem::take(&mut s.brought))
        };
        bridge.grant_files(&uris);
        let mut s = s.borrow_mut();
        let data = std::mem::take(&mut s.brought_data);
        data.into_iter()
            .map(|data| {
                let id = bridge.next_id();
                s.web.blobs.insert(id, data);
                id as f64
            })
            .collect::<Vec<f64>>()
    });
    let s = shared.clone();
    let module = module.func("clearJsResponder", move || {
        s.borrow_mut().ops.push(Op::Command {
            id: 1,
            command: nsh_core::Command::ClearJsResponder,
        });
    });
    let s = shared.clone();
    let module = module.func("rootBack", move || {
        s.borrow_mut().ops.push(Op::Command {
            id: 1,
            command: nsh_core::Command::Back,
        });
    });
    let s = shared.clone();
    let module = module.func(
        "setRecover",
        move |cx: &mut nshs::HostCx, f: TsFunc<(), ()>| {
            s.borrow_mut().recover = Some(Root::new(cx, &f));
        },
    );
    let s = shared.clone();
    let module = module.func(
        "setHotFailed",
        move |cx: &mut nshs::HostCx, f: TsFunc<(), ()>| {
            let mut s = s.borrow_mut();
            // (Only a development build has `nsh:hot`.)
            s.ops.push(Op::TakeHotUpdates);
            s.hot_failed = Some(Root::new(cx, &f));
        },
    );
    let s = shared.clone();
    let module = module.func(
        "setFrames",
        move |cx: &mut nshs::HostCx, run: TsFunc<(f64,), ()>, wants: TsFunc<(), bool>| {
            s.borrow_mut().frames = Some((Root::new(cx, &run), Root::new(cx, &wants)));
        },
    );
    let s = shared.clone();
    module.func(
        "setDispatcher",
        move |cx: &mut nshs::HostCx, f: Dispatcher| {
            s.borrow_mut().dispatcher = Some(Root::new(cx, &f));
        },
    )
}

/// The first frame of `stack` in the app's code (`at f (App.tsx:3:5)` → `f
/// (App.tsx:3:5)`).
#[cfg(debug_assertions)]
pub(crate) fn app_frame(stack: &str) -> Option<&str> {
    let frames = stack.lines().filter_map(|l| l.trim().strip_prefix("at "));
    // (A frame without a location is of a function the compiler made.)
    let own =
        |frame: &&str| frame.contains(" (") && !frame.contains("(nsh:") && !frame.contains("(<");
    frames.into_iter().find(own)
}

/// The level the console writes at that has number `level`.
fn log_level(level: f64) -> log::Level {
    match level as u32 {
        1 => log::Level::Error,
        2 => log::Level::Warn,
        3 => log::Level::Info,
        _ => log::Level::Debug,
    }
}
