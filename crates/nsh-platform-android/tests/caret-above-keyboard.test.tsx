// Run with --target android and a docked software keyboard. TextView asks the scroll view around it to show its caret,
// but ScrollView counts what is under its bottom padding, the keyboard's room, as in sight.
import { expect, open, test } from "nsh/test";

test("typing keeps the caret of a growing input above the keyboard", async () => {
  const app = await open("./CaretAboveKeyboard.tsx");
  await app.type("id:note", "a");
  await app.waitFor("text:keyboard:up lines:1");
  await app.wait(500);
  await app.type("id:note", "\n".repeat(30));
  await app.waitFor("text:keyboard:up lines:31");
  await app.wait(600);
  expect(app.shows("text:caret:clear")).toBe(true);
  // The page stays where the user scrolls it until they type on.
  await app.scroll("id:page", -300);
  await app.wait(500);
  expect(app.shows("text:caret:covered")).toBe(true);
  await app.type("id:note", "b");
  await app.waitFor("text:caret:clear");
});

test("the keyboard coming up leaves the caret of a long input in sight", async () => {
  const app = await open("./CaretAboveKeyboard.tsx");
  await app.press("id:long");
  await app.waitFor("text:keyboard:up lines:60");
  await app.wait(1000);
  expect(app.shows("text:caret:clear")).toBe(true);
});

test("the page follows a caret put elsewhere", async () => {
  const app = await open("./CaretAboveKeyboard.tsx");
  await app.press("id:long");
  await app.waitFor("text:keyboard:up lines:60");
  await app.wait(1000);
  await app.press("id:start");
  await app.wait(800);
  expect(app.shows("text:caret:clear")).toBe(true);
  await app.press("id:end");
  await app.wait(800);
  expect(app.shows("text:caret:clear")).toBe(true);
});

test("a text area that scrolls leaves the page around it where it is", async () => {
  const app = await open("./CaretAboveKeyboard.tsx");
  await app.press("id:boxed");
  await app.waitFor("text:keyboard:up lines:60");
  await app.wait(1000);
  expect(app.shows("text:caret:clear")).toBe(true);
  await app.scroll("id:page", -300);
  // The caret's line moves in the box, and is under the keyboard still.
  await app.wheel("id:note", { y: 100 });
  await app.wait(500);
  expect(app.shows("text:caret:covered")).toBe(true);
});
