// Run with --target android. A page that leaves its stack hears its transition
// end once it has gone. The app deletes a page it pops, what is in it first, in
// the next collection, at once after 5 s without one (a Rust app: in the batch
// that takes the page out): the page went then, and the end reached nobody. The
// back button's told the app before the page had gone, and the app took it out
// then.
import { expect, open, test } from "nsh/test";

for (const [page, at] of [["default", ""], ["fade", ""], ["none", " at once"], ["iris", ""]]) {
  test(`${page}: a page the app pops hears its transition end once it has gone`, async () => {
    const app = await open("./NavTransition.tsx");
    await app.press(`text:Open ${page}`);
    await app.waitFor(`text:heard:comes,there${at}`);
    await app.press("text:Pop");
    await app.waitFor("text:depth:1");
    await app.waitFor(`text:heard:comes,there${at},goes,gone${at}`);
  });

  test(`${page}: a page the back button pops hears it before it is dismissed`, async () => {
    const app = await open("./NavTransition.tsx");
    await app.press(`text:Open ${page}`);
    await app.waitFor(`text:heard:comes,there${at}`);
    await app.back();
    await app.waitFor("text:depth:1");
    const heard = `text:heard:comes,there${at},goes,gone${at},dismissed`;
    await app.waitFor(heard);
    await app.wait(500);
    expect(app.shows(heard)).toBe(true);
  });
}

for (const page of ["default", "iris"]) {
  test(`${page}: a page popped after a long look goes as slowly`, async () => {
    const app = await open("./NavTransition.tsx");
    await app.press(`text:Open ${page}`);
    await app.waitFor("text:heard:comes,there");
    await app.wait(5500);
    await app.press("text:Pop");
    await app.waitFor("text:heard:comes,there,goes,gone");
  });
}

test("a page goes with the animation set as it is popped", async () => {
  const app = await open("./NavTransition.tsx");
  await app.press("text:Open default");
  await app.waitFor("text:heard:comes,there");
  await app.press("text:Cut");
  await app.waitFor("text:heard:comes,there,goes,gone at once");
});

test("a touch where a shader draws the pages is for no one", async () => {
  const app = await open("./NavTransition.tsx");
  await app.press("text:Open slow");
  await app.waitFor("text:heard:comes,there");
  await app.back();
  // Half way: a step waits 2 s for what moves. The list, not to be seen yet, has a button there, and the view around
  // the stack hears presses.
  await app.press("id:app", { position: { x: 100, y: 240 } });
  await app.waitFor("text:heard:comes,there,goes,gone,dismissed");
  expect(app.shows("text:depth:1")).toBe(true);
});

for (const by of ["Back", "a key", "a wheel"]) {
  test(`${by} while a page goes is for the page below`, async () => {
    const app = await open("./NavTransition.tsx");
    await app.press("text:Open asks");
    await app.press("text:Over");
    await app.waitFor("text:heard:comes,there,comes,there");
    await app.back();
    // Half way, as above. The app pops the page below, not the one that goes once more.
    if (by === "Back") await app.back();
    else if (by === "a key") await app.keyboard.press("F1");
    else await app.wheel("id:bar", { y: 64 });
    await app.waitFor("text:depth:1");
  });
}

test("a page popped before it has come in hears the end of both", async () => {
  const app = await open("./NavTransition.tsx");
  // The way back is as short as the way it had come.
  const heard = () => app.texts().find((text) => text.startsWith("heard:"))?.replaceAll(" at once", "");
  await app.press("text:Glance");
  await app.waitUntil(() => heard() === "heard:comes,there,goes,gone");
  await app.wait(500);
  expect(heard()).toBe("heard:comes,there,goes,gone");
  expect(app.shows("text:depth:1")).toBe(true);
});
