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

test("bind(keystroke, action) binds a named action that onAction handlers run (#6399)", () => {
  const tables = [];
  let onKey;
  const invoke = (op, args) => { if (op === 451) tables.push(args[0]); if (op === 450) return args[0].replace("cmd", "mod"); };
  const keymap = createKeymap(invoke, { getOwner: () => null }, { rootProp(_, f) { onKey = f; } }, {}, () => {});
  assert.equal(keymap.bind("mod+n", "demo::New"), undefined);
  // No handler yet: the keystroke stays out of the table, as on native.
  assert.deepEqual(tables.at(-1), []);
  const seen = [];
  const remove = keymap.onAction("demo::New", event => seen.push(event));
  const [[text, id]] = tables.at(-1);
  assert.equal(text, "mod+n");
  onKey(id);
  assert.deepEqual(seen, [{ action: "demo::New", args: undefined, keystroke: "mod+n" }]);
  // A context binding waits for the focus chain, as on native.
  keymap.bind("mod+s", "demo::New", { context: "Editor" });
  assert.deepEqual(tables.at(-1).map(([t]) => t), ["mod+n"]);
  // `null` unbinds the keystroke, under any spelling of it.
  keymap.bind("cmd+n", null);
  assert.deepEqual(tables.at(-1), []);
  remove();
  assert.throws(() => keymap.bind("mod+n", ""), TypeError);
});

test("all keys for an action use the newest handler's options until it is removed", () => {
  let table, onKey;
  const invoke = (op, args) => { if (op === 451) table = args[0]; else return args[0]; };
  const keymap = createKeymap(invoke, { getOwner: () => null }, { rootProp(_, f) { onKey = f; } }, {}, () => {});
  const seen = [];
  keymap.bind("down", "demo::Next");
  keymap.onAction("demo::Next", () => seen.push("first"), { when: "notEditing", overFocused: "pointer" });
  const remove = keymap.onAction("demo::Next", () => seen.push("second"), { when: "always", repeat: true, overFocused: true });
  keymap.bind("up", "demo::Next");
  for (const options of [{ when: "editing" }, { overFocused: "keyboard" }, false]) {
    assert.throws(() => keymap.onAction("demo::Next", () => {}, options), /keymap\.onAction/);
  }
  assert.deepEqual(table.map(row => row[0]), ["down", "up"]);
  for (const row of table) assert.deepEqual(row.slice(2), ["always", true, false, false, true]);
  onKey(table[0][1]);
  remove();
  for (const row of table) assert.deepEqual(row.slice(2), ["notEditing", false, false, false, "pointer"]);
  onKey(table[1][1]);
  assert.deepEqual(seen, ["second", "first"]);
});
