import { expect, open, test } from "nsh/test";

// The hit layer over the cells has the pointer: it passes the press on to the
// view `renderCell` draws, for its `active:` classes.
const REST = "#ddddddff";
const PRESSED = "#ff0000ff";

async function table() {
  const app = await open("./DataTablePressState.tsx", { width: 480, height: 360 });
  const color = (id: string) => app.viewStyle(`id:${id}`)!.backgroundColor;
  return { app, color };
}

test("a button in a cell shows pressed until the pointer is up", async () => {
  const { app, color } = await table();
  await app.dragAndHold("id:button-1", { x: 0, y: 0 });
  await app.wait(100);
  try {
    expect(color("button-1")).toBe(PRESSED);
    expect(color("button-1-mark")).toBe("#00ff00ff");
    expect(color("button-2")).toBe(REST);
  } finally {
    await app.drop();
  }
  await app.wait(100);
  expect(color("button-1") === PRESSED).toBe(false);
  expect(color("button-1-mark")).toBe(REST);
});

test("a button in a cell shows no press once the pointer left it", async () => {
  const { app, color } = await table();
  await app.dragAndHold("id:button-1", { x: 100, y: 0 });
  await app.wait(100);
  try {
    expect(color("button-1") === PRESSED).toBe(false);
  } finally {
    await app.drop();
  }
});

test("a range selection takes the press over", async () => {
  const { app, color } = await table();
  // Down on one button and up to the next: a range of two cells.
  await app.dragAndHold("id:button-1", "id:button-2");
  await app.wait(100);
  try {
    expect(color("button-1") === PRESSED).toBe(false);
    expect(color("button-2") === PRESSED).toBe(false);
  } finally {
    await app.drop();
  }
});

test("a scroll takes the press over", async () => {
  const { app, color } = await table();
  await app.dragAndHold("id:button-6", { x: 0, y: 0 });
  await app.wait(100);
  try {
    expect(color("button-6")).toBe(PRESSED);
    await app.keyboard.press("f8");
    await app.waitFor("Row 11");
    await app.wait(200);
    // The views of the rows that left show other rows now.
    for (let row = 11; row < 19; row++) expect(color(`button-${row}`) === PRESSED).toBe(false);
  } finally {
    await app.drop();
  }
});

test("a press of a cell without a view of the app's presses none", async () => {
  const { app, color } = await table();
  await app.dragAndHold("text:Row 1", { x: 0, y: 0 });
  await app.wait(100);
  try {
    expect(color("button-1") === PRESSED).toBe(false);
  } finally {
    await app.drop();
  }
});
