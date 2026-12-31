// The fingers may lift a frame or two before the content shows where they
// left it.
import { open, test } from "nsh/test";

test("a scroll view tells where the fingers left it as they lift", async () => {
  const app = await open("./ScrollLift.tsx", { width: 480, height: 400 });
  await app.scroll("id:row", 100);
  await app.waitFor("Row left at 100");
  await app.scroll("id:page", 100);
  await app.waitFor("Page left at 100, refreshed 0 times");
  // It refreshes from 358 points past the top.
  await app.scroll("id:page", -100 - 370);
  await app.waitFor("Page left at 0, refreshed 1 times");
});
