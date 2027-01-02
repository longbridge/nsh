// Run with --target android. A view that a translation moves out of its
// parent covers what it shows over, and nothing else: a button between the
// parent and the moved view is pressed, though the parent's area holds it.
import { expect, open, test } from "nsh/test";

test("a moved view covers a button only where it shows", async () => {
  const app = await open("./MovedArea.tsx");
  await app.waitFor("Pressed: none");
  await app.drag("id:over", { x: 0, y: 0 });
  await app.wait(300);
  expect(app.shows("Pressed: none")).toBe(true);
  for (const row of ["past", "clipped", "faded", "faded parent"]) {
    await app.drag(`id:${row}-button`, { x: 0, y: 0 });
    await app.waitFor(`Pressed: ${row}`);
  }
});
