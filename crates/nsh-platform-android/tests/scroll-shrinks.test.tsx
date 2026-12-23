// Run with --target android: ScrollView clamps to the height it has while a layout animation shrinks it.
import { expect, open, test } from "nsh/test";

test("a list at its end stays there as its content and its height shrink together", async () => {
  const app = await open("./ScrollShrinks.tsx");
  await app.waitFor("end=0");
  await app.press("id:shrink");
  // Past the animation (200 ms): the list is at its end on the way too.
  await new Promise((resolve) => setTimeout(resolve, 800));
  expect(app.texts()).toContain("end=0");
});
