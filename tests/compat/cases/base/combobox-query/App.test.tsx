import { expect, open, test } from "nsh/test";

test("Return picks the first enabled match when the app opens the list later", async () => {
  const app = await open("./App.tsx", { platform: "windows" });
  await app.type("id:search", "bl");
  expect(app.texts()).toContain("Query bl");
  expect(app.shows("Blue")).toBe(false);
  await app.keyboard.press("f12");
  expect(app.texts()).toContain("Blue");
  await app.keyboard.press("enter");
  expect(app.texts()).toContain("Selected blue");
});
