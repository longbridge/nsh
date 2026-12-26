// Run with --target android. Sample the centers of the full block glyph and its two shifted masks.
import { expect, open, test } from "nsh/test";
import { middles } from "./pixels";

test("stacked text shadows leave translucent ink alone and draw the first layer on top", async () => {
  const app = await open("./TextShadowLayers.tsx");
  const [ink, left, right, legacy] = await middles(app, ["ink", "left", "right", "legacy"]);
  expect(Math.abs(ink[0] - 127)).toBeLessThan(8);
  // Half-alpha red over half-alpha green over white.
  expect(left[0] - left[1]).toBeGreaterThan(40);
  expect(left[1] - left[2]).toBeGreaterThan(40);
  expect(right[2] - right[0]).toBeGreaterThan(80);
  // The old property still draws only the widest layer, on the right.
  expect(legacy).toEqual([255, 255, 255]);
}, 60_000);
