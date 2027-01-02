// `DragOptions.hold`, stationary `dragAndHold`, and `drop` on the web target.
// Run with `nsh test crates/nsh-platform-web/tests/drag-hold --target web`.
import { expect, open, test } from "nsh/test";

const web = { width: 400, height: 320, platform: "web" } as const;

test("dragAndHold keeps activeStyle active on web until drop", async () => {
  const app = await open("./DragHold.tsx", web);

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
  const app = await open("./DragHold.tsx", web);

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
