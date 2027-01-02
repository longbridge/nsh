//! `Terminal` draws a line by cell: a wide character and the text after
//! it sit on the columns the emulator gave them, as the backgrounds and
//! the cursor do, whatever the font's own advances; the segments a line is
//! drawn in continue each other, so a selection copies the line whole.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use nsh_base::{
    Terminal, TerminalApi, TerminalEmulator, TerminalEmulatorFactory, TerminalEvent, VtEmulator,
    diff_view, editor::editor, terminal,
};
use nsh_core::{Color, MountItem, Size, ViewKind, element::measure_text, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// A cell's width and a CJK character's advance, as the harness measured
/// them.
static CELL: AtomicU32 = AtomicU32::new(0);
static ZHONG: AtomicU32 = AtomicU32::new(0);

/// A terminal 400 wide and five rows of 18 high, whose emulator has
/// `ab中cd|` on its first line.
#[component]
fn Harness() -> impl IntoElement {
    let cell = measure_text("13px monospace", "0000000000") / 10.0;
    CELL.store(cell.0.to_bits(), Ordering::Relaxed);
    ZHONG.store(
        measure_text("13px monospace", "中").0.to_bits(),
        Ordering::Relaxed,
    );
    provide_context(TerminalEmulatorFactory::new(|size, scrollback| {
        let mut vt = VtEmulator::new(size, scrollback);
        vt.feed("ab中cd|".as_bytes());
        Box::new(vt)
    }));
    view()
        .w(px(400.0))
        .h(px(18.0 * 5.0))
        .child(terminal().font_family("monospace").flex_1())
}

fn load(at: &AtomicU32) -> f32 {
    f32::from_bits(at.load(Ordering::Relaxed))
}

#[test]
fn a_wide_character_and_the_text_after_it_sit_on_their_columns() {
    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(400.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<Harness>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    let continued = Arc::new(Mutex::new(0usize));
    let into = continued.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::ViewProps { props, .. } = item
                && props.continues_text
            {
                *into.lock().unwrap() += 1;
            }
        }
    });
    app.wait_for("text:cd|").unwrap();
    let (cell, zhong) = (load(&CELL), load(&ZHONG));
    let mut texts: Vec<f32> = app
        .screen()
        .layout_nodes()
        .into_iter()
        .filter(|n| n.kind == ViewKind::Text && n.bounds.origin.y.0 < 18.0)
        .map(|n| n.bounds.origin.x.0)
        .collect();
    texts.sort_by(f32::total_cmp);
    // `ab` at column 0; 中 on columns 2 and 3, centered; `cd|` at column 4,
    // where a flowing line would have it at 2 cells plus 中's own advance.
    let want = [0.0, 2.0 * cell + (2.0 * cell - zhong) / 2.0, 4.0 * cell];
    assert_eq!(texts.len(), 3, "{texts:?}");
    for (got, want) in texts.iter().zip(want) {
        // Layout places views on whole points.
        assert!((got - want).abs() < 0.5, "{texts:?}, want {want:?}");
    }
    assert_eq!(
        *continued.lock().unwrap(),
        2,
        "the two segments after the first continue it"
    );
}

