// Run with --target android. What listens only to `onLongPress` leaves the
// taps to the view around it, and its long press is its own: a long press of
// that view's does not come as well.
import { expect, open, test } from "nsh/test";

for (const id of ["view", "text", "clipped"]) {
  test(`a long press inside is not one of the view around it (${id})`, async () => {
    const app = await open("./NestedLongPress.tsx");
    await app.longPress(`id:${id}`);
    await app.waitFor(`text:/${id}$/`);
    await app.wait(300);
    expect(app.shows(`text:Heard: ${id}`)).toBe(true);
    await app.drag(`id:${id}`, { x: 0, y: 0 });
    await app.waitFor(`text:Heard: ${id} tap`);
  });
}

test("the view around keeps its long press beside them", async () => {
  const app = await open("./NestedLongPress.tsx");
  await app.longPress("id:outer");
  await app.waitFor("text:Heard: outer");
});
