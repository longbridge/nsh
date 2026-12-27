// UIKit regression: run this directory with `nsh test --target ios`.
// UIKit puts an animated push off while the stack's first page waits for its
// layout pass, and tells `didShow` of that page meanwhile, which read as the
// user going back from the pushed one (`StackHost::reconcile`).
import { expect, open, test } from "nsh/test";

test("a page pushed before the stack was drawn stays", async () => {
  const app = await open("./EarlyPush.tsx");
  await app.press("text:Start");
  await app.waitFor("text:page:second");
  // Longer than the push and the pop that followed it.
  await app.wait(1500);
  expect(app.shows("text:depth:2")).toBe(true);
  expect(app.shows("text:dismissed:0")).toBe(true);
  // The stack goes on as any other: a pop shows the first page.
  await app.press("text:Pop second");
  await app.waitFor("text:depth:1");
  await app.waitFor("text:page:root");
});
