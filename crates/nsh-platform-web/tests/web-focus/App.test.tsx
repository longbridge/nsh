// `ref.focus()` on a web view gives its page the keyboard, as on macOS and
// Windows. In Chrome only: headless runs show no page. Run with
// `nsh test crates/nsh-platform-web/tests/web-focus --target web`.
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

/** The app with its pages loaded and the keyboard in its own field. */
async function typingInTheField(): Promise<App> {
  const app = await open("./App.tsx");
  await app.waitFor("Page: xy", { timeout: 10_000 });
  await app.waitFor("Others: xy", { timeout: 10_000 });
  await app.type("id:field", "a");
  await app.waitFor("Field: a");
  return app;
}

test("focus() on a web view gives its page the keyboard, blur() takes it back", async () => {
  const app = await typingInTheField();
  await app.press("Focus page");
  await app.keyboard.press("z");
  await app.waitFor("Page: xzy");
  await app.press("Blur page");
  await app.keyboard.press("q");
  await app.wait(300);
  expect(app.shows("Page: xzy")).toBe(true);
  expect(app.shows("Field: a")).toBe(true);
});

test("a web view kept out of the focus, or disabled, does not take the keyboard", async () => {
  const app = await typingInTheField();
  for (const name of ["Focus kept out", "Focus disabled"]) {
    await app.press(name);
    await app.keyboard.press("z");
    await app.wait(300);
    expect(app.shows("Others: xy")).toBe(true);
  }
});

test("a page that is still loading takes the keyboard once it is there", async () => {
  const app = await typingInTheField();
  await app.press("Open page");
  await app.waitFor("Opened: xy", { timeout: 10_000 });
  await app.keyboard.press("z");
  await app.waitFor("Opened: xzy");
});

test("the page of a new source has the keyboard the one before it had", async () => {
  const app = await typingInTheField();
  await app.press("Open page");
  await app.waitFor("Opened: xy", { timeout: 10_000 });
  await app.press("Change page");
  await app.waitFor("Opened: uv", { timeout: 10_000 });
  await app.keyboard.press("z");
  await app.waitFor("Opened: uzv");
  await app.press("Reload page");
  await app.waitFor("Opened: uv", { timeout: 10_000 });
  await app.keyboard.press("z");
  await app.waitFor("Opened: uzv");
  await app.press("Change page twice");
  await app.waitFor("Opened: op", { timeout: 10_000 });
  await app.keyboard.press("z");
  await app.waitFor("Opened: ozp");
  // The keyboard is in the app's field as the source changes.
  await app.type("id:field", "b");
  await app.press("Change and focus page");
  await app.waitFor("Opened: st", { timeout: 10_000 });
  await app.keyboard.press("z");
  await app.waitFor("Opened: szt");
});
