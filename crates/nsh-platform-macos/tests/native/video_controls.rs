//! A video whose `controls` change keeps its picture and its position: with
//! `paused` changed in the same update, just after it or long before, and at
//! the video's end. AVFoundation gives a view made just before the player
//! pauses no frame (`readyForDisplay` stays false: the video is black), and one
//! made after shows the position last sought. The first is a race: those cases
//! run a few rounds.
//!
//! `NSH_VIDEO_CONTROLS_CHECK_ONLY=1` runs it alone.
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{
        Encode, Encoding, MainThreadMarker, MainThreadOnly, Message, msg_send,
        rc::{Retained, autoreleasepool},
        runtime::{AnyClass, AnyObject, Bool, NSObjectProtocol},
    },
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

/// Rounds of the cases that race the first frame.
const ROUNDS: usize = 4;

static PAUSED: AtomicBool = AtomicBool::new(true);
static CONTROLS: AtomicBool = AtomicBool::new(false);

#[component]
fn Page() -> impl IntoElement {
    let paused = signal(PAUSED.load(Ordering::SeqCst));
    let controls = signal(CONTROLS.load(Ordering::SeqCst));
    set_interval(Duration::from_millis(2), move || {
        // One update carries both.
        batch(|| {
            controls.set(CONTROLS.load(Ordering::SeqCst));
            paused.set(PAUSED.load(Ordering::SeqCst));
        });
    });
    video(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/host/clip.mp4"))
        .muted(true)
        .paused(move || paused.get())
        .controls(move || controls.get())
        .w(px(200.0))
        .h(px(200.0))
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

// SAFETY: the layout and encoding of CoreMedia's `CMTime`.
unsafe impl Encode for CMTime {
    const ENCODING: Encoding = Encoding::Struct(
        "?",
        &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
    );
}

/// What shows a player: an `AVPlayerView`, or an `AVPlayerLayer` in a view.
struct Shown {
    controls: bool,
    screen: Retained<AnyObject>,
}

impl Shown {
    fn find(view: &NSView) -> Option<Self> {
        // Key-value observing puts a subclass of its own in between.
        let is = |name| AnyClass::get(name).is_some_and(|cls| view.isKindOfClass(cls));
        let controls = is(c"AVPlayerView");
        if controls {
            let screen: Retained<AnyObject> = view.retain().into();
            return Some(Shown { controls, screen });
        }
        if is(c"NshVideoLayerView") {
            let screen: Retained<AnyObject> = view.layer()?.into();
            return Some(Shown { controls, screen });
        }
        view.subviews().iter().find_map(|v| Self::find(&v))
    }

    fn ready(&self) -> bool {
        // SAFETY: AVPlayerLayer's and AVPlayerView's getter.
        let ready: Bool = unsafe { msg_send![&self.screen, isReadyForDisplay] };
        ready.as_bool()
    }

    fn player(&self) -> Retained<AnyObject> {
        // SAFETY: AVPlayerLayer's and AVPlayerView's getter; NSH set it.
        unsafe { msg_send![&self.screen, player] }
    }

    /// The position in seconds.
    fn time(&self) -> f64 {
        // SAFETY: AVPlayer's getter.
        let time: CMTime = unsafe { msg_send![&self.player(), currentTime] };
        time.value as f64 / f64::from(time.timescale.max(1))
    }

    fn rate(&self) -> f32 {
        // SAFETY: AVPlayer's getter.
        unsafe { msg_send![&self.player(), rate] }
    }
}

fn pump(seconds: f64) {
    autoreleasepool(|_| {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
    });
}

/// Runs the loop until `done` of what shows the video, or for `limit`
/// seconds; whether it was done.
fn until(root: &NSView, limit: f64, done: impl Fn(&Shown) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs_f64(limit);
    loop {
        if autoreleasepool(|_| Shown::find(root).is_some_and(|shown| done(&shown))) {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        pump(0.002);
    }
}

fn time(root: &NSView) -> f64 {
    autoreleasepool(|_| Shown::find(root).expect("a video").time())
}

/// What the video does around the change of its `controls`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Case {
    /// It was paused long before.
    PausedBefore,
    /// It pauses in the same update.
    PausesWith,
    /// It pauses in the next one.
    PausesAfter,
    /// It was paused, and plays on from the same update.
    PlaysWith,
    /// It played to its end, twice.
    Ended,
}

/// Plays the clip and changes `controls` from `from`; what is wrong with the
/// picture then, if anything.
fn change(mtm: MainThreadMarker, from: bool, case: Case) -> Result<(), String> {
    CONTROLS.store(from, Ordering::SeqCst);
    PAUSED.store(true, Ordering::SeqCst);
    // SAFETY: created on the main thread and retained until after close.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(240.0, 240.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (240, 240),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    app.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.orderFront(None);
    let root = app.view();
    assert!(
        until(&root, 10.0, Shown::ready),
        "the clip never showed its first frame"
    );
    PAUSED.store(false, Ordering::SeqCst);
    assert!(
        until(&root, 5.0, |shown| shown.time() > 0.6),
        "the clip never played"
    );
    let pause = || {
        PAUSED.store(true, Ordering::SeqCst);
        assert!(until(&root, 5.0, |shown| shown.rate() == 0.0), "no pause");
        pump(0.3);
    };
    match case {
        Case::PausedBefore | Case::PlaysWith => {
            pause();
            CONTROLS.store(!from, Ordering::SeqCst);
            PAUSED.store(case == Case::PausedBefore, Ordering::SeqCst);
        }
        Case::PausesWith => {
            CONTROLS.store(!from, Ordering::SeqCst);
            PAUSED.store(true, Ordering::SeqCst);
        }
        Case::PausesAfter => {
            CONTROLS.store(!from, Ordering::SeqCst);
            assert!(until(&root, 5.0, |shown| shown.controls != from));
            PAUSED.store(true, Ordering::SeqCst);
        }
        Case::Ended => {
            let ended = |shown: &Shown| shown.time() > 2.9 && shown.rate() == 0.0;
            assert!(until(&root, 10.0, ended), "the clip never ended");
            pause();
            PAUSED.store(false, Ordering::SeqCst);
            assert!(until(&root, 5.0, |shown| shown.time() < 1.0), "no replay");
            assert!(until(&root, 10.0, ended), "the replay never ended");
            pause();
            CONTROLS.store(!from, Ordering::SeqCst);
        }
    }
    let before = time(&root);
    let plays = case == Case::PlaysWith;
    assert!(
        until(&root, 5.0, |shown| shown.controls != from
            && (shown.rate() != 0.0) == plays),
        "the change never came"
    );
    let ready = until(&root, 1.5, Shown::ready);
    // A jump shows a moment after the change.
    pump(0.3);
    let after = time(&root);
    app.stop();
    window.close();
    pump(0.1);
    if !ready {
        return Err("no picture".into());
    }
    if after < before - 0.05 || !plays && after > before + 0.5 {
        return Err(format!("moved from {before:.2} s to {after:.2} s"));
    }
    Ok(())
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    let mut wrong = Vec::new();
    for (case, rounds) in [
        (Case::PausedBefore, 2),
        (Case::PausesWith, ROUNDS),
        (Case::PausesAfter, 2),
        (Case::PlaysWith, 2),
        (Case::Ended, 1),
    ] {
        for from in [true, false] {
            for round in 0..rounds {
                if let Err(problem) = change(mtm, from, case) {
                    wrong.push(format!(
                        "controls {from} -> {}, {case:?}, round {round}: {problem}",
                        !from
                    ));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "a change of `controls` lost the picture or the position:\n{}",
        wrong.join("\n")
    );
    println!("video_controls: a change of `controls` keeps the picture and the position");
}
