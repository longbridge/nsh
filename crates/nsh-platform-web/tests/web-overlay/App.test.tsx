// A menu open over a web view closes on an Escape and on a press in the
// view's page, whose events the app gets none of. In Chrome only: headless
// runs show no page. Run with
// `nsh test crates/nsh-platform-web/tests/web-overlay --target web`.
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

/** A real click in the page's textarea. */
const pressPage = (app: App) => app.press("id:page", { position: { x: 40, y: 30 } });

async function openMenu(app: App, closes: number) {
  await app.press("Actions");
  await app.waitFor(`Menu: open=true closes=${closes}`);
}

test("with the keyboard in the page, Escape and a press in it close the menu", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Page: text= escapes=0 downs=0", { timeout: 10_000 });
  await pressPage(app);
  for (const key of ["a", "b", "left"]) await app.keyboard.press(key);
  await app.waitFor("Page: text=ab escapes=0 downs=1");

  await openMenu(app, 0);
  await app.keyboard.press("escape");
  await app.waitFor("Menu: open=false closes=1");
  // The focus and the caret stayed where they were, and the Escape was the menu's.
  await app.keyboard.press("c");
  await app.waitFor("Page: text=acb escapes=0 downs=1");

  await openMenu(app, 1);
  await pressPage(app);
  await app.waitFor("Menu: open=false closes=2");
  await app.waitFor("Page: text=acb escapes=0 downs=2");

  // With nothing open, Escape is the page's.
  await app.keyboard.press("escape");
  await app.waitFor("Page: text=acb escapes=1 downs=2");
});

test("with the keyboard in the app, a press in the page closes the menu once", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Page: text= escapes=0 downs=0", { timeout: 10_000 });
  await app.type("id:field", "a");
  await app.waitFor("Field: a");
  await openMenu(app, 0);
  await pressPage(app);
  await app.waitFor("Menu: open=false closes=1");
  await app.waitFor("Page: text= escapes=0 downs=1");
  await app.wait(300);
  expect(app.shows("Menu: open=false closes=1")).toBe(true);
});

test("a press in a page that reports nothing closes the menu, the app focusing the page does not", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Page: text= escapes=0 downs=0", { timeout: 10_000 });
  await app.type("id:field", "a");
  await openMenu(app, 0);
  await app.press("id:silent", { position: { x: 40, y: 30 } });
  await app.waitFor("Menu: open=false closes=1");

  await app.type("id:field", "b");
  await openMenu(app, 1);
  await app.press("Focus silent page");
  await app.wait(300);
  expect(app.shows("Menu: open=true closes=1")).toBe(true);
});

test("a press in a page closes the menu after a focus() the browser refused", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Page: text= escapes=0 downs=0", { timeout: 10_000 });
  await app.press("Open dialog");
  await app.waitFor("Dialog: true");
  await app.press("Focus under dialog");
  await app.keyboard.press("escape");
  await app.waitFor("Dialog: false");
  await openMenu(app, 0);
  await app.press("id:silent", { position: { x: 40, y: 30 } });
  await app.waitFor("Menu: open=false closes=1");
});
