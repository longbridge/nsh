//! What a module's main-thread function shows system UI over: the surface
//! that ran it. Modules outside NSH (nshm) run UIKit code with
//! `run_on_main_thread`; while such a function runs, its surface is
//! current here, so a camera or a share sheet a module presents covers
//! that surface's window ([`presenting_controller`]) and a popover points
//! at the view of the element it belongs to ([`native_view`]), as the
//! system UI NSH shows itself does.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use dispatch2::{DispatchQueue, DispatchTime, MainThreadBound};
use nsh_core::{NodeId, ROOT_ID};
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_ui_kit::{UIApplication, UIView, UIViewController, UIWindow, UIWindowScene};

use crate::mount::SharedMounter;

thread_local! {
    /// The mounter of the surface whose main-thread function runs now.
    static CURRENT: RefCell<Option<SharedMounter>> = const { RefCell::new(None) };
}

/// Runs `f` with `mounter`'s surface as the current one.
pub(crate) fn run_for(mounter: SharedMounter, f: impl FnOnce()) {
    let previous = CURRENT.with_borrow_mut(|current| current.replace(mounter));
    f();
    CURRENT.with_borrow_mut(|current| *current = previous);
}

/// The native view of element `node` (its `ref`'s node, `NodeRef` in a
/// module's arguments) of the surface whose function a module runs on the
/// main thread (`run_on_main_thread`), in the surface or in one of its
/// modals; [`ROOT_ID`] is the surface's root view. For system UI that
/// belongs to an element: a popover's source view, a menu's anchor. Take
/// it while the function runs and keep it as long as the UI needs it.
///
/// For anchoring and presenting system UI only: a module never changes,
/// re-parents, restyles or removes a view NSH owns.
///
/// `None` outside such a function, when no view of the surface carries
/// `node` (not rendered, or removed since), or while a batch is being
/// applied to the surface. The view may be out of a window (a screen not
/// shown); check its `window()` before pointing at it.
pub fn native_view(mtm: MainThreadMarker, node: NodeId) -> Option<Retained<UIView>> {
    let mounter = CURRENT.with_borrow(Clone::clone)?;
    let mounter = mounter.get(mtm).try_borrow().ok()?;
    mounter.as_ref()?.ui_view(node)
}

/// The controller to present system UI over from a function a module runs
/// on the main thread (`run_on_main_thread`): the top one of the window of
/// the surface that ran it, else of the application's key window. `None`
/// when there is no window to present over.
///
/// For presenting system UI only: a module presents over it and never
/// changes, re-parents, restyles or removes a view NSH owns.
pub fn presenting_controller(mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
    if let Some(view) = native_view(mtm, ROOT_ID)
        && let Some(top) = crate::system::top_controller(&view)
    {
        return Some(top);
    }
    // A window is in no window itself (`UIView.window` of it is nil).
    let root = key_window(mtm)?.rootViewController()?;
    Some(crate::system::top_presented(root))
}

/// How long a presentation waits before it looks again at what is in its
/// way, in milliseconds (a frame).
const LOOK_MS: u64 = 16;

/// The most looks it makes (ten seconds: a sheet's transition is half of
/// one, but Quick Look loads before it shows, for seconds on a busy device).
const MAX_LOOKS: u32 = (10_000 / LOOK_MS) as u32;

/// Presents `controller` over `view`'s window once nothing there is
/// appearing or leaving, what the batch being applied closes included: UIKit
/// drops what is presented over a controller in a transition, and tells
/// nobody. `done` hears once whether it shows: when it is all there, or when
/// there is no window to present over, the transition does not end or UIKit
/// refuses.
pub(crate) fn present_settled(
    view: &UIView,
    controller: Retained<UIViewController>,
    done: impl FnOnce(bool) + 'static,
) {
    present_settled_while(view, controller, || true, done);
}

