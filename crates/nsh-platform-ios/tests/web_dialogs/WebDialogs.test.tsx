// UIKit regression: run this directory with `nsh test --target ios` on an
// iPhone simulator. A page's `alert()`, `confirm()` and `prompt()` show the
// system's alert and the page waits for its answer; without one `confirm()`
// is `false` at once.
import { expect, open, test, type App } from "nsh/test";

async function start() {
  const app = await open("./App.tsx");
  await app.waitFor("text:heard: ready", { timeout: 20_000 });
  return app;
}

test("a page goes on with what the user answers", async () => {
  const app = await start();
  await app.press("alert");
  await app.wait(1000);
  expect(app.texts()).toContain("heard: ready");
  await app.press("id:under-ok");
  await app.waitFor("text:heard: ready closed");
  await app.press("confirm");
  await app.wait(1000);
  await app.press("id:under-ok");
  await app.waitFor("text:heard: ready closed true");
  await app.press("confirm");
  await app.wait(1000);
  await app.press("id:under-cancel");
  await app.waitFor("text:heard: ready closed true false");
});

test("a prompt gives the page its text", async () => {
  const app = await start();
  await app.press("prompt");
  // The keyboard comes up with it.
  await app.wait(2000);
  await app.press("id:prompt-ok");
  await app.waitFor("text:heard: ready Ann");
  await app.press("prompt");
  await app.wait(2000);
  await app.press("id:prompt-cancel");
  await app.waitFor("text:heard: ready Ann null");
});

test("a reload closes the alert", async () => {
  const app = await start();
  await app.press("reload");
  await app.waitFor("text:heard: ready still false");
  await app.wait(1000);
  // Nothing is over the app now.
  await app.press("id:under-ok");
  await app.waitFor("text:heard: ready still false missed");
});

test("the alert goes with its web view", async () => {
  const app = await start();
  await app.press("remove");
  await app.waitFor("text:removed");
  await app.waitFor("text:heard: ready still false");
  await app.wait(1000);
  // Nothing is over the app now.
  await app.press("id:under-ok");
  await app.waitFor("text:heard: ready still false missed");
});

test("a page in a web view made ahead shows its alert", async () => {
  const app = await start();
  await app.press("remove");
  await app.waitFor("text:heard: ready still false");
  // Long enough for the next web view to be ready (`SpareWeb`).
  await app.wait(1500);
  await app.press("show again");
  await app.waitFor("text:heard: ready still false ready", { timeout: 20_000 });
  await app.press("confirm");
  await app.wait(1000);
  expect(app.texts()).toContain("heard: ready still false ready");
  await app.press("id:under-ok");
  await app.waitFor("text:heard: ready still false ready true");
});

test("a page that keeps asking gives the app back", async () => {
  const app = await start();
  await app.press("on");
  let asked = 0;
  while (asked < 20 && !app.texts().includes("heard: ready done")) {
    await app.wait(700);
    await app.press("id:under-ok");
    asked++;
  }
  // The last answer lets the page finish; nothing asks after it.
  await app.waitFor("text:heard: ready done");
  expect(asked).toBeLessThan(13);
});

test("a page whose web view fades away shows none", async () => {
  const app = await start();
  await app.press("remove slowly");
  await app.waitFor("text:removed");
  // Cancelled at once: an alert would wait for the user.
  await app.waitFor("text:heard: ready later false", { timeout: 2000 });
});

test("the app's own alert over a page's answers first", async () => {
  const app = await start();
  app.onDialog(() => "Yes");
  await app.press("app over");
  await app.wait(3000);
  expect(app.texts()).toContain("heard: ready still app yes");
  await app.press("id:under-ok");
  await app.waitFor("text:heard: ready still app yes true");
});

test("the app's own alert shows also as a page's comes up", async () => {
  const app = await start();
  app.onDialog(() => "Yes");
  await app.press("both");
  await app.waitFor("text:heard: ready both app yes");
  await app.wait(1000);
  await app.press("id:under-ok");
  await app.waitFor("text:heard: ready both app yes true");
});

test("the app's own alert shows also as a page's goes", async () => {
  for (const goes of ["reload, ask", "remove, ask"]) {
    const app = await start();
    app.onDialog(() => "Yes");
    await app.press(goes);
    await app.wait(3000);
    expect(app.texts()).toContain("heard: ready still false app yes");
  }
});

test("an alert asked for as a sheet comes up shows over it", async () => {
  const app = await start();
  await app.press("under sheet");
  await app.waitFor("text:A sheet");
  await app.wait(1500);
  expect(app.texts()).toContain("heard: ready");
  await app.press("id:under-ok");
  await app.waitFor("text:heard: ready true");
});

test("a frame without an origin shows none", async () => {
  const app = await start();
  await app.press("frame");
  await app.waitFor("text:heard: ready frame false");
});

test("a page in a sheet keeps its alert as the app changes around it", async () => {
  const app = await start();
  await app.press("in sheet");
  await app.waitFor("text:sheet heard: ready ready", { timeout: 20_000 });
  await app.press("confirm in sheet");
  await app.waitFor("text:sheet heard: ready ready still");
  await app.waitFor("text:added in the sheet");
  await app.wait(1000);
  expect(app.texts()).toContain("sheet heard: ready ready still");
  await app.press("id:under-ok");
  await app.waitFor("text:sheet heard: ready ready still true");
});
