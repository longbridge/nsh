import { expect, open, test } from "nsh/test";

test("dragAndHold keeps activeStyle active on macOS until drop", async () => {
  const app = await open("./DragHold.tsx", { width: 400, height: 320 });

  expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#112233ff");
  await app.dragAndHold("id:btn", { x: 0, y: 0 }, { hold: 0 });
  try {
    expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#aa2233ff");
  } finally {
    await app.drop();
  }
  expect(app.viewStyle("id:btn")!.backgroundColor).toBe("#112233ff");
});

test("dragAndHold honors custom hold duration and holds drag preview until drop", async () => {
  const app = await open("./DragHold.tsx", { width: 400, height: 320 });

  await app.dragAndHold("id:btn", { x: 0, y: 0 }, { hold: 350 });
  try {
    expect(app.texts()).toContain("dropped=nothing longs=1");
  } finally {
    await app.drop();
  }

  await app.dragAndHold("id:source", "id:target");
  try {
    await app.waitFor("preview");
    expect(app.texts()).toContain("dropped=nothing longs=1");
  } finally {
    await app.drop();
  }
  await app.waitFor("dropped=target longs=1");
  await app.waitUntil(() => !app.shows("preview"));
});

test("a drag that closes its own window ends there, and the next one works", async () => {
  const app = await open("./DragHold.tsx", { width: 400, height: 320 });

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
