//! Compiled JSX run against a stand-in renderer (`tests/fixtures/jsx/rt.ts`, which
//! builds a tree of plain nodes), its result printed.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use nsh_nshs::jsx::{Global, Mentioned, NshJsx};
use nshs::{Project, Transforms, Vm};

/// Runs `app` (a `.tsx` module) and returns what it logs.
fn run(app: &str) -> Result<String, String> {
    run_in(app, None)
}

/// [`run`] in an app whose directory is `app_root`.
fn run_in(app: &str, app_root: Option<&str>) -> Result<String, String> {
    run_with(
        app,
        NshJsx {
            app_root: app_root.map(str::to_owned),
            ..Default::default()
        },
    )
}

/// [`run`] with what `jsx` adds to its modules.
fn run_with(app: &str, jsx: NshJsx) -> Result<String, String> {
    let dir = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
    let mut vm = Vm::new();
    vm.set_project(Project {
        paths: vec![
            (
                "nsh".into(),
                vec![format!("{dir}/tests/fixtures/jsx/nsh.ts")],
            ),
            (
                "nsh-rt".into(),
                vec![format!("{dir}/tests/fixtures/jsx/rt.ts")],
            ),
            (
                "nsh/base".into(),
                vec![format!("{dir}/tests/fixtures/jsx/base.ts")],
            ),
            (
                "web".into(),
                vec![format!("{dir}/tests/fixtures/jsx/web.ts")],
            ),
        ],
        transforms: Transforms(vec![Arc::new(NshJsx {
            runtime: "nsh-rt".into(),
            ..jsx
        })]),
        ..Default::default()
    });
    let out = Rc::new(RefCell::new(String::new()));
    let sink = out.clone();
    vm.set_console(move |_, line| {
        sink.borrow_mut().push_str(line);
        sink.borrow_mut().push('\n');
    });
    vm.load("/app/src/app.tsx", app)
        .map_err(|e| e.to_string())?;
    let s = out.borrow().clone();
    Ok(s)
}

const HEAD: &str = r#"import { View, Text, List } from "nsh";
import { dump, Node } from "nsh-rt";
"#;

fn check(body: &str, want: &str) {
    match run(&format!("{HEAD}{body}")) {
        Ok(got) => assert_eq!(got.trim_end(), want, "for:\n{body}"),
        Err(e) => panic!("{e}\nfor:\n{body}"),
    }
}

#[test]
fn host_elements_props_and_children() {
    check(
        r#"
let n = 0;
const root: Node = <View id="a" flag count={n} label={String(n)} onPress={() => n + 1}>
  <Text>hi {n}</Text>
</View>;
console.log(dump(root));
"#,
        r#"<~view1 id="a" flag=true count=0 label=bound:"0" onPress=fn:1><'text2>"hi "{0}</'text2></~view1>"#,
    );
}

#[test]
fn objects_made_each_time_are_not_kept() {
    check(
        r#"
const c = { on: true };
const kept = { flex: 1 };
const all = { kept: kept };
console.log(dump(<View style={{ flex: Number(c.on) }} />));
console.log(dump(<View style={c.on ? { flex: 2 } : ({ flex: 3 })} />));
console.log(dump(<View style={all.kept} />));
"#,
        "<view style=made:{\"flex\":1}></view>\n<view style=made:{\"flex\":2}></view>\n<view style=bound:{\"flex\":1}></view>",
    );
}

#[test]
fn components_get_getters_and_children() {
    check(
        r#"
function Card(props: { title: string; n: number; children?: any }): Node {
  const out = new Node("card");
  out.props.push(props.title + ":" + props.n);
  return out;
}
const t = { s: "x" };
let k = 2;
const c: Node = <Card title={t.s} n={k}>a</Card>;
console.log(dump(c));
const v: Node = <View><Card title="y" n={1} /><Text>z</Text></View>;
console.log(dump(v));
"#,
        "<card x:2></card>\n<~view1><card y:1></card><'text2>\"z\"</'text2></~view1>",
    );
}

