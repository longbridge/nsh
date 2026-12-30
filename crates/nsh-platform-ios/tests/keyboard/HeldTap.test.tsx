// Run with --target ios: with `keyboardShouldPersistTaps="handled"`, a tap on
// what takes only long presses is handled by nothing and ends the editing
// (#9190). The long press itself, and a tap on a button, keep it.
import { expect, open, test, type App } from "nsh/test";

async function editing(): Promise<App> {
  const app = await open("./HeldTap.tsx");
  await tap(app, "id:field");
  await app.waitFor("text:focus:field");
  await app.wait(800);
  return app;
}

/** A finger that lands on `target` and lifts without moving. */
const tap = (app: App, target: string) => app.drag(target, { x: 0, y: 0 });

for (const id of ["held", "held-text"]) {
  test(`a tap on what takes only long presses ends the editing (${id})`, async () => {
    const app = await editing();
    await app.longPress(`id:${id}`);
    await app.waitFor("text:holds:1");
    await app.wait(500);
    expect(app.shows("text:focus:field")).toBe(true);
    await tap(app, `id:${id}`);
    await app.waitFor("text:focus:none");
    expect(app.shows("text:holds:1")).toBe(true);
  });
}

test("a tap on a button keeps the editing", async () => {
  const app = await editing();
  await tap(app, "id:button");
  await app.waitFor("text:presses:1");
  await app.wait(500);
  expect(app.shows("text:focus:field")).toBe(true);
});
