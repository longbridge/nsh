// Corner payloads through the DOM mounter, without a browser or Wasm.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const source = await readFile(new URL("nsh.js", import.meta.url), "utf8");

function element() {
  const names = new Set();
  return {
    _animation: {},
    _frame: [0, 0, 40, 40],
    _kind: "view",
    style: {},
    classList: {
      add: (name) => names.add(name),
      remove: (name) => names.delete(name),
      contains: (name) => names.has(name),
      toggle: (name, on) => on ? names.add(name) : names.delete(name),
    },
  };
}

for (const supported of [true, false]) {
  test(`explicit corner shapes and reset, CSS support ${supported}`, async () => {
    const saved = { CSS: globalThis.CSS, document: globalThis.document };
    globalThis.CSS = { supports: (_, value) => supported && value !== "superellipse(3)" };
    globalThis.document = {
      createElement: () => ({ sheet: {
        cssRules: [],
        insertRule(text) {
          this.cssRules.push({ style: {}, cssText: text });
          return this.cssRules.length - 1;
        },
      } }),
      head: { append() {} },
    };
    try {
      const { Player, CLASSES } = await import(
        `data:text/javascript,${encodeURIComponent(`${source}\nexport { Player, CLASSES };\n// support ${supported}`)}`
      );
      const el = element();
      const player = Object.create(Player.prototype);
      Object.assign(player, {
        views: new Map([[1, el]]),
        batchCount: 1,
        updateAsleep() {},
        springs() {},
        placeInset() {},
      });
      CLASSES.rules.set("base", { style: { overflow: "clip" } });
      for (const shape of ["superellipse(2)", "superellipse(0)", "superellipse(-1)", "square", "notch"]) {
        player.op_s(["s", 1, "base", null, null, null, 12, 10, 8, 6, shape]);
        assert.deepEqual(el._corners, [12, 10, 8, 6]);
        assert.equal(el._cornerShape, shape);
        if (supported) {
          assert.equal(CLASSES.texts.get(el._cornerClass),
            `border-radius:12px 10px 8px 6px;corner-shape:${shape};--nsh-round:12px 10px 8px 6px;`);
        } else {
          assert.equal(el._cornerClass, null);
        }
        assert.equal(el.classList.contains("nsh-curve-clip"), supported);
      }
      // A browser may accept corner-shape but reject a particular value.
      player.op_s(["s", 1, "base", null, null, null, 12, 10, 8, 6, "superellipse(3)"]);
      assert.equal(el._cornerClass, null);
      assert.equal(el.classList.contains("nsh-curve-clip"), false);

      // Legacy continuous corners still use the native reach/diagonal fit.
      el._frame = [0, 0, 100, 100];
      player.op_s(["s", 1, "base", null, null, null, 12, 12, 12, 12]);
      assert.equal(el._cornerShape, null);
      if (supported) {
        assert.equal(CLASSES.texts.get(el._cornerClass),
          "border-radius:18.336px 18.336px 18.336px 18.336px;corner-shape:superellipse(1.7);--nsh-round:12px 12px 12px 12px;");
        // Border and inset overlays share the shape, and clear on reset.
        el._border = element();
        el._inset = element();
        player.placeCorners(el);
        assert.equal(el._border._cornerClass, el._cornerClass);
        assert.equal(el._inset._cornerClass, el._cornerClass);
        el._frame = [0, 0, 30, 30];
        player.placeCorners(el);
        assert.equal(el._cornerClass, null);
        el._border = null;
        el._inset = null;
      }
      player.op_s(["s", 1, "base", null, null, null]);
      assert.equal(el._corners, null);
      assert.equal(el._cornerShape, null);
      assert.equal(el._cornerClass, null);
      assert.equal(el.classList.contains("nsh-curve-clip"), false);
    } finally {
      globalThis.CSS = saved.CSS;
      globalThis.document = saved.document;
    }
  });
}
