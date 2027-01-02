import { expect, open, test } from "nsh/test";

test("a small step reaches the app through the button and keyboard", async () => {
  const app = await open("./App.tsx", { platform: "windows" });
  await app.press("More");
  expect(app.texts()).toContain("Amount 1.25e-12");
  await app.keyboard.press("tab");
  await app.keyboard.press("down");
  expect(app.texts()).toContain("Amount 0");
  await app.keyboard.press("pageup");
  expect(app.texts()).toContain("Amount 1.25e-11");
});
