//! A file drag from another app, as AppKit tells a window's view of it:
//! `onFileDragOver` says where it is and which modifier keys are held, once
//! for each move or key change however often AppKit repeats its update, and
//! `onFileDrop` has the keys of the release.
//!
//! And a drag of text: `TextDrop` goes to the closest enabled view that
//! listens to it, and a `RichEditor` inserts it where it was let go, also
//! over its keyboard sink; an input's text, and a drag no view takes, are
//! left alone, and files and links go where they went.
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
use nsh_base::{
    input,
    rich_editor::{
        extensions::{ExtensionManager, kit::starter_kit, starter},
        model::Schema,
        state::{EditorState, EditorStateConfig},
        view::{EditorSession, NodeViews, RichEditorChange, rich_editor},
    },
};
use nsh_core::{EventKind, EventPayload, MouseEvent, prelude::*};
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
const LINK: &str = "https://example.com/a";
const FILE_URL: &str = "public.file-url";
const WEB_URL: &str = "public.url";
const TEXT: &str = "public.utf8-plain-text";
const HTML: &str = "public.html";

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

fn text_row(name: &'static str) -> nsh_core::element::View {
    let row = view().relative().w(px(200.0)).h(px(40.0)).on(
        EventKind::TextDrop,
        move |p: &EventPayload| {
            if let EventPayload::TextDrop(drop) = p {
                let at = drop.page_position;
                note(format!(
                    "{name} text {:?} html {:?} at {},{}",
                    drop.text, drop.html, at.x.0, at.y.0
                ));
            }
        },
    );
    if name != "text" {
        return row;
    }
    // Where the drag is, as an editor shows where the text would go.
    row.on_file_drag_enter(move |_: &FileDragEvent| note(format!("{name} enter")))
        .on_file_drag_over(move |e: &MouseEvent| {
            note(format!("{name} over {},{}", e.position.x.0, e.position.y.0));
        })
        .on_file_drag_leave(move || note(format!("{name} leave")))
}

fn session() -> EditorSession {
    let manager = ExtensionManager::with_core(vec![starter_kit()]).expect("the kit resolves");
    let schema = Schema::new(ExtensionManager::schema_spec(manager.extensions())).unwrap();
    let doc = schema
        .node_from_json(&serde_json::json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Hello"}]},
        ]}))
        .unwrap();
    let plugins = starter::plugins(&schema);
    let state =
        EditorState::create(EditorStateConfig::new(schema).doc(doc).plugins(plugins)).unwrap();
    EditorSession::new(state, NodeViews::new())
}

/// Where the rows are, by their middle.
const TEXT_ROW: f64 = 100.0;
const DISABLED_ROW: f64 = 140.0;
const BOTH_ROW: f64 = 180.0;
const EDITOR: f64 = 205.0;

