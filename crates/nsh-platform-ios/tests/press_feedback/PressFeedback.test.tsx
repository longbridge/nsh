// Inside a scroll view a press waits, so that a drag scrolls instead. A tap
// quicker than that shows its pressed look as the finger lifts, and has to
// show it for a moment, or nobody sees it.
import { expect, open, test, type App } from "nsh/test";

/** A finger that lands on `target` and lifts without moving, before a press in a scroll view starts. */
const tap = (app: App, target: string) => app.drag(target, { x: 0, y: 0 });

/** How long the look of box `id` showed, and how long after `onPressUp`, in milliseconds. */
const times = async (app: App, id: string) => {
  await app.waitFor(`text:/^${id}=\\d/`);
  const text = app.texts().find((t) => t.startsWith(`${id}=`)) ?? "";
  const [shown, after] = text.slice(id.length + 1).split(":").map(Number);
  return { shown, after };
};

test("a quick tap in a scroll view shows the pressed look for a moment", async () => {
  const app = await open("./App.tsx");
  await tap(app, "id:row");
  expect((await times(app, "row")).after).toBeGreaterThan(40);
});

test("so does a view that only has a pressed look", async () => {
  const app = await open("./App.tsx");
  await tap(app, "id:look");
  expect((await times(app, "look")).shown).toBeGreaterThan(40);
});

test("a drag that scrolls shows none", async () => {
  const app = await open("./App.tsx");
  await app.drag("id:row", { x: 0, y: -80 });
  await app.wait(400);
  expect(app.texts()).toContain("row=never");
});

test("a finger that scrolls once the look shows ends it at once", async () => {
  const app = await open("./App.tsx");
  await app.drag("id:row", { x: 0, y: -80 }, { hold: 140 });
  expect((await times(app, "row")).after).toBeLessThan(20);
});

// A simulator with a hardware keyboard attached shows no software keyboard:
// then the tap presses the row, and its look stays.
test("a tap that only hides the keyboard does not keep the look", async () => {
  const app = await open("./App.tsx");
  await tap(app, "id:field");
  await app.wait(800);
  const up = app.shows("text:keyboard:up");
  await tap(app, "id:row");
  const { after } = await times(app, "row");
  if (up) expect(after).toBeLessThan(20);
  else expect(after).toBeGreaterThan(40);
});

test("the look of a press long enough to see ends as the finger lifts", async () => {
  const app = await open("./App.tsx");
  await tap(app, "id:outside");
  const { shown, after } = await times(app, "outside");
  expect(shown).toBeGreaterThan(64);
  expect(after).toBeLessThan(20);
});
