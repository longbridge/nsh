//! A file drag from another app, as AppKit tells a window's view of it:
//! `onFileDragOver` says where it is and which modifier keys are held, once
//! for each move or key change however often AppKit repeats its update, and
//! `onFileDrop` has the keys of the release.
//!
//! No drag session starts: the check calls the view's `NSDraggingDestination`
//! methods with a dragging info of its own, over a pasteboard of its own, and
//! takes the place of `NSEvent.modifierFlags`. It owns its process.
//!
//! ```sh
//! NSH_FILE_DRAG_CHECK_ONLY=1 cargo test -p nsh-platform-macos --test native -- --ignored
//! ```

use std::{
    cell::{Cell, RefCell},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use dispatch2::DispatchQueue;
use nsh_core::{MouseEvent, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{
        ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Imp, NSObject, Sel},
        sel,
    },
    objc2_app_kit::{
        NSApplication, NSDragOperation, NSEvent, NSEventModifierFlags, NSPasteboard, NSView,
    },
    objc2_foundation::{NSPoint, NSString},
};

const CASE: &str = "NSH_FILE_DRAG_CASE";
const FILE: &str = "file:///tmp/nsh-file-drag.txt";

/// What the destinations heard, in order.
static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The modifier keys held, as `NSEvent.modifierFlags` says.
static HELD: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// The drag, on the main thread.
    static DRAG: RefCell<Option<Retained<DraggingInfo>>> = const { RefCell::new(None) };
}

fn note(what: String) {
    HEARD.lock().unwrap().push(what);
}

#[derive(Default)]
struct Drag {
    /// In the window's base coordinates.
    at: Cell<NSPoint>,
    board: Cell<Option<Retained<NSPasteboard>>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; the methods have
    // `NSDraggingInfo`'s signatures.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Drag]
    #[name = "NshTestDraggingInfo"]
    struct DraggingInfo;

    impl DraggingInfo {
        #[unsafe(method(draggingLocation))]
        fn location(&self) -> NSPoint {
            self.ivars().at.get()
        }

        #[unsafe(method(draggingSourceOperationMask))]
        fn mask(&self) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method_id(draggingPasteboard))]
        fn board(&self) -> Retained<NSPasteboard> {
            let board = self.ivars().board.take().expect("the drag's pasteboard");
            self.ivars().board.set(Some(board.clone()));
            board
        }
    }
);

/// In the place of `+modifierFlags`.
extern "C-unwind" fn modifier_flags(_: &AnyClass, _: Sel) -> NSEventModifierFlags {
    NSEventModifierFlags(HELD.load(Ordering::SeqCst))
}

fn hold_keys() {
    let method = NSEvent::class()
        .class_method(sel!(modifierFlags))
        .expect("AppKit has the method");
    // SAFETY: the function has the method's signature.
    unsafe {
        method.set_implementation(std::mem::transmute::<
            extern "C-unwind" fn(&AnyClass, Sel) -> NSEventModifierFlags,
            Imp,
        >(modifier_flags));
    }
}

fn row(name: &'static str) -> impl IntoElement {
    view()
        .w(px(200.0))
        .h(px(40.0))
        .on_file_drag_enter(move |e: &FileDragEvent| note(format!("{name} enter {}", e.uris.len())))
        .on_file_drag_over(move |e: &MouseEvent| {
            note(format!(
                "{name} over {},{} page {},{} alt {}",
                e.position.x.0,
                e.position.y.0,
                e.page_position.x.0,
                e.page_position.y.0,
                e.modifiers.alt
            ));
        })
        .on_file_drag_leave(move || note(format!("{name} leave")))
        .on_file_drop(move |e: &FileDropEvent| {
            note(format!(
                "{name} drop {} alt {}",
                e.uris.join(" "),
                e.modifiers.alt
            ));
        })
}

#[component]
fn Scene() -> impl IntoElement {
    view().size_full().child(row("first")).child(row("second"))
}

/// Runs `f` on the main thread, between its events.
fn on_main<R: Send>(f: impl FnOnce(MainThreadMarker) -> R + Send) -> R {
    let mut out = None;
    DispatchQueue::main().exec_sync(|| {
        out = Some(f(MainThreadMarker::new().expect("the main queue's thread")));
    });
    out.expect("the main queue ran it")
}

