// Escape closes a dialog wherever the focus is: the surface behind it keeps
// the keys while nothing in the dialog has the focus.
import { expect, open, test } from "nsh/test";

test("Escape with nothing focused closes the top dialog, then the one under it", async () => {
  const app = await open("./DialogEscape.tsx");
  await app.keyboard.press("mod+1");
  await app.waitFor("outer");
  await app.keyboard.press("mod+2");
  await app.waitFor("inner");
  await app.keyboard.press("escape");
  await app.waitFor("text:log: inner-cancel");
  await app.waitFor("inner", { state: "gone" });
  expect(app.shows("outer")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("text:log: inner-cancel outer-cancel");
  await app.waitFor("outer", { state: "gone" });
});

test("Escape with the focus behind the dialog closes it", async () => {
  const app = await open("./DialogEscape.tsx");
  await app.keyboard.press("tab");
  await app.waitFor("text:log: focus");
  await app.keyboard.press("mod+1");
  await app.waitFor("outer");
  await app.keyboard.press("escape");
  await app.waitFor("text:log: focus outer-cancel");
});

test("Escape tells a dialog that stays open", async () => {
  const app = await open("./DialogEscape.tsx");
  await app.keyboard.press("mod+k");
  await app.keyboard.press("mod+2");
  await app.waitFor("inner");
  await app.keyboard.press("escape");
  await app.waitFor("text:log: inner-cancel");
  await app.wait(500);
  expect(app.shows("inner")).toBe(true);
});
