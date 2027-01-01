// Where the keyboard focus goes as a dialog closes that opened with nothing
// focused. A control takes no focus from the mouse, so the press that opened
// the dialog names it.
import { expect, open, test } from "nsh/test";

const start = async () => {
  const app = await open("./DialogReturn.tsx", { width: 480, height: 480 });
  await app.waitFor("Focus: none");
  return app;
};
type App = Awaited<ReturnType<typeof start>>;
const close = async (app: App) => {
  await app.waitFor("Dialog");
  await app.keyboard.press("escape");
  await app.wait(600);
  expect(app.texts()).not.toContain("Dialog");
};

test("the button pressed to open a dialog has the focus as it closes", async () => {
  const app = await start();
  await app.press("id:open");
  expect(app.texts()).toContain("Focus: none");
  await close(app);
  expect(app.texts()).toContain("Focus: open");
  await app.keyboard.press("enter");
  await app.waitFor("Dialog");
});

test("a dialog a key opens gives no focus to a button pressed earlier", async () => {
  const app = await start();
  await app.press("id:other");
  await app.keyboard.press("mod+k");
  await close(app);
  expect(app.texts()).toContain("Focus: none");
});

test("a control that has the focus keeps it over the one pressed", async () => {
  const app = await start();
  await app.keyboard.press("tab");
  await app.waitFor("Focus: other");
  await app.press("id:open");
  await close(app);
  expect(app.texts()).toContain("Focus: other");
});
