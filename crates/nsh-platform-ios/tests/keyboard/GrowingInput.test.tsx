// A multiline input as tall as its text has nothing to scroll, so the page
// around it keeps its caret above the keyboard: as the keyboard comes up, and
// as the user types. A simulator with a hardware keyboard attached shows no
// software keyboard, and these tests wait for one.
import { expect, open, test } from "nsh/test";

test("typing keeps the caret of a growing input above the keyboard", async () => {
  const app = await open("./GrowingInput.tsx");
  await app.type("id:note", "a");
  await app.waitFor("text:keyboard:up lines:1");
  await app.wait(500);
  await app.type("id:note", "\n".repeat(30));
  await app.waitFor("text:keyboard:up lines:31");
  await app.wait(300);
  expect(app.shows("text:caret:clear")).toBe(true);
  // The page stays where the user scrolls it until they type on.
  await app.scroll("id:page", -300);
  await app.wait(500);
  expect(app.shows("text:caret:covered")).toBe(true);
  await app.type("id:note", "b");
  await app.waitFor("text:caret:clear");
});

test("the keyboard coming up leaves the caret of a long input in sight", async () => {
  const app = await open("./GrowingInput.tsx");
  await app.press("id:long");
  await app.waitFor("text:keyboard:up lines:60");
  await app.wait(800);
  expect(app.shows("text:caret:clear")).toBe(true);
});

test("the page follows the caret a selection collapses to", async () => {
  const app = await open("./GrowingInput.tsx");
  await app.press("id:long");
  await app.waitFor("text:keyboard:up lines:60");
  await app.wait(800);
  await app.scroll("id:page", -300);
  await app.press("id:all");
  await app.wait(300);
  expect(app.shows("text:caret:covered")).toBe(true);
  await app.press("id:end");
  await app.waitFor("text:caret:clear");
});

test("a text area that scrolls leaves the page around it where it is", async () => {
  const app = await open("./GrowingInput.tsx");
  await app.press("id:boxed");
  await app.waitFor("text:keyboard:up lines:60");
  await app.wait(800);
  expect(app.shows("text:caret:clear")).toBe(true);
  await app.scroll("id:page", -300);
  // The caret's line moves in the box, and is under the keyboard still.
  await app.scroll("id:note", 100);
  await app.wait(500);
  expect(app.shows("text:caret:covered")).toBe(true);
});
