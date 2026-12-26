// Run with --target android: only the page itself posts to `onMessage`, from its first script on, and its frames do not
// (`WebBox.bridge`).
import { open, test } from "nsh/test";

test("a frame of the page cannot post to the app", async () => {
  const app = await open("./WebViewFrames.tsx");
  await app.waitFor("text:first, 42, frame: undefined, token: false");
  // The next page has the bridge too, and so has a page loaded again.
  await app.press("id:next");
  await app.waitFor("text:first, 42, frame: undefined, token: false, next page");
  await app.press("id:reload");
  await app.waitFor("text:first, 42, frame: undefined, token: false, next page, next page");
});

test("a page already shown is heard once the app listens, and its frame is not", async () => {
  const app = await open("./WebViewLateMessage.tsx");
  await app.waitFor("text:shown");
  await app.press("id:listen");
  await app.waitFor("text:heard: the page");
});
