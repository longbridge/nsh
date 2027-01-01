//! A window opens within its `minSize` and `maxSize` (#9543): the size it
//! opens at, its `defaultSize` or the platform's, or the bounds it was kept
//! at, is held to them before it shows, so it is placed (centered, over its
//! parent, on its screen) at the size it shows at. AppKit's content limits
//! hold only the user's resizes: a window made at another size kept it. The
//! app is a process of its own, with its windows off the user's screen.

use std::{
    cell::RefCell,
    process::{Command, ExitCode},
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    time::{Duration, Instant},
};

use nsh_core::{
    desktop::{
        SizeToContent, TitleBarOptions, TitleBarStyle, WindowAttributes, WindowFrameStyle,
        WindowKind, WindowMode, WindowPosition,
    },
    element::desktop,
    prelude::*,
};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, Message, rc::Retained},
    objc2_app_kit::{NSAccessibility, NSApplication, NSView, NSWindow},
    objc2_foundation::{NSPoint, NSRect},
};

const MAIN: &str = "Window size limits main";

/// The test id of a case window's content.
const CONTENT: &str = "limits-content";

const MIN: Size<Points> = Size {
    width: Points(760.0),
    height: Points(510.0),
};

fn sz(width: f32, height: f32) -> Size<Points> {
    size(px(width), px(height))
}

/// The content size a case's window shows at.
#[derive(Clone, Copy, Debug)]
enum Expect {
    Size(f64, f64),
    /// Larger than any screen: fitted on its screen as it shows.
    OnItsScreen,
    /// Larger than any screen, as its `minSize` says: AppKit fits no window
    /// on its screen below its least size, so its top left corner (the
    /// title bar) is on its screen.
    LargerThanItsScreen(f64, f64),
}

/// What a case's window is centered on.
#[derive(Clone, Copy, PartialEq)]
enum Centered {
    No,
    Screen,
    Main,
}

/// One window the app opens: its title, how it opens, and how it shows.
struct Case {
    title: &'static str,
    open: fn(desktop::Window) -> desktop::Window,
    expect: Expect,
    centered: Centered,
    /// Its content size once a maximized window is restored.
    restored: Option<(f64, f64)>,
    /// Whether its content is laid out at its size by the time it shows.
    laid_out_first: bool,
}

impl Case {
    const fn new(
        title: &'static str,
        open: fn(desktop::Window) -> desktop::Window,
        width: f64,
        height: f64,
    ) -> Case {
        Case {
            title,
            open,
            expect: Expect::Size(width, height),
            centered: Centered::No,
            restored: None,
            laid_out_first: true,
        }
    }

    const fn centered(mut self, on: Centered) -> Case {
        self.centered = on;
        self
    }

    /// A dialog shows before its content is laid out at its size, with or
    /// without limits: only its size and place are checked.
    const fn shown_before_laid_out(mut self) -> Case {
        self.laid_out_first = false;
        self
    }

    /// Whether its window fits its content (`sizeToContent`), whose size is
    /// its own; other windows' content fills them.
    fn fits(&self) -> bool {
        self.title.starts_with("fits its content")
    }
}

fn attrs(set: impl FnOnce(&mut WindowAttributes)) -> WindowAttributes {
    let mut a = WindowAttributes::default();
    set(&mut a);
    a
}

fn limits(min: Option<Size<Points>>, max: Option<Size<Points>>) -> WindowAttributes {
    attrs(|a| {
        a.min_size = min.map(Some);
        a.max_size = max.map(Some);
    })
}

