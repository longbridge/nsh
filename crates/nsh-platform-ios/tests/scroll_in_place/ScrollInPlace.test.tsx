// UIKit, Android and browsers tell of a scroll only when it moves something.
// The core follows the target of an animated scroll until it lands: where the
// list is there already it must not wait for a report, or the list goes back
// to that target once its viewport changes. Run this directory with
// `nsh test --target ios`, and with `android` and `web`.
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

function height(app: App): number {
  return Math.round(app.layout("id:list")!.height);
}

/** How far `row` ends above the end of the list, in points. */
function aboveEnd(app: App, row: string): number {
  const [list, last] = [app.layout("id:list")!, app.layout(`text:${row}`)!];
  // `+ 0`: a hair past the end rounds to -0, which is not 0 to `toBe`.
  return Math.round(list.y + list.height - last.y - last.height) + 0;
}

test("a list follows its end after a scroll that moved nothing", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("text:Row 40");
  await app.wait(500);
  expect(aboveEnd(app, "Row 40")).toBe(0);
  expect(height(app)).toBe(400);
  await app.press("text:Show");
  await app.wait(800);
  expect(aboveEnd(app, "Row 40")).toBe(0);
  await app.press("text:Bar");
  await app.wait(800);
  expect(height(app)).toBe(332);
  expect(aboveEnd(app, "Row 40")).toBe(0);
  await app.press("text:Add");
  await app.waitFor("text:Row 41");
  await app.wait(800);
  expect(aboveEnd(app, "Row 41")).toBe(0);
});

test("a list follows its end after a scroll to a row just added", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("text:Row 40");
  await app.wait(500);
  await app.press("text:Send");
  await app.waitFor("text:Row 41");
  await app.wait(800);
  expect(aboveEnd(app, "Row 41")).toBe(0);
  await app.press("text:Bar");
  await app.wait(800);
  expect(height(app)).toBe(332);
  expect(aboveEnd(app, "Row 41")).toBe(0);
});
