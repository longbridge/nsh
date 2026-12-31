// iOS takes the keyboard's suggestion bar away under an open menu and brings
// it back after: a menu button above the keyboard stays by its menu (#9195).
// It leaves the bar in place under a menu a test's touch opened, so the app
// takes it away itself. It needs the software keyboard: turn the simulator's
// hardware keyboard off.
import { expect, open, test } from "nsh/test";

test("a menu button above the keyboard stays by its open menu", async () => {
  const app = await open("./MenuAbove.tsx");
  await app.drag("id:field", { x: 0, y: 0 });
  await app.wait(1200);
  const heard = () => app.texts().find((text) => text.startsWith("heights:"));
  expect(heard()).toMatch(/ [1-9]\d*$/);
  const before = { heard: heard(), y: app.layout("id:add")!.y };
  await app.press("id:arm");
  await app.press("id:add");
  await app.waitFor("text:bar:false");
  await app.wait(1500);
  expect(heard()).toBe(before.heard);
  expect(app.layout("id:add")!.y).toBe(before.y);
  await app.chooseMenuItem("One");
  await app.waitFor("text:picked:one");
  // The bar is still gone: the app hears of the lower keyboard now.
  await app.wait(1500);
  expect(app.layout("id:add")!.y).toBeGreaterThan(before.y);
});
