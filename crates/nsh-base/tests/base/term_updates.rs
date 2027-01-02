//! `Terminal` draws a line in few nodes, and a write that changes every
//! line remakes only those: the workload of several terminals rewriting
//! their screens in place (#5622).

use std::sync::{Arc, Mutex};

use nsh_base::{Terminal, TerminalApi, terminal};
use nsh_core::{MountItem, Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// Frame `frame` of the #5622 probe: 16 lines, each three times a colored
/// `abcdefgh` and eight digits in the default color.
fn frame(frame: usize) -> String {
    let rows: Vec<String> = (0..16)
        .map(|row| {
            let color = 31 + (row + frame) % 7;
            let digits = format!("{:08}", frame * 16 + row);
            format!("\x1b[{color}mabcdefgh\x1b[0m{digits}").repeat(3)
        })
        .collect();
    format!("\x1b[H{}\x1b[0m", rows.join("\r\n"))
}

/// A terminal 16 rows high, and a button that writes the next frame.
#[component]
fn Probe() -> impl IntoElement {
    let term_ref = component_ref::<Terminal>();
    let written = signal(0usize);
    view()
        .child(
            view().w(px(640.0)).h(px(18.0 * 16.5)).child(
                terminal()
                    .font_family("monospace")
                    .component_ref(&term_ref)
                    .flex_1(),
            ),
        )
        .child(
            view()
                .test_id("write")
                .w(px(40.0))
                .h(px(20.0))
                .on_press(move || {
                    let Some(api) = term_ref.api::<TerminalApi>() else {
                        return;
                    };
                    let n = written.get_untracked();
                    api.write(frame(n));
                    written.set(n + 1);
                }),
        )
        .child(text(move || format!("Written {}", written.get())))
}

/// What the writes sent: nodes made and removed, and all mount items.
#[derive(Default, Debug)]
struct Counts {
    created: usize,
    removed: usize,
    items: usize,
}

#[test]
fn a_rewritten_screen_takes_few_nodes_per_line_and_remakes_only_its_text() {
    let config = EngineConfig {
        viewport: Size::new(px(800.0), px(600.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<Probe>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    let counts = Arc::new(Mutex::new(Counts::default()));
    let into = counts.clone();
    app.observe(move |_, batch| {
        let mut c = into.lock().unwrap();
        for item in &batch.items {
            c.items += 1;
            match item {
                MountItem::Create { .. } => c.created += 1,
                MountItem::Remove { .. } => c.removed += 1,
                _ => {}
            }
        }
    });
    app.wait_for("id:write").unwrap();
    app.press("id:write").unwrap();
    app.wait_for("text:Written 1").unwrap();
    app.wait_for("text:abcdefgh00000015abcdefgh00000015abcdefgh00000015")
        .unwrap();
    let nodes = app.screen().layout_nodes().len();
    *counts.lock().unwrap() = Counts::default();
    let work = app.work_counts().unwrap();
    for n in 2..=6 {
        app.press("id:write").unwrap();
        app.wait_for(&format!("text:Written {n}")).unwrap();
    }
    let c = counts.lock().unwrap();
    let work = app.work_counts().unwrap().since(work);
    eprintln!("layout nodes: {nodes}; five rewrites: {c:?}; {work:?}");
    // Per line: its row and its one segment's text (the runs are spans of
    // it), with no layer for backgrounds or text between them; the rest is
    // the terminal's box, its list, input sink and the harness.
    assert!(nodes <= 64, "{nodes} layout nodes for 16 lines");
    // A rewrite changes the lines' texts in place: no node made or removed.
    assert_eq!((c.created, c.removed), (0, 0), "{c:?}");
    assert!(
        c.items <= 5 * 17,
        "a text item per line and the label: {c:?}"
    );
}

/// A terminal that keeps four lines besides its screen, and buttons that
/// write the next one and the next 20.
#[component]
fn Log() -> impl IntoElement {
    let term_ref = component_ref::<Terminal>();
    let written = signal(0usize);
    let button = move |id: &'static str, lines: usize| {
        view()
            .test_id(id)
            .w(px(40.0))
            .h(px(20.0))
            .on_press(move || {
                let Some(api) = term_ref.api::<TerminalApi>() else {
                    return;
                };
                let n = written.get_untracked();
                let next = n + 1..=n + lines;
                api.write(next.map(|n| format!("line {n}\r\n")).collect::<String>());
                written.set(n + lines);
            })
    };
    view()
        .child(
            view().test_id("box").w(px(640.0)).h(px(18.0 * 16.5)).child(
                terminal()
                    .font_family("monospace")
                    .component_ref(&term_ref)
                    .scrollback(4_u32)
                    .flex_1(),
            ),
        )
        .child(button("write", 1))
        .child(button("burst", 20))
        .child(text(move || format!("Written {}", written.get())))
}

/// A build that prints past the scrollback: the rows move with their lines,
/// and only the new one is drawn.
#[test]
fn a_line_past_a_full_scrollback_draws_no_other_again() {
    let config = EngineConfig {
        viewport: Size::new(px(800.0), px(600.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<Log>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    let drawn = Arc::new(Mutex::new(Vec::<String>::new()));
    let into = drawn.clone();
    app.observe(move |_, batch| {
        let texts = batch.items.iter().filter_map(|item| match item {
            MountItem::Text { text, .. } => Some(text.text.to_string()),
            _ => None,
        });
        into.lock()
            .unwrap()
            .extend(texts.filter(|t| t.starts_with("line ")));
    });
    app.wait_for("id:write").unwrap();
    for n in 1..=35 {
        if n == 31 {
            drawn.lock().unwrap().clear();
        }
        app.press("id:write").unwrap();
        app.wait_for(&format!("text:Written {n}")).unwrap();
    }
    app.wait_for("text:line 35").unwrap();
    let written: Vec<String> = (31..=35).map(|n| format!("line {n}")).collect();
    assert_eq!(*drawn.lock().unwrap(), written);
}

/// Output that replaces the whole screen changes the rows' text in place.
#[test]
fn a_screen_past_a_full_scrollback_makes_no_row_again() {
    let config = EngineConfig {
        viewport: Size::new(px(800.0), px(600.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<Log>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    let made = Arc::new(Mutex::new(0));
    let into = made.clone();
    app.observe(move |_, batch| {
        let new = |item: &&MountItem| matches!(item, MountItem::Create { .. });
        *into.lock().unwrap() += batch.items.iter().filter(new).count();
    });
    app.wait_for("id:burst").unwrap();
    for n in 1..=5 {
        if n == 4 {
            *made.lock().unwrap() = 0;
        }
        app.press("id:burst").unwrap();
        app.wait_for(&format!("text:line {}", n * 20)).unwrap();
    }
    assert_eq!(*made.lock().unwrap(), 0);
    // So it does with the view scrolled back, once the lines in it are gone.
    let top = |app: &Headless, n: usize| {
        let row = app.screen().layout(&format!("text:line {n}")).unwrap();
        row.unwrap().bounds.origin.y
    };
    let at_end = top(&app, 82);
    app.wheel("id:box", point(px(0.0), px(-600.0))).unwrap();
    app.settle();
    let at_top = top(&app, 82);
    assert!(at_top > at_end, "scrolled back: {at_end:?} {at_top:?}");
    *made.lock().unwrap() = 0;
    for n in 6..=8 {
        app.press("id:burst").unwrap();
        app.wait_for(&format!("text:Written {}", n * 20)).unwrap();
    }
    assert_eq!(top(&app, 142), at_top, "no longer at the top");
    assert_eq!(*made.lock().unwrap(), 0);
}