const CASES: &[Case] = &[
    // Without limits, the platform's size, as before.
    Case::new("none", |w| w, 480.0, 360.0),
    Case::new(
        "min",
        |w| w.attributes(limits(Some(MIN), None)),
        760.0,
        510.0,
    ),
    Case::new(
        "min width only",
        |w| w.attributes(limits(Some(sz(600.0, 100.0)), None)),
        600.0,
        360.0,
    ),
    Case::new(
        "max",
        |w| w.attributes(limits(None, Some(sz(300.0, 200.0)))),
        300.0,
        200.0,
    ),
    Case::new(
        "max width only",
        |w| w.attributes(limits(None, Some(sz(400.0, 1000.0)))),
        400.0,
        360.0,
    ),
    Case::new(
        "min over max",
        |w| w.attributes(limits(Some(MIN), Some(sz(700.0, 400.0)))),
        760.0,
        510.0,
    ),
    Case::new(
        "default under min",
        |w| {
            w.default_size(sz(400.0, 300.0))
                .attributes(limits(Some(MIN), None))
        },
        760.0,
        510.0,
    ),
    Case::new(
        "default over min",
        |w| {
            w.default_size(sz(1000.0, 720.0))
                .attributes(limits(Some(MIN), None))
        },
        1000.0,
        720.0,
    ),
    Case::new(
        "default over max",
        |w| {
            w.default_size(sz(1000.0, 720.0))
                .attributes(limits(None, Some(sz(800.0, 600.0))))
        },
        800.0,
        600.0,
    ),
    // The user's resizes keep the ratio; the window opens as its limits say.
    Case::new(
        "min aspect ratio",
        |w| {
            w.attributes(attrs(|a| {
                a.min_size = Some(Some(MIN));
                a.aspect_ratio = Some(Some(16.0 / 9.0));
            }))
        },
        760.0,
        510.0,
    ),
    // The content reaches under the title bar, as the limits do.
    Case::new(
        "min hidden title bar",
        |w| {
            w.attributes(attrs(|a| {
                a.min_size = Some(Some(MIN));
                let mut bar = TitleBarOptions::default();
                bar.style = TitleBarStyle::Hidden;
                a.title_bar = Some(bar);
            }))
        },
        760.0,
        510.0,
    ),
    Case::new(
        "min frameless",
        |w| {
            w.attributes(attrs(|a| {
                a.min_size = Some(Some(MIN));
                a.frame = Some(WindowFrameStyle::None);
            }))
        },
        760.0,
        510.0,
    ),
    Case::new(
        "min centered",
        |w| {
            w.default_position(WindowPosition::Center)
                .attributes(limits(Some(MIN), None))
        },
        760.0,
        510.0,
    )
    .centered(Centered::Screen),
    Case::new(
        "max centered",
        |w| {
            w.default_position(WindowPosition::Center)
                .attributes(limits(None, Some(sz(300.0, 200.0))))
        },
        300.0,
        200.0,
    )
    .centered(Centered::Screen),
    Case::new(
        "dialog min",
        |w| {
            w.kind(WindowKind::Dialog)
                .parent("main")
                .attributes(limits(Some(MIN), None))
        },
        760.0,
        510.0,
    )
    .centered(Centered::Main)
    .shown_before_laid_out(),
    Case::new(
        "panel min",
        |w| {
            w.kind(WindowKind::Panel)
                .attributes(limits(Some(MIN), None))
        },
        760.0,
        510.0,
    ),
    Case::new(
        "popup min",
        |w| {
            w.kind(WindowKind::Popup)
                .attributes(limits(Some(MIN), None))
        },
        760.0,
        510.0,
    )
    .centered(Centered::Screen),
    Case::new("popup", |w| w.kind(WindowKind::Popup), 480.0, 360.0).centered(Centered::Screen),
    Case {
        restored: Some((760.0, 510.0)),
        expect: Expect::OnItsScreen,
        ..Case::new(
            "min maximized",
            |w| {
                w.default_mode(WindowMode::Maximized)
                    .attributes(limits(Some(MIN), None))
            },
            0.0,
            0.0,
        )
    },
    Case {
        expect: Expect::LargerThanItsScreen(5000.0, 4000.0),
        ..Case::new(
            "min larger than the screen",
            |w| {
                w.default_position(WindowPosition::Center)
                    .attributes(limits(Some(sz(5000.0, 4000.0)), None))
            },
            0.0,
            0.0,
        )
    },
    Case {
        expect: Expect::OnItsScreen,
        ..Case::new(
            "default larger than the screen",
            |w| {
                w.default_position(WindowPosition::Center)
                    .default_size(sz(5000.0, 4000.0))
            },
            0.0,
            0.0,
        )
    },
    // `sizeToContent` resizes within the limits after the first layout.
    Case::new(
        "fits its content",
        |w| w.attributes(attrs(|a| a.size_to_content = Some(SizeToContent::Both))),
        200.0,
        100.0,
    ),
    Case::new(
        "fits its content min",
        |w| {
            w.attributes(attrs(|a| {
                a.size_to_content = Some(SizeToContent::Both);
                a.min_size = Some(Some(MIN));
            }))
        },
        760.0,
        510.0,
    ),
    // Kept at 300x200 in its screen's bottom right corner by the first,
    // restored by the second, which has a `minSize` now: grown from its top
    // left corner, then moved back onto its screen.
    Case::new(
        "kept",
        |w| {
            w.id("kept")
                .restore_bounds(true)
                .default_size(sz(300.0, 200.0))
        },
        300.0,
        200.0,
    ),
    Case::new(
        "kept min",
        |w| {
            w.id("kept")
                .restore_bounds(true)
                .attributes(limits(Some(MIN), None))
        },
        760.0,
        510.0,
    ),
];