/// Cells, row height, cursor placement and reported grid dimensions grow with
/// the user's text size (`fontScale`), as the row texts drawn by core do.
#[test]
fn cells_cursor_and_rows_follow_the_users_text_size() {
    const CURSOR: Color = Color::rgba(0x0d, 0x94, 0x88, 0xff);

    #[component]
    fn ScaledHarness() -> impl IntoElement {
        let last_size = signal(String::new());
        provide_context(TerminalEmulatorFactory::new(|size, scrollback| {
            let mut vt = VtEmulator::new(size, scrollback);
            vt.feed(b"alpha\r\nbeta\r\nprompt# ");
            Box::new(vt)
        }));
        view()
            .child(
                view().w(px(400.0)).h(px(200.0)).child(
                    terminal()
                        .font_family("monospace")
                        .font_size(px(14.0))
                        .line_height(px(20.0))
                        .cursor_style(|s| s.bg(CURSOR))
                        .on_resize(move |ev: &TerminalEvent| {
                            if let TerminalEvent::Resize(cols, rows) = *ev {
                                last_size.set(format!("Grid {cols}x{rows}"));
                            }
                        })
                        .flex_1(),
                ),
            )
            .child(text(move || last_size.get()))
    }

    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(260.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<ScaledHarness>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    let cursor_id = Arc::new(Mutex::new(None));
    let into = cursor_id.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::ViewStyle { id, style } = item
                && style.background_color == CURSOR
            {
                *into.lock().unwrap() = Some(*id);
            }
        }
    });
    app.wait_for("text:prompt#").unwrap();
    let parse_grid_from = |screen: &nsh_testing::Screen| -> Option<(u32, u32)> {
        let label = screen
            .layout_nodes()
            .into_iter()
            .filter_map(|n| n.text.as_ref().map(|t| t.text.text.clone()))
            .find(|t| t.starts_with("Grid "))?;
        let (c, r) = label.strip_prefix("Grid ")?.split_once('x')?;
        Some((c.parse().ok()?, r.parse().ok()?))
    };
    app.wait_until("initial grid reported", Duration::from_secs(5), |s| {
        parse_grid_from(s).is_some()
    })
    .unwrap();
    let row_y = |app: &Headless, needle: &str| {
        app.screen()
            .layout_nodes()
            .into_iter()
            .find(|n| {
                n.kind == ViewKind::Text
                    && n.text
                        .as_ref()
                        .is_some_and(|t| t.text.text.trim_end() == needle)
            })
            .map(|n| n.bounds.origin.y.0)
            .unwrap_or_else(|| panic!("no row reads {needle:?}"))
    };
    let cursor_bounds = |app: &Headless| {
        let id = cursor_id
            .lock()
            .unwrap()
            .expect("terminal cursor view mounted");
        app.screen()
            .layout_nodes()
            .into_iter()
            .find(|n| n.id == id)
            .expect("terminal cursor node")
            .bounds
    };

    let pitch_1x = row_y(&app, "beta") - row_y(&app, "alpha");
    assert!((pitch_1x - 20.0).abs() < 0.5, "1x pitch: {pitch_1x}");
    let cursor_1x = cursor_bounds(&app);
    let (cols_1x, rows_1x) = parse_grid_from(app.screen()).expect("1x grid");
    assert_eq!(rows_1x, 10, "200 / 20 = 10 rows at 1x");

    app.set_environment("fontScale", |env| env.font_scale = 1.25)
        .unwrap();
    app.wait_until("scaled grid reported", Duration::from_secs(5), |s| {
        parse_grid_from(s).is_some_and(|(cols, rows)| cols < cols_1x && rows == 8)
    })
    .unwrap();
    let (cols_scaled, rows_scaled) = parse_grid_from(app.screen()).expect("scaled grid");
    assert!(
        cols_scaled < cols_1x && rows_scaled == 8,
        "scaled grid should shrink: 1x={cols_1x}x{rows_1x} scaled={cols_scaled}x{rows_scaled}"
    );

    let pitch_scaled = row_y(&app, "beta") - row_y(&app, "alpha");
    assert!(
        (pitch_scaled - 25.0).abs() < 0.5,
        "1.25x pitch should be 25pt, got {pitch_scaled}"
    );
    let prompt_node = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| {
            n.kind == ViewKind::Text
                && n.text
                    .as_ref()
                    .is_some_and(|t| t.text.text.trim_end() == "prompt#")
        })
        .expect("prompt text node");
    let prompt_text = &prompt_node.text.as_ref().unwrap().text;
    assert!(
        (prompt_text.spans[0].style.font_size.0 - 17.5).abs() < 0.05,
        "drawn glyph size should be 14 * 1.25 = 17.5pt, got {}",
        prompt_text.spans[0].style.font_size.0
    );
    assert!(prompt_text.no_wrap, "terminal row text must not soft-wrap");

    let cursor_scaled = cursor_bounds(&app);
    assert!(
        cursor_scaled.origin.x.0 > cursor_1x.origin.x.0 + 5.0,
        "cursor x should grow with scaled cell width: 1x={} scaled={}",
        cursor_1x.origin.x.0,
        cursor_scaled.origin.x.0
    );
    assert!(
        cursor_scaled.origin.x.0
            >= prompt_node.bounds.origin.x.0 + prompt_node.bounds.size.width.0 - 1.0,
        "cursor ({}) must not lag behind scaled prompt right edge ({})",
        cursor_scaled.origin.x.0,
        prompt_node.bounds.origin.x.0 + prompt_node.bounds.size.width.0
    );
    assert!(
        (cursor_scaled.size.height.0 - 25.0).abs() < 0.5,
        "cursor height should match scaled 25pt row height, got {}",
        cursor_scaled.size.height.0
    );

    // A curve that grows text of this size less than the scale says.
    app.set_environment("fontCurve", |env| {
        env.font_scale = 2.0;
        env.font_curve = Some([12.0, 15.0, 18.0, 21.0, 27.0, 30.0, 32.0, 34.0, 100.0].map(px));
    })
    .unwrap();
    app.wait_until("curved grid reported", Duration::from_secs(5), |s| {
        parse_grid_from(s).is_some_and(|(cols, rows)| cols < cols_scaled && rows == 6)
    })
    .unwrap();
    assert_eq!(row_y(&app, "beta") - row_y(&app, "alpha"), 30.0);
}

