//! The web globals on ts-lite (`runtime/globals.ts`, `runtime/web.ts`):
//! `fetch`'s requests reach the core as [`FetchOp`]s and its events settle
//! the responses (text, JSON, a failure, a refusal, an abort); blobs, blob
//! URLs and `data:` URLs are answered locally, and an image of a blob URL
//! shows its bytes; `crypto.randomUUID`, `URL`.

use nsh_core::{
    Op, Prop,
    platform::{FetchEvent, FetchOp, HttpBody, HttpHead},
};

fn start() -> nsh_tsl::App {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/web.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    match nsh_tsl::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    }
}

/// The fixture's log (its last text), by line.
fn log(app: &mut nsh_tsl::App) -> Vec<String> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    log_of(ops)
}

fn log_of(ops: Vec<Op>) -> Vec<String> {
    let last = ops
        .into_iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text),
            _ => None,
        })
        .next_back()
        .unwrap_or_default();
    last.lines().map(str::to_owned).collect()
}

fn head(status: u16, url: &str, headers: &[(&str, &str)]) -> FetchEvent {
    FetchEvent::Head(HttpHead {
        status,
        status_text: "OK".into(),
        url: url.into(),
        redirected: false,
        headers: headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    })
}

#[test]
fn fetch_reaches_the_core_and_settles() {
    let mut app = start();
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    // The image of a blob URL has the blob's bytes.
    let source = ops.iter().find_map(|op| match op {
        Op::SetProp {
            prop: Prop::Source(Some(source)),
            ..
        } => Some(source.clone()),
        _ => None,
    });
    let source = source.unwrap_or_else(|| panic!("no image source: {ops:#?}"));
    assert_eq!(
        source.data.as_ref().map(|d| d.bytes().to_vec()),
        Some(vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
    );
    assert!(!source.uri.starts_with("blob:"), "{}", source.uri);
    let lines = log_of(ops);
    assert!(lines.iter().any(|l| l == "uuid true true"), "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|l| l == "url https://example.com/b?x=1#h example.com 1"),
        "{lines:?}"
    );

    let mut net = Vec::new();
    assert!(app.has_network());
    app.take_network(&mut net);
    let starts: Vec<_> = net
        .iter()
        .filter_map(|(id, op)| match op {
            FetchOp::Start(r) => Some((*id, r.clone())),
            _ => None,
        })
        .collect();
    let by_url = |url: &str| {
        starts
            .iter()
            .find(|(_, r)| r.url == url)
            .unwrap_or_else(|| panic!("no request of {url}: {starts:?}"))
            .clone()
    };
    let (text, text_req) = by_url("https://example.com/text");
    assert_eq!(text_req.method, "GET");
    assert!(text_req.headers.contains(&("x-test".into(), "1".into())));
    assert!(text_req.headers.contains(&("accept".into(), "*/*".into())));
    let (json, json_req) = by_url("https://example.com/json");
    assert_eq!(json_req.method, "POST");
    assert_eq!(json_req.body, HttpBody::Bytes(b"ping".to_vec()));
    assert!(
        json_req
            .headers
            .contains(&("content-type".into(), "text/plain;charset=UTF-8".into()))
    );
    let (fail, _) = by_url("https://example.com/fail");
    let (denied, _) = by_url("https://denied.example/");
    let (slow, _) = by_url("https://example.com/slow");
    // (Local URLs never reach the core.)
    assert_eq!(starts.len(), 5, "{starts:?}");

    // A text body in two chunks.
    app.fetch_event(
        text,
        head(
            200,
            "https://example.com/text",
            &[("Content-Type", "text/plain")],
        ),
    );
    app.fetch_event(text, FetchEvent::Data("héllo, ".as_bytes().to_vec()));
    app.fetch_event(text, FetchEvent::Data(b"world".to_vec()));
    app.fetch_event(text, FetchEvent::End);
    app.fetch_event(json, head(201, "https://example.com/json", &[]));
    app.fetch_event(json, FetchEvent::Data(br#"{"n": 7, "s": "x"}"#.to_vec()));
    app.fetch_event(json, FetchEvent::End);
    app.fetch_event(fail, FetchEvent::Failed("connection refused".into()));
    app.fetch_refused(denied, "not granted", "https://denied.example/");
    let lines = log(&mut app);
    for line in [
        "text 200 true text/plain héllo, world",
        "json 7 x OK",
        "fail true Network request failed: connection refused",
        "refused ERR_ACCESS_DENIED https://denied.example/",
        "abort AbortError",
        "blob 12 text/plain true héllo world hi",
        "revoked Network request failed: no such blob",
    ] {
        assert!(lines.iter().any(|l| l == line), "{line:?} in {lines:#?}");
    }

    // The abort cancels the slow request; its events are ignored after.
    let mut net = Vec::new();
    app.take_network(&mut net);
    assert_eq!(net, [(slow, FetchOp::Cancel)]);
    app.fetch_event(slow, head(200, "https://example.com/slow", &[]));
    app.fetch_event(slow, FetchEvent::End);
    let lines = log(&mut app);
    assert!(!lines.iter().any(|l| l.contains("resolved")), "{lines:#?}");
}

#[test]
fn websocket_states_and_events() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path =
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/websocket.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    assert_eq!(
        log(&mut app),
        [
            "scheme SyntaxError",
            "connect ws://example.com/chat",
            "state 0 ws://example.com/chat",
            "early InvalidStateError",
            "open 1",
            "send hi",
            "send 1,2",
            "message echo ws://example.com",
            "listener",
            "message 3,4 ws://example.com",
            "listener",
            "close 1000 done",
            "closing 2",
            "closed 1000 done true 3",
        ]
    );
}
