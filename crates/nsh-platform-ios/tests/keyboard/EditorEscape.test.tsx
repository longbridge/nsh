// An Escape a rich editor has no use for goes on to the dialog around it, as
// an input's does: the editor binds Escape for its plugins and passes it on,
// and the core asks the window to go back. One Escape goes back one step.
import { type App, expect, open, test } from "nsh/test";

async function focus(app: App, name: string) {
  await app.keyboard.press("mod+e");
  await app.waitFor(`text:/${name}-focus$/`);
}

test("Escape in a rich editor closes the dialog around it", async () => {
  const app = await open("./EditorEscape.tsx");
  await app.keyboard.press("mod+1");
  await app.waitFor("single");
  await focus(app, "single");
  await app.keyboard.press("escape");
  await app.waitFor("text:log: single-focus single-cancel");
  await app.waitFor("single", { state: "gone" });
});

test("Escape in a rich editor tells a dialog that stays open, where the editor keeps the keys", async () => {
  const app = await open("./EditorEscape.tsx");
  await app.keyboard.press("mod+k");
  await app.keyboard.press("mod+1");
  await app.waitFor("single");
  await focus(app, "single");
  await app.keyboard.press("escape");
  await app.waitFor("text:log: single-focus single-cancel");
  await app.wait(500);
  // Asked once: nothing else took the same press.
  expect(app.shows("text:log: single-focus single-cancel")).toBe(true);
  expect(app.shows("single")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("text:log: single-focus single-cancel single-cancel");
  expect(app.shows("single")).toBe(true);
});

test("Escape in a rich editor closes only the dialog it is in", async () => {
  const app = await open("./EditorEscape.tsx");
  await app.keyboard.press("mod+2");
  await app.waitFor("outer");
  await app.keyboard.press("mod+3");
  await app.waitFor("inner");
  await focus(app, "inner");
  await app.keyboard.press("escape");
  await app.waitFor("text:log: inner-focus inner-cancel");
  await app.waitFor("inner", { state: "gone" });
  await app.wait(800);
  expect(app.shows("outer")).toBe(true);
  expect(app.shows("text:log: inner-focus inner-cancel")).toBe(true);
});

test("Escape in a rich editor on a page of a stack in a dialog pops that page alone", async () => {
  const app = await open("./EditorEscape.tsx");
  await app.keyboard.press("mod+4");
  await app.waitFor("text:depth:1");
  await app.press("text:Push from 1");
  await app.waitFor("text:depth:2");
  await app.press("text:Push from 2");
  await app.waitFor("text:depth:3");
  await app.wait(800);
  await focus(app, "page");
  await app.keyboard.press("escape");
  await app.waitFor("text:depth:2");
  await app.wait(800);
  expect(app.shows("text:depth:2")).toBe(true);
  expect(app.shows("text:log: page-focus")).toBe(true);
});

test("Escape in a rich editor closes a sheet that leaves what is behind it usable", async () => {
  const app = await open("./EditorEscape.tsx");
  await app.keyboard.press("mod+5");
  await app.waitFor("sheet");
  await app.wait(800);
  // The sheet takes going back while the focus is in it.
  await focus(app, "sheet");
  await app.keyboard.press("escape");
  await app.waitFor("text:log: sheet-focus sheet-cancel");
  await app.waitFor("sheet", { state: "gone" });
});
