//! nsh's examples on ts-lite, as they are: they compile, render and answer
//! events.

use nsh_core::{EventKind, EventPayload, KeyEvent, Op};

fn start(example: &str) -> nsh_tsl::App {
    let _ = env_logger::builder().is_test(true).try_init();
    let path =
        format!("{}/../../examples/{example}", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    match nsh_tsl::App::start_with(&path, &source, &[nsh_base::registry()], &desktop()) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    }
}

/// A desktop's environment (the examples' platform).
fn desktop() -> nsh_core::platform::Environment {
    nsh_core::platform::Environment {
        os: nsh_core::platform::Os::Windows,
        idiom: nsh_core::platform::Idiom::Desktop,
        ..Default::default()
    }
}

fn texts(ops: &[Op]) -> Vec<String> {
    ops.iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn listened(ops: &[Op], kind: EventKind) -> Vec<u32> {
    ops.iter()
        .filter_map(|op| match op {
            Op::Listen {
                id,
                event,
                enabled: true,
            } if *event == kind => Some(*id),
            _ => None,
        })
        .collect()
}

#[test]
fn state_styles_and_header_styles_are_props() {
    // hopper's buttons press with `activeStyle`, its pages style their
    // header with `headerStyle`. (A big app: a deep stack in debug builds.)
    let (active, header) = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(|| {
            let mut app = start("hopper/App.tsx");
            let mut ops = Vec::new();
            app.take_ops(&mut ops);
            let has = |f: fn(&nsh_core::Prop) -> bool| {
                ops.iter()
                    .any(|op| matches!(op, Op::SetProp { prop, .. } if f(prop)))
            };
            (
                has(|p| matches!(p, nsh_core::Prop::ActiveStyle(Some(_)))),
                has(|p| matches!(p, nsh_core::Prop::HeaderStyle(Some(_)))),
            )
        })
        .unwrap()
        .join()
        .unwrap();
    assert!(
        active && header,
        "activeStyle {active}, headerStyle {header}"
    );
}

#[test]
fn keyboard_capture_lists_key_events() {
    let mut app = start("keyboard-capture/App.tsx");
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let downs = listened(&ops, EventKind::KeyDown);
    assert_eq!(downs.len(), 1, "{ops:#?}");
    let mut key = KeyEvent::default();
    key.key = "a".into();
    key.code = "KeyA".into();
    key.modifiers.shift = true;
    app.dispatch_event(downs[0], EventKind::KeyDown, &EventPayload::Key(key));
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let texts = texts(&ops);
    assert!(texts.iter().any(|t| t == "down a KeyA shift"), "{ops:#?}");
}

#[test]
fn base_components_render_and_answer() {
    let mut app = start("../crates/nsh-tsl/tests/fixtures/base.tsx");
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let rust_props: Vec<_> = ops
        .iter()
        .filter_map(|op| match op {
            Op::SetProp {
                id,
                prop: nsh_core::Prop::RustProp(key, _),
            } => Some((*id, *key)),
            _ => None,
        })
        .collect();
    assert!(rust_props.iter().any(|(_, k)| *k == "disabled"), "{ops:#?}");
    let button = rust_props[0].0;
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::SetListened { host, listened: true } if *host == button)),
        "{ops:#?}"
    );
    assert!(texts(&ops).iter().any(|t| t == "0"), "{ops:#?}");
    for _ in 0..3 {
        app.dispatch_event(
            button,
            EventKind::NativeEvent,
            &EventPayload::Native {
                name: "press".into(),
                data: serde_json::Value::Null,
            },
        );
    }
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    assert!(texts(&ops).iter().any(|t| t == "3"), "{ops:#?}");
    // `disabled` follows the count.
    assert!(
        ops.iter().any(|op| matches!(
            op,
            Op::SetProp {
                prop: nsh_core::Prop::RustProp("disabled", Some(_)),
                ..
            }
        )),
        "{ops:#?}"
    );
}

/// The ids of the elements of tag `tag` made by `ops`.
fn created(ops: &[Op], tag: nsh_core::Tag) -> Vec<u32> {
    ops.iter()
        .filter_map(|op| match op {
            Op::Create { id, tag: t } if *t == tag => Some(*id),
            _ => None,
        })
        .collect()
}

/// The id of the text node `text` made last by `ops`, and its ancestors'
/// ids as `ops` insert them (nearest first).
fn text_path(ops: &[Op], text: &str) -> Vec<u32> {
    let Some(mut id) = ops.iter().rev().find_map(|op| match op {
        Op::CreateText { id, text: t } if t == text => Some(*id),
        _ => None,
    }) else {
        return Vec::new();
    };
    let mut path = vec![id];
    while let Some(parent) = ops.iter().find_map(|op| match op {
        Op::Insert { parent, child, .. } if *child == id => Some(*parent),
        _ => None,
    }) {
        path.push(parent);
        id = parent;
    }
    path
}

