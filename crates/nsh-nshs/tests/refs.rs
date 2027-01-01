//! The methods of elements' refs (`src/command.rs`): each sends its command
//! to its node, in order, and the core's answers settle their promises.

use nsh_core::{Command, EventKind, EventPayload, NodeId, Op, WebInput, element::JsEvent};

fn take(app: &mut nsh_nshs::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
}

#[test]
fn methods_send_commands() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/refs.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app =
        nsh_nshs::App::start_with(&path, &source, &[nsh_base::registry()], &Default::default())
            .unwrap_or_else(|e| panic!("{e}"));
    let view: NodeId = take(&mut app)
        .iter()
        .find_map(|op| match op {
            Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            } => Some(*id),
            _ => None,
        })
        .expect("the view");
    app.dispatch_event(view, EventKind::Press, &EventPayload::None);
    let ops = take(&mut app);
    let commands: Vec<&Command> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Command { command, .. } => Some(command),
            _ => None,
        })
        .collect();
    let text: Vec<String> = commands.iter().map(|c| format!("{c:?}")).collect();
    let names: Vec<&str> = text
        .iter()
        .map(|c| c.split([' ', '(', '{']).next().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Focus",
            "Blur",
            "SelectAll",
            "ClearSelection",
            "Reveal",
            "LayoutAnimation",
            "SetSelection",
            "SetSelection",
            "InsertText",
            "CommitComposition",
            "ScrollTo",
            "ZoomTo",
            "ScrollToEnd",
            "ScrollTo",
            "ScrollToIndex",
            "Reload",
            "GoBack",
            "GoForward",
            "StopLoading",
            "InjectJavaScript",
            "PostMessage",
            "SendInput",
            "Load",
            "Seek",
            "Native",
            "MeasureScrollPosition",
        ]
    );
    assert_eq!(*commands[6], Command::SetSelection { start: 2, end: 2 });
    assert_eq!(*commands[7], Command::SetSelection { start: 1, end: 3 });
    assert_eq!(*commands[8], Command::InsertText("hi".into()));
    assert!(text[13].contains("12"), "{}", text[13]);
    assert!(
        matches!(
            commands[14],
            Command::ScrollToIndex {
                index: 7,
                animated: false,
                ..
            }
        ),
        "{}",
        text[14]
    );
    assert!(matches!(
        commands[21],
        Command::SendInput(WebInput::Click { .. })
    ));
    let Command::Native { name, args } = commands[24] else {
        panic!("{}", text[24])
    };
    assert_eq!(&**name, "go");
    assert_eq!(args.to_string(), r#"{"a":[1,null]}"#);
    // The core's answers.
    let Command::MeasureScrollPosition { call } = commands[25] else {
        panic!("{}", text[25])
    };
    app.deliver(JsEvent::Reply {
        call: *call,
        result: Ok(Box::new(serde_json::json!({ "index": 3, "offset": 4 }))),
    });
    let evaluated: Vec<(u32, std::time::Duration)> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Evaluate { call, timeout, .. } => Some((*call, *timeout)),
            _ => None,
        })
        .collect();
    assert_eq!(evaluated.len(), 1);
    assert_eq!(evaluated[0].1.as_millis(), 1000);
    app.deliver(JsEvent::Reply {
        call: evaluated[0].0,
        result: Ok(Box::new(serde_json::json!({ "value": [4] }))),
    });
    // The log, whose last line is the latest text.
    let log = take(&mut app)
        .into_iter()
        .rev()
        .find_map(|op| match op {
            Op::SetText { text, .. } => Some(text),
            _ => None,
        })
        .expect("the log");
    let mut lines: Vec<&str> = log.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "RangeError: evaluate's timeout must be a positive number of milliseconds",
            "TypeError: load: a header name must be an HTTP token and its value have no CR, LF or NUL",
            r#"position {"index":3,"offset":4}"#,
            r#"value {"value":[4]}"#,
        ]
    );
}
