// Run by run.py, which serves the pages: a form's POST stays within the web view's `allowNavigation` (`WebBox.Client`).
import { type App, expect, open, test } from "nsh/test";

const refused = "ERR_ACCESS_DENIED http://10.0.2.2:8788/landed";
const heard = (app: App) => app.texts().at(-1)!.split(" | ");
const hears = (app: App, line: string) => app.waitUntil(() => heard(app).includes(line), { timeout: 10000 });

async function shows(name: string): Promise<App> {
  const app = await open("./App.tsx");
  await app.press(`id:${name}`);
  return app;
}

for (const name of ["page", "blank", "own-frame", "other-frame"]) {
  test(`${name}: a POST to a site that is not granted is refused, and the page stays`, async () => {
    const app = await shows(name);
    // A frame of another site may only aim at the top, and a page only open another, as the user presses.
    if (name === "blank" || name === "other-frame") {
      await hears(app, `loaded http://127.0.0.1:8788/${name}`);
      await new Promise((done) => setTimeout(done, 1000));
      await app.press("id:press");
    }
    await hears(app, refused);
    await app.press("id:ask");
    await hears(app, "here");
    expect(heard(app)).not.toContain("landed at 10.0.2.2");
  });
}

test("a POST to a granted site goes through", async () => {
  const app = await shows("granted");
  await hears(app, "landed at 127.0.0.1");
  await hears(app, "loaded http://127.0.0.1:8788/landed");
});

test("a frame's own POST goes through", async () => {
  const app = await shows("in-frame");
  await hears(app, "frame landed at 10.0.2.2");
});

for (const name of ["sent-on", "sent-on-early"]) {
  test(`${name}: a granted site cannot send a POST on to one that is not`, async () => {
    const app = await shows(name);
    await hears(app, refused);
    // Time for the refused page to post, had it stayed.
    await new Promise((done) => setTimeout(done, 1000));
    expect(heard(app)).not.toContain("landed at 10.0.2.2");
  });
}

test("a page is heard after a POST that brought no other", async () => {
  const app = await shows("inline");
  await app.waitFor("text:/loaded/");
  await new Promise((done) => setTimeout(done, 1500));
  await app.press("id:ask");
  await hears(app, "here");
});
