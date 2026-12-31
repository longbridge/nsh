// Run with --target android. An animated scroll goes to its target, not on
// to the end that the fling before it was heading for (#8865).
import { expect, open, test } from "nsh/test";

/** The number after `name:` on the page. */
const read = (app, name) => Number(app.texts().find((t) => t.startsWith(`${name}:`)).slice(name.length + 1));

test("an animated scroll after a fling stops at its target on a page that grew", async () => {
  const app = await open("./ScrollAfterFling.tsx");
  await app.waitFor("id:page");
  await app.wait(400);
  await app.drag("id:page", { y: -150 });
  await app.wait(1500);
  // The fling came to rest before the page's end, at 600.
  const rest = read(app, "y");
  expect(rest > 50 && rest < 590).toBe(true);
  await app.press("id:grow");
  await app.wait(300);
  await app.press("id:go");
  await app.wait(1500);
  expect(read(app, "y")).toBe(900);
  expect(read(app, "farthest")).toBe(900);
});
