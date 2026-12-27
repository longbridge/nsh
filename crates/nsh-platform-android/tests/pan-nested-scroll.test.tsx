// Run with --target android: a horizontal scroll view inside a horizontal
// `panActivation` view keeps swipes in directions it can scroll (both when the
// activation threshold is reached before Android's touch slop and when the
// scroll view crosses slop first), and yields to the outer pan or responder at
// its start and end edges (#8513).
import { expect, open, test } from "nsh/test";

test("a horizontal scroll inside a horizontal panActivation scrolls along its room and yields at its start edge", async () => {
  const app = await open("./PanNestedScroll.tsx");
  await app.waitFor("id:pan-chip-2");

  // At start (offset.x == 0), swiping right has no scroll room -> outer pan activates.
  await app.drag("id:pan-chip-1", { x: 120, y: 0 });
  await app.waitFor("text:outer-pan: panned");
  expect(app.texts()).toContain("pan-scroll: at start");

  await app.press("id:reset");
  await app.waitFor("text:outer-pan: still");

  // Swiping left has scroll room -> inner scroll takes it even though activeOffsetX (5pt) < touchSlop.
  await app.drag("id:pan-chip-2", { x: -160, y: 0 });
  await app.waitFor("text:pan-scroll: scrolled");
  expect(app.texts()).toContain("outer-pan: still");
});

test("a horizontal scroll inside a horizontal panActivation responder keeps scrollable swipes and yields at both boundaries", async () => {
  const app = await open("./PanNestedScroll.tsx");
  await app.waitFor("id:resp-chip-2");

  // At start (offset.x == 0), swiping right grants the outer responder.
  await app.drag("id:resp-chip-1", { x: 120, y: 0 });
  await app.waitFor("text:responder: moved");
  expect(app.texts()).toContain("resp-scroll: at start");

  await app.press("id:reset");
  await app.waitFor("text:responder: still");

  // Swiping left scrolls the inner strip without granting the outer responder.
  await app.drag("id:resp-chip-2", { x: -160, y: 0 });
  await app.waitFor("text:resp-scroll: scrolled");
  expect(app.texts()).toContain("responder: still");

  // Jump to end boundary: swiping left now has no scroll room -> outer responder takes it.
  await app.press("id:to-end");
  await app.waitFor("text:resp-scroll: at end");
  await app.drag("id:resp-scroll", { x: -120, y: 0 });
  await app.waitFor("text:responder: moved");
});

test("a horizontal scroll inside activeOffsetX 12 scrolls on a drag and yields at the boundary", async () => {
  const app = await open("./PanNestedScroll.tsx");
  await app.waitFor("id:quick-chip-2");

  await app.drag("id:quick-chip-1", { x: 120, y: 0 });
  await app.waitFor("text:quick-outer: panned");
  expect(app.texts()).toContain("quick-scroll: at start");

  await app.press("id:reset");
  await app.waitFor("text:quick-outer: still");

  await app.drag("id:quick-chip-2", { x: -160, y: 0 });
  await app.waitFor("text:quick-scroll: scrolled");
  expect(app.texts()).toContain("quick-outer: still");
});