#[test]
fn control_flow() {
    check(
        r#"
const items = ["a", "b"];
let on = true;
const v: Node = <View>
  <Each of={items}>{(item: string) => <Text>{item}</Text>}</Each>
  <If when={on} else={<Text>no</Text>}><Text>yes</Text></If>
  <If when={!on}><Text>hidden</Text></If>
</View>;
console.log(dump(v));
"#,
        // (One insert for the run of three; `undefined` shows as nothing.)
        "<view>{[[<text>{\"a\"}</text>, <text>{\"b\"}</text>], <~text2>\"yes\"</~text2>, ]}</view>",
    );
}

#[test]
fn static_parts_are_made_by_templates() {
    check(
        r#"
const v: Node = <View><View style={{ flex: 1 }}><Text>hi</Text></View></View>;
console.log(dump(v));
"#,
        r#"<~view4><view style={"flex":1}><text>"hi"</text></view></~view4>"#,
    );
    // Those something is done with are parts, and what is not static goes
    // between them where it is written.
    check(
        r#"
import { Input } from "nsh/base";
let n = 1;
const more = { id: "s" };
const v: Node = <View>
  <Text>a</Text>
  {n}
  <View id="b"><Text>b {n} c</Text><Text>d</Text></View>
  <Input testID="i" />
  <Input testID="j" />
  <Text>e</Text>
  <View><View><Text>f</Text></View></View>
  <Text id="g" {...more}>g</Text>
  <Input testID="k" />
</View>;
console.log(dump(v));
"#,
        concat!(
            r#"<~view3><text>"a"</text>{1}<'view1 id="b"><'text2>"b "{1}" c"</'text2><text>"d"</text></'view1>"#,
            r#"<~input1 testID="i"></~input1><~input1 testID="j"></~input1>"#,
            r#"<'text6>"e"</'text6><view><view><text>"f"</text></view></view>"#,
            r#"<'text2 id="g" spread:{"id":"s"}>"g"</'text2><~input1 testID="k"></~input1></~view3>"#
        ),
    );
}

#[test]
fn constant_props_next_to_changing_ones_have_their_types() {
    let e = error(
        r#"import { Input } from "nsh/base";
let q = "x";
console.log(typeof (<Input testID={q}
  value={3} />));
"#,
    );
    assert!(e.contains("no property `value`"), "{e}");
    assert!(e.contains("app.tsx:5:"), "{e}");
}

/// `<C<T> …>`: the component is called with the type arguments written.
#[test]
fn type_arguments_are_given_to_the_component() {
    const CHOICE: &str = r#"
interface Item<T extends string> { value: T; label: string }
interface ChoiceProps<T extends string> { items: Item<T>[]; value?: T; onChange: (value: T) => void }
function Choice<T extends string>(props: ChoiceProps<T>): Node {
  const out = new Node("choice");
  out.props.push(props.items.map((i) => i.value + ":" + i.label).join());
  props.onChange(props.items[1].value);
  return out;
}
let picked: "a" | "b" = "a";
const t = { a: "A" };
"#;
    // (`items` reads a member, so it is given by a getter.)
    let items = r#"items={[{ value: "a", label: t.a }, { value: "b", label: "B" }]}"#;
    let want = "<choice a:A,b:B></choice> b";
    let check_choice = |tag: &str, more: &str| {
        check(
            &format!(
                r#"{CHOICE}{more}
const c: Node = <{tag}<"a" | "b"> value={{picked}} onChange={{(v) => {{ picked = v; }}}} {items} />;
console.log(dump(c), picked);"#
            ),
            want,
        );
    };
    check_choice("Choice", "");
    check_choice(
        "Kept",
        "const Kept = <T extends string>(props: ChoiceProps<T>): Node => <Choice<T> {...props} />;",
    );
    check_choice(
        "ui.Choice",
        "const ui = { Choice<T extends string>(props: ChoiceProps<T>): Node { return Choice<T>(props); } };",
    );
    // No props.
    check(
        r#"
function None<T extends string>(props: { value?: T }): Node { return new Node("none"); }
console.log(dump(<None<"a"> />));
"#,
        "<none></none>",
    );
}

