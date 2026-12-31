// The keys that go back close an open popover before what it is on, in a window of the app's own too
// (`nsh test crates/nsh-platform-macos/tests/host/BackOverlay.test.tsx --target macos`; also linux and windows).
import { expect, open, test } from "nsh/test";

test("back closes a popover, the dialog it is in, then the page", async () => {
  const app = await open("./BackOverlay.tsx");
  const back = () => app.keyboard.press("alt+left");
  await app.press("Open page");
  await app.press("Open page popover");
  await app.waitFor("In page popover");
  await back();
  await app.waitFor("In page popover", { state: "gone" });
  expect(app.shows("Open dialog")).toBe(true);

  await app.press("Open dialog");
  await app.press("Open dialog popover");
  await app.waitFor("In dialog popover");
  await back();
  await app.waitFor("In dialog popover", { state: "gone" });
  expect(app.shows("Open dialog popover")).toBe(true);

  await back();
  await app.waitFor("Open dialog popover", { state: "gone" });
  await back();
  await app.waitFor("Open page");
});