#[component]
fn Scene() -> impl IntoElement {
    let session = session();
    let changed = session.clone();
    view()
        .size_full()
        .child(row("first"))
        .child(row("second"))
        .child(
            text_row("text").child(
                input()
                    .absolute()
                    .left(px(100.0))
                    .w(px(100.0))
                    .h(px(40.0))
                    .multiline(true)
                    .on_change(|text: &str| note(format!("input {text:?}"))),
            ),
        )
        .child(text_row("disabled").disabled(true))
        .child(
            text_row("both")
                .on_file_drag_enter(|_: &FileDragEvent| note("both enter".into()))
                .on_file_drag_leave(|| note("both leave".into()))
                .on_file_drop(|e: &FileDropEvent| {
                    note(format!(
                        "both drop {} {}",
                        e.uris.join(" "),
                        e.links.join(" ")
                    ));
                }),
        )
        .child(
            view().w(px(300.0)).h(px(100.0)).child(
                rich_editor()
                    .editor(session)
                    .on_change(move |_: &RichEditorChange| {
                        note(format!("editor {}", changed.state().doc()))
                    })
                    .size_full(),
            ),
        )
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

type Find = fn(MainThreadMarker) -> Option<Retained<NSView>>;

/// The text views of the window's inputs, in the page's order.
fn text_view(mtm: MainThreadMarker, n: usize) -> Option<Retained<NSView>> {
    fn collect(view: &NSView, found: &mut Vec<Retained<NSView>>) {
        if view.class().name() == c"NshTextView" {
            found.push(view.into());
        }
        for view in &view.subviews() {
            collect(&view, found);
        }
    }
    let mut found = Vec::new();
    let root = window_destination(mtm)?;
    collect(&root, &mut found);
    found.into_iter().nth(n)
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
    start(&[(FILE_URL, FILE)]);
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
    check_text();
}

/// A new drag of one item, its `data` by type.
fn start(data: &[(&str, &str)]) {
    on_main(|mtm| {
        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        for (kind, text) in data {
            board.setString_forType(&NSString::from_str(text), &NSString::from_str(kind));
        }
        let info = DraggingInfo::alloc(mtm).set_ivars(Drag::default());
        // SAFETY: NSObject's initializer.
        let info: Retained<DraggingInfo> = unsafe { msg_send![super(info), init] };
        info.ivars().board.set(Some(board));
        DRAG.set(Some(info));
    });
}

/// Drags `data` to `(x, y)` and lets it go there: what the views heard, or
/// `None` when the drag was refused, by every step alike.
fn drop_at(data: &[(&str, &str)], x: f64, y: f64) -> Option<Vec<String>> {
    drop_on(window_destination, data, x, y)
}

/// [`drop_at`], the drag told to the view `to` finds: AppKit tells the
/// deepest one registered at the point, which is an input's text view there.
fn drop_on(to: Find, data: &[(&str, &str)], x: f64, y: f64) -> Option<Vec<String>> {
    start(data);
    let took = [
        sel!(draggingEntered:),
        sel!(draggingUpdated:),
        sel!(prepareForDragOperation:),
        sel!(performDragOperation:),
    ]
    .map(|step| tell_to(to, step, x, y, false));
    tell_to(to, sel!(draggingEnded:), x, y, false);
    let heard = heard();
    if took == [false; 4] {
        assert_eq!(heard, [""; 0], "a refused drag says nothing");
        return None;
    }
    assert_eq!(took, [true; 4]);
    Some(heard)
}

fn check_text() {
    let text: &[_] = &[(TEXT, "a b")];
    let rich: &[_] = &[(TEXT, "a b"), (HTML, "a <b>b</b>")];
    let link: &[_] = &[(WEB_URL, LINK), (TEXT, LINK)];
    let file: &[_] = &[(FILE_URL, FILE), (TEXT, "/tmp/nsh-file-drag.txt")];

    assert_eq!(
        drop_at(text, 30.0, TEXT_ROW).unwrap(),
        [
            "text over 30,20",
            "text leave",
            r#"text text "a b" html "" at 30,100"#
        ]
    );
    assert_eq!(
        drop_at(rich, 30.0, TEXT_ROW).unwrap()[2..],
        [r#"text text "a b" html "a <b>b</b>" at 30,100"#]
    );
    // A link no view takes as a link, as its text; a file never.
    assert_eq!(
        drop_at(link, 30.0, TEXT_ROW).unwrap()[2..],
        [format!(r#"text text "{LINK}" html "" at 30,100"#)]
    );
    assert_eq!(drop_at(file, 30.0, TEXT_ROW), None);
    // An input there refuses what its own text view was not offered.
    assert_eq!(drop_at(text, 150.0, TEXT_ROW), None);
    assert_eq!(drop_at(text, 30.0, DISABLED_ROW), None);
    assert_eq!(drop_at(text, 30.0, 20.0), None, "a view of files alone");

    // A view that takes both hears of files and links as before, and no
    // enter and leave of a text drag whose place it does not listen to.
    assert_eq!(
        drop_at(text, 30.0, BOTH_ROW).unwrap(),
        [r#"both text "a b" html "" at 30,180"#]
    );
    assert_eq!(
        drop_at(link, 30.0, BOTH_ROW).unwrap(),
        [
            "both enter".into(),
            format!("both drop  {LINK}"),
            "both leave".into()
        ]
    );
    assert_eq!(
        drop_at(file, 30.0, BOTH_ROW).unwrap(),
        [
            "both enter".into(),
            format!("both drop {FILE} "),
            "both leave".into()
        ]
    );

    assert_eq!(
        drop_at(rich, 290.0, EDITOR).unwrap(),
        [r#"editor doc(paragraph("Helloa ", bold("b")))"#]
    );
    // Over the editor's keyboard sink, at its caret, as anywhere else in it.
    let sink: Find = |mtm| text_view(mtm, 1);
    assert_eq!(
        drop_on(sink, text, 1.0, EDITOR).unwrap(),
        [r#"editor doc(paragraph("a bHelloa ", bold("b")))"#]
    );
    // An input's own text view takes text itself, and no file it took not.
    let field: Find = |mtm| text_view(mtm, 0);
    assert_eq!(
        drop_on(field, text, 110.0, TEXT_ROW).unwrap(),
        [r#"input "a b""#]
    );
    println!("file_drag: text goes to the view that takes text");
}

/// Calls the destination's `method` with the drag at `(x, y)`, from the
/// window's content's top left corner, and Option held or not: whether it
/// takes the drag.
fn tell(method: Sel, x: f64, y: f64, option: bool) -> bool {
    tell_to(window_destination, method, x, y, option)
}

/// [`tell`], the view `to` finds rather than the window's.
fn tell_to(to: Find, method: Sel, x: f64, y: f64, option: bool) -> bool {
    on_main(|mtm| {
        let root = window_destination(mtm).expect("the window's destination");
        let view = to(mtm).expect("the destination");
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
                .set(root.convertPoint_toView(NSPoint::new(x, y), None));
            let info: &AnyObject = info;
            // SAFETY: a method of `NSDraggingDestination`, which takes the
            // info and answers an operation, a BOOL (the register's low byte)
            // or nothing.
            unsafe {
                let method_of = view.class().instance_method(method).expect("the method");
                let call: extern "C-unwind" fn(&NSView, Sel, &AnyObject) -> usize =
                    std::mem::transmute(method_of.implementation());
                call(&view, method, info) & 0xff != 0
            }
        })
    })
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
