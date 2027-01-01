// Run with --target android: until its page paints, a WebView fills what it may draw on with its own color, which is
// its box and not the rest of the window (`WebBox.setClipChildren`).
import { expect, open, test } from "nsh/test";
import { middles } from "./pixels";

test("a web view covers nothing around it before its page paints", async () => {
  const app = await open("./WebViewFirstFrame.tsx");
  await app.press("id:load");
  await app.waitFor("text:loading");
  await new Promise((resolve) => setTimeout(resolve, 1500));
  const [above, web, below] = await middles(app, ["above", "web", "below"]);
  expect(above).toEqual([0, 255, 0]);
  expect(below).toEqual([0, 255, 0]);
  // The page has not painted: this is the WebView's own color.
  expect(web).not.toEqual([0, 0, 255]);
});
