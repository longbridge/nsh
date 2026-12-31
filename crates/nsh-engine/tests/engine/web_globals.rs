//! The web globals (`console`, frames, events, abort signals, promises
//! nobody handles) do the same on either VM.

use nsh_engine::AppErrorKind;

use crate::{logs, rust_classes::shown};

/// The lines an app of `body` logs that contain `marker`, without it, once
/// the app says it is done (`done()`).
fn logged(marker: &str, body: &str) -> Vec<String> {
    logs::capture();
    let app = format!(
        r#"import {{ mount, signal, Text }} from "nsh";
const state = signal("waiting");
const done = () => state.set("done");
{body}
mount(() => <Text>{{state()}}</Text>);
"#
    );
    let (engine, rx) = crate::rust_classes::start(&app, Vec::new());
    assert_eq!(shown(&rx, "done"), "done");
    drop(engine);
    logs::lines_containing(marker)
        .iter()
        .map(|line| line.replacen(marker, "", 1))
        .collect()
}

#[test]
fn the_console_shows_values_as_a_browser_does() {
    let lines = logged(
        "console-3f1 ",
        r#"
const m = "console-3f1";
function named() {}
class Point { x = 1; private y = 2; sum() { return this.x + this.y; } }
const cycle: any = {};
cycle.self = cycle;
console.log(m, "text", 1, -0, 1.5, NaN, true, null, undefined, 12n);
console.info(m, { a: 1, b: [1, "two", null] }, [1, 2], new Point());
console.debug(m, named, () => 1);
console.warn(m, new Map([[1, 2]]), new Date(0), cycle);
console.log(m);
console.log(m, new TypeError("no").toString());
done();
"#,
    );
    assert_eq!(
        lines[..4],
        [
            "text 1 0 1.5 NaN true null undefined 12",
            r#"{"a":1,"b":[1,"two",null]} [1,2] {"x":1,"y":2}"#,
            "[Function named] [Function (anonymous)]",
            r#"{} "1970-01-01T00:00:00.000Z" [object Object]"#,
        ]
    );
    assert_eq!(lines[4], "TypeError: no");
}

#[test]
fn the_console_shows_an_errors_stack_in_the_app() {
    let lines = logged(
        "console-77c",
        r#"
function fail(): never { throw new Error("console-77c"); }
try { fail(); } catch (e) { console.error(e); }
done();
"#,
    );
    assert_eq!(lines.len(), 1, "{lines:?}");
    let mut parts = lines[0].lines();
    assert_eq!(parts.next(), Some("Error: "));
    let frame = parts.next().unwrap_or_default().trim_start();
    assert!(frame.starts_with("at fail"), "{}", lines[0]);
    assert!(!lines[0].contains("(nsh:"), "{}", lines[0]);
}

#[test]
fn an_app_replaces_a_function_of_the_console() {
    let lines = logged(
        "console-9ab ",
        r#"
const log = console.log;
console.log = (...args: unknown[]) => log("console-9ab", "own:", ...args);
console.log("a", 1);
console.log = log;
console.log("console-9ab", "b");
done();
"#,
    );
    assert_eq!(lines, ["own: a 1", "b"]);
}

/// The app starts all the same, and the reason is logged as it is.
#[test]
fn a_promise_rejected_as_the_app_starts_does_not_stop_it() {
    let lines = logged(
        "start-41d",
        r#"
Promise.reject(new Error("start-41d an error"));
Promise.reject("start-41d a text");
setTimeout(done, 0);
"#,
    );
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].starts_with("unhandled rejection: Error:  an error"),
        "{lines:?}"
    );
    assert_eq!(lines[1], "unhandled rejection:  a text");
}

#[test]
fn listeners_and_frames_take_what_browsers_take() {
    let lines = logged(
        "events-5e0 ",
        r#"
const m = "events-5e0";
let frame: number | undefined;
cancelAnimationFrame(frame as any);
const target = new EventTarget();
target.addEventListener("ping", function (this: any, e: Event) {
  console.log(m, this === target, e.type);
});
target.dispatchEvent(new Event("ping"));
const c = new AbortController();
c.signal.addEventListener("abort", () => console.log(m, "aborted", c.signal.reason));
c.abort("stop");
try { c.signal.throwIfAborted(); } catch (e) { console.log(m, typeof e, e); }
cancelAnimationFrame(requestAnimationFrame(() => console.log(m, "frame")));
done();
"#,
    );
    assert_eq!(lines, ["true ping", "aborted stop", "string stop"]);
}

#[test]
fn streams_pass_on_the_reason_they_are_given() {
    let lines = logged(
        "streams-c28 ",
        r#"
const m = "streams-c28";
const caught = async (p: Promise<unknown>) => { try { await p; return "none"; } catch (e) { return e; } };
async function run() {
  const failing = new ReadableStream<number>({ start(c) { c.error("broken"); } });
  console.log(m, await caught(failing.getReader().read()));
  const none = new ReadableStream<number>({ start(c) { c.error(undefined); } });
  console.log(m, await caught(none.pipeTo(new WritableStream<number>())));
  let told: unknown = "nothing";
  const writable = new WritableStream<number>({ abort(reason) { told = reason; } });
  await writable.abort(null);
  console.log(m, told, await caught(writable.getWriter().closed));
  const c = new AbortController();
  c.abort(7);
  const open = new ReadableStream<number>({});
  console.log(m, await caught(open.pipeTo(new WritableStream<number>(), { signal: c.signal })));
  done();
}
run();
"#,
    );
    assert_eq!(lines, ["broken", "undefined", "null null", "7"]);
}

/// A listener that throws does not stop the others; the app hears of it as
/// an uncaught exception, whatever it threw.
#[test]
fn what_a_listener_throws_is_uncaught() {
    let errors = crate::errors::reports(
        "const t = new EventTarget();\n\
         t.addEventListener('x', () => { throw new Error('listener-a'); });\n\
         t.addEventListener('x', () => { throw new Error('listener-b'); });\n\
         setTimeout(() => t.dispatchEvent(new Event('x')), 0);",
        nsh_engine::Limits::default(),
    );
    let messages: Vec<_> = errors.iter().map(|e| e.message.as_str()).collect();
    assert_eq!(messages, ["Error: listener-a", "Error: listener-b"]);
    assert!(errors.iter().all(|e| e.kind == AppErrorKind::Uncaught));
}
