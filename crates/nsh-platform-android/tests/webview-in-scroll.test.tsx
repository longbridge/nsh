// Run with --target android: a web view with `scrollable={false}` gives the `Scroll` around it the drags its page
// leaves unused, as on iOS, and keeps the ones the page uses.
import { open, test } from "nsh/test";

for (const name of ["plain", "tall", "nested"]) {
  test(`a drag over a ${name} page that does not scroll scrolls the Scroll around it`, async () => {
    const app = await open("./WebViewInScroll.tsx");
    await app.waitFor(`text:${name} ready`);
    await app.drag(`id:${name}`, { x: 0, y: -140 });
    await app.waitFor("text:offset moved");
  });
}

test("a drag over a scrollable element in the page scrolls it, not the Scroll", async () => {
  const app = await open("./WebViewInScroll.tsx");
  await app.waitFor("text:inner ready");
  await app.drag("id:inner", { x: 0, y: -140 });
  await app.waitFor("text:inner scrolled");
  await app.waitFor("text:offset still");
});

test("a drag the page's touch handlers cancel stays with the page", async () => {
  const app = await open("./WebViewInScroll.tsx");
  await app.waitFor("text:handled ready");
  await app.drag("id:handled", { x: 0, y: -140 });
  await app.waitFor("text:handled moved");
  await app.waitFor("text:offset still");
});
