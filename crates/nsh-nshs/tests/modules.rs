//! UI sets' module functions on nshs: arguments and results as JSON,
//! ops and tasks queued for the core, their answers delivered back.

use nsh_core::{
    Op,
    element::{
        JsEvent, JsHost, JsIn, JsOwned, JsValue, PropError, Registry, Rows, RustCall, TsTypes,
    },
    platform::Environment,
    prelude::*,
};

fn take(app: &mut nsh_nshs::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
}

fn texts(ops: &[Op]) -> Vec<String> {
    ops.iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn sync_calls_ops_and_answers() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path =
        format!("{}/tests/fixtures/modules.tsx", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_nshs::App::start_with(
        &path,
        &source,
        &[nsh_base::registry()],
        &Environment::default(),
    ) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let ops = take(&mut app);
    let shown = texts(&ops);
    assert!(
        shown.contains(&"blocks 2 Title\n\nSome text.".to_owned()),
        "{shown:?}"
    );
    let calls: Vec<u32> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Rust(r) if matches!(r.run, RustCall::Task(_) | RustCall::Op(_)) => Some(r.call),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 2, "{ops:?}");
    app.deliver(JsEvent::Reply {
        call: calls[0],
        result: Ok(Box::new(
            serde_json::json!({ "action": "ok", "value": null }),
        )),
    });
    assert_eq!(texts(&take(&mut app)), ["action ok"]);
    app.deliver(JsEvent::Reply {
        call: calls[1],
        result: Err(nsh_core::element::Thrown::Type("no actions".into())),
    });
    assert_eq!(texts(&take(&mut app)), ["TypeError"]);
}

/// The rows a chart is given (whose own type is a component's `T[]`).
pub struct Given(Rows);

impl JsValue for Given {
    fn ts_type(_: &mut TsTypes) -> String {
        "any".into()
    }
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        Rows::from_js(value).map(Given)
    }
    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        self.0.to_js(host)
    }
}

/// What a chart reads of rows.
#[module]
pub struct Table;

#[module]
impl Table {
    /// The columns of `rows` (its numbers, as its keys come first).
    pub fn columns(rows: Given) -> String {
        let rows = rows.0;
        let columns = rows
            .keys()
            .map(|k| format!("{k}:{:?}", rows.column(k).unwrap()));
        columns.collect::<Vec<_>>().join(" ")
    }
}

/// Rows of one shape and of others, with getters, made one property at a
/// time, and no objects at all.
#[test]
fn rows_are_read_by_their_keys() {
    let source = r#"
import { mount, Text } from "nsh";
import { Table } from "test/table";
interface Row { a: number; b: string; c?: number }
const rows: Row[] = [{ a: 1, b: "x", c: 2 }, { a: 3, b: "y" }, { c: 5, a: 4, b: "z" }];
let runs = 0;
const live = [{ a: 1 }, { a: 2, get twice() { runs++; return this.a * 2; } }];
const made: any = {};
made.a = 7;
made.d = 8;
made.b = null;
const mixed: any[] = [made, 5, null, [1], { a: 9 }];
mount(() => <Text>{`${Table.columns(rows)}|${Table.columns(live)} ${runs}|${Table.columns(mixed)}`}</Text>);
"#;
    let mut ui = Registry::ui_set("test/table");
    ui.module::<Table>();
    let app = nsh_nshs::App::start_with("Rows.tsx", source, &[ui], &Environment::default());
    let mut app = app.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        texts(&take(&mut app)),
        [
            "a:[1.0, 3.0, 4.0] c:[2.0, NaN, 5.0]|a:[1.0, 2.0] twice:[NaN, 4.0] 1|\
             a:[7.0, NaN, NaN, NaN, 9.0] d:[8.0, NaN, NaN, NaN, NaN]"
        ]
    );
}

/// The ref's methods of [`Input`].
pub struct InputApi {
    field: ElementRef,
}

#[methods]
impl InputApi {
    /// Takes the keyboard focus.
    pub fn focus(&self) {
        self.field.focus();
    }
}

/// The props of [`Input`] and [`Body`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct OwnProps {
    /// What it shows.
    pub children: Prop<Children>,
}

/// A component whose ref's type is named like the runtime's (`InputRef`).
#[component(methods = InputApi)]
pub fn Input(props: OwnProps, cx: Scope<NoEvent>) -> impl IntoElement {
    let field = element_ref();
    cx.methods(InputApi {
        field,
    });
    view().element_ref(&field).child(props.children)
}

/// A component named like a type of the web's.
#[component]
pub fn Body(props: OwnProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    view().child(props.children)
}

