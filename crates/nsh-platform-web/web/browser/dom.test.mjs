import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createDom } from "./dom.js";

/** The methods of nsh-js's nodes (`NODE_METHODS` in `src/dom.rs`). */
async function nativeNodeMethods() {
  const source = await readFile(new URL("../../../nsh-js/src/dom.rs", import.meta.url), "utf8");
  const start = source.indexOf("pub(crate) const NODE_METHODS: ");
  assert.ok(start >= 0, "dom.rs has no NODE_METHODS");
  const items = source.slice(start, source.indexOf("\n];\n", start));
  return [...items.matchAll(/\(\s*"(\w+)",\s*\d+,/g)].map(m => m[1]);
}

test("a node has every method of the native backends' nodes", async () => {
  const names = await nativeNodeMethods();
  assert.ok(names.includes("focus") && names.includes("animateLayout"), JSON.stringify(names));
  const values = { nodeIds: new WeakMap(), nodes: new Map() };
  createDom(() => { throw new Error("unexpected native operation"); }, values, { getOwner: () => null }, () => false, () => {});
  const node = values.makeNode(2);
  for (const name of names) assert.equal(typeof node[name], "function", `a node's \`${name}\``);
});

test("animateLayout sends the node a layout animation with the transition as its update phase", () => {
  const values = { nodeIds: new WeakMap(), nodes: new Map() };
  const calls = [];
  createDom((op, args) => { calls.push([op, args]); }, values, { getOwner: () => null }, () => true, () => {});
  const view = values.makeNode(2);
  const transition = { type: "bezier", bezier: [0.2, 0, 0, 1], duration: 320 };
  view.animateLayout(transition);
  view.animateLayout();
  view.animateLayout(300);
  assert.deepEqual(calls, [
    [314, [2, "layoutAnimation", { update: transition }]],
    [314, [2, "layoutAnimation", { update: {} }]],
    [314, [2, "layoutAnimation", { update: {} }]],
  ]);
  assert.throws(() => view.animateLayout.call({}, transition), TypeError);
});

test("WebView evaluate returns rejected promises on the browser backend", async () => {
  const values = { nodeIds: new WeakMap(), nodes: new Map() };
  createDom(() => { throw new Error("unexpected native operation"); }, values, { getOwner: () => null }, () => false, () => {});
  const web = values.makeNode(2);
  const unsupported = web.evaluate("document.title");
  assert.ok(unsupported instanceof Promise);
  await assert.rejects(unsupported, { code: "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM" });
  await assert.rejects(web.evaluate(42), TypeError);
  await assert.rejects(web.evaluate.call(null, "1"), TypeError);
  await assert.rejects(web.evaluate("1", 5), TypeError);
});

test("a template's instance is made as its elements, props, texts and appends are", () => {
  const values = { nodeIds: new WeakMap(), nodes: new Map() };
  const calls = [];
  let next = 2;
  const dom = createDom((op, args) => {
    calls.push([op, args.map(a => values.nodeIds.get(a) ?? a)]);
    if (op === 300 || op === 301) return values.makeNode(next++);
  }, values, { getOwner: () => null }, () => true, () => {});
  const t = dom.rt.template(["view", { testID: "card" }, ["text", null, "Hi"], ["view", null]]);
  dom.rt.clone(t);
  assert.deepEqual(calls, [
    [300, ["view"]],
    [303, [2, "testID", "card"]],
    [300, ["text"]],
    [301, ["Hi"]],
    [302, [3, 4, null]],
    [300, ["view"]],
    [302, [2, 3, null]],
    [302, [2, 5, null]],
  ]);
});
