// Run with --target ios: `ref.focus()` gives the page of a web view the
// hardware keyboard and `ref.blur()` takes it back; `focusable={false}` and
// `disabled`, the web view's or that of a view around it, keep it out.
import { expect, open, test } from "nsh/test";

/** The app, once its page has loaded. */
async function openPage() {
  const app = await open("./App.tsx");
  // WebKit's first page in a process that just started can take a while.
  await app.waitFor("text:on page:", { timeout: 30_000 });
  return app;
}

test("focus() and blur() move the hardware keyboard into the page and out", async () => {
  const app = await openPage();
  await app.press("id:focus");
  await app.waitFor("text:on focused:");
  await app.keyboard.press("a");
  await app.waitFor("text:on focused:a");
  await app.press("id:blur");
  await app.waitFor("text:on page:a");
  await app.keyboard.press("b");
  await app.wait(300);
  expect(app.texts()).toContain("on page:a");
  await app.press("id:focus");
  await app.waitFor("text:on focused:a");
  await app.keyboard.press("c");
  await app.waitFor("text:on focused:ac");
}, 60_000);

for (const mode of ["unfocusable", "disabled", "region"]) {
  test(`focus() on a web view that is ${mode} leaves the keyboard where it is`, async () => {
    const app = await openPage();
    await app.press(`id:${mode}`);
    await app.press("id:focus");
    await app.wait(300);
    await app.keyboard.press("a");
    await app.wait(300);
    expect(app.texts()).toContain(`${mode} page:`);
    // And takes it again once nothing keeps it out.
    await app.press("id:on");
    await app.press("id:focus");
    await app.waitFor("text:on focused:");
    await app.keyboard.press("b");
    await app.waitFor("text:on focused:b");
  }, 60_000);
}
