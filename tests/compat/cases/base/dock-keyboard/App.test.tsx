import { expect, open, test } from "nsh/test";

test("the dock edge follows the desktop Tab order", async () => {
  const app = await open("./App.tsx", { platform: "windows", width: 620, height: 340 });
  const width = () => app.layout("id:Files")!.width;
  expect(width()).toBe(160);
  await app.keyboard.press("tab");
  await app.keyboard.press("tab");
  await app.keyboard.press("right");
  if (app.shows("id:host-macos")) {
    expect(width()).toBe(160);
    return;
  }
  expect(width()).toBe(170);
  expect(app.texts()).toContain("Files width: 170");
  await app.keyboard.press("tab");
  await app.keyboard.press("left");
  expect(width()).toBe(170);
  await app.keyboard.press("shift+tab");
  await app.keyboard.press("left");
  expect(width()).toBe(160);
});
