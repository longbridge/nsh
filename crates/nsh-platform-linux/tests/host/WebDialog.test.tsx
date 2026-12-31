// A dialog gives the keyboard back to the web view's page that had it
// (`nsh test crates/nsh-platform-linux/tests/host --target linux`).
import { type App, open, test } from "nsh/test";

/** Page `name`, pressed or reached with Tab, opens the dialog, whose field
 * takes a key; `close` closes it, and one more key comes. */
async function throughDialog(name: string, close: (app: App) => Promise<void>) {
  const app = await open("./WebDialog.tsx");
  await app.waitFor("Loaded: 4", { timeout: 10_000 });
  if (name === "plain") await app.keyboard.press("Tab");
  else await app.press(`id:${name}`);
  await app.keyboard.press("d");
  await app.waitFor("id:done");
  // The dialog has the keyboard meanwhile.
  await app.type("id:field", "a");
  await app.waitFor("Field: [a]");
  await close(app);
  await app.waitFor("id:done", { state: "gone" });
  await app.keyboard.press("b");
  return app;
}

for (const name of ["plain", "pressable", "focusable"]) {
  test(`a page (${name}) has the keyboard again once a dialog over it closes`, async () => {
    const app = await throughDialog(name, (app) => app.press("id:done"));
    await app.waitFor(`Typed: [${name}:d ${name}:b ]`);
  });
}

test("a page has the keyboard again once Escape closes a dialog over it", async () => {
  const app = await throughDialog("pressable", (app) => app.keyboard.press("Escape"));
  await app.waitFor("Typed: [pressable:d pressable:b ]");
});

test("a page kept out of the focus does not get it from a closing dialog", async () => {
  const app = await throughDialog("unfocusable", (app) => app.press("id:done"));
  await app.wait(300);
  await app.waitFor("Typed: [unfocusable:d ]");
});
