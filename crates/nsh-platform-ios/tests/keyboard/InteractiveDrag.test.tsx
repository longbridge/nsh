// A view that makes room for the keyboard with `env(keyboard-inset-height)`
// follows the keyboard during an interactive drag (`keyboardDismissMode:
// "interactive"`), not only after the notification when the drag ends. From
// iOS 26 on the guide UIKit moves with the finger has to be read on each
// layout pass, since the drag posts no frame notifications. It needs the
// software keyboard: turn the simulator's hardware keyboard off.
import { type App, expect, open, test } from "nsh/test";

const shown = (app: App, name: string): number => {
  const text = app.texts().find((t) => t.startsWith(`${name}:`)) ?? `${name}:0`;
  return Number(text.slice(name.length + 1));
};
const height = (app: App): number => shown(app, "height");

/** Opens the app with the keyboard up; where its bar is then, and how far
 * down from the middle of the list `past` the keyboard's top edge is. */
async function typing(past: number) {
  const app = await open("./InteractiveDrag.tsx");
  await app.drag("id:field", { x: 0, y: 0 });
  await app.waitFor("text:keyboard:up");
  await app.wait(1000);
  const list = app.layout("id:list")!;
  const bar = app.layout("id:bar")!;
  const down = bar.y + bar.height + past - (list.y + list.height / 2);
  return { app, up: bar.y, before: height(app), down };
}

test("a bar above the keyboard follows a finger and comes back with it", async () => {
  const { app, up, before, down } = await typing(150);
  expect(before).toBeGreaterThan(100);
  // The finger stays down: the bar and the height are read mid-drag.
  await app.dragAndHold("id:list", { x: 0, y: down });
  await app.wait(200);
  expect(app.layout("id:bar")!.y).toBeGreaterThan(up + 100);
  expect(height(app)).toBeLessThan(before - 100);
  // The list got taller at each step, and is still pulled past its top.
  expect(shown(app, "offset")).toBeLessThan(-80);
  // Let go at rest, the keyboard comes back up.
  await app.drop();
  await app.wait(800);
  expect(app.layout("id:bar")!.y).toBe(up);
  expect(height(app)).toBe(before);
});

test("the bar goes down with a keyboard a finger throws away", async () => {
  const { app, up, before, down } = await typing(200);
  await app.drag("id:list", { x: 0, y: down });
  await app.waitFor("text:keyboard:down");
  await app.wait(600);
  expect(app.layout("id:bar")!.y).toBeGreaterThan(up + before * 0.8);
});

test("a list that moves down with the whole content stays at the finger", async () => {
  const app = await open("./InteractivePan.tsx");
  await app.drag("id:field", { x: 0, y: 0 });
  await app.waitFor("text:keyboard:up");
  await app.wait(1000);
  await app.drag("id:list", { x: 0, y: -250 });
  await app.wait(1500);
  const before = shown(app, "offset");
  expect(before).toBeGreaterThan(150);
  await app.dragAndHold("id:list", { x: 0, y: 600 });
  await app.wait(200);
  // It scrolls until the finger is at the keyboard, and from there on moves
  // with it, not both.
  const scrolled = before - shown(app, "offset");
  expect(scrolled).toBeGreaterThan(300);
  expect(scrolled).toBeLessThan(515);
  await app.drop();
});