/// The ops making and placing nodes, one per line.
fn brief(ops: &[Op]) -> String {
    ops.iter()
        .filter(|op| {
            matches!(
                op,
                Op::Create { .. }
                    | Op::CreateText { .. }
                    | Op::SetText { .. }
                    | Op::Insert { .. }
                    | Op::Remove { .. }
            )
        })
        .map(|op| format!("{op:?}\n"))
        .collect()
}

/// The node of the implicit first window `mount` opens on a desktop.
fn implicit_window(ops: &[Op]) -> Option<u32> {
    ops.iter().find_map(|op| match op {
        Op::Command {
            id,
            command: nsh_core::Command::Desktop(c),
        } if matches!(&**c, nsh_core::desktop::DesktopCommand::OpenWindow(o) if o.implicit) => {
            Some(*id)
        }
        _ => None,
    })
}

#[test]
fn a_view_is_passed_to_a_component() {
    let mut app = start("../crates/nsh-tsl/tests/fixtures/view_ref.tsx");
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let scroll = created(&ops, nsh_core::Tag::Scroll);
    assert_eq!(scroll.len(), 1, "{}", brief(&ops));
    let target = ops.iter().find_map(|op| match op {
        Op::SetProp {
            prop: nsh_core::Prop::RustProp("scroll", Some(value)),
            ..
        } => Some(value),
        _ => None,
    });
    let target = target.unwrap_or_else(|| panic!("{ops:#?}"));
    let target = target.clone().take::<nsh_base::ScrollbarTarget>();
    assert_eq!(target.and_then(|t| t.node()), Some(scroll[0]));
}

#[test]
fn navigation_pushes_pops_and_closes() {
    let mut app = start("../crates/nsh-tsl/tests/fixtures/nav.tsx");
    let take = |app: &mut nsh_tsl::App| {
        let mut ops = Vec::new();
        app.take_ops(&mut ops);
        ops
    };
    let ops = take(&mut app);
    let stacks = created(&ops, nsh_core::Tag::Stack);
    assert_eq!(stacks.len(), 1, "{}", brief(&ops));
    let stack = stacks[0];
    // The first page, in the stack, with its header in a header item:
    // (text node, `<Text>`, item, page).
    let home = created(&ops, nsh_core::Tag::Screen);
    assert_eq!(home.len(), 1, "{}", brief(&ops));
    let home = home[0];
    let path = text_path(&ops, "Home page");
    assert!(
        path.contains(&home) && path.contains(&stack),
        "{path:?} {}",
        brief(&ops)
    );
    let header = text_path(&ops, "Home header");
    let items = created(&ops, nsh_core::Tag::HeaderItem);
    assert!(
        items.len() == 1 && header.get(2) == Some(&items[0]) && header.get(3) == Some(&home),
        "{header:?} {}",
        brief(&ops)
    );
    assert!(
        ops.iter().any(|op| matches!(
            op,
            Op::SetProp { id, prop: nsh_core::Prop::HeaderSlot(_) } if *id == items[0]
        )),
        "{}",
        brief(&ops)
    );
    // The page and the dialog listen to their dismissal.
    // (Besides the implicit first window around the app.)
    let main = implicit_window(&ops);
    let modal: Vec<_> = created(&ops, nsh_core::Tag::Modal)
        .into_iter()
        .filter(|m| Some(*m) != main)
        .collect();
    assert_eq!(modal.len(), 1, "{}", brief(&ops));
    let dismissals = listened(&ops, EventKind::Dismiss);
    assert!(
        dismissals.contains(&home) && dismissals.contains(&modal[0]),
        "{}",
        brief(&ops)
    );
    let t = texts(&ops);
    assert!(t.iter().any(|t| t == "Dialog body"), "{}", brief(&ops));
    assert!(t.iter().any(|t| t == "none"), "{}", brief(&ops));

    // A push renders the second page into the stack (`onChange`).
    // (Buttons: a `<View onPress>`'s handler takes a `PressEvent`, which
    // ts-lite cannot call by reflection yet.)
    let press = |app: &mut nsh_tsl::App, button: u32| {
        app.dispatch_event(
            button,
            EventKind::NativeEvent,
            &EventPayload::Native {
                name: "press".into(),
                data: serde_json::Value::Null,
            },
        );
    };
    let push = path[2];
    press(&mut app, push);
    let ops = take(&mut app);
    let detail = created(&ops, nsh_core::Tag::Screen);
    assert_eq!(detail.len(), 1, "{}", brief(&ops));
    let detail = detail[0];
    let inserted = |ops: &[Op], page: u32| {
        ops.iter().any(|op| {
            matches!(op, Op::Insert { parent, child, .. } if *parent == stack && *child == page)
        })
    };
    let removed = |ops: &[Op], page: u32| {
        ops.iter().any(
            |op| matches!(op, Op::Remove { parent, child } if *parent == stack && *child == page),
        )
    };
    assert!(inserted(&ops, detail), "{}", brief(&ops));
    assert!(
        texts(&ops).iter().any(|t| t == "home,detail"),
        "{}",
        brief(&ops)
    );

    // The user pops it natively: the route goes, the app hears it.
    app.dispatch_event(detail, EventKind::Dismiss, &EventPayload::None);
    let ops = take(&mut app);
    assert!(removed(&ops, detail), "{}", brief(&ops));
    // The page under it stays where it is.
    assert!(
        !removed(&ops, home) && !inserted(&ops, home),
        "{}",
        brief(&ops)
    );
    let t = texts(&ops);
    assert!(t.iter().any(|t| t == "home"), "{}", brief(&ops));
    assert!(t.iter().any(|t| t == "1"), "{}", brief(&ops));

    // Pushed again (a new page), then popped by the app.
    press(&mut app, push);
    let ops = take(&mut app);
    let again = created(&ops, nsh_core::Tag::Screen);
    assert!(again.len() == 1 && again[0] != detail, "{}", brief(&ops));
    let pop = text_path(&ops, "Detail page")[2];
    press(&mut app, pop);
    let ops = take(&mut app);
    assert!(removed(&ops, again[0]), "{}", brief(&ops));
    assert!(texts(&ops).iter().any(|t| t == "home"), "{}", brief(&ops));

    // Escape on the dialog closes it (`onOpenChange`), which removes it
    // (and it alone).
    app.dispatch_event(modal[0], EventKind::RequestClose, &EventPayload::None);
    let ops = take(&mut app);
    let removals: Vec<_> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Remove { child, .. } => Some(*child),
            _ => None,
        })
        .collect();
    assert_eq!(removals, [modal[0]], "{}", brief(&ops));
}

