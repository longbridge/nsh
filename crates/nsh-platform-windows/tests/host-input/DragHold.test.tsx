// `DragOptions.hold`, stationary `dragAndHold`, and window-closing drags on the
// real Windows host (`nsh test crates/nsh-platform-windows/tests/host-input/DragHold.test.tsx --target windows`).
import { expect, open, test } from "nsh/test";

const desktop = { width: 400, height: 320, platform: "windows" } as const;

test("dragAndHold keeps activeStyle active on Windows until drop", async () => {
  const app = await open("./DragHold.tsx", desktop);

  expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#112233ff");
  await app.dragAndHold("id:btn", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#aa2233ff");
  } finally {
    await app.drop();
  }
  expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#112233ff");
});

test("drag and dragAndHold honor custom hold duration and hold drag preview until drop", async () => {
  const app = await open("./DragHold.tsx", desktop);

  await app.dragAndHold("id:btn", { x: 0, y: 0 }, { hold: 350 });
  try {
    expect(app.texts()).toContain("dropped=nothing longs=1");
  } finally {
    await app.drop();
  }

  await app.drag("id:btn", { x: 30, y: 0 }, { hold: 350 });
  await app.waitFor("dropped=nothing longs=2");

  await app.dragAndHold("id:source", "id:target", { hold: 0 });
  try {
    await app.waitFor("preview");
    expect(app.texts()).toContain("dropped=nothing longs=2");
  } finally {
    await app.drop();
  }
  await app.waitFor("dropped=target longs=2");
  await app.waitUntil(() => !app.shows("preview"));
});

test("a drag that closes its own window ends there, and the next one works", async () => {
  const app = await open("./DragHold.tsx", desktop);

  await app.press("id:open");
  await app.waitFor("panel body");
  await app.drag("id:panel", { x: 60, y: 0 });
  await app.waitUntil(() => !app.shows("panel body"));

  await app.dragAndHold("id:btn", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#aa2233ff");
  } finally {
    await app.drop();
  }
  expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#112233ff");
});