/// [`present_settled`], given up if `wanted` no longer holds when the way is
/// free.
pub(crate) fn present_settled_while(
    view: &UIView,
    controller: Retained<UIViewController>,
    wanted: impl Fn() -> bool + 'static,
    done: impl FnOnce(bool) + 'static,
) {
    let done: Done = Box::new(done);
    // What covers the whole screen (a preview shown already) takes the view
    // out of its window.
    let Some(window) = view.window().or_else(|| key_window(view.mtm())) else {
        return done(false);
    };
    let presentation = Presentation {
        window,
        controller,
        wanted: Box::new(wanted),
        done: Rc::new(Cell::new(Some(done))),
        looks: 0,
    };
    // The batch closes a sheet after its commands.
    presentation.later(0, Presentation::look);
}

/// What hears whether a controller shows.
type Done = Box<dyn FnOnce(bool)>;

/// One [`present_settled`].
struct Presentation {
    window: Retained<UIWindow>,
    controller: Retained<UIViewController>,
    wanted: Box<dyn Fn() -> bool>,
    done: Rc<Cell<Option<Done>>>,
    looks: u32,
}

impl Presentation {
    /// Presents the controller if nothing is in its way.
    fn look(self) {
        if !(self.wanted)() {
            return self.finish(false);
        }
        let Some(root) = self.window.rootViewController() else {
            return self.finish(false);
        };
        let top = crate::system::top_presented(root);
        // What the top one still presents is leaving (`top_presented`).
        if top.presentedViewController().is_some() || top.isBeingPresented() {
            return self.again(Self::look);
        }
        let done = self.done.clone();
        let controller = self.controller.clone();
        let shown = block2::RcBlock::new(move || match done.take() {
            Some(done) => done(true),
            // Too late: it was answered that it does not show.
            None => controller.dismissViewControllerAnimated_completion(false, None),
        });
        top.presentViewController_animated_completion(&self.controller, true, Some(&shown));
        self.again(move |this| this.watch(top));
    }

    /// UIKit takes a moment to present the controller over `top`, or refuses
    /// with a line in the log, and the completion never runs.
    fn watch(self, top: Retained<UIViewController>) {
        // Its completion answers, or did.
        if self.controller.presentingViewController().is_some() || self.answered() {
            return;
        }
        if top.presentedViewController().is_some() {
            // Another one was faster, and is what to present over now.
            return self.again(Self::look);
        }
        self.again(move |this| this.watch(top));
    }

    fn answered(&self) -> bool {
        let done = self.done.take();
        let answered = done.is_none();
        self.done.set(done);
        answered
    }

    fn finish(self, shown: bool) {
        if let Some(done) = self.done.take() {
            done(shown);
        }
    }

    /// Goes on with `next` in a frame, or gives up.
    fn again(mut self, next: impl FnOnce(Self) + 'static) {
        if self.looks >= MAX_LOOKS {
            return self.finish(false);
        }
        self.looks += 1;
        self.later(LOOK_MS, next);
    }

    fn later(self, ms: u64, next: impl FnOnce(Self) + 'static) {
        let mtm = self.window.mtm();
        let next = MainThreadBound::new((self, next), mtm);
        let when = DispatchTime::NOW.time((ms * 1_000_000) as i64);
        let waits = DispatchQueue::main().after(when, move || {
            if let Some(mtm) = MainThreadMarker::new() {
                let (this, next) = next.into_inner(mtm);
                next(this);
            }
        });
        if let Err(err) = waits {
            log::error!("cannot wait to present: {err:?}");
        }
    }
}

/// The key window of the application's foreground scenes.
fn key_window(mtm: MainThreadMarker) -> Option<Retained<UIWindow>> {
    let app = UIApplication::sharedApplication(mtm);
    let scenes = app.connectedScenes();
    for scene in scenes.iter() {
        let Ok(scene) = scene.downcast::<UIWindowScene>() else {
            continue;
        };
        if let Some(window) = scene.windows().iter().find(|w| w.isKeyWindow()) {
            return Some(window);
        }
    }
    None
}
