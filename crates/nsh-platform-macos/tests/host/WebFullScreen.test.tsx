// `element.requestFullscreen` works in every web view, also in the one the
// platform makes ahead at an idle moment
// (`nsh test crates/nsh-platform-macos/tests/host --target macos`).
import { open, test } from "nsh/test";

test("a page may take the screen in every web view", async () => {
  const app = await open("./WebFullScreen.tsx");
  await app.waitFor("Page 1: true", { timeout: 10_000 });
  for (const page of [2, 3]) {
    await app.wait(1000);
    await app.press("Next page");
    await app.waitFor(`Page ${page}: true`, { timeout: 10_000 });
  }
});
