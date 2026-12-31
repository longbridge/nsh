import { expect, open, test } from "nsh/test";

test("each view sees its local position, including an ancestor with no listener", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  await app.hover("id:child");
  expect(app.shows("Event: enter move 20 15")).toBe(true);
  await app.press("Read");
  expect(app.shows("Values: 56 27 15 0 0")).toBe(true);
  await app.hover("id:box");
  expect(app.shows("Event: left")).toBe(true);
  await app.hover("Read");
  await app.press("Read");
  expect(app.shows("Values: 100 60 15 0 0")).toBe(true);
});

test("a mouse drag updates position and pan translation separately", async () => {
  const app = await open("./App.tsx", { platform: "web" });
  await app.drag("id:box", { x: 40, y: 25 });
  await app.press("Read");
  expect(app.shows("Values: 140 85 3 40 0")).toBe(true);
});

test("a finger moves only the pan", async () => {
  const app = await open("./App.tsx", { platform: "ios" });
  await app.drag("id:box", { x: 40, y: 25 });
  await app.press("Read");
  expect(app.shows("Values: 1 2 3 40 0")).toBe(true);
});

test("moving the view under a still mouse does not feed back into its position", async () => {
  const app = await open("./App.tsx", { platform: "windows", clock: {} });
  await app.hover("id:moving");
  await app.clock!.runFor(100);
  await app.press("Read");
  expect(app.shows("Values: 1 2 3 0 80")).toBe(true);
});

test("removing a binding leaves the value alone until the mouse moves with it bound again", async () => {
  const app = await open("./App.tsx", { platform: "macos" });
  await app.press("Toggle");
  await app.press("Set");
  await app.hover("id:box");
  await app.press("Read");
  expect(app.shows("Values: 9 2 3 0 0")).toBe(true);
  await app.press("Toggle");
  await app.hover("id:box");
  await app.press("Read");
  expect(app.shows("Values: 100 60 3 0 0")).toBe(true);
});

test("the next mouse move takes over a running animation", async () => {
  const app = await open("./App.tsx", { platform: "macos", clock: {} });
  app.clock!.pause();
  await app.press("Start");
  await app.clock!.runFor(100);
  expect(app.shows("Animation: running")).toBe(true);
  await app.hover("id:box");
  expect(app.shows("Animation: interrupted")).toBe(true);
  await app.press("Read");
  expect(app.shows("Values: 100 60 3 0 0")).toBe(true);
});
