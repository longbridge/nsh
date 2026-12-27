// `ref.blur()` on a web view whose page has the keyboard
// (`nsh test crates/nsh-platform-macos/tests/host --target macos`).
import { expect, open, test } from "nsh/test";

test("blur() on a web view gives the keyboard back to the app", async () => {
  const app = await open("./WebBlur.tsx");
  await app.waitFor("Loaded: true", { timeout: 10_000 });
  await app.press("id:page");
  await app.keyboard.press("j");
  await app.waitFor("Page: [j]");
  expect(app.shows("App: []")).toBe(true);
  // The page has the app blur the web view.
  await app.keyboard.press("b");
  await app.waitFor("Page: [jb]");
  await app.keyboard.press("j");
  await app.waitFor("App: [j]");
  expect(app.shows("Page: [jb]")).toBe(true);
});
