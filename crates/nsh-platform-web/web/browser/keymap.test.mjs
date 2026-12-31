// The browser host's keymap without a browser or nsh.wasm:
// `node --test crates/nsh-platform-web/web/browser/keymap.test.mjs`.
import test from "node:test";
import assert from "node:assert/strict";
import { createKeymap } from "./keymap.js";

test("a binding's options reach Rust's table: when, repeat, passThrough and forFocus", () => {
  const tables = [];
  const invoke = (op, args) => { if (op === 451) tables.push(args[0]); };
  const keymap = createKeymap(invoke, { getOwner: () => null }, { rootProp() {} }, {}, () => {});
  keymap.bind("space", () => {}, { forFocus: true });
  keymap.bind("mod+k", () => {}, { when: "always", repeat: true, passThrough: true });
  assert.deepEqual(tables.at(-1).map(([text, , when, repeat, passThrough, forFocus]) => [text, when, repeat, passThrough, forFocus]), [
    ["space", undefined, false, false, true],
    ["mod+k", "always", true, true, false],
  ]);
});

test("a shortcut its owner makes again in the same turn keeps its id, and no other gets one", async () => {
  let tables = [], undo = [], owner = [7, 1], onKey;
  const invoke = (op, args) => { if (op === 451) tables.push(args[0].map(([text, id]) => `${text} ${id}`)); };
  const reactive = { getOwner: () => owner, cleanup: f => undo.push(f) };
  const keymap = createKeymap(invoke, reactive, { rootProp(_, f) { onKey = f; } }, {}, () => {});
  const seen = [];
  // The effect runs (again), in the order its graph cleans up.
  const run = (label, options) => {
    undo.splice(0).reverse().forEach(f => f());
    keymap.bind("tab", () => seen.push(`${label} older`), options);
    keymap.bind("tab", () => seen.push(label), options);
  };
  run("first");
  run("again");
  assert.deepEqual(tables.at(-1), ["tab 1", "tab 2"]);
  onKey(2);
  assert.deepEqual(seen, ["again"]);
  run("other options", { repeat: true });
  assert.deepEqual(tables.at(-1), ["tab 3", "tab 4"]);
  owner = [7, 2];
  run("another owner", { repeat: true });
  assert.deepEqual(tables.at(-1), ["tab 5", "tab 6"]);
  undo.splice(0).forEach(f => f());
  await undefined;
  run("a later turn", { repeat: true });
  assert.deepEqual(tables.at(-1), ["tab 7", "tab 8"]);
  // A key matched for one that is gone runs nothing.
  onKey(2);
  assert.deepEqual(seen, ["again"]);
  owner = null;
  const first = keymap.bind("f1", () => {});
  first();
  keymap.bind("f1", () => {});
  assert.deepEqual(tables.at(-1), ["tab 7", "tab 8", "f1 10"]);
});

// The calls on Rust's action keymap (452 to 456), answered by `answers`.
// `tables`: the names and the entries of each table sent.
function actionKeymap(answers = {}) {
  const calls = [], tables = [];
  let onKey;
  const invoke = (op, args) => {
    if (op === 451) tables.push([[], args[0]]);
    else if (op === 455) { answers[op]?.(...args); tables.push([args[0], args[1]]); }
    else { calls.push([op, ...args]); return answers[op]?.(...args); }
  };
  const keymap = createKeymap(invoke, { getOwner: () => null }, { rootProp(_, f) { onKey = f; } }, { appleKeyboard: true }, () => {});
  return { keymap, calls, tables, key: id => onKey(id) };
}

test("the keys of the actions with a handler reach the table, and the newest handler runs (#6399)", () => {
  const { keymap, calls, tables, key } = actionKeymap({
    456: i => i === 0 ? ["demo::New", { levels: 1 }, "cmd+n"] : undefined,
  });
  keymap.bind("mod+n", "demo::New", { context: "Editor" });
  keymap.bind("mod+s", null);
  // The last value: whether Rust has this app's action keymap yet.
  assert.deepEqual(calls.filter(([op]) => op === 453), [[453, "mod+n", "demo::New", "Editor", true, false], [453, "mod+s", null, undefined, true, true]]);
  // No handler: no key of an action is sent.
  assert.deepEqual(tables, []);
  const seen = [];
  const older = keymap.onAction("demo::New", () => seen.push("older"));
  const newer = keymap.onAction("demo::New", event => seen.push(event));
  assert.deepEqual(tables.at(-1), [["demo::New", "demo::New"], []]);
  // The entries of `bind`'s handlers go along.
  const unbind = keymap.bind("mod+u", () => {});
  assert.deepEqual(tables.at(-1), [["demo::New", "demo::New"], [["mod+u", 1, undefined, false, false, false, false]]]);
  unbind();
  // Above the handlers of `keymap.bind`, below Rust's own shortcuts: the core
  // keeps the keys of ids from `1 << 31` from JS.
  const id = 1 << 30;
  key(id);
  assert.deepEqual(seen, [{ action: "demo::New", args: { levels: 1 }, keystroke: "cmd+n" }]);
  newer(); newer();
  key(id);
  assert.equal(seen.at(-1), "older");
  // A key matched before its binding went away runs nothing.
  key(id + 1);
  older();
  assert.deepEqual(tables.at(-1), [[], []]);
  assert.equal(seen.length, 2);
});

test("an app without the action keymap still refuses a mistyped keystroke", () => {
  // Rust's call does nothing there (`nsh_feature_keymap`).
  const { keymap } = actionKeymap({ 450: text => { if (text === "mod+kk") throw new Error("no"); } });
  assert.equal(keymap.bind("mod+k", "demo::New"), undefined);
  assert.throws(() => keymap.bind("mod+kk", "demo::New"), { name: "TypeError", message: "keymap.bind: no" });
  assert.throws(() => keymap.label("mod+kk"), { name: "TypeError", message: "keymap.label: no" });
});

test("load takes JSON text or the table, and a refused call changes nothing", () => {
  const { keymap, calls, tables } = actionKeymap({
    452: json => { if (json === "[1]") throw new Error("no"); },
    454: name => [name],
    455: names => { if (names.includes("bad")) throw new Error("no"); },
  });
  keymap.load('[{"bindings":{}}]');
  keymap.load([{ bindings: { f3: ["demo::Step", { amount: 10 }] } }]);
  assert.deepEqual(calls.map(c => c[1]), ['[{"bindings":{}}]', '[{"bindings":{"f3":["demo::Step",{"amount":10}]}}]']);
  assert.throws(() => keymap.load([1]), { name: "TypeError", message: "keymap.load: no" });
  assert.deepEqual(keymap.keystrokesFor("demo::Step"), ["demo::Step"]);
  assert.throws(() => keymap.onAction("bad", () => {}), { name: "TypeError", message: "keymap.onAction: no" });
  assert.throws(() => keymap.onAction("demo::Step"), TypeError);
  assert.deepEqual(tables, []);
  keymap.onAction("demo::Step", () => {});
  assert.deepEqual(tables, [[["demo::Step"], []]]);
});
