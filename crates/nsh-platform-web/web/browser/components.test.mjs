import test from "node:test";
import assert from "node:assert/strict";
import { createComponents } from "./components.js";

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
  const components = createComponents((op, args) => calls.push([op, args]), {}, reactive, dom, () => {});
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
  const components = createComponents((op, args) => { calls.push(op === 206 ? [op, args[2]] : [op]); }, {}, reactive, dom, () => {});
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
  const components = createComponents(invoke, {}, reactive, dom, () => {});
  const spec = { name: "Editor", id: 0, events: [], methods: [], hostProps: [], props: [{ name: "value", kind: "value" }] };
  assert.throws(() => components.make(spec, () => {})({ value: "text" }), /refused/);
  assert.deepEqual(calls, [210, 206, 211]);
});

// Only a pump of the engine takes what a write queued, and nothing pumps
// after a browser timer: a timer that changed nothing but a component's prop
// showed the change at the next input.
test("each write of a component wakes the engine", () => {
  const log = [];
  const cleanups = [];
  let run;
  const reactive = {
    getOwner: () => null, signal: () => () => false, cleanup: fn => cleanups.push(fn),
    renderEffect: fn => { run = fn; fn(); }, computed: fn => fn, untracked: fn => fn(),
  };
  const dom = { rt: { element: () => ({ id: 1 }), prop() {} } };
  const components = createComponents(op => log.push(op), {}, reactive, dom, () => log.push("wake"));
  const spec = {
    name: "Sheet", id: 0, events: ["openChange"], methods: [], hostProps: [],
    props: [{ name: "open", kind: "value" }],
  };
  let open = false;
  components.make(spec, () => {})({ get open() { return open; }, onOpenChange() {} });
  assert.deepEqual(log, [305, "wake", 316, "wake", 210, 206, "wake", 211]);

  log.length = 0;
  open = true;
  run();
  assert.deepEqual(log, [210, 206, "wake", 211]);

  // A run that changes nothing leaves the engine asleep.
  log.length = 0;
  run();
  assert.deepEqual(log, [210, 211]);

  log.length = 0;
  for (const fn of cleanups) fn();
  assert.deepEqual(log, [316, "wake"]);
});