/// Which examples start (`cargo test -p nsh-tsl --test examples -- --ignored
/// --nocapture`): each one's first errors.
#[test]
#[ignore = "a survey, not a check"]
fn survey() {
    // (Big apps need a deep stack in debug builds.)
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(survey_examples)
        .unwrap()
        .join()
        .unwrap();
}

fn survey_examples() {
    let root = format!("{}/../../examples", env!("CARGO_MANIFEST_DIR"));
    let mut entries: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.path().join("App.tsx"))
        .filter(|p| p.exists())
        .collect();
    entries.sort();
    let mut started = 0;
    for path in &entries {
        let path = path.to_string_lossy().replace('\\', "/");
        let source = std::fs::read_to_string(&path).unwrap();
        match nsh_tsl::App::start_with(&path, &source, &[nsh_base::registry()], &desktop()) {
            Ok(_) => {
                started += 1;
                println!("ok    {path}");
            }
            Err(e) => {
                let mut first: Vec<_> =
                    e.0.lines()
                        .filter(|l| l.starts_with("error"))
                        .take(4)
                        .collect();
                if first.is_empty() {
                    first = e.0.lines().take(3).collect();
                }
                println!("FAIL  {path}\n      {}", first.join("\n      "));
            }
        }
    }
    println!("{started}/{} examples start", entries.len());
}

/// Which of the website's demos (`website/demos/*.tsx`) start: each
/// one's first errors (`NSH_DEMO_FILTER` keeps the names containing it).
#[test]
#[ignore = "a survey, not a check"]
fn survey_website() {
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(survey_website_demos)
        .unwrap()
        .join()
        .unwrap();
}