/// With a spread the component goes through `merge`, with its type
/// arguments when it is a function of the module; those of another value
/// are inferred.
#[test]
fn type_arguments_are_given_with_spreads() {
    const PICK: &str = r#"
interface Props<T extends string> { first?: any; count?: number; value?: T; onChange?: (value: T) => void }
function Pick<T extends string>(props: Props<T>): Node {
  const out = new Node("pick");
  out.props.push(String(props.count));
  return out;
}
const Arrow = <T extends string>(props: Props<T>): Node => Pick<T>(props);
const ui = { Pick<T extends string>(props: Props<T>): Node { return Pick<T>(props); } };
const Held = ui.Pick;
let picked: "a" | "b" = "a";
const t = { a: "a" };
const more = { count: 1 };
"#;
    for tag in ["Pick", "Arrow"] {
        check(
            &format!(
                r#"{PICK}
console.log(dump(<{tag}<"a" | "b"> {{...more}} onChange={{(v) => {{ picked = v; }}}} />));"#
            ),
            "<pick 2></pick>",
        );
    }
    for tag in ["ui.Pick", "Held"] {
        check(
            &format!(
                r#"{PICK}
console.log(dump(<{tag}<string> {{...more}} value={{t.a}} />), dump(<{tag}<"a"> />));"#
            ),
            "<pick 2></pick> <pick undefined></pick>",
        );
    }
}

/// TypeScript takes attributes with a hyphen that the props do not declare.
#[test]
fn attributes_with_a_hyphen_need_no_prop() {
    check(
        r#"
import { Input } from "nsh/base";
const t = { on: true };
console.log(dump(<Input aria-expanded={!t.on} />));
console.log(dump(<Input testID={String(t.on)} aria-label="x" data-n={3} />));
"#,
        concat!(
            "<input aria-expanded=bound:false></input>\n",
            r#"<~input1 aria-label="x" data-n=3 testID=bound:"true"></~input1>"#,
        ),
    );
    // Others still are checked, next to them.
    let e = error(
        r#"import { Input } from "nsh/base";
const t = { on: true };
console.log(typeof (<Input aria-busy={t.on} missing={t.on} />));
"#,
    );
    assert!(e.contains("no property `missing`"), "{e}");
}

/// A variable gets the node, a parameter's function is called with it.
#[test]
fn refs_are_assigned_or_called() {
    check(
        r#"
let kept!: Node;
const stop = (id: string, ref?: (n: Node) => void): Node => <View id={id} ref={ref} />;
<View id="a" ref={kept} />;
stop("b");
stop("c", (n) => console.log("got", dump(n)));
console.log("kept", dump(kept));
"#,
        "got <view id=\"c\"></view>\nkept <~view1 id=\"a\"></~view1>",
    );
}

/// `ref={props.ref}` with no `ref` given leaves the props alone; a field or an
/// item that can hold the node is assigned it, its key evaluated once.
#[test]
fn refs_no_one_passed_are_left_out() {
    check(
        r#"
import { Input } from "nsh/base";
interface Props {
  ref?: (n: Node) => void;
  either?: ((n: Node) => void) | null;
  rows: ((n: Node) => void)[];
}
const Plain = (props: Props): Node => <View ref={props.ref} />;
const Nested = (props: Props): Node => <Input ref={props.ref} />;
const Keyed = (props: Props): Node => <View ref={props.rows[2]} />;
const Nullable = (props: Props): Node => <View ref={props.either} />;
for (const C of [Plain, Nested, Keyed, Nullable]) {
  const props: Props = { rows: [] };
  C(props);
  console.log(props.ref === undefined, props.either === undefined, props.rows.length);
}
Plain({ rows: [], ref: (n) => console.log("got", dump(n)) });
const fields: { view?: Node; [key: string]: Node | undefined } = {};
const nodes: Node[] = [];
const mixed: { ref?: Node | ((n: Node) => void) } = {};
let keys = 0;
const key = (): string => "key" + ++keys;
<View ref={fields.view} />;
<View ref={fields[key()]} />;
<View ref={nodes[0]} />;
<View ref={mixed.ref} />;
let late: { view?: Node } | undefined;
const Late = (): Node | null => (late ? <Input ref={late.view} /> : null);
late = {};
Late();
console.log(late.view !== undefined);
console.log(Object.keys(fields).join(), keys, nodes.length, mixed.ref !== undefined);
"#,
        "true true 0\ntrue true 0\ntrue true 0\ntrue true 0\n\
         got <view></view>\ntrue\nview,key1 1 1 true",
    );
}

