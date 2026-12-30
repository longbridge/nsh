// `onDialog` answers the app's dialog, not a page's sheet that shows too
// (`nsh test crates/nsh-platform-macos/tests/host --target macos`).
import { expect, open, test } from "nsh/test";

test("the app's dialog over a page's is the one the app hears", async () => {
  const app = await open("./WebDialogOver.tsx");
  await app.waitFor("text:heard: ready", { timeout: 20_000 });
  app.onDialog(() => "OK");
  await app.press("id:over");
  await app.wait(3000);
  expect(app.texts()).toContain("heard: ready app ok");
});
