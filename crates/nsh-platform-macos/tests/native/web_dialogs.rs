//! A web page's `alert()`, `confirm()` and `prompt()` show an `NSAlert`
//! sheet and the page goes on with what the user answered (WKUIDelegate
//! `webView:runJavaScript...Panel...`): without the delegate methods WebKit
//! shows nothing and `confirm()` is `false`. The app stopping, the web view
//! going and another page coming take the sheet away and still answer WebKit
//! once (an unanswered completion handler raises in WebKit).
//!
//! Read from the real AppKit windows, as `web_file_input.rs`. Needs a desktop
//! session with the screen unlocked. Runs on its own:
//! `NSH_WEB_DIALOGS_CHECK_ONLY=1 cargo test -p nsh-platform-macos --test native -- --ignored`.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use nsh_core::{
    element::{desktop::window, input},
    prelude::*,
};
use nsh_platform_macos as platform;
use platform::{
    objc2::{MainThreadMarker, MainThreadOnly, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSButton, NSTextField, NSView, NSWindow,
        NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};

/// What the page posted, in order (the app runs on the engine's thread).
static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The script the page runs.
static SCRIPT: Mutex<&str> = Mutex::new("");
/// What the app is to do next: [`RELOAD`], [`REMOVE`], [`SOURCE`] or
/// [`AGAIN`].
static APP: AtomicU32 = AtomicU32::new(0);
const RELOAD: u32 = 1;
const REMOVE: u32 = 2;
const SOURCE: u32 = 3;
const AGAIN: u32 = 4;

#[component]
fn Page() -> impl IntoElement {
    let page = element_ref();
    let shown = signal(true);
    let other = signal(false);
    let round = signal(0);
    let reload = page;
    set_interval(Duration::from_millis(10), move || {
        match APP.swap(0, Ordering::SeqCst) {
            RELOAD => reload.reload(),
            REMOVE => shown.set(false),
            SOURCE => other.set(true),
            AGAIN => round.set(round.get_untracked() + 1),
            _ => {}
        }
    });
    view().flex_1().child(dynamic(move || {
        shown.get().then(|| {
            let script = *SCRIPT.lock().unwrap();
            web_view_html(
                move || {
                    if other.get() {
                        return "<body>another page".to_owned();
                    }
                    format!(
                        "<body><script>const say = (m) => window.nsh.postMessage(String(m)); {script}</script></body><!--{}-->",
                        round.get()
                    )
                },
                Some("https://example.com/a/b"),
            )
            .element_ref(&page)
            .h(px(300.0))
            .on_message(|data: &str| HEARD.lock().unwrap().push(data.to_owned()))
        })
    }))
}

fn heard(what: &str) -> bool {
    HEARD.lock().unwrap().iter().any(|m| m == what)
}

fn pump(seconds: f64) {
    let end = Instant::now() + Duration::from_secs_f64(seconds);
    while Instant::now() < end {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
    }
}

/// Runs the main run loop until `done` holds, for at most 30 s.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(
            Instant::now() < deadline,
            "{what} never happened; heard {:?}",
            HEARD.lock().unwrap()
        );
        pump(0.01);
    }
}

/// The views of type `T` in `view`'s subtree that show.
fn all<T: platform::objc2::DowncastTarget>(view: &NSView) -> Vec<Retained<T>> {
    let mut found = Vec::new();
    for v in view.subviews().iter() {
        if v.isHidden() {
            continue;
        }
        found.extend(all(&v));
        found.extend(v.downcast::<T>().ok());
    }
    found
}

/// The sheet showing `text`, once it is up.
fn sheet(window: &NSWindow, text: &str) -> Retained<NSWindow> {
    let mut found = None;
    until(&format!("the sheet {text:?}"), || {
        found = window.attachedSheet().filter(|s| {
            s.contentView().is_some_and(|v| {
                all::<NSTextField>(&v)
                    .iter()
                    .any(|t| t.stringValue().to_string() == text)
            })
        });
        found.is_some()
    });
    found.unwrap()
}

/// Whether `sheet` says which page it is from.
fn names_page(sheet: &NSWindow) -> bool {
    all::<NSTextField>(&sheet.contentView().unwrap())
        .iter()
        .any(|t| t.stringValue().to_string() == "https://example.com")
}

/// Presses the cancel button (Escape's) of `sheet`, or the other one.
fn press(sheet: &NSWindow, cancel: bool) {
    let buttons = all::<NSButton>(&sheet.contentView().unwrap());
    let button = buttons
        .iter()
        .find(|b| (b.keyEquivalent().to_string() == "\u{1b}") == cancel)
        .expect("the button");
    // SAFETY: AppKit's documented action, on the main thread.
    unsafe { button.performClick(None) };
}

