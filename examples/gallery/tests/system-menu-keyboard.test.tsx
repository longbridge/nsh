// Run with --target ios, on a simulator with no hardware keyboard connected
// (I/O > Keyboard): a system menu opens while nothing is edited, and the
// software keyboard stays away, whether the surface's root or a focused view
// holds the hardware keys (#7850).
import { expect, open, test } from "nsh/test";

const FIXTURE = "./fixtures/system-menu-keyboard.tsx";

test("a menu button's menu brings no keyboard", async () => {
  const app = await open(FIXTURE);
  await app.press("Arrange");
  await app.wait(1000);
  expect(app.texts()).toContain("keyboard: down");
  await app.chooseMenuItem("By name");
  await app.waitFor("text:/^last: name/");
});

test("a focused view leaves the keyboard away under a menu", async () => {
  const app = await open(FIXTURE);
  await app.press("id:stop");
  await app.waitFor("text:/focused: true/");
  await app.press("Arrange");
  await app.wait(1000);
  expect(app.texts()).toContain("keyboard: down");
  await app.chooseMenuItem("By date");
  await app.waitFor("text:/^last: date/");
});

test("a held finger's context menu brings no keyboard", async () => {
  const app = await open(FIXTURE);
  await app.longPress("id:held");
  await app.wait(1000);
  expect(app.texts()).toContain("keyboard: down");
  await app.chooseMenuItem("By name");
  await app.waitFor("text:/^last: name/");
});

// Last: hardware keys may keep the simulator's software keyboard away.
test("shortcuts work with a menu closed again", async () => {
  const app = await open(FIXTURE);
  await app.keyboard.press("k");
  await app.waitFor("text:/shortcuts: 1/");
  await app.press("Arrange");
  await app.closeMenu();
  await app.keyboard.press("k");
  await app.waitFor("text:/shortcuts: 2/");
  await app.press("id:stop");
  await app.waitFor("text:/focused: true/");
  await app.press("Arrange");
  await app.chooseMenuItem("By name");
  await app.waitFor("text:/^last: name/");
  await app.keyboard.press("k");
  await app.waitFor("text:/shortcuts: 3/");
});