/// The case the app opens next, plus one (0: none).
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// The app closes the window it opened last.
static CLOSE: AtomicBool = AtomicBool::new(false);

#[component]
fn App() -> impl IntoElement {
    let opened: Rc<RefCell<Option<desktop::WindowRef>>> = Rc::default();
    set_interval(Duration::from_millis(10), move || {
        if CLOSE.swap(false, SeqCst)
            && let Some(window) = opened.borrow_mut().take()
        {
            window.close();
        }
        let next = NEXT.swap(0, SeqCst);
        let Some(case) = next.checked_sub(1).and_then(|i| CASES.get(i)) else {
            return;
        };
        let window = (case.open)(desktop::window().id(format!("case-{next}")));
        let fits = case.fits();
        // The title goes last: `attributes` replaces the window's.
        let window = window.title(case.title).content(move || {
            let content = view().test_id(CONTENT);
            let content = if fits {
                content.w(px(200.0)).h(px(100.0))
            } else {
                content.size_full()
            };
            content.child(text("content"))
        });
        *opened.borrow_mut() = Some(desktop::open_window(window).expect("the window opens"));
    });
    desktop::window()
        .id("main")
        .title(MAIN)
        .default_size(sz(1000.0, 720.0))
        .content(|| text("main"))
}

fn window(title: &str) -> Option<Retained<NSWindow>> {
    NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
        .windows()
        .iter()
        .find(|window| window.title().to_string() == title && window.isVisible())
}

fn after(ms: i64, run: impl FnOnce() + Send + 'static) {
    dispatch2::DispatchQueue::main()
        .after(dispatch2::DispatchTime::NOW.time(ms * 1_000_000), run)
        .unwrap();
}

/// Runs `then` once `ready` holds.
fn when(ready: impl Fn() -> bool + Send + 'static, then: impl FnOnce() + Send + 'static) {
    if ready() {
        then();
    } else {
        after(20, move || when(ready, then));
    }
}

/// The view with test id `id` in `view`'s tree.
fn find_in(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|i| i.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|v| find_in(&v, id))
}

/// Runs `then` with window `title`'s content size and its content's laid
/// out size as soon as it shows (looked for every millisecond).
fn shown(title: &'static str, then: impl FnOnce((f64, f64), (f64, f64)) + Send + 'static) {
    let Some(window) = window(title) else {
        return after(1, move || shown(title, then));
    };
    let laid_out = window
        .contentView()
        .and_then(|view| find_in(&view, CONTENT))
        .map_or((0.0, 0.0), |view| {
            let size = view.frame().size;
            (size.width, size.height)
        });
    then(content(&window), laid_out);
}

/// `window`'s content size.
fn content(window: &NSWindow) -> (f64, f64) {
    let size = window.contentRectForFrameRect(window.frame()).size;
    (size.width, size.height)
}

/// How far the center of `frame` is from the center of `area`.
fn off_center(frame: NSRect, area: NSRect) -> (f64, f64) {
    (
        frame.origin.x + frame.size.width / 2.0 - area.origin.x - area.size.width / 2.0,
        frame.origin.y + frame.size.height / 2.0 - area.origin.y - area.size.height / 2.0,
    )
}

/// Waits until window `title`'s content size held for 200 ms (a window
/// that fits its content resizes once it is laid out), then runs `then`.
fn settled(title: &'static str, then: impl FnOnce() + Send + 'static) {
    fn wait(
        title: &'static str,
        last: (f64, f64),
        since: Instant,
        then: impl FnOnce() + Send + 'static,
    ) {
        let now = content(&window(title).unwrap());
        if now != last {
            return after(20, move || wait(title, now, Instant::now(), then));
        }
        if since.elapsed() < Duration::from_millis(200) {
            return after(20, move || wait(title, last, since, then));
        }
        then();
    }
    wait(
        title,
        content(&window(title).unwrap()),
        Instant::now(),
        then,
    );
}