/// A set may name its components as nsh and the web name types of theirs.
#[test]
fn a_sets_names_are_its_own() {
    let source = r#"
import { mount, Text } from "nsh";
import { Body, Input, type InputRef } from "test/names";
let field: InputRef | undefined;
mount(() => <Body><Input ref={(r: InputRef) => { field = r; }}><Text>{"in both"}</Text></Input></Body>);
field?.focus();
"#;
    let mut ui = Registry::ui_set("test/names");
    ui.register::<Input>().register::<Body>();
    let app = nsh_nshs::App::start_with("Names.tsx", source, &[ui], &Environment::default());
    let mut app = app.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(texts(&take(&mut app)), ["in both"]);
}

/// What `writeFile` asks of an async iterable, back to the app that calls it
/// as the core does (`null`: it is none).
pub struct Pull(Option<std::rc::Rc<dyn nsh_core::element::CallbackHandle>>);

impl JsValue for Pull {
    fn ts_type(_: &mut TsTypes) -> String {
        "string | Uint8Array | AsyncIterable<string | Uint8Array>".into()
    }
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let host = value.host();
        let pull = host.chunk_puller(value.raw())?;
        Ok(Pull(pull.and_then(|pull| host.callback(pull))))
    }
    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let pull = self.0.as_ref().and_then(|pull| pull.value(host));
        Ok(JsOwned::new(host, pull.unwrap_or_else(|| host.null())))
    }
}

/// [`Pull`] as what the app calls.
pub struct Puller(Pull);

impl JsValue for Puller {
    fn ts_type(_: &mut TsTypes) -> String {
        "any".into()
    }
    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        Pull::from_js(value).map(Puller)
    }
    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        self.0.to_js(host)
    }
}

/// What a test does with an async iterable.
#[module]
pub struct Chunks;

#[module]
impl Chunks {
    /// The function that gives the chunks of `data`, or `null`.
    pub fn of(data: Pull) -> Puller {
        Puller(data)
    }
}

/// An async iterable reaches Rust as one, with its own type and as `any`: its
/// chunks come one at a time, and it ends when it is let go of half way.
#[test]
fn async_iterables_are_pulled() {
    let source = r#"
import { mount, signal, Text } from "nsh";
import { Chunks } from "test/chunks";
const shown = signal("");
const seen: string[] = [];
async function* chunks(): AsyncGenerator<string | Uint8Array> {
  try {
    yield "a";
    yield new Uint8Array([7]);
  } finally {
    seen.push("over");
  }
}
async function* broken(): AsyncGenerator<string> {
  yield "a";
  throw new RangeError("dropped");
}
async function all(pull: any): Promise<void> {
  try {
    while (true) {
      const next: any = await pull(false);
      if (next.done) break;
      seen.push(typeof next.value === "string" ? next.value : `${next.value.length} byte`);
    }
  } catch (e) {
    seen.push(String(e));
  }
  // Nothing is left to end.
  await pull(true);
  seen.push("|");
}
async function main(): Promise<void> {
  await all(Chunks.of(chunks()));
  const generator: any = chunks();
  await all(Chunks.of(generator));
  await all(Chunks.of(new Response("body").body!));
  const body: any = new Response("body").body;
  await all(Chunks.of(body));
  await all(Chunks.of(broken()));
  const half: any = Chunks.of(chunks());
  await half(false);
  await half(true);
  seen.push("|");
  // Ended before it began: it never begins.
  const body2 = new Response("body").body!;
  const unused: any = Chunks.of(body2);
  await unused(true);
  seen.push(`locked ${body2.locked}`);
  for (const other of ["text", new Uint8Array(2)]) seen.push(`${Chunks.of(other) === null}`);
  const object: any = { a: 1 };
  seen.push(`${Chunks.of(object) === null}`);
  shown.set(seen.join(" "));
}
main().catch((e) => shown.set(String(e)));
mount(() => <Text>{shown()}</Text>);
"#;
    let mut ui = Registry::ui_set("test/chunks");
    ui.module::<Chunks>();
    let app = nsh_nshs::App::start_with("Chunks.tsx", source, &[ui], &Environment::default());
    let mut app = app.unwrap_or_else(|e| panic!("{e}"));
    let shown = texts(&take(&mut app));
    assert_eq!(
        shown.last().map(String::as_str),
        Some(
            "a 1 byte over | a 1 byte over | 4 byte | 4 byte | a RangeError: dropped | over | \
             locked false true true true"
        ),
        "{shown:?}"
    );
}
