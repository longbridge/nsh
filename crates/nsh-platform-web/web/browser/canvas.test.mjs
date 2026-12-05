// The browser host's canvas facade without a browser or nsh.wasm:
// `node --test crates/nsh-platform-web/web/browser/canvas.test.mjs`.
import test from "node:test";
import assert from "node:assert/strict";
import { createCanvas } from "./canvas.js";

function browserContext() {
  const invoke = (op, args) => {
    if (op === 600) return { path: [], context: [], properties: [] };
    if (op === 603) return args[2].length;
  };
  const { OffscreenCanvas } = createCanvas(invoke, {}, {}, () => true, () => {});
  return new OffscreenCanvas(10, 10).getContext("2d");
}

test("an odd line dash comes back repeated", () => {
  const context = browserContext();
  context.setLineDash([5]);
  assert.deepEqual(context.getLineDash(), [5, 5]);
  context.setLineDash([1, 2, 3]);
  assert.deepEqual(context.getLineDash(), [1, 2, 3, 1, 2, 3]);
});

test("an even line dash comes back as it was set", () => {
  const context = browserContext();
  context.setLineDash([1, 2]);
  assert.deepEqual(context.getLineDash(), [1, 2]);
});

test("a context without a dash gives an empty list", () => {
  assert.deepEqual(browserContext().getLineDash(), []);
});

test("changing the returned dash does not change the context", () => {
  const context = browserContext();
  context.setLineDash([1, 2]);
  context.getLineDash().push(9);
  assert.deepEqual(context.getLineDash(), [1, 2]);
});

test("a number is measured as the text it is drawn as", () => {
  assert.equal(browserContext().measureText(42).width, 2);
});

test("a string is measured as it is", () => {
  assert.equal(browserContext().measureText("hello").width, 5);
});