/// The view of `window` that takes drags: the one registered for them.
fn destination(view: &NSView) -> Option<Retained<NSView>> {
    if view.registeredDraggedTypes().count() > 0 {
        return Some(view.into());
    }
    view.subviews().iter().find_map(|view| destination(&view))
}

fn window_destination(mtm: MainThreadMarker) -> Option<Retained<NSView>> {
    NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .find_map(|window| destination(&*window.contentView()?))
}

/// What the destinations heard once the app handled what was sent to it.
fn heard() -> Vec<String> {
    std::thread::sleep(Duration::from_millis(300));
    on_main(|_| std::mem::take(&mut *HEARD.lock().unwrap()))
}

fn check() {
    let end = Instant::now() + Duration::from_secs(20);
    while !on_main(|mtm| window_destination(mtm).is_some()) {
        assert!(Instant::now() < end, "no view took drags");
        std::thread::sleep(Duration::from_millis(10));
    }
    on_main(|mtm| {
        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        board.setString_forType(
            &NSString::from_str(FILE),
            &NSString::from_str("public.file-url"),
        );
        let info = DraggingInfo::alloc(mtm).set_ivars(Drag::default());
        // SAFETY: NSObject's initializer.
        let info: Retained<DraggingInfo> = unsafe { msg_send![super(info), init] };
        info.ivars().board.set(Some(board));
        DRAG.set(Some(info));
    });
    let entered = sel!(draggingEntered:);
    let updated = sel!(draggingUpdated:);

    tell(entered, 30.0, 10.0, false);
    assert_eq!(
        heard(),
        ["first enter 1", "first over 30,10 page 30,10 alt false"]
    );
    for _ in 0..3 {
        tell(updated, 30.0, 10.0, false);
    }
    assert_eq!(heard(), [""; 0], "a drag that rests says nothing");
    tell(updated, 30.0, 10.0, true);
    assert_eq!(heard(), ["first over 30,10 page 30,10 alt true"]);
    tell(updated, 35.0, 10.0, true);
    assert_eq!(heard(), ["first over 35,10 page 35,10 alt true"]);
    tell(updated, 35.0, 52.0, true);
    assert_eq!(
        heard(),
        [
            "first leave",
            "second enter 1",
            "second over 35,12 page 35,52 alt true"
        ]
    );
    tell(sel!(prepareForDragOperation:), 35.0, 52.0, true);
    tell(sel!(performDragOperation:), 35.0, 52.0, true);
    HELD.store(0, Ordering::SeqCst);
    assert_eq!(
        heard(),
        [
            format!("second drop {FILE} alt true"),
            "second leave".into()
        ]
    );
}

/// Calls the destination's `method` with the drag at `(x, y)`, from the
/// window's content's top left corner, and Option held or not.
fn tell(method: Sel, x: f64, y: f64, option: bool) {
    on_main(|mtm| {
        let view = window_destination(mtm).expect("the destination");
        let held = if option {
            NSEventModifierFlags::Option.0
        } else {
            0
        };
        HELD.store(held, Ordering::SeqCst);
        DRAG.with_borrow(|info| {
            let info = info.as_ref().expect("the drag");
            info.ivars()
                .at
                .set(view.convertPoint_toView(NSPoint::new(x, y), None));
            let info: &AnyObject = info;
            // SAFETY: a method of `NSDraggingDestination`, which takes the
            // info and answers an operation or a BOOL, left unread.
            unsafe {
                let method_of = view.class().instance_method(method).expect("the method");
                let call: extern "C-unwind" fn(&NSView, Sel, &AnyObject) -> usize =
                    std::mem::transmute(method_of.implementation());
                call(&view, method, info);
            }
        });
    });
}

#[allow(clippy::field_reassign_with_default)]
pub(super) fn run_case() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(60));
        eprintln!("file drag check timed out");
        std::process::exit(2);
    });
    hold_keys();
    let mut options = platform::AppOptions::default();
    options.title = "File drag check".into();
    options.background = true;
    std::thread::spawn(|| {
        let done = std::panic::catch_unwind(check);
        std::process::exit(if done.is_ok() { 0 } else { 1 });
    });
    let _ = platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<Scene>()),
        options,
    );
    panic!("the check ends the process");
}

pub(super) fn run() {
    let output = Command::new(std::env::current_exe().unwrap())
        .arg("--ignored")
        .env(CASE, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("file_drag: moves and key changes are told once, and the drop has its keys");
}
