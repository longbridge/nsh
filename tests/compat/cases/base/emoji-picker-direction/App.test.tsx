import { expect, open, test } from "nsh/test";

test("horizontal keys follow the emoji list direction without a search field", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  await app.keyboard.press("tab");
  await app.keyboard.press("down");
  expect(app.texts()).toContain("Highlighted 😀");
  await app.keyboard.press("left");
  expect(app.texts()).toContain("Highlighted 😃");
  await app.keyboard.press("right");
  expect(app.texts()).toContain("Highlighted 😀");
  await app.keyboard.press("f2");
  await app.keyboard.press("right");
  expect(app.texts()).toContain("Highlighted 😃");
  await app.keyboard.press("f2");
  await app.keyboard.press("right");
  expect(app.texts()).toContain("Highlighted 😀");
});
