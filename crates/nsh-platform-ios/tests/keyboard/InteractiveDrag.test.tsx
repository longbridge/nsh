// A view that makes room for the keyboard with `env(keyboard-inset-height)`
// follows the keyboard during an interactive drag (`keyboardDismissMode:
// "interactive"`), not only after the notification when the drag ends. From
// iOS 26 on the guide UIKit moves with the finger has to be read on each
// layout pass, since the drag posts no frame notifications. It needs the
// software keyboard: turn the simulator's hardware keyboard off.
import { type App, expect, open, test } from "nsh/test";

const height = (app: App): number => {
  const text = app.texts().find((t) => t.startsWith("height:")) ?? "height:0";
  return Number(text.slice("height:".length));
};

test("a bar above the keyboard moves down with an interactive drag", async () => {
  const app = await open("./InteractiveDrag.tsx");
  await app.drag("id:field", { x: 0, y: 0 });
  await app.waitFor("text:keyboard:up");
  await app.wait(1000);
  const up = app.layout("id:bar")!.y;
  const before = height(app);
  expect(before).toBeGreaterThan(100);
  const list = app.layout("id:list")!;
  const bar = app.layout("id:bar")!;
  // Drag from the middle of the list to past the keyboard's top edge, by more
  // than half its height so that letting go dismisses it. The finger stays
  // down so the bar and the height are read mid-drag.
  const keyboardTop = bar.y + bar.height;
  const down = keyboardTop + before / 2 + 40 - (list.y + list.height / 2);
  await app.dragAndHold("id:list", { x: 0, y: down });
  await app.wait(200);
  expect(app.layout("id:bar")!.y).toBeGreaterThan(up + before / 3);
  expect(height(app)).toBeLessThan(before * 0.7);
  await app.drop();
  await app.waitFor("text:keyboard:down");
  await app.wait(600);
  expect(app.layout("id:bar")!.y).toBeGreaterThan(up + before * 0.8);
});

test("the bar comes back up with a keyboard that is let go early", async () => {
  const app = await open("./InteractiveDrag.tsx");
  await app.drag("id:field", { x: 0, y: 0 });
  await app.waitFor("text:keyboard:up");
  await app.wait(1000);
  const up = app.layout("id:bar")!.y;
  const before = height(app);
  const list = app.layout("id:list")!;
  const bar = app.layout("id:bar")!;
  const down = bar.y + bar.height + 60 - (list.y + list.height / 2);
  await app.dragAndHold("id:list", { x: 0, y: down });
  await app.wait(200);
  expect(app.layout("id:bar")!.y).toBeGreaterThan(up + 20);
  await app.drop();
  await app.wait(600);
  expect(app.layout("id:bar")!.y).toBe(up);
  expect(height(app)).toBe(before);
});
