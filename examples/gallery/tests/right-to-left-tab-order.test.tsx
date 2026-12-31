// Tab goes through a row that is laid out right to left from its first item,
// the one furthest right, to its last, in an app and on a desktop that go
// left to right; the cells of a list that is not mirrored go from the left,
// where they are. GTK and AppKit order Tab by a view's direction, which the
// platform has to give them.
import { expect, open, test } from "nsh/test";

const stops =
  "first P1 P2 P3 R1 R2 R3 M1 M2 M3 G1a G1b G2a G2b G3a G3b G4a G4b H1a H1b H2a H2b last".split(" ");

test("Tab follows a right-to-left row from its right", async () => {
  const app = await open("./fixtures/right-to-left-tab-order.tsx", { platform: "macos", width: 400, height: 420 });
  await app.waitFor("text:H2b");
  for (const _ of stops) await app.keyboard.press("tab");
  const there = `focus ${stops.join(" ")}`;
  await app.waitFor(`text:${there}`);
  for (const _ of stops.slice(1)) await app.keyboard.press("shift+tab");
  const back = stops.slice(0, -1).reverse().join(" ");
  await app.waitFor(`text:${there} ${back}`);
  expect(app.shows(`text:${there} ${back}`)).toBe(true);
});
