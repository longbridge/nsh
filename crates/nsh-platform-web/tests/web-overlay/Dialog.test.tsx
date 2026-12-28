import { expect, open, test } from "nsh/test";

test("the app's own Escape binding goes before a dialog closing, in its web view too", async () => {
  const app = await open("./Dialog.tsx");
  await app.press("Open form");
  await app.waitFor("Page: ready", { timeout: 10_000 });
  await app.press("id:page", { position: { x: 40, y: 40 } });
  await app.keyboard.press("a");
  await app.waitFor("Page: a");
  await app.keyboard.press("escape");
  await app.waitFor("text:/asked=1$/");
  expect(app.shows("Dialog: open=true asked=1")).toBe(true);
});

test("a page under a dialog cannot close it", async () => {
  const app = await open("./Dialog.tsx");
  await app.press("Forge");
  await app.waitFor("text:/^Under: forged/", { timeout: 10_000 });
  await app.press("Open form");
  await app.waitFor("Page: ready", { timeout: 10_000 });
  await app.wait(1000);
  expect(app.shows("Dialog: open=true asked=0")).toBe(true);
});