fn survey_website_demos() {
    let _ = env_logger::builder().is_test(true).try_init();
    let root = format!("{}/../../website/demos", env!("CARGO_MANIFEST_DIR"));
    let filter = std::env::var("NSH_DEMO_FILTER").unwrap_or_default();
    let mut entries: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "tsx"))
        .filter(|p| p.to_string_lossy().contains(&filter))
        .collect();
    entries.sort();
    let mut started = 0;
    for path in &entries {
        let path = path.to_string_lossy().replace('\\', "/");
        let source = std::fs::read_to_string(&path).unwrap();
        match nsh_tsl::App::start_with(&path, &source, &[nsh_base::registry()], &desktop()) {
            Ok(mut app) => {
                let mut ops = Vec::new();
                app.take_ops(&mut ops);
                let first = ops.len();
                if std::env::var_os("NSH_DEMO_OPS").is_some() {
                    let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
                    for op in &ops {
                        let d = format!("{op:?}");
                        let key: String = d.chars().take_while(|c| c.is_alphanumeric()).collect();
                        let key = if key == "SetProp" {
                            let p = d.split("prop: ").nth(1).unwrap_or("");
                            format!(
                                "SetProp {}",
                                p.chars()
                                    .take_while(|c| c.is_alphanumeric())
                                    .collect::<String>()
                            )
                        } else {
                            key
                        };
                        *kinds.entry(key).or_default() += 1;
                    }
                    println!("      {kinds:?}");
                }
                // Lays out the views listening (what waits for its size
                // renders then), a few rounds as new ones appear.
                let frame = nsh_core::geometry::Bounds {
                    origin: nsh_core::geometry::point(nsh_core::Points(0.0), nsh_core::Points(0.0)),
                    size: nsh_core::geometry::size(
                        nsh_core::Points(900.0),
                        nsh_core::Points(700.0),
                    ),
                };
                let mut laid = std::collections::HashSet::new();
                let mut total = first;
                for _ in 0..3 {
                    let ids: Vec<_> = listened(&ops, EventKind::Layout)
                        .into_iter()
                        .filter(|id| laid.insert(*id))
                        .collect();
                    if ids.is_empty() {
                        break;
                    }
                    for id in ids {
                        app.dispatch_event(id, EventKind::Layout, &EventPayload::Layout(frame));
                    }
                    ops.clear();
                    app.take_ops(&mut ops);
                    total += ops.len();
                }
                started += 1;
                println!("ok    {path} ({first} ops, {total} laid out)");
            }
            Err(e) => {
                let mut first: Vec<_> =
                    e.0.lines()
                        .filter(|l| l.starts_with("error") || l.starts_with("  -->"))
                        .take(6)
                        .collect();
                if first.is_empty() {
                    first = e.0.lines().take(3).collect();
                }
                println!("FAIL  {path}\n      {}", first.join("\n      "));
            }
        }
    }
    println!("{started}/{} website demos start", entries.len());
}

/// Starts the example `NSH_EXAMPLE` names (`tasks/App.tsx`) and prints its
/// errors in full (long lines cut): for looking into a survey's failure.
#[test]
#[ignore = "a tool, not a check"]
fn one() {
    let Ok(example) = std::env::var("NSH_EXAMPLE") else {
        return;
    };
    let _ = env_logger::builder().is_test(true).try_init();
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || {
            let path = format!("{}/../../examples/{example}", env!("CARGO_MANIFEST_DIR"))
                .replace('\\', "/");
            let source = std::fs::read_to_string(&path).unwrap();
            let mut sets = vec![nsh_base::registry()];
            if example.starts_with("rust-exports/") {
                sets.push(rust_exports_native::registry());
            }
            if example.starts_with("post-editor/") {
                sets.push(post_editor_native::registry());
            }
            if example.starts_with("extra/") {
                sets.push(nsh_extra::registry());
            }
            // `NSH_CACHE_DIR`: the compiled app is kept there, as an engine
            // keeps it.
            let mut dirs = nsh_core::element::AppDirs::default();
            dirs.cache_dir = std::env::var_os("NSH_CACHE_DIR").map(Into::into);
            let context = nsh_core::element::EngineContext::default().with(dirs);
            let _entered = context.enter();
            match nsh_tsl::App::start_with(&path, &source, &sets, &desktop()) {
                Ok(mut app) => {
                    let mut ops = Vec::new();
                    app.take_ops(&mut ops);
                    println!("started: {} ops", ops.len());
                    for op in &ops {
                        if let nsh_core::Op::CreateText { text, .. }
                        | nsh_core::Op::SetText { text, .. } = op
                        {
                            println!("  text {text:?}");
                        }
                    }
                    // Lays every view listening out (canvases draw then).
                    let frame = nsh_core::geometry::Bounds {
                        origin: nsh_core::geometry::point(
                            nsh_core::Points(0.0),
                            nsh_core::Points(0.0),
                        ),
                        size: nsh_core::geometry::size(
                            nsh_core::Points(240.0),
                            nsh_core::Points(160.0),
                        ),
                    };
                    for id in listened(&ops, EventKind::Layout) {
                        app.dispatch_event(id, EventKind::Layout, &EventPayload::Layout(frame));
                    }
                    let mut ops = Vec::new();
                    app.take_ops(&mut ops);
                    for op in &ops {
                        if let nsh_core::Op::Draw { id, drawing } = op {
                            println!("  draw {id}: {} ops", drawing.ops.len());
                        }
                    }
                }
                Err(e) => {
                    for line in e.0.lines() {
                        let cut: String = line.chars().take(20000).collect();
                        println!("{cut}");
                    }
                }
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
