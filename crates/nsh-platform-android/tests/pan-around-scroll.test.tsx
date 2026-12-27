// Run with --target android: a sideways pan view around a vertical scroll
// view (a schedule's timeline around its rows) takes the drags that are
// mostly sideways when the finger passes the offsets, however steep; the
// rows scroll with the rest. A sideways strip inside such a view keeps the
// drags it can scroll for.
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
