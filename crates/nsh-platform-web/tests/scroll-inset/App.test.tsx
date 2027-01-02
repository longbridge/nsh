// Run with `nsh test crates/nsh-platform-web/tests/scroll-inset --target web`:
// `contentInset` on the web keeps room around the content in its layer and
// converts offsets between the core and the browser's scrollport.
import { type App, expect, open, test } from "nsh/test";

/** How far view `inner` is from the start of `outer` along `axis`. */
const from = (app: App, outer: string, inner: string, axis: "x" | "y") =>
  Math.round(app.layout(`id:${inner}`)![axis] - app.layout(`id:${outer}`)![axis]);

const start = () => open("./App.tsx", { width: 800, height: 700 });

for (const zooms of [false, true]) {
  test(`a ${zooms ? "zoomable " : ""}scroll view counts from the start of its content`, async () => {
    const app = await start();
    if (zooms) await app.press("id:zooms");
    // It starts before its content, in the room there.
    await app.waitFor("card=-104");
    expect(from(app, "card", "cover", "x")).toBe(104);
    await app.press("id:measure");
    await app.waitFor("measured=104");
    for (const x of [0, 56, -48]) {
      await app.press(`id:to ${x}`);
      await app.waitFor(`card=${x}`);
      expect(from(app, "card", "cover", "x")).toBe(0 - x);
      await app.press("id:measure");
      await app.waitFor(`measured=${0 - x}`);
    }
  });
}

test("snapping settles to the content start despite a leading contentInset", async () => {
  const app = await start();
  await app.waitFor("card=-104");
  expect(from(app, "card", "cover", "x")).toBe(104);
  await app.press("id:snaps");
  await app.waitFor("card=0");
  expect(from(app, "card", "cover", "x")).toBe(0);
});

test("a list between two bars ends above one and sticks its header below the other", async () => {
  const app = await start();
  await app.waitFor("list=-40");
  expect(from(app, "list", "row 0", "y")).toBe(40);
  await app.press("id:fifth");
  await app.waitFor("list=240");
  expect(from(app, "list", "row 5", "y")).toBe(0);
  await app.press("id:end");
  await app.waitFor("list=688");
  expect(from(app, "list", "row 19", "y")).toBe(304 - 32 - 48);
  expect(from(app, "list", "row 0", "y")).toBe(40);
  // The rows move down with a taller bar.
  await app.press("id:bar");
  await app.waitFor("list=632");
  expect(from(app, "list", "row 0", "y")).toBe(96);
});

test("a title hidden by scrolling settles when the room before the content grows", async () => {
  const app = await start();
  await app.press("id:titled");
  await app.press("id:end");
  await app.waitFor("list=688");
  expect(from(app, "list", "row 0", "y")).toBe(0);
  // The rows move down by 56, which brings as much of the title back, then settles.
  await app.press("id:bar");
  await app.waitFor("list=632");
  await app.wait(400);
  expect(from(app, "list", "row 0", "y")).toBe(0);
});

test("reveal with nearest keeps a target clear of contentInset on both ends", async () => {
  const app = await start();
  await app.waitFor("box=-40");
  expect(from(app, "box", "box-top", "y")).toBe(40);
  await app.press("id:reveal-down");
  await app.waitFor("box=96");
  expect(from(app, "box", "box-mid", "y")).toBe(240 - 48 - 48);
  await app.press("id:reveal-up");
  await app.waitFor("box=-40");
  expect(from(app, "box", "box-top", "y")).toBe(40);
});
