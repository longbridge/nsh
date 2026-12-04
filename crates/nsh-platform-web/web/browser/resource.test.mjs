// The browser host's resource facade without a browser or nsh.wasm:
// `node --test crates/nsh-platform-web/web/browser/resource.test.mjs`.
import test from "node:test";
import assert from "node:assert/strict";
import { createResource } from "./resource.js";

function load(fetcher) {
  let cleanup;
  const invoke = op => {
    if (op === 800) return 1;
    if (op === 801) return [1, "pending"];
    if (op === 804) return "ready";
    if (op === 805) return "errored";
  };
  const signal = initial => {
    let value = initial;
    const read = () => value;
    read.set = next => { value = next; };
    read.update = update => { value = update(value); };
    return read;
  };
  const reactive = {
    signal,
    batch: fn => fn(),
    untracked: fn => fn(),
    renderEffect: fn => fn(),
    cleanup: fn => { cleanup = fn; },
  };
  createResource(invoke, reactive, () => true, () => {})(fetcher);
  return () => cleanup();
}

test("the signal of a load that resolved is not aborted when the resource goes away", async () => {
  let signal;
  const stop = load(info => { signal = info.signal; return Promise.resolve("done"); });
  await new Promise(resolve => setImmediate(resolve));
  stop();
  assert.equal(signal.aborted, false);
});

test("the signal of a load that returned a plain value is not aborted when the resource goes away", () => {
  let signal;
  const stop = load(info => { signal = info.signal; return "done"; });
  stop();
  assert.equal(signal.aborted, false);
});

test("the signal of a load that failed is not aborted when the resource goes away", async () => {
  let signal;
  const stop = load(info => { signal = info.signal; return Promise.reject(new Error("failed")); });
  await new Promise(resolve => setImmediate(resolve));
  stop();
  assert.equal(signal.aborted, false);
});

test("the signal of a load that still runs is aborted when the resource goes away", () => {
  let signal;
  const stop = load(info => { signal = info.signal; return new Promise(() => {}); });
  stop();
  assert.equal(signal.aborted, true);
});
