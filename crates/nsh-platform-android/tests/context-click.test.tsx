// Run with --target android: a mouse's secondary button opens a context menu, as on the desktops and iPadOS.
import { expect, open, test } from "nsh/test";

test("a right click tells the view listening to onContextMenu where, with a mouse, and presses nothing", async () => {
  const app = await open("./ContextClick.tsx");
  const box = app.layout("id:listener")!;
  // A spot of the listener's own, across its width: its middle is the listener's.
  await app.rightClick("id:spot");
  await app.waitFor(`text:listener menu mouse ${Math.round(box.width / 2)}`);
  expect(app.texts().some((t) => t.includes("pressed"))).toBe(false);
});

test("a right click on a view inside the listener goes to the listener, not to its press", async () => {
  const app = await open("./ContextClick.tsx");
  await app.rightClick("id:child");
  await app.waitFor("text:/^listener menu mouse /");
  expect(app.texts().some((t) => t.includes("pressed"))).toBe(false);
});

test("a right click where no view listens presses as before", async () => {
  const app = await open("./ContextClick.tsx");
  await app.rightClick("id:plain");
  await app.waitFor("text:plain pressed");
});

test("a right click in a text field is the field's", async () => {
  const app = await open("./ContextClick.tsx");
  await app.rightClick("id:field");
  await app.wait(500);
  expect(app.texts().some((t) => t.includes("listener"))).toBe(false);
});

test("a right click in a web view is the page's", async () => {
  const app = await open("./ContextClick.tsx");
  await app.rightClick("id:page");
  await app.wait(500);
  expect(app.texts().some((t) => t.includes("listener"))).toBe(false);
});

test("a right click opens a ContextMenu's system menu, which is chosen from", async () => {
  const app = await open("./ContextClick.tsx");
  await app.rightClick("id:note");
  await app.chooseMenuItem("Star");
  await app.waitFor("text:chose star");
});