/// Only a field of functions is left out: one of another type says so.
#[test]
fn a_ref_of_another_type_is_an_error() {
    for (ty, name) in [("string", "string"), ("null", "null")] {
        let e = error(&format!(
            "const props: {{ name?: {ty} }} = {{}};\n<View ref={{props.name}} />;"
        ));
        assert!(e.contains("TypeError") && e.contains(name), "{e}");
    }
}

#[test]
fn props_see_the_refs_written_before_them() {
    check(
        r#"
import { Input } from "nsh/base";
let first: Node | undefined;
let second: Node | undefined;
const v: Node = <View>
  <View ref={first} />
  <Input ref={second} testID={first === undefined ? "too early" : "after"} />
  <View id={second === undefined ? "too early" : "after"} />
</View>;
console.log(dump(v));
"#,
        r#"<~view1><'view1></'view1><input testID="after"></input><'view1 id="after"></'view1></~view1>"#,
    );
}

#[test]
fn local_bindings_shadow_tags() {
    check(
        r#"
function Item(props: { n: number }): Node {
  return new Node("item" + props.n);
}
function wrap(View: (props: { n: number }) => Node): Node {
  return <View n={3} />;
}
console.log(dump(wrap(Item)), dump(<Item n={1} />));
"#,
        "<item3></item3> <item1></item1>",
    );
}

#[test]
fn props_keep_the_narrowing_around_them() {
    // (`p.icon` is narrowed in the getter the prop becomes, as tsc reads
    // the source.)
    check(
        r#"
function Label(props: { name: string; size: "s" | "l" }): Node {
  const out = new Node("label");
  out.props.push(props.name + ":" + props.size);
  return out;
}
const SIZES = { small: "s", large: "l" } as const;
function Row(p: { icon?: string; size: "small" | "large" | "none" }): Node {
  return (
    <View>
      {p.icon && p.size !== "none" ? <Label name={p.icon} size={SIZES[p.size]} /> : null}
    </View>
  );
}
console.log(dump(Row({ icon: "x", size: "large" })), dump(Row({ size: "small" })));
"#,
        "<view>{fn:<label x:l></label>}</view> <view>{fn:null}</view>",
    );
}

#[test]
fn if_function_child_gets_when_type() {
    // (`entry` is `() => Entry`: `when`'s value without `null`.)
    check(
        r#"
interface Entry { emoji: string }
function Preview(p: { entry: Entry | null }): any {
  return <If when={p.entry} else={"none"}>{(entry) => entry().emoji}</If>;
}
console.log(Preview({ entry: { emoji: "x" } }), Preview({ entry: null }));
"#,
        "x none",
    );
}

#[test]
fn elements_in_braces_are_expressions() {
    check(
        r#"
const plain: Node = <View><View id={String(1)} /></View>;
const braces: Node = <View>{<View id={String(1)} />}</View>;
console.log(dump(plain), dump(braces));
let made = 0;
function Slot(p: { icon: any; again: any }): Node {
  const out = new Node("slot");
  out.kids.push(p.icon, p.icon);
  return out;
}
function Icon(p: { n: number }): Node { made++; return new Node("icon"); }
const slot: Node = <Slot icon=<Icon n={1} /> again={<Icon n={2} />} />;
console.log(dump(slot), made);
const flow: any = <If when={false} else={<Icon n={3} />}>x</If>;
console.log(dump(flow), made);
"#,
        "<~view1><'view1 id=bound:\"1\"></'view1></~view1> <view>{fn:<view id=bound:\"1\"></view>}</view>\n\
         <slot><icon></icon><icon></icon></slot> 2\n\
         <icon></icon> 3",
    );
}

