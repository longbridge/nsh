// Run with --target android: what a tap outside a selectable view does to the text selected in it.
import { type App, open, test } from "nsh/test";

async function select(): Promise<App> {
  const app = await open("./SelectionPress.tsx");
  await app.longPress("id:area");
  await app.waitFor("text:Selected: Marigold");
  return app;
}

/** A finger down and up on the middle of `id`, which `press` allows only on what hears presses. */
async function tap(app: App, id: string) {
  await app.drag(`id:${id}`, { x: 0, y: 0 });
}

test("a tap on a control outside keeps the selection for its action", async () => {
  const app = await select();
  for (const id of ["reply", "button", "link", "beside", "menu"]) {
    await tap(app, id);
    await app.waitFor(`text:Acted: ${id}=Marigold`);
    await app.wait(300);
    await app.waitFor("text:Selected: Marigold");
  }
});

for (const id of ["blank", "hold", "hint", "touches", "slider", "input"]) {
  test(`a tap on "${id}" ends it`, async () => {
    const app = await select();
    await tap(app, id);
    await app.waitFor("text:Selected: ");
  });
}

test("a field its action focuses ends it", async () => {
  const app = await select();
  await tap(app, "compose");
  await app.waitFor("text:Acted: compose=Marigold");
  await app.waitFor("text:Selected: ");
});

test("a tap on a system control keeps it", async () => {
  const app = await select();
  await tap(app, "system");
  await app.wait(300);
  await app.waitFor("text:Selected: Marigold");
});
