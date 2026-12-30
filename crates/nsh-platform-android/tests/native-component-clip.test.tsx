// Run with --target android.
import { expect, open, test } from "nsh/test";
import { middles, samples } from "./pixels";

test("a native component fills only its own box", async () => {
  const app = await open("./NativeComponentClip.tsx");
  await app.waitFor("id:fill");
  const [above, fill, below] = await middles(app, ["above", "fill", "below"]);
  expect(above).toEqual([0, 255, 0]);
  expect(fill).toEqual([255, 0, 0]);
  expect(below).toEqual([0, 255, 0]);
});

test("overflow visible lets a native component draw past its box", async () => {
  const app = await open("./NativeComponentClip.tsx");
  await app.waitFor("id:overflow");
  await app.press("id:overflow");
  await app.waitFor("text:overflow=1");
  const [above, fill, below] = await middles(app, ["above", "fill", "below"]);
  expect(above).toEqual([255, 0, 0]);
  expect(fill).toEqual([255, 0, 0]);
  expect(below).toEqual([255, 0, 0]);

  await app.press("id:overflow");
  await app.waitFor("text:overflow=0");
  const [clippedAbove, clippedFill, clippedBelow] = await middles(app, ["above", "fill", "below"]);
  expect(clippedAbove).toEqual([0, 255, 0]);
  expect(clippedFill).toEqual([255, 0, 0]);
  expect(clippedBelow).toEqual([0, 255, 0]);
});

test("overflow hidden clips a native component to its rounded box", async () => {
  const app = await open("./NativeComponentClip.tsx");
  await app.waitFor("id:rounded");
  const [corner, center] = await samples(app, [
    { id: "rounded", dx: 3, dy: 3 },
    { id: "rounded", dx: 60, dy: 32 },
  ]);
  expect(corner).toEqual([0, 255, 0]);
  expect(center).toEqual([255, 0, 0]);
});
