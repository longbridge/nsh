// Run with --target ios. With `keyboardShouldPersistTaps="handled"`, a tap
// that something takes keeps the editing and the keyboard; a tap that
// nothing takes ends them. A view that only takes long presses takes no tap:
// a tap on it ends the editing, a long press on it keeps it. A touch held
// past the long-press delay is no tap, as with "never".
import { expect, open, test, type App } from "nsh/test";

/** The page with its field focused. */
async function editing(): Promise<App> {
  const app = await open("./HandledLongPress.tsx");
  await tap(app, "id:name");
  await app.waitFor("text:focus:name");
  await app.wait(800);
  return app;
}

/** A finger that lands on `target` and lifts without moving. */
const tap = (app: App, target: string) => app.drag(target, { x: 0, y: 0 });

/** The selector of a target: a view by its test id, or a span of the text. */
const at = (target: string) => (target.endsWith("-span") ? `id:para >> text:${target}` : `id:${target}`);

for (const target of ["long", "hold-span", "menu", "disabled", "responder", "blank"]) {
  test(`a tap on ${target} ends the editing`, async () => {
    const app = await editing();
    await tap(app, at(target));
    await app.waitFor("text:focus:none");
    await app.wait(300);
    expect(app.shows("text:presses:0 held:0")).toBe(true);
  });
}

for (const target of ["both", "outer", "inner", "tap-span"]) {
  test(`a tap on ${target} keeps the editing and presses`, async () => {
    const app = await editing();
    await tap(app, at(target));
    await app.waitFor("text:presses:1 held:0");
    await app.wait(500);
    expect(app.shows("text:focus:name")).toBe(true);
  });
}

for (const target of ["long", "both", "inner", "hold-span"]) {
  test(`a long press on ${target} keeps the editing`, async () => {
    const app = await editing();
    await app.longPress(at(target));
    await app.waitFor("text:presses:0 held:1");
    await app.wait(500);
    expect(app.shows("text:focus:name")).toBe(true);
  });
}

test("a long press on a context menu's trigger opens it", async () => {
  const app = await editing();
  await app.longPress("id:menu");
  await app.waitFor("text:menu-item");
});

test("a touch held on blank space is no tap and keeps the editing", async () => {
  const app = await editing();
  await app.drag("id:blank", { x: 0, y: 0 }, { hold: 900 });
  await app.wait(500);
  expect(app.shows("text:focus:name")).toBe(true);
});
