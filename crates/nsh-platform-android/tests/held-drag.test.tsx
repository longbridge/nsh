// Run with --target android: `dragAndHold` keeps its finger on the glass until `drop`, so the steps between see, and
// photograph, what shows only while a finger is down; `hold` rests it before it moves, as a long press does.
import { type App, expect, open, test } from "nsh/test";
import { middles } from "./pixels.ts";

const RED = [255, 0, 0], BLUE = [0, 0, 255];
const readout = (app: App) => app.texts().find((t) => /reading/.test(t));

test("a chart's crosshair stays under a held finger, in a screenshot too, and leaves with it", async () => {
  const app = await open("./HeldDrag.tsx");
  await app.waitFor("text:no reading");
  // From the chart's middle, 150 in.
  await app.dragAndHold("id:chart", { x: 60, y: 0 });
  try {
    await app.waitFor("text:reading 210");
    // Well past a long press: nothing but `drop` lifts the finger.
    await app.wait(1000);
    expect(readout(app)).toBe("reading 210");
    // Under the finger, give or take the pixel a point rounds to.
    const chart = app.layout("id:chart")!, crosshair = app.layout("id:crosshair")!;
    expect(Math.abs(crosshair.x + crosshair.width / 2 - (chart.x + 210))).toBeLessThan(1);
    const [there, middle] = await middles(app, ["crosshair", "chart"]);
    expect(there).toEqual(RED);
    expect(middle).toEqual(BLUE);
  } finally {
    await app.drop();
  }
  await app.waitFor("text:no reading");
});

test("a finger held where it landed reads the chart there, and the next gesture starts over", async () => {
  const app = await open("./HeldDrag.tsx");
  for (const _ of [1, 2]) {
    await app.dragAndHold("id:chart", { x: 0, y: 0 });
    try {
      await app.waitFor("text:reading 150");
    } finally {
      await app.drop();
    }
    await app.waitFor("text:no reading");
  }
});

test("`hold` rests the finger before it moves: long enough, it is a long press", async () => {
  const app = await open("./HeldDrag.tsx");
  // The card takes 500 ms for a long press. The default 100 ms leave it well before: neither a press nor a long press.
  await app.dragAndHold("id:card", { x: 0, y: 120 });
  await app.drop();
  await app.wait(700);
  expect(app.shows("text:resting")).toBe(true);
  await app.dragAndHold("id:card", { x: 0, y: 120 }, { hold: 800 });
  try {
    await app.waitFor("text:picked up");
  } finally {
    await app.drop();
  }
  expect(app.shows("text:picked up")).toBe(true);
});
