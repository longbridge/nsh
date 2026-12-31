// The fingers go on moving after the page turned its scrolling off.
import { expect, open, test } from "nsh/test";

test("a drag ends when scrolling is turned off under the fingers", async () => {
  const app = await open("./ScrollOff.tsx", { width: 480, height: 400 });
  await app.scroll("id:page", 600);
  await app.waitFor("text:Heard: start end rest");
  await app.wait(200);
  expect(app.shows("text:Heard: start end rest")).toBe(true);
});
