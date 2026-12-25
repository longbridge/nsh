// Run with --target android. A file written again since its picture was
// decoded: the view that shows it next has the picture kept at once, and the
// new one as soon as the change is found, with a single `onLoad`.
import { expect, open, test } from "nsh/test";
import { middles } from "../pixels";

const red = [255, 0, 0], blue = [0, 0, 255];

test("an image view shows a file as it is now", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("loads=0 file=red");
  await app.press("id:show");
  await app.waitFor("loads=1 file=red");
  await app.wait(300);
  expect(await middles(app, ["picture"])).toEqual([red]);
  await app.press("id:show");
  await app.press("id:blue");
  await app.waitFor("loads=1 file=blue");
  await app.press("id:show");
  await app.waitFor("loads=2 file=blue");
  await app.wait(500);
  expect(await middles(app, ["picture"])).toEqual([blue]);
  expect(app.shows("loads=2 file=blue")).toBe(true);

  // Written back, then not written: each time what the file has now.
  await app.press("id:show");
  await app.press("id:red");
  await app.waitFor("loads=2 file=red");
  await app.press("id:show");
  await app.waitFor("loads=3 file=red");
  await app.wait(500);
  expect(await middles(app, ["picture"])).toEqual([red]);
  await app.press("id:show");
  await app.press("id:show");
  await app.waitFor("loads=4 file=red");
  expect(await middles(app, ["picture"])).toEqual([red]);
});
