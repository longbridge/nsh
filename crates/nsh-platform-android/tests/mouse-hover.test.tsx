// Run with --target android: a mouse (a tablet's, a Chromebook's) hovers views, as on the desktops: the
// views it leaves hear it first, innermost first, then those it enters, outermost first.
import { expect, open, test } from "nsh/test";

test("a mouse entering a view tells it, and moves over it tell it", async () => {
  const app = await open("./MouseHover.tsx");
  await app.hover("id:a");
  await app.waitFor("text:a entered");
  await app.waitFor("text:a moves some");
  expect(app.texts()).toContain("b moves none");
});

test("a view without mouse listeners gets the mouse position in its own points", async () => {
  const app = await open("./MouseHover.tsx");
  await app.hover("id:values");
  // Read off center: a touch must not replace the mouse position.
  await app.press("id:read");
  await app.waitFor("text:50,22");
});

test("a mouse moving to another view tells the one it left, then the one it entered", async () => {
  const app = await open("./MouseHover.tsx");
  await app.hover("id:a");
  await app.waitFor("text:a entered");
  await app.hover("id:b");
  await app.waitFor("text:a entered, a left, b entered");
  expect(app.texts()).toContain("b moves some");
});

test("a mouse entering views inside each other tells the outer one first, and leaves it last", async () => {
  const app = await open("./MouseHover.tsx");
  await app.hover("id:inner");
  await app.waitFor("text:a entered, inner entered");
  await app.hover("id:b");
  await app.waitFor("text:a entered, inner entered, inner left, a left, b entered");
});

test("a mouse moving into a view inside another stays over the outer one", async () => {
  const app = await open("./MouseHover.tsx");
  await app.hover("id:a");
  await app.waitFor("text:a entered");
  await app.hover("id:inner");
  await app.waitFor("text:a entered, inner entered");
  await app.hover("id:a");
  await app.waitFor("text:a entered, inner entered, inner left");
});

test("a hover style that a press took away and gave back shows under the mouse again", async () => {
  const app = await open("./MouseHover.tsx");
  const hovered = async () => {
    await app.wait(150);
    return app.viewStyle("id:tab")?.backgroundColor !== undefined;
  };
  await app.hover("id:tab");
  expect(await hovered()).toBe(true);
  await app.press("id:tab");
  expect(await hovered()).toBe(false);
  await app.hover("id:b");
  await app.press("id:back");
  expect(await hovered()).toBe(false);
  await app.hover("id:tab");
  expect(await hovered()).toBe(true);
  await app.hover("id:b");
  expect(await hovered()).toBe(false);
});