const OK: bool = false;
const CANCEL: bool = true;

/// Two inputs, and a page in a window of the app's own.
#[component]
fn TwoWindows() -> impl IntoElement {
    let html = "<body><script>const say = (m) => window.nsh.postMessage(String(m)); say('here'); say(confirm('second?'))</script></body>";
    view()
        .flex_1()
        .child(input().h(px(30.0)))
        .child(input().h(px(30.0)))
        .child(window().title("Second").open(true).content(move || {
            web_view_html(html, Some("https://example.com/"))
                .h(px(200.0))
                .on_message(|data: &str| HEARD.lock().unwrap().push(data.to_owned()))
        }))
}

/// A page's sheet is on its own window, and the focus of the main one, which
/// the user goes on in, stays theirs.
fn check_second_window(mtm: MainThreadMarker) {
    let app = platform::Root::of::<TwoWindows>();
    show(mtm, app, |_, main| {
        let mut second = None;
        until("the second window's sheet", || {
            second = (NSApplication::sharedApplication(mtm).windows().iter())
                .find(|w| w.title().to_string() == "Second" && w.attachedSheet().is_some());
            second.is_some()
        });
        assert!(main.attachedSheet().is_none(), "the main window is free");
        let inputs = all::<NSTextField>(&main.contentView().unwrap());
        let input = inputs.iter().filter(|t| t.isEditable()).nth(1).unwrap();
        assert!(main.makeFirstResponder(Some(input)));
        press(&sheet(&second.unwrap(), "second?"), OK);
        until("the answer", || heard("true"));
        pump(0.3);
        assert!(input.currentEditor().is_some(), "the focus stays");
    });
}

/// A page that asks while the one it left for still loads: its sheet goes
/// as the other one shows.
fn check_leaving(mtm: MainThreadMarker) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let script = format!(
        "say('here'); location = 'http://{}/'; setTimeout(() => confirm('leaving?'), 100);",
        server.local_addr().unwrap()
    );
    let (go, wait) = mpsc::channel::<()>();
    let answers = std::thread::spawn(move || {
        let stream = server.accept().unwrap().0;
        wait.recv().unwrap();
        serve(stream, "<script>window.nsh.postMessage('there')</script>");
    });
    check(mtm, Box::leak(script.into_boxed_str()), |_, window| {
        sheet(window, "leaving?");
        go.send(()).unwrap();
        until("the other page", || heard("there"));
        until("the sheet gone with its page", || {
            window.attachedSheet().is_none()
        });
    });
    answers.join().unwrap();
}

/// Answers the sheets that come up until none does for a while.
fn answer_all(window: &NSWindow) -> usize {
    let (mut answered, mut last) = (0, Instant::now());
    while last.elapsed() < Duration::from_millis(1500) {
        assert!(answered < 30, "the page goes on asking");
        if let Some(sheet) = window.attachedSheet() {
            press(&sheet, OK);
            answered += 1;
            last = Instant::now();
        }
        pump(0.05);
    }
    answered
}

/// A page that keeps asking, or reloads itself to, does not keep the app from
/// the user, and what the app loads after may ask again.
fn check_asking_on(mtm: MainThreadMarker) {
    let on = "say('here'); for (let i = 0; i < 40; i++) confirm('again'); say('done');";
    check(mtm, on, |_, window| {
        assert_eq!(answer_all(window), 10);
        until("the loop's end", || heard("done"));
        HEARD.lock().unwrap().clear();
        APP.store(AGAIN, Ordering::SeqCst);
        assert_eq!(answer_all(window), 10, "the page the app loaded");
        until("the loop's end", || heard("done"));
    });
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let script = format!("location = 'http://{}/';", server.local_addr().unwrap());
    let pages = std::thread::spawn(move || {
        for page in 0..40 {
            let body = if page < 39 {
                "<script>alert('again'); location.reload()</script>"
            } else {
                "<script>window.nsh.postMessage('done')</script>"
            };
            serve(server.accept().unwrap().0, body);
        }
    });
    check(mtm, Box::leak(script.into_boxed_str()), |_, window| {
        assert_eq!(answer_all(window), 10, "the page that reloads itself");
        until("the last page", || heard("done"));
    });
    pages.join().unwrap();
}

