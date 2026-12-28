//! Presenting a controller of the system's (the camera, the video picker)
//! over the surface that asked, also while a sheet over it closes or opens.

use std::{cell::Cell, ptr::NonNull, rc::Rc};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime, MainThreadBound};
use objc2::{
    MainThreadMarker,
    rc::{Retained, Weak},
    runtime::ProtocolObject,
};
use objc2_ui_kit::{
    UIViewController, UIViewControllerTransitionCoordinator,
    UIViewControllerTransitionCoordinatorContext, UIWindow,
};

/// The most waits for transitions before giving up: a transition takes one,
/// a look for one ending takes [`LOOK_MS`].
const MAX_WAITS: u32 = 120;

/// How long to wait before looking again at a transition that cannot tell
/// when it ends, in milliseconds (a frame).
const LOOK_MS: u64 = 16;

/// How often a controller that may come or go without a word is looked at,
/// in milliseconds.
pub(crate) const WATCH_MS: u64 = 500;

/// Presents `controller` over the top controller of `window` (the
/// surface's), once no transition runs there, and calls `done` with whether
/// it is presented. UIKit postpones a presentation over a controller whose
/// presented one is being dismissed (a sheet closing as the app asks) until
/// that dismissal ends, telling nothing of it meanwhile, and refuses one
/// over a controller being presented: that is waited for here first. UIKit
/// refuses silently, so a controller not presented by the next turn, nor
/// after `looks` more looks a frame apart, is one it refused; should UIKit
/// present it yet, it is dismissed.
pub(crate) fn present(
    controller: Retained<UIViewController>,
    window: Option<Retained<UIWindow>>,
    looks: u32,
    done: impl FnOnce(bool) + 'static,
) {
    Presenting {
        controller,
        window,
        waits: MAX_WAITS,
        looks,
        done,
    }
    .start();
}

/// A controller on its way to the screen.
struct Presenting<F> {
    controller: Retained<UIViewController>,
    window: Option<Retained<UIWindow>>,
    /// The waits for transitions left.
    waits: u32,
    /// The looks for the controller presented left.
    looks: u32,
    done: F,
}

impl<F: FnOnce(bool) + 'static> Presenting<F> {
    /// Hands the controller to UIKit once no transition runs.
    fn start(mut self) {
        // Presented since the last look: UIKit raises when asked again.
        if self.controller.presentingViewController().is_some() {
            return (self.done)(true);
        }
        // Found again after each wait: what closed meanwhile uncovered its
        // presenter, what was presented covers it.
        let Some(mut top) = self.window.as_ref().and_then(|w| w.rootViewController()) else {
            return (self.done)(false);
        };
        while let Some(next) = top.presentedViewController() {
            if next.isBeingDismissed() {
                break;
            }
            top = next;
        }
        let moving = match top.presentedViewController() {
            Some(leaving) => Some(leaving),
            None if top.isBeingPresented() => Some(top.clone()),
            None => None,
        };
        if let Some(moving) = moving {
            if self.waits == 0 {
                return (self.done)(false);
            }
            self.waits -= 1;
            return after_transition(&moving, move || self.start());
        }
        top.presentViewController_animated_completion(&self.controller, true, None);
        let mtm = MainThreadMarker::from(&*top);
        later(mtm, 0, move || self.look(top));
    }

    /// Looks whether the controller is presented over `top`.
    fn look(mut self, top: Retained<UIViewController>) {
        let presented = self.controller.presentingViewController().is_some();
        if presented {
            return (self.done)(true);
        }
        let mtm = MainThreadMarker::from(&*top);
        if self.looks == 0 {
            withdraw(mtm, Weak::from_retained(&self.controller));
            return (self.done)(false);
        }
        self.looks -= 1;
        // A sheet that began to close only after the controller was handed
        // over it: UIKit drops what it had not presented by then.
        let gone = top.viewIfLoaded().and_then(|view| view.window()).is_none();
        later(mtm, LOOK_MS, move || {
            if gone {
                self.start();
            } else {
                self.look(top);
            }
        });
    }
}

/// Dismisses `controller`, given up on, should UIKit present it yet: until
/// then only UIKit holds it, and it goes when it was refused.
fn withdraw(mtm: MainThreadMarker, controller: Weak<UIViewController>) {
    later(mtm, WATCH_MS, move || {
        let Some(late) = controller.load() else {
            return;
        };
        if late.presentingViewController().is_some() {
            return late.dismissViewControllerAnimated_completion(false, None);
        }
        withdraw(mtm, controller);
    });
}

/// Runs `then` on the main queue once the transition `moving` is in ends,
/// or a frame later when it cannot tell.
fn after_transition(moving: &UIViewController, then: impl FnOnce() + 'static) {
    let mtm = MainThreadMarker::from(moving);
    let once = Rc::new(Cell::new(Some(then)));
    let done = {
        let once = once.clone();
        RcBlock::new(
            move |_: NonNull<ProtocolObject<dyn UIViewControllerTransitionCoordinatorContext>>| {
                // The main queue's next turn: the transition is over by
                // then, and what it postponed has begun.
                if let Some(then) = once.take() {
                    later(mtm, 0, then);
                }
            },
        )
    };
    // Refused when the transition is already ending: look again shortly.
    let waiting = moving.transitionCoordinator().is_some_and(|coordinator| {
        coordinator.animateAlongsideTransition_completion(None, Some(&done))
    });
    if !waiting && let Some(then) = once.take() {
        later(mtm, LOOK_MS, then);
    }
}

/// Runs `f` on the main queue after `ms` milliseconds, or on its next turn.
pub(crate) fn later(mtm: MainThreadMarker, ms: u64, f: impl FnOnce() + 'static) {
    let f = MainThreadBound::new(f, mtm);
    let run = move || {
        let mtm = MainThreadMarker::new().expect("the main queue runs on the main thread");
        (f.into_inner(mtm))();
    };
    if ms == 0 {
        return DispatchQueue::main().exec_async(run);
    }
    let when = DispatchTime::NOW.time((ms * 1_000_000) as i64);
    if let Err(error) = DispatchQueue::main().after(when, run) {
        log::warn!("cannot look at a presented controller again: {error:?}");
    }
}