/// Opens each case in turn and prints, for `run`: its index, its content
/// size, the content size it first showed at, how far it is off its
/// screen's and the main window's centers, whether it lies in its screen's
/// visible area, its content size once restored (0 0 unless it opened
/// maximized), and the size its content was laid out at when it showed.
fn step(index: usize) {
    let Some(case) = CASES.get(index) else {
        return platform::quit_app();
    };
    let title = case.title;
    NEXT.store(index + 1, SeqCst);
    shown(title, move |first, first_laid_out| {
        settled(title, move || {
            let window = window(title).unwrap();
            let frame = window.frame();
            let area = window.screen().unwrap().visibleFrame();
            let size = content(&window);
            let screen = off_center(frame, area);
            let main = off_center(frame, self::window(MAIN).unwrap().frame());
            let top = frame.origin.y + frame.size.height;
            let top_left = frame.origin.x >= area.origin.x
                && frame.origin.x < area.origin.x + area.size.width
                && top <= area.origin.y + area.size.height
                && top > area.origin.y;
            let inside = top_left
                && frame.origin.y >= area.origin.y
                && frame.origin.x + frame.size.width <= area.origin.x + area.size.width;
            let restored = if CASES[index].restored.is_some() {
                window.zoom(None);
                content(&window)
            } else {
                (0.0, 0.0)
            };
            println!(
                "case {index} {} {} {} {} {} {} {} {} {inside} {top_left} {} {} {} {}",
                size.0,
                size.1,
                first.0,
                first.1,
                screen.0,
                screen.1,
                main.0,
                main.1,
                restored.0,
                restored.1,
                first_laid_out.0,
                first_laid_out.1,
            );
            let close = move || {
                CLOSE.store(true, SeqCst);
                when(
                    move || self::window(title).is_none(),
                    move || step(index + 1),
                );
            };
            if title == "kept" {
                // Where the core keeps it once the move is reported.
                window.setFrameOrigin(NSPoint::new(
                    area.origin.x + area.size.width - frame.size.width,
                    area.origin.y,
                ));
                return after(300, close);
            }
            close();
        });
    });
}

pub(super) fn run_case() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(60));
        eprintln!("window_size_limits timed out");
        std::process::exit(2);
    });
    after(0, || when(|| window(MAIN).is_some(), || step(0)));
    let data = std::env::temp_dir().join(format!("nsh-window-size-limits-{}", std::process::id()));
    let options = platform::AppOptions {
        headless: true,
        data_dir: Some(data.clone()),
        ..Default::default()
    };
    let code = platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<App>()),
        options,
    );
    let _ = std::fs::remove_dir_all(&data);
    assert_eq!(code, ExitCode::SUCCESS);
}

pub(super) fn run() {
    // The child inherits the parent's environment: one that reaches this
    // (a dispatch branch ahead of the case's) would start the check again,
    // and again in each child.
    if std::env::var_os("NSH_WINDOW_SIZE_LIMITS_CASE").is_some() {
        eprintln!("window_size_limits: the case process started the check again");
        std::process::exit(2);
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .arg("--ignored")
        .env("NSH_WINDOW_SIZE_LIMITS_CASE", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    let lines: Vec<Vec<&str>> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("case "))
        .map(|line| line.split(' ').collect())
        .collect();
    assert_eq!(lines.len(), CASES.len(), "{stdout}\n{stderr}");
    let near = |a: f64, b: f64| (a - b).abs() <= 1.0;
    let mut wrong = Vec::new();
    for (case, line) in CASES.iter().zip(&lines) {
        let n = |i: usize| line[i].parse::<f64>().unwrap();
        let (size, first) = ((n(1), n(2)), (n(3), n(4)));
        let (screen, main) = ((n(5), n(6)), (n(7), n(8)));
        let (inside, top_left) = (line[9] == "true", line[10] == "true");
        let restored = (n(11), n(12));
        let first_laid_out = (n(13), n(14));
        let mut fault = |what: String| wrong.push(format!("{}: {what}", case.title));
        match case.expect {
            Expect::Size(w, h) | Expect::LargerThanItsScreen(w, h) if size != (w, h) => {
                fault(format!("{size:?}, not {w}x{h}"))
            }
            _ => {}
        }
        if first != size {
            fault(format!("showed at {first:?} first, then {size:?}"));
        }
        if case.laid_out_first
            && !case.fits()
            && !(near(first_laid_out.0, first.0) && near(first_laid_out.1, first.1))
        {
            fault(format!(
                "showed at {first:?} with its content laid out at {first_laid_out:?}"
            ));
        }
        match case.expect {
            Expect::LargerThanItsScreen(..) if !top_left => {
                fault("its title bar is off its screen's visible area".into())
            }
            Expect::LargerThanItsScreen(..) => {}
            _ if !inside => fault("off its screen's visible area".into()),
            _ => {}
        }
        let off = match case.centered {
            Centered::No => None,
            Centered::Screen => Some(screen),
            Centered::Main => Some(main),
        };
        if let Some((x, y)) = off
            && !(near(x, 0.0) && near(y, 0.0))
        {
            fault(format!("{x},{y} off center"));
        }
        if let Some(r) = case.restored
            && restored != r
        {
            fault(format!("restored to {restored:?}, not {r:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "a window opens outside its size limits:\n{}\n{stdout}",
        wrong.join("\n")
    );
    println!("window_size_limits: a window opens within its minSize and maxSize");
}