/// Answers one request with a page of `body`.
fn serve(mut stream: TcpStream, body: &str) {
    let _ = stream.read(&mut [0; 4096]);
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

/// The buttons under a long message are on the screen.
fn check_long(mtm: MainThreadMarker) {
    for script in [
        "alert('line\\n'.repeat(300)); say('closed');",
        "alert('\u{5b57}'.repeat(5e6)); say('closed');",
        // Far wider, and far taller, than other characters.
        "alert('\u{fdfd}'.repeat(900)); say('closed');",
        "alert('\u{1242b}'.repeat(900)); say('closed');",
        "const t = 'text'.repeat(1e5); if (prompt('W'.repeat(5e6), t) === t) say('closed');",
    ] {
        check(mtm, script, |_, window| {
            let mut sheet = None;
            until("the sheet", || {
                sheet = window.attachedSheet();
                sheet.is_some()
            });
            let sheet = sheet.unwrap();
            // Between the menu bar and the Dock, once it is all the way out.
            let screen = window.screen().unwrap().visibleFrame();
            pump(0.6);
            let frame = sheet.frame();
            assert!(
                frame.min().y >= screen.min().y && frame.max().y <= screen.max().y,
                "{script}: {frame:?} on {screen:?}"
            );
            press(&sheet, OK);
            until("the answer", || heard("closed"));
        });
    }
}

/// Runs `script` in a page, then `check` with the window.
fn check(
    mtm: MainThreadMarker,
    script: &'static str,
    check: impl FnOnce(&platform::AppView, &NSWindow),
) {
    *SCRIPT.lock().unwrap() = script;
    show(mtm, platform::Root::of::<Page>(), check);
}

/// Shows `app` in a window for `check`.
fn show(
    mtm: MainThreadMarker,
    app: platform::Root,
    check: impl FnOnce(&platform::AppView, &NSWindow),
) {
    HEARD.lock().unwrap().clear();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(600.0, 300.0), NSSize::new(500.0, 400.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str("NSH web dialogs"));
    let surface = platform::AppView::new(mtm, platform::AppOptions::default());
    window.setContentView(Some(&surface.view()));
    window.makeKeyAndOrderFront(None);
    surface.load(platform::App::Rust(app));
    check(&surface, &window);
    until("the sheet gone", || window.attachedSheet().is_none());
    // WebKit drops the completion handler soon after: it raises if unanswered.
    pump(0.3);
    drop(surface);
    window.close();
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    // Each waits for its answer; the next shows after it.
    check(
        mtm,
        "alert('one'); say('closed'); say(confirm('two')); say(confirm('three')); \
         say(prompt('four', 'text')); say(prompt('five', 'text')); say(prompt('six'));",
        |_, window| {
            let one = sheet(window, "one");
            assert!(names_page(&one), "the page is named");
            pump(0.2);
            assert!(!heard("closed"), "the page waits for its alert");
            press(&one, OK);
            press(&sheet(window, "two"), OK);
            press(&sheet(window, "three"), CANCEL);
            press(&sheet(window, "four"), OK);
            press(&sheet(window, "five"), CANCEL);
            press(&sheet(window, "six"), OK);
            until("the last answer", || HEARD.lock().unwrap().len() == 6);
            assert_eq!(
                *HEARD.lock().unwrap(),
                ["closed", "true", "false", "text", "null", ""]
            );
        },
    );
    check_second_window(mtm);
    check_leaving(mtm);
    check_asking_on(mtm);
    check_long(mtm);
    // A frame with no origin does not pass for the page or the app.
    check(
        mtm,
        "const f = document.createElement('iframe'); f.sandbox = 'allow-scripts allow-modals'; \
         f.src = 'data:text/html,<body onload=\"parent.postMessage(confirm(1), \\'*\\')\">'; \
         onmessage = (e) => say(e.data); document.body.append(f);",
        |_, window| {
            until("the frame's answer", || heard("false"));
            assert!(window.attachedSheet().is_none());
        },
    );
    // A page out of sight does not bring its window back.
    check(
        mtm,
        "say('here'); setTimeout(() => say(confirm('late?')), 300);",
        |_, window| {
            until("the page", || heard("here"));
            window.orderOut(None);
            until("the cancelled answer", || heard("false"));
            assert!(!window.isVisible(), "the window stays away");
        },
    );
    let asks = "say('here'); say(confirm('stay?'));";
    check(mtm, asks, |surface, window| {
        sheet(window, "stay?");
        surface.stop();
    });
    check(mtm, asks, |_, window| {
        sheet(window, "stay?");
        APP.store(REMOVE, Ordering::SeqCst);
    });
    check(mtm, asks, |_, window| {
        sheet(window, "stay?");
        APP.store(SOURCE, Ordering::SeqCst);
        until("the cancelled answer", || heard("false"));
    });
    // The page is stopped until its dialog goes: a reload would wait too.
    check(mtm, asks, |_, window| {
        sheet(window, "stay?");
        APP.store(RELOAD, Ordering::SeqCst);
        until("the cancelled answer", || heard("false"));
    });
    println!(
        "web dialogs: alert, confirm and prompt show and answer the page; they go with the app, the web view and the page"
    );
}
