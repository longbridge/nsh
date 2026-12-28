// Run with --target android: a view that changes places among its siblings stays in the window, so the touch it is
// under goes on.
import { expect, open, test } from "nsh/test";

test("a card raised above its siblings as its drag starts is dragged to the end", async () => {
  const app = await open("./DragMoves.tsx");
  await app.drag("id:card", { x: 0, y: 120 });
  await app.waitFor("text:last: card 0 120");
});

test("a row that goes to its new place as its drag starts is dragged to the end", async () => {
  const app = await open("./DragMoves.tsx");
  await app.drag("id:row-a", { x: 0, y: 120 });
  await app.waitFor("text:last: a 0 120");
  expect(app.texts()).toContain("order: bcda");
});

test("a drag that ends as its view goes to another parent says where it got to", async () => {
  const app = await open("./DragMoves.tsx");
  await app.drag("id:rehomed", { x: 0, y: 300 });
  await app.waitFor("text:ended: where it was");
});

test("a field keeps the focus as its row changes places", async () => {
  const app = await open("./DragMoves.tsx");
  await app.type("id:field-a", "one");
  await app.press("id:turn");
  await app.waitFor("text:order: dcba");
  await app.wait(300);
  expect(app.texts()).toContain("blurs: 0");
});
