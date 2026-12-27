// The keys that scroll go where a wheel would: at the end of a page, Page Down
// does not move the row under the pointer sideways instead, and Left moves a
// right-to-left list towards what is on its left.
import { open, test } from "nsh/test";

test("vertical keys scroll the page, never the rows in it", async () => {
  const app = await open("./KeyScroll.tsx", { width: 360, height: 320 });
  await app.hover("id:page");
  await app.keyboard.press("end");
  await app.waitFor("down 640, across 0");
  await app.keyboard.press("pagedown");
  await app.keyboard.press("pageup");
  await app.waitFor("down 360, across 0");
  // Along its own axis the row moves.
  await app.keyboard.press("right");
  await app.waitFor("down 360, across 40");
});

test("Left and Right move a right-to-left list the way they point", async () => {
  const app = await open("./KeyList.tsx", { width: 360, height: 320 });
  await app.hover("id:list");
  await app.keyboard.press("left");
  await app.waitFor("at 40");
  await app.keyboard.press("right");
  await app.waitFor("at 0");
});
