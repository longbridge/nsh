import { expect, open, test } from "nsh/test";

test("the arrow keys follow the direction of the tree list", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  await app.keyboard.press("tab");
  await app.keyboard.press("left");
  expect(app.texts()).toContain("lib.rs");
  await app.keyboard.press("left");
  expect(app.texts()).toContain("Selected lib");
  await app.keyboard.press("right");
  expect(app.texts()).toContain("Selected src");
  await app.keyboard.press("right");
  expect(app.shows("lib.rs")).toBe(false);
});
