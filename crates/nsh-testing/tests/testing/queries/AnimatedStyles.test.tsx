import { expect, open, test } from "nsh/test";

const start = async () => {
  const app = await open("./AnimatedStyles.tsx", { clock: {} });
  app.clock!.pause();
  const opacity = (id: string) => Math.round(app.viewStyle(`id:${id}`)!.opacity * 100);
  return { app, opacity };
};

test("a value's opacity is read as it was set last", async () => {
  const { app, opacity } = await start();
  expect(opacity("glow")).toBe(0);
  await app.press("Glow");
  expect(opacity("glow")).toBe(100);
  await app.press("Set");
  expect(opacity("panel")).toBe(25);
  // Through the views around, as a style's.
  expect(app.viewStyle("id:card")!.effectiveOpacity).toBeCloseTo(0.125);
});

test("an animation's end is read while it runs, and after", async () => {
  const { app, opacity } = await start();
  await app.press("Fade");
  expect(opacity("panel")).toBe(0);
  await app.clock!.runFor(500);
  expect(opacity("panel")).toBe(0);
  await app.press("Spring");
  expect(opacity("panel")).toBe(75);
  await app.clock!.runFor(5000);
  expect(opacity("panel")).toBe(75);
  await app.press("Shade");
  expect(app.viewStyle("id:card")).toMatchObject({
    backgroundColor: "#0000ffff",
    borderColors: ["#ffffffff", "#ffffffff", "#ffffffff", "#ffffffff"],
  });
});

test("an animation stopped on its way is read where it stands", async () => {
  const { app, opacity } = await start();
  await app.press("Fade");
  await app.clock!.runFor(500);
  await app.press("Stop");
  expect(opacity("panel")).toBeGreaterThan(40);
  expect(opacity("panel")).toBeLessThan(60);
});
