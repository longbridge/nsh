// Corner payloads through the DOM mounter, without a browser or Wasm.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const source = await readFile(new URL("nsh.js", import.meta.url), "utf8");

function element() {
  const names = new Set();
  const properties = new Map();
  return {
    _animation: {},
    _frame: [0, 0, 40, 40],
    _kind: "view",
    style: {
      setProperty: (name, value) => properties.set(name, value),
      removeProperty: (name) => properties.delete(name),
      getPropertyValue: (name) => properties.get(name) || "",
    },
    classList: {
      add: (name) => names.add(name),
      remove: (name) => names.delete(name),
      contains: (name) => names.has(name),
      toggle: (name, on) => on ? names.add(name) : names.delete(name),
    },
  };
}

for (const supported of [true, false]) {
  test(`four corner shapes, bounded updates and reset, CSS support ${supported}`, async () => {
    const saved = { CSS: globalThis.CSS, document: globalThis.document };
    globalThis.CSS = { supports: (_, value) => supported && !value.includes("superellipse(3)") };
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
        placeChild() {},
      });
      CLASSES.rules.set("base", { style: { overflow: "clip" } });
      const update = (...corners) => player.op_s(["s", 1, "base", el._border ? "border" : null, null, null, ...corners]);
      const apply = (shapes) => update(12, 10, 8, 6, shapes);
      const assertCorners = (layer, shape, radius = "12px 10px 8px 6px") => {
        assert.equal(layer.style.getPropertyValue("corner-shape"), supported ? shape : "");
        assert.equal(layer.style.borderRadius, supported ? radius : "");
        assert.equal(layer.style.getPropertyValue("--nsh-round"), supported ? "12px 10px 8px 6px" : "");
      };
      const assertCleared = (layer) => {
        assert.equal(layer.style.borderRadius, "");
        assert.equal(layer.style.getPropertyValue("corner-shape"), "");
        assert.equal(layer.style.getPropertyValue("--nsh-round"), "");
      };
      for (const [shapes, value] of [
        [[2, 2, 2, 2], "superellipse(2) superellipse(2) superellipse(2) superellipse(2)"],
        [[0, 0, 0, 0], "superellipse(0) superellipse(0) superellipse(0) superellipse(0)"],
        [[-1, -1, -1, -1], "superellipse(-1) superellipse(-1) superellipse(-1) superellipse(-1)"],
        [["square", "square", "square", "square"], "square square square square"],
        [["notch", "notch", "notch", "notch"], "notch notch notch notch"],
        [[-1, 2, 0, "notch"], "superellipse(-1) superellipse(2) superellipse(0) notch"],
        [[1, "square", 1.234567, -1], "superellipse(1) square superellipse(1.234567) superellipse(-1)"],
      ]) {
        apply(shapes);
        assert.deepEqual(el._corners, [12, 10, 8, 6]);
        assert.equal(el._cornerShape, value);
        assertCorners(el, value);
        assert.equal(el.classList.contains("nsh-curve-clip"), supported);
      }

      // Replacing the shape (including mixtures) never retains K or a rule.
      const rules = CLASSES.rules.size, texts = CLASSES.texts.size;
      const sheetSizes = Object.values(CLASSES.sheets).map((s) => s.cssRules.length);
      for (let i = 0; i < 2048; i++) apply([-1 - i / 1000, 2 + i / 1000, 1, "square"]);
      assert.equal(CLASSES.rules.size, rules);
      assert.equal(CLASSES.texts.size, texts);
      assert.deepEqual(Object.values(CLASSES.sheets).map((s) => s.cssRules.length), sheetSizes);

      // A rejected mixture clears the previous inline override, not to continuous.
      apply([-1, 3, 0, "notch"]);
      assertCleared(el);
      assert.equal(el.classList.contains("nsh-curve-clip"), false);
      for (const invalid of [[2], [2, 2, 2, "round; color:red"], [2, 2, NaN, 2], [2, 2, Infinity, 2]]) {
        apply([2, 0, -1, "notch"]);
        apply(invalid);
        assertCleared(el);
        assert.equal(el._corners, null);
      }
      player.op_s(["s", 1, "base", null, null, null, 12, 10, -8, 6, [2, 0, -1, 1]]);
      assertCleared(el);
      player.op_s(["s", 1, "base", null, null, null, 12, 10, Infinity, 6, [2, 0, -1, 1]]);
      assertCleared(el);

      // Border and inset layers made/replaced after styling get every corner.
      apply([-1, 2, 0, "notch"]);
      el._border = element();
      el._inset = element();
      player.placeCorners(el);
      assertCorners(el._border, "superellipse(-1) superellipse(2) superellipse(0) notch");
      assertCorners(el._inset, "superellipse(-1) superellipse(2) superellipse(0) notch");
      el._border = element();
      player.placeCorners(el);
      assertCorners(el._border, "superellipse(-1) superellipse(2) superellipse(0) notch");

      // Shape -> continuous -> explicit single corner -> round/reset.
      el._frame = [0, 0, 100, 100];
      update(12, 10, 8, 6);
      assert.equal(el._cornerShape, null);
      for (const layer of [el, el._border, el._inset]) {
        assertCorners(layer, "superellipse(1.7)", [12, 10, 8, 6].map((r) => `${r * 1.528}px`).join(" "));
      }
      apply([0, 1, 1, 1]);
      for (const layer of [el, el._border, el._inset]) assertCorners(layer, "superellipse(0) superellipse(1) superellipse(1) superellipse(1)");
      el._frame = [0, 0, 10, 10];
      player.placeCorners(el);
      assertCorners(el, "superellipse(0) superellipse(1) superellipse(1) superellipse(1)");
      update(12, 10, 8, 6);
      for (const layer of [el, el._border, el._inset]) assertCleared(layer);
      update();
      assert.equal(el._corners, null);
      assert.equal(el._cornerShape, null);
      for (const layer of [el, el._border, el._inset]) assertCleared(layer);
      assert.equal(el.classList.contains("nsh-curve-clip"), false);
    } finally {
      globalThis.CSS = saved.CSS;
      globalThis.document = saved.document;
    }
  });
}
