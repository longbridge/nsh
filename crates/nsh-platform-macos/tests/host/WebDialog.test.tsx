// A dialog gives the keyboard back to the web view's page that had it
// (`nsh test crates/nsh-platform-macos/tests/host --target macos`).
import { type App, open, test } from "nsh/test";

/** Page `name` opens the dialog, whose field takes a key; `close` closes it. */
async function typesAgain(name: string, close: (app: App) => Promise<void>) {
  const app = await open("./WebDialog.tsx");
  await app.waitFor("Loaded: 3", { timeout: 10_000 });
  await app.press(`id:${name}`);
  await app.keyboard.press("d");
  await app.waitFor("id:done");
  // The dialog has the keyboard meanwhile.
  await app.type("id:field", "a");
  await app.waitFor("Field: [a]");
  await close(app);
  await app.waitFor("id:done", { state: "gone" });
  await app.keyboard.press("b");
  await app.waitFor(`Typed: [${name}:d ${name}:b ]`);
}

for (const name of ["pressable", "focusable", "plain"]) {
  test(`a page (${name}) has the keyboard again once a dialog over it closes`, () =>
    typesAgain(name, (app) => app.press("id:done")));
}

test("a page has the keyboard again once Escape closes a dialog over it", () =>
  typesAgain("pressable", (app) => app.keyboard.press("Escape")));
