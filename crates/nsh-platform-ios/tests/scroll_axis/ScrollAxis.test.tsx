// A scroll the app asks for moves a view along its axis alone. UIKit's offset has both, and one of 0 across the axis took
// the room `contentInset` keeps beside the content. Run this directory with `nsh test --target ios`.
import { type App, expect, open, test } from "nsh/test";

/** Where view `inner` is in scroll view `outer`. */
function at(app: App, outer: string, inner: string) {
  const [view, content] = [app.layout(`id:${outer}`)!, app.layout(`id:${inner}`)!];
  return [Math.round(content.x - view.x), Math.round(content.y - view.y)];
}

test("a scroll view keeps its place across its axis", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("text:Row 0");
  expect(at(app, "strip", "cards")).toEqual([24, 16]);
  expect(at(app, "list", "row 0")).toEqual([24, 16]);
  await app.press("Go");
  await app.waitFor("text:Row 5");
  await app.wait(300);
  expect(at(app, "strip", "cards")).toEqual([-80, 16]);
  expect(at(app, "list", "row 5")).toEqual([24, 0]);
});

test("a scroll view follows the inset beside its content", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("text:Row 0");
  await app.press("Grow");
  await app.wait(300);
  expect(at(app, "strip", "cards")).toEqual([24, 26]);
  expect(at(app, "list", "row 0")).toEqual([34, 16]);
  await app.press("Go");
  await app.waitFor("text:Row 5");
  await app.wait(300);
  expect(at(app, "strip", "cards")).toEqual([-80, 26]);
  expect(at(app, "list", "row 5")).toEqual([34, 0]);
});