/// A `fontSize` that is not a number (`Number(undefined)`) shows the text of
/// the components that measure in the size drawn, under a curve as without.
#[test]
fn a_font_size_that_is_not_a_number_still_shows_the_text() {
    #[component]
    fn Sizeless() -> impl IntoElement {
        provide_context(TerminalEmulatorFactory::new(|size, scrollback| {
            let mut vt = VtEmulator::new(size, scrollback);
            vt.feed(b"shell");
            Box::new(vt)
        }));
        let size = px(f32::NAN);
        let part = || view().w(px(400.0)).h(px(200.0));
        view()
            .child(part().child(editor().default_value("code").font_size(size).size_full()))
            .child(
                part().child(
                    diff_view()
                        .old_value("before")
                        .new_value("after")
                        .font_size(size)
                        .size_full(),
                ),
            )
            .child(part().child(terminal().font_size(size).flex_1()))
    }

    for curve in [
        None,
        Some([16.0, 20.0, 24.0, 26.0, 30.0, 34.0, 36.0, 38.0, 100.0].map(px)),
    ] {
        let mut config = EngineConfig {
            viewport: Size::new(px(400.0), px(700.0)),
            ..EngineConfig::new(nsh_testing::windowed_root::<Sizeless>())
        };
        config.environment.font_scale = 2.0;
        config.environment.font_curve = curve;
        let mut app = Headless::start(config).expect("the engine starts");
        for text in ["code", "after", "shell"] {
            app.wait_for(&format!("text:{text}"))
                .unwrap_or_else(|e| panic!("{text}, curve {}: {e}", curve.is_some()));
        }
    }
}

/// A command or a URL wider than the terminal pastes as it was printed: the
/// rows it takes are one line, with the blanks between them.
#[test]
fn a_copy_joins_the_rows_a_line_wrapped_to() {
    #[component]
    fn Wrapping() -> impl IntoElement {
        let field = component_ref::<Terminal>();
        let cols = signal(0);
        view()
            .child(
                view().w(px(400.0)).h(px(90.0)).child(
                    terminal()
                        .component_ref(&field)
                        .font_family("monospace")
                        .read_only(true)
                        .on_resize(move |e: &TerminalEvent| {
                            if let TerminalEvent::Resize(now, _) = *e {
                                cols.set(now);
                            }
                        })
                        .flex_1(),
                ),
            )
            .child(text("write").on_press(move || {
                // The first row ends in two blanks.
                let start = "x".repeat(cols.get_untracked() as usize - 2);
                let api = field.api::<TerminalApi>().unwrap();
                api.write(format!("{start}  end\r\nnext"));
            }))
            .child(text(move || format!("Columns {}", cols.get())))
    }

    let mut config = EngineConfig {
        viewport: Size::new(px(400.0), px(200.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<Wrapping>())
    };
    config.environment.os = nsh_core::platform::Os::Linux;
    config.environment.idiom = nsh_core::platform::Idiom::Desktop;
    let mut app = Headless::start(config).expect("the engine starts");
    app.wait_for("text:write").unwrap();
    app.wait_for_gone("text:Columns 0", Duration::from_secs(5))
        .unwrap();
    let cols = app
        .screen()
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("Columns ")?.parse::<usize>().ok())
        .expect("the columns");
    app.press("text:write").unwrap();
    app.wait_for("text:next").unwrap();
    // From the middle of the last line up to the same column of the first
    // row.
    app.drag("text:next", point(px(0.0), px(-36.0)), Default::default())
        .unwrap();
    app.press_key("mod+c").unwrap();
    let copied = app.screen().clipboard().unwrap_or_default();
    assert_eq!(copied, format!("{}  end\nne", "x".repeat(cols - 4)));
}
