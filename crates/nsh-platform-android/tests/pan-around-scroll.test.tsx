// Run with --target android: a sideways pan view around a vertical scroll
// view (a schedule's timeline around its rows) takes the drags that are
// mostly sideways when the finger passes the offsets, however steep; the
// rows scroll with the rest. A sideways strip inside such a view keeps the
// drags it can scroll for, except those from the edge of an edge pan.
import { expect, open, test } from "nsh/test";

test("a mostly sideways diagonal on a sideways pan view around a scroll view pans the view", async () => {
  const app = await open("./PanAroundScroll.tsx");
  await app.drag("id:row-3", { x: -150, y: -100 });
  await app.waitFor("text:timeline: panned");
  expect(app.texts()).toContain("list: at top");
});

test("a mostly vertical diagonal on a sideways pan view around a scroll view scrolls it", async () => {
  const app = await open("./PanAroundScroll.tsx");
  await app.drag("id:row-3", { x: -100, y: -150 });
  await app.waitFor("text:list: scrolled");
  expect(app.texts()).toContain("timeline: still");
});

test("a tap that wobbles sideways under the offset presses a row inside", async () => {
  const app = await open("./PanAroundScroll.tsx");
  await app.drag("id:row-3", { x: 8, y: 0 });
  await app.waitFor("text:pressed: row 3");
  expect(app.texts()).toContain("timeline: still");
});

// The test agent's finger is under 8 points along, then at 10: one move passes the
// strip's touch slop (8 points) and the pan's offset (9) together, as a quick
// finger's does.
test("a quick drag on a strip inside a sideways pan view scrolls the strip", async () => {
  const app = await open("./PanAroundStrip.tsx");
  await app.drag("id:card-2", { x: -100, y: 0 });
  await app.waitFor("text:strip: scrolled");
  expect(app.texts()).toContain("view: still");
});

test("a drag the strip has no room for pans the view around it", async () => {
  const app = await open("./PanAroundStrip.tsx");
  await app.drag("id:card-2", { x: 100, y: 0 });
  await app.waitFor("text:view: panned");
  expect(app.texts()).toContain("strip: at start");
});

// Along 100 : 150, one move takes the finger from 5 to 6.7 points sideways and from
// 7.5 to 10 down: past the pan's offset (6) and the list's touch slop (8) together.
test("a steep quick drag that activates the view's own pan starts it over a list", async () => {
  const app = await open("./PanAroundList.tsx");
  await app.drag("id:row-5", { x: -100, y: -150 });
  await app.waitFor("text:view: panned");
  expect(app.texts()).toContain("list: at top");
});

// One move takes the finger between the strip's touch slop (8 points) and the pan's
// 10: a strip that does not wait takes the drag there.
test("a drag from the edge of an edge pan pans it, not the strip inside", async () => {
  const app = await open("./PanFromEdge.tsx");
  await app.drag("id:edge", { x: -150, y: 0 });
  await app.waitFor("text:last: pan");
});

test("a drag from the edge pans a view that listens to touches too", async () => {
  const app = await open("./PanFromEdge.tsx");
  await app.drag("id:heard-edge", { x: -150, y: 0 });
  await app.waitFor("text:last: heard pan");
});

test("a drag from the edge pans a view with a shadow that clips the strip inside", async () => {
  const app = await open("./PanFromEdge.tsx");
  await app.drag("id:shadow-edge", { x: -150, y: 0 });
  await app.waitFor("text:last: shadow pan");
});

test("a drag away from the edge scrolls the strip", async () => {
  const app = await open("./PanFromEdge.tsx");
  await app.drag("id:middle", { x: -150, y: 0 });
  await app.waitFor("text:last: strip");
});

test("a drag along the edge scrolls the list inside", async () => {
  const app = await open("./PanFromEdge.tsx");
  await app.drag("id:list-edge", { x: 0, y: -150 });
  await app.waitFor("text:last: list");
});
