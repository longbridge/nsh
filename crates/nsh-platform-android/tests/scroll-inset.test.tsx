// Run with --target android: `contentInset` is a padding of its scroll views, which count from before that room.
import { type App, expect, open, test } from "nsh/test";

/** How far view `inner` is from the start of `outer` along `axis`. */
const from = (app: App, outer: string, inner: string, axis: "x" | "y") =>
  Math.round(app.layout(`id:${inner}`)![axis] - app.layout(`id:${outer}`)![axis]);

for (const zooms of [false, true]) {
  test(`a ${zooms ? "zoomable " : ""}scroll view counts from the start of its content`, async () => {
    const app = await open("./ScrollInset.tsx");
    if (zooms) await app.press("id:zooms");
    // It starts before its content, in the room there.
    await app.waitFor("card=-104");
    expect(from(app, "card", "cover", "x")).toBe(104);
    for (const x of [0, 56, -48]) {
      await app.press(`id:to ${x}`);
      await app.waitFor(`card=${x}`);
      expect(from(app, "card", "cover", "x")).toBe(0 - x);
    }
  });
}

test("a scroll view let go in the room before its content snaps to the content", async () => {
  const app = await open("./ScrollInset.tsx");
  await app.dragAndHold("id:card", { x: -60, y: 0 });
  await app.wait(200);
  await app.drop();
  await app.waitFor("card=0");
  expect(from(app, "card", "cover", "x")).toBe(0);
});

test("a list between two bars ends above one and sticks its header below the other", async () => {
  const app = await open("./ScrollInset.tsx");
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

test("a title hidden by scrolling is not left halfway when the room before the content grows", async () => {
  const app = await open("./ScrollInset.tsx");
  await app.press("id:titled");
  await app.press("id:end");
  await app.waitFor("list=688");
  expect(from(app, "list", "row 0", "y")).toBe(0);
  // The rows move down by 56, which brings as much of the title back.
  await app.press("id:bar");
  await app.waitFor("list=632");
  await app.wait(400);
  expect(from(app, "list", "row 0", "y")).toBe(0);
});

test("a title comes back with a list that a finger holds, and hides once the finger lifts", async () => {
  const app = await open("./ScrollInset.tsx");
  await app.press("id:titled");
  await app.press("id:bar in a drag");
  await app.dragAndHold("id:list", { x: 0, y: -250 });
  expect(from(app, "list", "row 0", "y")).toBe(0);
  // A second later the rows move down by 56 under the finger, and the title with them.
  await app.wait(1500);
  expect(from(app, "list", "row 0", "y")).toBe(56);
  await app.drop();
  await app.wait(400);
  expect(from(app, "list", "row 0", "y")).toBe(0);
});
