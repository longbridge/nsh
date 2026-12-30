// Run with --target android: an outline's width and color move in a transition, on a view that clips its children too.
import { expect, open, test } from "nsh/test";
import { middles } from "./pixels";

const boxes = ["plain", "clip", "round"];
const white = (c: number[]) => c.every((v) => v > 250);
const red = (c: number[]) => c[0] > 200 && c[1] < 60 && c[2] < 60;
const mixed = (c: number[]) => c[0] > 25 && c[0] < 230 && c[2] > 25 && c[2] < 230 && c[1] < 60;

test("an outline grows and changes its color in a transition", async () => {
  const app = await open("./OutlineTransition.tsx");
  const ids = [...boxes.flatMap((b) => [`${b}-near`, `${b}-far`, `${b}-out`]), "color-ring"];
  const look = async () => Object.fromEntries((await middles(app, ids)).map((c, i) => [ids[i], c]));

  const before = await look();
  for (const b of boxes) expect(white(before[`${b}-near`])).toBe(true);
  expect(red(before["color-ring"])).toBe(true);

  await app.press("id:go");
  // Between its two widths: over the near mark, not yet over the far one.
  const partway = new Set<string>();
  let last = before;
  for (let i = 0; i < 20 && !boxes.every((b) => red(last[`${b}-far`])); i++) {
    last = await look();
    for (const b of boxes) if (red(last[`${b}-near`]) && white(last[`${b}-far`])) partway.add(b);
    // The larger child is cut where its box ends, through the whole transition.
    for (const b of boxes) expect(white(last[`${b}-out`])).toBe(true);
    if (mixed(last["color-ring"])) partway.add("color");
  }
  expect([...partway].sort()).toEqual(["clip", "color", "plain", "round"]);
  for (const b of boxes) expect(red(last[`${b}-far`])).toBe(true);
});
