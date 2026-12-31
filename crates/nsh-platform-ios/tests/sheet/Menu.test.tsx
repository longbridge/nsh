// UIKit regression: run this directory with `nsh test --target ios`.
import { expect, open, test } from "nsh/test";

test("back closes a menu open in a system sheet, then the sheet", async () => {
  const app = await open("./Menu.tsx");
  await app.press("Open sheet");
  await app.press("Open menu");
  await app.waitFor("In menu");
  await app.back();
  await app.waitFor("In menu", { state: "gone" });
  expect(app.shows("Open menu")).toBe(true);
  await app.back();
  await app.waitFor("Open menu", { state: "gone" });
});
