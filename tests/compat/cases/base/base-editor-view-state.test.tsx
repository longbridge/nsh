import { expect, open, test } from "nsh/test";

test("an Editor takes the folds and the line at the top with its text", async () => {
  const app = await open("./App.tsx");
  await app.press("id:case-base-editor-view-state");
  await app.press("id:measure");
  await app.waitFor("Top: 50 Folds: 52-60");
  await app.press("id:switch");
  await app.press("id:measure");
  await app.waitFor("Top: 20 Folds: 22-30");
  // The reader scrolls to line 30; a new text with other folds and no line at
  // the top: the scroll it is at, those folds, and no report of the old folds
  // on the new text.
  await app.press("id:reader");
  await app.wait(200);
  await app.press("id:switch-bare");
  await app.wait(300);
  await app.press("id:measure");
  await app.waitFor("Top: 30 Folds: 70-80");
  expect(app.texts()).toContain("Reports: 22-30 | none | 70-80");
  // A new text and its line at the top, in the app's own batch after an
  // await: the line is at the top.
  await app.press("id:reveal");
  await app.wait(300);
  await app.press("id:measure");
  await app.waitFor("Top: 90 Folds: 70-80");
  // Other folds and a line at the top in an update of their own, then a new
  // text that differs at its end without them: it keeps the scroll and the
  // folds the editor has.
  await app.press("id:stale");
  await app.wait(300);
  await app.press("id:measure");
  await app.waitFor("Top: 90 Folds: 70-80");
});
