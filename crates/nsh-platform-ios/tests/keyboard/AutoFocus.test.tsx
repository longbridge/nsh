// An `autoFocus` input that mounts in the same batch as its container has
// no window when it is configured, and UIKit refuses `becomeFirstResponder`
// for it. It takes the focus as it enters the window (#3707), as on macOS
// and Android. Each container holds a plain input before the `autoFocus`
// one: with a hardware keyboard attached, UIKit's own focus system may move
// the focus to the first input, which must not be what focuses the
// `autoFocus` one. An input without `autoFocus` takes no focus.
import { expect, open, test } from "nsh/test";

test("an autoFocus input in a page sheet takes the focus as the sheet opens", async () => {
  const app = await open("./AutoFocus.tsx");
  await app.press("id:showSheet");
  await app.waitFor("text:focus:sheetField");
  await app.wait(600);
  expect(app.shows("text:focus:sheetField")).toBe(true);
});

test("an autoFocus text area mounted with its container takes the focus", async () => {
  const app = await open("./AutoFocus.tsx");
  await app.press("id:showInline");
  await app.waitFor("text:focus:inlineArea");
  await app.wait(300);
  expect(app.shows("text:focus:inlineArea")).toBe(true);
});

test("an input without autoFocus mounted with its container takes no focus", async () => {
  const app = await open("./AutoFocus.tsx");
  await app.press("id:showPlain");
  await app.waitFor("id:plainField");
  await app.wait(500);
  expect(app.shows("text:focus:none")).toBe(true);
});
