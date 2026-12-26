import test from "node:test";
import assert from "node:assert/strict";
import { createExtensions } from "./extensions.js";

test("shipped extensions activate once in the app, even if an earlier one fails", async t => {
  const errors = t.mock.method(console, "error", () => {});
  const shipped = ["a", "b", "c"].map(id => ({ id, version: "1.0.0", build: 2, api: "1.0" }));
  const calls = [];
  const failure = new Error("registration failed");
  const api = { register: id => calls.push(id) };
  const extensions = createExtensions(shipped, async chunk => {
    calls.push(chunk);
    if (chunk === "ext/b.js") throw failure;
    return { default: async host => {
      assert.equal(host, api);
      await Promise.resolve();
      if (chunk === "ext/a.js") throw failure;
      host.register("tool");
    } };
  });
  const initial = shipped.map(info => ({ ...info, state: "running" }));
  assert.deepEqual(extensions.list(), initial);
  extensions.list()[0].id = "changed";
  assert.deepEqual(calls, []);
  const first = extensions.activate(api);
  assert.equal(extensions.activate({}), first);
  assert.deepEqual(await first, [
    { id: "a", ok: false, error: failure },
    { id: "b", ok: false, error: failure },
    { id: "c", ok: true },
  ]);
  assert.equal(extensions.activate({}), first);
  assert.deepEqual(errors.mock.calls.map(call => call.arguments), [
    ["[nsh] extension a failed to activate:", failure],
    ["[nsh] extension b failed to activate:", failure],
  ]);
  assert.deepEqual(calls, ["ext/a.js", "ext/b.js", "ext/c.js", "tool"]);
  assert.deepEqual(extensions.list().map(info => info.state), ["failed", "failed", "running"]);
});

test("an empty web host exposes the extension API without runtime installation", async () => {
  const extensions = createExtensions([], assert.fail);
  assert.deepEqual(extensions.list(), []);
  assert.deepEqual(await extensions.activate({}), []);
  await assert.rejects(extensions.install("../escape"), TypeError);
  await assert.rejects(extensions.install(new Uint8Array()), TypeError);
  await assert.rejects(extensions.uninstall("a/b"), TypeError);
  const unavailable = { code: "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM" };
  await assert.rejects(extensions.install(new Uint8Array([1])), unavailable);
  await assert.rejects(extensions.uninstall("com.example.tools"), unavailable);
});
