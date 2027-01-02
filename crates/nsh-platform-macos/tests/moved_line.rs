//! A line that goes into a list, or comes out of one, glides there in its
//! own AppKit view: the view it had stays in the window, and its first frames
//! are where it showed. AppKit views live on the main thread, so this test
//! runs without libtest's harness, on the process's own.

#[cfg(target_os = "macos")]
#[path = "support/display.rs"]
mod display;
#[cfg(target_os = "macos")]
#[path = "support/window.rs"]
mod test_window;

#[cfg(target_os = "macos")]
fn main() {
    if display::asleep() {
        println!("moved_line: skipped, the display is asleep");
        return;
    }
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        sync::atomic::{AtomicU32, Ordering},
        time::{Duration, Instant},
    };

    use nsh_base::rich_editor::{
        commands::CommandRegistry,
        extensions::starter,
        state::{EditorState, EditorStateConfig},
        view::{EditorSession, NodeViews, RichEditorClasses, rich_editor},
    };
    use nsh_core::{LayoutAnimation, LayoutCurve, LayoutTransition, element::Root, prelude::*};
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
        objc2_app_kit::{NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask},
        objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
    };
    use serde_json::json;

    /// How many times the list was asked to be turned on or off.
    static ASKED: AtomicU32 = AtomicU32::new(0);

    /// Three lines. The second becomes a list, and a line again.
    #[component]
    fn Lines() -> impl IntoElement {
        let line =
            |text: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": text}]});
        let schema = starter::schema();
        let doc = json!({"type": "doc", "content": [line("one"), line("two"), line("three")]});
        let doc = schema.node_from_json(&doc).unwrap();
        let plugins = starter::plugins(&schema);
        let state =
            EditorState::create(EditorStateConfig::new(schema).doc(doc).plugins(plugins)).unwrap();
        let session = EditorSession::new(state, NodeViews::new());
        let run = {
            let session = session.clone();
            move |name: &str, args: serde_json::Value| {
                let schema = session.state().schema().clone();
                let command = CommandRegistry::builtin()
                    .make(name, &args, &schema)
                    .unwrap();
                assert!(session.run(&command), "{name}");
            }
        };
        run(
            "setTextSelection",
            json!({"position": {"from": 7, "to": 7}}),
        );
        let done = std::cell::Cell::new(0);
        set_interval(Duration::from_millis(5), move || {
            if done.get() < ASKED.load(Ordering::SeqCst) {
                done.set(done.get() + 1);
                animate_layout(LayoutAnimation {
                    update: Some(LayoutTransition::new(LayoutCurve::Linear, 400.0)),
                    ..LayoutAnimation::default()
                });
                run(
                    "toggleList",
                    json!({"listName": "bulletList", "itemName": "listItem"}),
                );
            }
        });
        let mut classes = RichEditorClasses::default();
        classes.nodes = Some([("bulletList".to_owned(), "pl-10 py-4".to_owned())].into());
        rich_editor().editor(session).classes(classes).size_full()
    }

    fn spin(seconds: f64) {
        let soon = NSDate::dateWithTimeIntervalSinceNow(seconds);
        NSRunLoop::currentRunLoop().runUntilDate(&soon);
    }

    /// Where `view` is in `root`.
    fn place(view: &NSView, root: &NSView) -> (f64, f64) {
        let at = view.convertRect_toView(view.bounds(), Some(root)).origin;
        (at.x, at.y)
    }

    fn all(view: &NSView, out: &mut Vec<Retained<NSView>>) {
        out.push(view.retain());
        for child in view.subviews().iter() {
            all(&child, out);
        }
    }

    /// Asks for the change, and follows `line` for `ms`: where it was.
    fn follow(line: &NSView, root: &NSView, ms: u64) -> Vec<(f64, f64)> {
        let mut way = vec![place(line, root)];
        ASKED.fetch_add(1, Ordering::SeqCst);
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms) {
            spin(0.004);
            way.push(place(line, root));
        }
        way
    }

    /// The way goes straight to `end` and never back, by several places. How
    /// fast is not looked at: a busy machine shows a frame late.
    fn glides(what: &str, way: &[(f64, f64)], end: (f64, f64)) {
        let from = way[0];
        // How far along it is, by each of its numbers.
        let along = |(x, y): (f64, f64)| {
            let part = |at: f64, from: f64, to: f64| (at - from) / (to - from);
            (part(x, from.0, end.0), part(y, from.1, end.1))
        };
        let mut last = 0.0;
        let mut places = 0;
        for &at in way {
            let (x, y) = along(at);
            assert!(
                x >= last - 0.01 && x <= 1.01 && (x - y).abs() < 0.1,
                "{what}: at {at:?} on the way from {from:?} to {end:?}"
            );
            places += usize::from(x > last + 0.01 && x < 0.99);
            last = last.max(x);
        }
        assert!(places >= 3, "{what}: jumped, {places} places on the way");
        assert!(
            last > 0.99,
            "{what}: ended at {:?}, not {end:?}",
            way.last()
        );
    }

    pub(super) fn run() {
        let mtm = MainThreadMarker::new().expect("the main thread");
        let _app = NSApplication::sharedApplication(mtm);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 300.0));
        // SAFETY: a plain titled window, released by the test's end.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let options = AppOptions {
            size: (400, 300),
            ..AppOptions::default()
        };
        let app = AppView::new(mtm, options);
        let root = app.view();
        window.setContentView(Some(&root));
        crate::test_window::show_invisible(&window);
        app.load(Root::of::<Lines>().into());
        // The innermost views of the lines, from the top.
        let lines = || {
            let mut views = Vec::new();
            all(&root, &mut views);
            views.retain(|v| {
                let size = v.frame().size;
                v.subviews().is_empty() && size.width > 300.0 && (10.0..40.0).contains(&size.height)
            });
            views
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while lines().len() != 3 {
            assert!(Instant::now() < deadline, "the three lines never showed");
            spin(0.02);
        }
        let line = lines()[1].clone();
        let (x, y) = place(&line, &root);
        // The list's padding: 40 points at its left, 16 over it.
        let (flat, deep) = ((x, y), (x + 40.0, y - 16.0));

        glides("into the list", &follow(&line, &root, 600), deep);
        glides("out of it", &follow(&line, &root, 600), flat);
        assert!(line.window().is_some(), "the line was made again");
        println!("moved_line: in and out: ok");

        // Turned back half way, it goes on from there.
        let half = follow(&line, &root, 150);
        let way = follow(&line, &root, 600);
        // It goes on for the moment the change takes.
        let far = |&(x, _): &(f64, f64)| x;
        let turn = (0..way.len()).fold(0, |turn, at| {
            if far(&way[at]) > far(&way[turn]) {
                at
            } else {
                turn
            }
        });
        let turned = way[turn];
        assert!(
            turned.0 > flat.0 + 5.0 && turned.0 < deep.0 - 5.0,
            "turned at {turned:?}, last seen at {:?}",
            half.last()
        );
        glides("turned back", &way[turn..], flat);
        assert!(line.window().is_some(), "the line was made again");
        println!("moved_line: turned back on its way: ok");
        app.stop();
        window.close();
    }
}
