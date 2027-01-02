// Run with --target ios. A hold on a linked image opens the menu of its
// link, except where the app's view in it has the hold: one that listens to
// long presses, or a `ContextMenu`. It selects no text in any of them.
import { expect, open, test } from "nsh/test";

test("a hold on a linked image opens the menu of its link", async () => {
  const app = await open("./LinkedImage.tsx");
  await app.longPress("id:plain");
  await app.chooseMenuItem("Share link");
  await app.waitFor("text:Heard: share");
});

test("a hold on a view that listens to long presses opens no menu", async () => {
  const app = await open("./LinkedImage.tsx");
  await app.longPress("id:own");
  await app.waitFor("text:Heard: own");
  await app.wait(500);
  await expect(() => app.closeMenu()).rejects.toThrow("no context menu is open");
});

test("a hold on a context menu's trigger opens that menu alone", async () => {
  const app = await open("./LinkedImage.tsx");
  await app.longPress("id:menu");
  await app.waitFor("text:Save image");
  await app.wait(500);
  await expect(() => app.closeMenu()).rejects.toThrow("no context menu is open");
  await app.waitFor("text:Heard:");
});
