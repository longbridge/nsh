// Run with --target android: `scrollable={false}` leaves a page the size it has in a browser, whichever of its elements
// has an `overflow`, and holds a body that scrolls by itself too.
import { open, test } from "nsh/test";

const SIZES = {
  plain: "800 × 900",
  "body scrolls": "800 × 900",
  // This page's body is a box of its own in a browser too.
  "both scroll": "200 × 80",
  "html scrolls": "800 × 900",
  "own sheets": "800 × 900",
};

test("a page the user cannot scroll keeps its size and stays where it is", async () => {
  const app = await open("./WebViewUnscrollable.tsx");
  for (const [name, size] of Object.entries(SIZES)) await app.waitFor(`text:${name}: ${size}`);
  for (const name of Object.keys(SIZES)) {
    await app.drag(`id:${name}`, { x: 0, y: -60 });
    await app.waitFor(`text:${name}: stayed`);
  }
});
