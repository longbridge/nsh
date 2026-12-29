// Run with --target android: the GL renderer draws a WebView in a layer through a surface as large as what shows of it.
// Where nothing does, that surface cannot be made and the RenderThread crashes (`WebBox.setClipChildren`).
import { open, test } from "nsh/test";

for (const [where, what] of [
  ["empty", "of no height"],
  ["outside", "outside the window"],
  ["beside", "beside the part that changes"],
] as const) {
  test(`a web view ${what} is drawn in a half-transparent box`, async () => {
    const app = await open("./WebViewUnseen.tsx");
    await app.press(`id:${where}`);
    await app.waitFor("text:drawn", { timeout: 20_000 });
  });
}
