// Run with --target android or --target ios. A view that takes the touches as
// they move ends the press of the button inside it: lifting the finger on the
// button is no press, and holding it there no long press. One that took them
// as the finger went down leaves the button's press be.
import { expect, open, test } from "nsh/test";

test("a drag a view around takes over does not press the button inside", async () => {
  const app = await open("./ResponderPress.tsx");
  await app.waitFor("id:move");
  await app.drag("id:move", { x: 60, y: 0 });
  await app.waitFor("text:log|move released");
  await app.wait(700);
  expect(app.shows("text:log|move released")).toBe(true);
});

test("a tap still presses it", async () => {
  const app = await open("./ResponderPress.tsx");
  await app.waitFor("id:move");
  await app.press("id:move");
  await app.waitFor("text:log|move pressed");
});

test("a responder from the finger's start leaves the press inside", async () => {
  const app = await open("./ResponderPress.tsx");
  await app.waitFor("id:start");
  await app.drag("id:start", { x: 30, y: 0 });
  await app.wait(300);
  expect(app.shows("text:/start pressed/")).toBe(true);
});
