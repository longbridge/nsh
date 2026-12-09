import { expect, open, test } from "nsh/test";

test("a removed child stays in its place with its ending look until its exit ran", async () => {
  const app = await open("./App.tsx", { clock: {} });
  const below = app.layout("id:below")!.y;
  await app.press("Toggle");
  expect(app.shows("banner pressed 0")).toBe(true);
  expect(app.viewStyle("id:banner")!.opacity).toBe(0);
  expect(app.layout("id:below")!.y).toBe(below);
  await app.clock!.runFor(350);
  expect(app.shows("banner pressed 0")).toBe(false);
  expect(app.layout("id:below")!.y).toBe(below - 40);
});

test("a child shown again before it went comes back, not made again", async () => {
  const app = await open("./App.tsx", { clock: {} });
  await app.press("banner pressed 0");
  await app.press("Toggle");
  await app.clock!.runFor(100);
  await app.press("Toggle");
  await app.clock!.runFor(400);
  expect(app.shows("banner pressed 1")).toBe(true);
  expect(app.viewStyle("id:banner")!.opacity).toBe(1);
});

test("a child added later starts from its starting look", async () => {
  const app = await open("./App.tsx", { clock: {} });
  expect(app.viewStyle("id:banner")!.opacity).toBe(1);
  await app.press("Toggle");
  await app.clock!.runFor(350);
  await app.clock!.pause();
  await app.press("Toggle");
  expect(app.viewStyle("id:banner")!.opacity).toBe(0);
  await app.clock!.resume();
  await app.clock!.runFor(100);
  expect(app.shows("banner pressed 0")).toBe(true);
  expect(app.viewStyle("id:banner")!.opacity).toBe(1);
});

test("out of flow, a leaving child gives up its room at once", async () => {
  const app = await open("./App.tsx", { clock: {} });
  const after = app.layout("id:after-flow")!.y;
  const at = app.layout("id:flow")!;
  await app.press("Toggle flow");
  expect(app.shows("flow pressed 0")).toBe(true);
  expect(app.viewStyle("id:flow")!.opacity).toBe(0);
  expect(app.layout("id:after-flow")!.y).toBe(after - 40);
  const leaving = app.layout("id:flow")!;
  expect([leaving.x, leaving.y, leaving.width, leaving.height]).toEqual([at.x, at.y, at.width, at.height]);
  await app.clock!.runFor(350);
  expect(app.shows("flow pressed 0")).toBe(false);
});

test("a row an Each drops leaves in its place", async () => {
  const app = await open("./App.tsx", { clock: {} });
  await app.press("Drop b");
  const rows = app.texts().filter((t) => t.startsWith("row-"));
  expect(rows).toEqual(["row-a pressed 0", "row-b pressed 0", "row-c pressed 0"]);
  await app.clock!.runFor(350);
  expect(app.texts().filter((t) => t.startsWith("row-"))).toEqual(["row-a pressed 0", "row-c pressed 0"]);
});

test("with less motion, children go at once", async () => {
  const app = await open("./App.tsx", { clock: {}, reducedMotion: true });
  await app.press("Toggle");
  expect(app.shows("banner pressed 0")).toBe(false);
});

test("with less motion, children shown again are made anew", async () => {
  const app = await open("./App.tsx", { clock: {}, reducedMotion: true });
  await app.press("banner pressed 0");
  expect(app.shows("banner pressed 1")).toBe(true);
  await app.press("Toggle");
  await app.press("Toggle");
  expect(app.shows("banner pressed 0")).toBe(true);
});
