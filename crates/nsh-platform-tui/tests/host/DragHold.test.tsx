// `DragOptions.hold`, stationary `dragAndHold`, and `drop` on the real TUI host
// (`nsh test crates/nsh-platform-tui/tests/host/DragHold.test.tsx --target tui`).
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

const viewport = { width: 400, height: 320, platform: "linux" } as const;

function readMoveDelay(app: App): number {
  const [line] = app.texts("id:timing");
  const match = line?.match(/delay=(-?\d+)/);
  expect(match).not.toBeNull();
  return Number(match![1]);
}

test("stationary dragAndHold keeps activeStyle active until drop", async () => {
  const app = await open("./DragHold.tsx", viewport);

  expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#112233ff");
  await app.dragAndHold("id:btn", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#aa2233ff");
  } finally {
    await app.drop();
  }
  expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#112233ff");
});

test("dragAndHold keeps drag preview visible until drop completes", async () => {
  const app = await open("./DragHold.tsx", viewport);

  await app.dragAndHold("id:source", "id:target", { hold: 0 });
  try {
    await app.waitFor("preview");
    expect(app.texts("id:drop-status")).toEqual(["dropped=nothing"]);
  } finally {
    await app.drop();
  }
  await app.waitFor("dropped=target");
  await app.waitUntil(() => !app.shows("preview"));
});

test("drag and dragAndHold honor custom hold duration before moving", async () => {
  const app = await open("./DragHold.tsx", viewport);

  await app.dragAndHold("id:pad", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.texts("id:timing")).toEqual(["delay=-1 moves=0"]);
  } finally {
    await app.drop();
  }

  await app.drag("id:pad", { x: 64, y: 0 }, { hold: 220 });
  expect(readMoveDelay(app)).toBeGreaterThanOrEqual(180);

  await app.dragAndHold("id:pad", { x: 64, y: 0 }, { hold: 220 });
  try {
    expect(readMoveDelay(app)).toBeGreaterThanOrEqual(180);
  } finally {
    await app.drop();
  }
});
