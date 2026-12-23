import test from "node:test";
import assert from "node:assert/strict";
import { createComponents } from "./components.js";
import { createDom } from "./dom.js";

// A component with a TSX `on…` handler reports it to the core's presence
// record (`Scope::has_listeners`, op 316), as the native JS host does:
// Slider only sends `change` while someone listens (#6420).
test("TSX event handlers mark the component as listened and clear it on cleanup", () => {
  const calls = [];
  const cleanups = [];
  const reactive = {
    getOwner: () => null, signal: () => () => false, cleanup: fn => cleanups.push(fn),
    renderEffect: fn => fn(), computed: fn => fn, untracked: fn => fn(),
  };
  let next = 1;
  const dom = { rt: { element: () => ({ id: next++ }), prop() {} } };
  const components = createComponents((op, args) => calls.push([op, args]), {}, reactive, dom);
  const spec = { name: "Slider", id: 0, props: [], events: ["change"], methods: [], hostProps: [] };
  const Slider = components.make(spec, () => {});
  const listened = () => calls.filter(([op]) => op === 316).map(([, [node, on]]) => [node.id, on]);

  const node = Slider({ onChange() {} });
  assert.deepEqual(listened(), [[node.id, true]]);
  for (const fn of cleanups) fn();
  assert.deepEqual(listened(), [[node.id, true], [node.id, false]]);

  calls.length = 0;
  Slider({});
  assert.deepEqual(listened(), []);
});

// The props one update of a component's props effect sends are one run: ops
// 210 and 211 mark where it begins and ends, as the native JS host marks it,
// so the core applies them in one batch (`nsh_core::PropRuns`), a text with
// the folds and the scroll that came with it.
test("one run of a component's props effect is marked from its first prop to its last", () => {
  const calls = [];
  const reactive = {
    getOwner: () => null, signal: () => () => false, cleanup() {},
    renderEffect: fn => fn(), computed: fn => fn, untracked: fn => fn(),
  };
  const dom = { rt: { element: () => ({ id: 1 }), prop() {} } };
  const components = createComponents((op, args) => { calls.push(op === 206 ? [op, args[2]] : [op]); }, {}, reactive, dom);
  const spec = {
    name: "Editor", id: 0, events: [], methods: [], hostProps: [],
    props: [{ name: "value", kind: "value" }, { name: "folds", kind: "value" }, { name: "scrollPosition", kind: "value" }],
  };
  components.make(spec, () => {})({ value: "text", folds: [], scrollPosition: 3 });
  assert.deepEqual(calls, [[210], [206, "value"], [206, "folds"], [206, "scrollPosition"], [211]]);
});

test("a run of a component's props effect ends when a prop throws", () => {
  const calls = [];
  const reactive = {
    getOwner: () => null, signal: () => () => false, cleanup() {},
    renderEffect: fn => fn(), computed: fn => fn, untracked: fn => fn(),
  };
  const dom = { rt: { element: () => ({ id: 1 }), prop() {} } };
  const invoke = op => { calls.push(op); if (op === 206) throw new Error("refused"); };
  const components = createComponents(invoke, {}, reactive, dom);
  const spec = { name: "Editor", id: 0, events: [], methods: [], hostProps: [], props: [{ name: "value", kind: "value" }] };
  assert.throws(() => components.make(spec, () => {})({ value: "text" }), /refused/);
  assert.deepEqual(calls, [210, 206, 211]);
});

/** Components on the real JSX runtime over no engine: the props set on nodes, and the effects made, a component's props effect the first. */
function componentsRuntime() {
  const values = { nodeIds: new WeakMap(), nodes: new Map(), signals: new Map(), memos: new Map() };
  const sets = [], runs = [];
  let next = 2;
  const invoke = (op, args) => {
    if (op === 300) return values.makeNode(next++);
    if (op === 303 && args[1] !== "component") sets.push(args.slice(1));
  };
  const reactive = {
    getOwner: () => null, signal: () => () => false, cleanup() {}, computed: fn => fn, untracked: fn => fn(),
    runWithOwner: (_, fn) => fn(), renderEffect: fn => { runs.push(fn); fn(); },
  };
  const dom = createDom(invoke, values, reactive, () => true, () => {});
  const Button = createComponents(invoke, values, reactive, dom)
    .make({ name: "Button", id: 0, props: [], events: [], methods: [], hostProps: ["testID", "tooltip"] }, () => {});
  return { Button, rt: dom.rt, sets, runs };
}

// `tooltip={<Tooltip>…</Tooltip>}` is a getter that builds the element each
// time it is read: read by the effect that sends every prop, a shown tooltip
// was replaced, and gone, whenever another prop changed.
test("a component's tooltip is built once however often its other props are sent", () => {
  const { Button, sets, runs } = componentsRuntime();
  let label = "a", built = 0;
  Button({ get testID() { return label; }, get tooltip() { return `tooltip ${++built}`; } });
  assert.deepEqual(sets.splice(0), [["testID", "a"], ["tooltip", "tooltip 1"]]);
  const [props, tooltip] = runs;
  label = "b";
  props();
  label = "c";
  props();
  assert.deepEqual(sets.splice(0), [["testID", "b"], ["testID", "c"]]);
  // A signal of the tooltip's changed: it alone is built again.
  tooltip();
  assert.deepEqual(sets, [["tooltip", "tooltip 2"]]);
});

test("a component's tooltip goes and comes with its condition, and with the props it is spread from", () => {
  const { Button, rt, sets, runs } = componentsRuntime();
  let shown = false, built = 0;
  Button({ get tooltip() { return shown ? `tooltip ${++built}` : undefined; } });
  for (shown of [true, false]) for (const run of [...runs]) run();
  assert.deepEqual(sets.splice(0), [["tooltip", undefined], ["tooltip", "tooltip 1"], ["tooltip", undefined]]);

  // `<Button {...look()} />`: the tooltip is among the props from some call on.
  runs.length = 0;
  let look = { testID: "a" };
  Button(rt.merge(() => look));
  assert.deepEqual(sets.splice(0), [["testID", "a"]]);
  look = { testID: "a", get tooltip() { return `tooltip ${++built}`; } };
  runs[0]();
  runs[0]();
  assert.deepEqual(sets, [["tooltip", "tooltip 2"]]);
});
