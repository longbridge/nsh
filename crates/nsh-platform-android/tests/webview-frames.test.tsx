// Run with --target android: only the page itself posts to `onMessage`, from its first script on, and its frames do not
// (`WebBox.bridge`).
import { open, test } from "nsh/test";

test("a frame of the page cannot post to the app", async () => {
  const app = await open("./WebViewFrames.tsx");
  await app.waitFor("text:first, 42, frame: undefined, token: false");
});
