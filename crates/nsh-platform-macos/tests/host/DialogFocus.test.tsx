// A field a dialog covers takes no keyboard focus, as on the other desktops
// and the web: what the user types must not go into it.
import { expect, open, test } from "nsh/test";

async function dialog() {
  const app = await open("./DialogFocus.tsx", { width: 480, height: 480 });
  await app.press("id:open");
  return app;
}

for (const id of ["focus", "mount"]) {
  test(`a field under a dialog takes no keys (${id})`, async () => {
    const app = await dialog();
    await app.press(`id:${id}`);
    await app.wait(300);
    await app.keyboard.press("a");
    await app.wait(300);
    expect(app.texts()).toContain("page: ");
  });
}

for (const id of ["focus-close", "close-focus"]) {
  test(`the page's field takes the keys as the dialog closes (${id})`, async () => {
    const app = await dialog();
    await app.press(`id:${id}`);
    await app.wait(600);
    await app.keyboard.press("a");
    await app.waitFor("text:page: a");
  });
}

test("a field in an overlay the dialog opens takes the keys", async () => {
  const app = await dialog();
  await app.press("id:overlay");
  await app.wait(300);
  await app.keyboard.press("a");
  await app.waitFor("text:over: a");
});