#[test]
fn import_meta_url_is_the_modules() {
    let app = "const here = import.meta.url;\nconsole.log(here, typeof import.meta);";
    assert_eq!(run(app).unwrap(), "file:///app/src/app.tsx object\n");
    assert_eq!(
        run_in(app, Some("/app/")).unwrap(),
        "app:/src/app.tsx object\n"
    );
    assert_eq!(
        run_in(app, Some("/other")).unwrap(),
        "file:///app/src/app.tsx object\n"
    );
}

/// Modules get the imports of the globals they use, unless they declare
/// them, and of what they mention.
#[test]
fn imports_are_added() {
    let jsx = || NshJsx {
        app_root: Some("/app".into()),
        globals: vec![
            Global::named("Blob", "web"),
            Global {
                name: "started".into(),
                module: "web".into(),
                export: "ready".into(),
            },
        ],
        mentions: vec![Mentioned {
            texts: vec!["nativeModule".into(), "web".into()],
            module: "web".into(),
        }],
        ..Default::default()
    };
    let run = |app: &str| run_with(app, jsx()).unwrap();
    let web = "web runs\n";
    assert_eq!(
        run(
            "const b: Blob = new Blob(3);\nconsole.log(b.size, started, new globalThis.Blob(1).size);"
        ),
        format!("{web}3 true 1\n")
    );
    // (By `globalThis` alone, and of a module with one of its own.)
    assert_eq!(
        run(
            "class Blob { own = 1; }\nclass Big extends globalThis.Blob {}\nconst b = new Big(4);\nconsole.log(b.size, b instanceof globalThis.Blob, new globalThis.Blob(2) instanceof Blob, new Blob().own);"
        ),
        format!("{web}4 true false 1\n")
    );
    assert_eq!(
        run("class Blob { size = 7; }\nconst started = 1;\nconsole.log(new Blob().size, started);"),
        "7 1\n"
    );
    // (`nativeModule` and `web`.)
    assert_eq!(
        run("console.log(\"nativeModule\", \"web\");"),
        format!("{web}nativeModule web\n")
    );
    assert_eq!(run("console.log(\"nativeModule\");"), "nativeModule\n");
    // (What declares the globals' types for modules outside of the app.)
    let types = nsh_nshs::jsx::type_imports(&jsx().globals, "let b: Blob;");
    assert_eq!(types, "import type { Blob as Blob } from \"web\";\n");
}

fn error(body: &str) -> String {
    run(&format!("{HEAD}{body}")).unwrap_err()
}

#[test]
fn reports_what_is_wrong() {
    let e = error("const v = <view />;");
    assert!(
        e.contains("lowercase tag <view>") && e.contains("write <View>"),
        "{e}"
    );
    let e = error("const v = <Missing />;");
    assert!(e.contains("<Missing> names nothing in scope"), "{e}");
    let e = error("const v = <View>hello</View>;");
    assert!(e.contains("text in <View> is not shown"), "{e}");
    let e = error("const v = <Each of={[1]} />;");
    assert!(e.contains("<Each> takes one child"), "{e}");
}

#[test]
fn errors_in_attribute_types_point_at_the_attribute() {
    // (The checks of the props' types are generated code: their errors
    // point into the element, so a `typeof` of a constant naming the
    // function is not left unknown and the error is not lost.)
    let e = error(
        r#"import { Input } from "nsh/base";
function Find() {
  const q = () => "x";
  return <Input testID={q()} missing={q()} />;
}
const TABS = [{ value: "x", body: Find }] as const;
type Tab = (typeof TABS)[number]["value"];
function demo(): string {
  let t: Tab = "x";
  return t;
}
console.log(demo());
"#,
    );
    assert!(e.contains("no property `missing`"), "{e}");
    assert!(e.contains("app.tsx:6:"), "{e}");
    assert!(!e.contains("not known yet"), "{e}");
}
