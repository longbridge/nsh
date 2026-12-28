// #8700: AppKit's sheet opening animation delayed a regular alert's first
// frame. A regular alert must use its own app-modal loop; only an action
// sheet attaches to the main window. This asks the macOS backend how it
// actually presents the pending dialog, rather than reading the request's
// presentation field.
import { expect, open, test } from "nsh/test";

const FIXTURE = "./fixtures/alert-dialog-presentation.tsx";

// Opens the fixture, and whether it runs on a real platform: headless runs
// take `host.handlers`, which a real platform rejects
// (`ERR_NSH_TEST_UNSUPPORTED`); the fixture uses none.
async function launch() {
  try {
    const app = await open(FIXTURE, { host: { handlers: { unused: null } } });
    return { app, native: false };
  } catch (err) {
    if ((err as { code?: string }).code !== "ERR_NSH_TEST_UNSUPPORTED") throw err;
    return { app: await open(FIXTURE), native: true };
  }
}

async function presentationAfter(label: string) {
  const { app, native } = await launch();
  // The presentation is the macOS backend's; other targets do not report it.
  if (!native || !app.shows("Platform: macos")) return { checked: false, presentation: null };
  let presentation: string | null = null;
  app.onDialog(async () => {
    // `waiting` is the turn before the alert reaches AppKit.
    await app.waitUntil(() => app.dialogPresentation() !== "waiting");
    presentation = app.dialogPresentation();
    return "OK";
  });
  await app.press(`text:${label}`);
  await app.waitFor("text:answer: ok");
  return { checked: true, presentation };
}

test("a regular alert uses an app-modal loop, not a window sheet", async () => {
  const { checked, presentation } = await presentationAfter("Show alert");
  if (!checked) return;
  expect(presentation).toBe("alert");
});

test("an action sheet stays attached to the main window", async () => {
  const { checked, presentation } = await presentationAfter("Show action sheet");
  if (!checked) return;
  expect(presentation).toBe("sheet");
});
