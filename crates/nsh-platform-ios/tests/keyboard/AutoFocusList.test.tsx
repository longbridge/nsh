// An `autoFocus` input that opens in view in a list row: the list stays
// where it is. UIKit scrolls to a field as it takes the focus, and in the
// middle of its batch the field still lay at the top of its row (#9182).
// The jump only shows with a hardware keyboard attached: with the software
// keyboard the list stays in place either way.
import { expect, open, test } from "nsh/test";

test("an autoFocus input opening in view leaves the list where it is", async () => {
  const app = await open("./AutoFocusList.tsx");
  await app.press("id:scroll");
  await app.waitFor("text:top:2000");
  await app.press("id:open");
  await app.waitFor("text:focused:true");
  await app.wait(700);
  expect(app.texts()).toContain("top:2000");
  await app.keyboard.press("a");
  await app.wait(200);
  expect(app.texts()).toContain("top:2000");
});
