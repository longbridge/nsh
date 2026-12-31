// A dialog gives the keyboard back to the web view's page that had it
// (`nsh test crates/nsh-platform-macos/tests/host --target macos`).
import { type App, open, test } from "nsh/test";

async function start() {
  const app = await open("./WebDialog.tsx");
  await app.waitFor("Loaded: 3", { timeout: 10_000 });
  return app;
}

/** "d" opens the dialog, whose field takes a key, and `close` closes it. */
async function throughDialog(app: App, close: (app: App) => Promise<void>) {
  await app.keyboard.press("d");
  await app.waitFor("id:done");
  // The dialog has the keyboard meanwhile.
  await app.type("id:field", "a");
  await app.waitFor("Field: [a]");
  await close(app);
  await app.waitFor("id:done", { state: "gone" });
}

/** Page `name` has the keyboard before the dialog and after it. */
async function typesAgain(name: string, close: (app: App) => Promise<void>) {
  const app = await start();
  await app.press(`id:${name}`);
  await throughDialog(app, close);
  await app.keyboard.press("b");
  await app.waitFor(`Typed: [${name}:d ${name}:b ]`);
  // The focus came, left for the dialog and came back, each once.
  if (name === "focusable") await app.waitFor("Focus: [+-+]");
}

for (const name of ["pressable", "focusable", "plain"]) {
  test(`a page (${name}) has the keyboard again once a dialog over it closes`, () =>
    typesAgain(name, (app) => app.press("id:done")));
}

test("a page has the keyboard again once Escape closes a dialog over it", () =>
  typesAgain("pressable", (app) => app.keyboard.press("Escape")));

test("a focusable web view that had the focus itself has it again, not its page", async () => {
  const app = await start();
  // Tab goes from the view around it to the web view, and only then into
  // the page.
  await app.press("id:around");
  await app.keyboard.press("Tab");
  await throughDialog(app, (app) => app.press("id:done"));
  await app.keyboard.press("b");
  await app.waitFor("Keys: [Tab d b ]");
  await app.keyboard.press("Tab");
  await app.keyboard.press("c");
  await app.waitFor("Typed: [focusable:c ]");
});
