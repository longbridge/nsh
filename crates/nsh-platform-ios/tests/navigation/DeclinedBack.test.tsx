// Going back that the app hears and declines goes back as without it, once:
// VoiceOver's escape gesture reaches the app's listener, which returns false,
// and the core asks the window to go back (`Command::Back`). The header's
// back button and the edge swipe pop one page as before.
import { type App, expect, open, test } from "nsh/test";

async function third(app: App, listen = true) {
  if (listen) {
    await app.press("text:Listen");
    await app.waitFor("text:Listening");
  }
  await app.press("text:Push from 1");
  await app.waitFor("text:/^depth:2 /");
  await app.press("text:Push from 2");
  await app.waitFor("text:/^depth:3 /");
  await app.wait(800);
}

test("a back press the app declines pops one page", async () => {
  const app = await open("./DeclinedBack.tsx");
  await third(app);
  // With the app listening, VoiceOver's escape gesture on the surface.
  await app.back();
  await app.waitFor("text:depth:2 heard:1 hidden:2");
  await app.wait(800);
  expect(app.shows("text:depth:2 heard:1 hidden:2")).toBe(true);
  // The top page heard it once: the pop that follows is no second press.
  expect(app.shows("text:requests:1")).toBe(true);
});

test("the header's back button pops one page", async () => {
  const app = await open("./DeclinedBack.tsx");
  // Nothing listens at the root: `back` presses the header's back button.
  await third(app, false);
  await app.back();
  await app.waitFor("text:depth:2 heard:0 hidden:2");
  await app.wait(800);
  expect(app.shows("text:depth:2 heard:0 hidden:2")).toBe(true);
  expect(app.shows("text:requests:1")).toBe(true);
});

test("an edge swipe pops one page while the app listens", async () => {
  const app = await open("./DeclinedBack.tsx");
  await third(app);
  await app.drag("id:edge", { x: 300, y: 0 });
  await app.waitFor("text:depth:2 heard:0 hidden:2");
  await app.wait(800);
  expect(app.shows("text:depth:2 heard:0 hidden:2")).toBe(true);
});

test("a back press the app declines leaves a stack that is not shown alone", async () => {
  const app = await open("./DeclinedBack.tsx");
  await app.press("text:Hide a stack");
  await app.waitFor("text:Hiding a stack");
  await third(app);
  // The hidden stack is inside the shown one's top page, so it would be the
  // innermost were it counted.
  await app.back();
  await app.waitFor("text:depth:2 heard:1 hidden:2");
  await app.wait(800);
  expect(app.shows("text:depth:2 heard:1 hidden:2")).toBe(true);
});
