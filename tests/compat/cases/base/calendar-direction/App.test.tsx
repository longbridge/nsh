import { expect, open, test } from "nsh/test";

test("Left and Right follow the direction of a calendar week", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  const start = "label:2026-10-14";
  const next = "label:2026-10-15";
  expect(app.layout(next)!.x < app.layout(start)!.x).toBe(true);
  for (let i = 0; i < 5; i++) await app.keyboard.press("tab");
  await app.keyboard.press("left");
  await app.keyboard.press("enter");
  expect(app.accessibility(next)?.selected).toBe(true);
  await app.keyboard.press("right");
  await app.keyboard.press("enter");
  expect(app.accessibility(start)?.selected).toBe(true);
});
