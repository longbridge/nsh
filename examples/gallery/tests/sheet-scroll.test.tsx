// A list in a swipe-to-close sheet scrolls; at its top, a drag down still
// closes the sheet, as does a drag on a button over the list.
import { expect, open, test } from "nsh/test";

test("pressing rows at both scroll edges keeps the sheet open", async () => {
  const app = await open("./fixtures/sheet-scroll.tsx");
  // This case exposes both edges; the other cases exercise the button over the list.
  await app.host.send("test:hide-overlay");
  // The first row is inside the driver's edge margin. At the start there
  // is no room to scroll back: a drag down would close the sheet.
  for (const row of ["Row 1", "Row 40", "Row 1"]) {
    await app.press(`text:${row}`);
    await app.waitFor(`text:pressed: ${row}`);
    expect(app.texts()).toContain("sheet: open");
  }
  expect(app.texts()).toContain("presses: Row 1, Row 40, Row 1");
});

test("a drag up on a sheet's list scrolls the list", async () => {
  const app = await open("./fixtures/sheet-scroll.tsx");
  await app.drag("Row 4", { x: 0, y: -200 });
  await app.waitFor("text:list: scrolled");
  expect(app.texts()).toContain("sheet: open");
});

test("a drag down on a sheet's list at its top closes the sheet", async () => {
  const app = await open("./fixtures/sheet-scroll.tsx");
  // Android's for now (a headless run does not close the sheet on this drag).
  if (!app.shows("Platform: android")) return;
  await app.drag("Row 4", { x: 0, y: 300 });
  await app.waitFor("text:sheet: closed");
});

test("a drag down on a button over a scrolled list moves the sheet", async () => {
  const app = await open("./fixtures/sheet-scroll.tsx");
  // Android's for now, as the case above.
  if (!app.shows("Platform: android")) return;
  await app.drag("Row 4", { x: 0, y: -200 });
  await app.waitFor("text:list: scrolled");
  // The button takes the touch, not the list under it: the list does not
  // scroll, so the drag moves the sheet.
  await app.drag("Button over the list", { x: 0, y: 300 });
  await app.waitFor("text:sheet: closed");
});

async function openDetentedSheet(detent: "compact" | "expanded") {
  const app = await open("./fixtures/sheet-scroll.tsx");
  if (!app.shows("Platform: android")) return;
  await app.waitFor("text:sheet: shown");
  await app.host.send("test:close-sheet");
  await app.waitFor("text:sheet: shown", { state: "gone" });
  await app.host.send(`test:${detent}-detent`);
  await app.waitFor("text:sheet: shown");
  if (detent === "expanded") await app.waitFor("text:list offset: 176");
  return app;
}

test("a short drag up on a detented sheet expands it before scrolling", async () => {
  const app = await openDetentedSheet("compact");
  if (!app) return;
  // Row 6 has no press handler in this mode: ScrollView takes DOWN itself.
  await app.drag("Row 6", { y: -100 });
  await app.waitFor("text:detent: expanded");
  expect(app.texts()).toContain("list: at top");
});

test("a long drag up on a detented sheet expands it and then scrolls", async () => {
  const app = await openDetentedSheet("compact");
  if (!app) return;
  await app.drag("Row 6", { y: -220 });
  await app.waitFor("text:detent: expanded");
  await app.waitFor("text:list: scrolled");
});

test("a short drag down on a detented sheet scrolls without lowering it", async () => {
  const app = await openDetentedSheet("expanded");
  if (!app) return;
  await app.drag("Row 5", { y: 50 });
  const prefix = "list offset: ";
  await app.waitUntil(() =>
    app.texts().some((t) => t.startsWith(prefix) && Number(t.slice(prefix.length)) < 176),
  );
  await app.wait(500);
  expect(app.texts()).toContain("detent: expanded");
});

test("a long drag down on a detented sheet scrolls to the top and then lowers it", async () => {
  const app = await openDetentedSheet("expanded");
  if (!app) return;
  await app.drag("Row 5", { y: 300 });
  await app.waitFor("text:list: at top");
  await app.waitFor("text:detent: compact");
  expect(app.texts()).toContain("sheet: open");
});
