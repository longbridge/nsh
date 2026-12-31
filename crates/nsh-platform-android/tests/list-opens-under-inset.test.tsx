// Run with --target android: a list with `contentInset` and `onLoadMoreAtStart` loads after a scroll, not as it opens.
// The platform tells where such a list opens, less than 0, which counted as the user's scroll.
import { expect, open, test } from "nsh/test";

test("a list that opens under an inset does not load at its start", async () => {
  const app = await open("./ListOpensUnderInset.tsx");
  await app.wait(600);
  expect(app.texts("id:loads")).toEqual(["loads 0"]);
  await app.scroll("id:list", 20);
  await app.waitFor("loads 1");
});
