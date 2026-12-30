//! Core Animation's drawing threads, made ready before a canvas moves to
//! them.
//!
//! The first layer of a process that draws asynchronously makes Core
//! Animation set up its Metal renderer in the commit that shows it: 10 ms or
//! more on the main thread, in the middle of the animation that asked for
//! it. The renderer is the process's, so a small hidden layer drawn on
//! another thread sets it up, and canvases go on drawing on the main thread
//! until then.

use std::cell::Cell;

use dispatch2::{DispatchQoS, DispatchQueue, GlobalQueueIdentifier, MainThreadBound};
use objc2::{
    ClassType, MainThreadMarker, Message, define_class, msg_send,
    rc::{Retained, autoreleasepool},
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGContext;
use objc2_quartz_core::{CALayer, CATransaction};

/// The layer's side in points: Core Animation draws smaller ones (16
/// points) without its renderer.
const SIDE: f64 = 32.0;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Cold,
    Warming,
    Ready,
}

thread_local! {
    /// The renderer's state, on the main thread.
    static STATE: Cell<State> = const { Cell::new(State::Cold) };
}

define_class!(
    /// Paints something of its own: a layer left empty needs no renderer.
    #[unsafe(super(CALayer))]
    #[name = "NshCanvasWarmUp"]
    struct WarmUp;

    impl WarmUp {
        #[unsafe(method(drawInContext:))]
        fn draw_in_context(&self, cx: &CGContext) {
            let circle = CGRect::new(CGPoint::new(4.0, 4.0), CGSize::new(SIDE - 8.0, SIDE - 8.0));
            CGContext::stroke_ellipse_in_rect(Some(cx), circle);
        }
    }
);

/// The layer on its way through the thread that draws it.
struct Sent(Retained<WarmUp>);

// SAFETY: Core Animation's layers may be used from any thread, one at a
// time: the main thread lets go of this one when it hands it over, and gets
// it back once it is drawn. `drawInContext:` reads no state.
unsafe impl Send for Sent {}

impl Sent {
    fn draw(&self) {
        autoreleasepool(|_| {
            CATransaction::begin();
            self.0.setNeedsDisplay();
            self.0.displayIfNeeded();
            CATransaction::commit();
            // This thread has no run loop to commit it.
            CATransaction::flush();
        });
    }
}

/// Whether a canvas may move to Core Animation's drawing threads. The first
/// time, starts getting them ready with a layer in `host`, a layer in a
/// window: the canvas asks again as it paints.
pub(crate) fn ready(host: &CALayer) -> bool {
    match STATE.get() {
        State::Ready => return true,
        State::Warming => return false,
        State::Cold => STATE.set(State::Warming),
    }
    let host = MainThreadBound::new(host.retain(), mtm());
    // `host` may be drawing now: its layers change after.
    DispatchQueue::main().exec_async(move || {
        // SAFETY: `+new` of a CALayer subclass.
        let layer: Retained<WarmUp> = unsafe { msg_send![WarmUp::class(), new] };
        layer.setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(SIDE, SIDE)));
        layer.setContentsScale(2.0);
        layer.setDrawsAsynchronously(true);
        layer.setHidden(true);
        host.get(mtm()).addSublayer(&layer);
        let layer = Sent(layer);
        DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
            DispatchQoS::UserInitiated,
        ))
        .exec_async(move || {
            layer.draw();
            DispatchQueue::main().exec_async(move || {
                let layer = layer;
                layer.0.removeFromSuperlayer();
                STATE.set(State::Ready);
            });
        });
    });
    false
}

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("canvases paint on the main thread")
}
