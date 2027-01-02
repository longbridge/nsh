import { expect, open, test } from "nsh/test";

const app = () => open("./Transform.tsx", { platform: "macos", width: 400, height: 400 });

test("a drag by a distance starts where the source's parent draws it", async () => {
  const a = await app();
  // From (100, 20) to (260, 60) on the page.
  await a.drag("id:source", { x: 160, y: 40 });
  expect(a.texts()).toContain("Start: 20,20 at 100,20");
  expect(a.texts()).toContain("Dropped: 20,20");
});

test("a drag between selectors reaches the drawn middle of the destination", async () => {
  const a = await app();
  expect(a.layout("id:source")!.x).toBe(0);
  expect(a.layout("id:target")!.x).toBe(140);
  await a.dragAndHold("id:source", "id:target");
  await a.drop();
  expect(a.texts()).toContain("Dropped: 20,20");
});

test("a stationary drag presses and releases inside the translated source", async () => {
  const a = await app();
  await a.dragAndHold("id:source", { x: 0, y: 0 });
  await a.drop();
  expect(a.texts()).toContain("Down: 20,20 at 100,20");
  expect(a.texts()).toContain("Pressed: true");
});

test("a drag selects text in the translated view's coordinates", async () => {
  const a = await app();
  await a.drag("id:first", { y: 17 });
  expect(a.texts()).toContain("Selected: 56789\n98765");
});

test("a drag follows the page while the source moves under it", async () => {
  const a = await app();
  await a.drag("id:moving", { x: 60 });
  expect(a.texts()).toContain("End: 40 at 80");
});

test("a parent hears the drag when its source leaves the tree", async () => {
  const a = await app();
  // Windows cancels the pointer when its target is removed.
  const windows = a.shows("id:parent-windows");
  await a.drag("id:removable", { x: 30 });
  expect(a.shows("id:removable")).toBe(false);
  expect(a.texts()).toContain(windows ? "Path: cancel 20,20" : "Path: 30,30 40,40 50,50 end 50,50");
});
