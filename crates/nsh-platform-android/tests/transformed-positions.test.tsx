// Run with --target android: a scaled view hears where a finger and a mouse are in it, its transform undone.
import { open, test } from "nsh/test";

test("a finger on a scaled view is where it is in the view", async () => {
  const app = await open("./TransformedPositions.tsx");
  await app.press("id:half", { position: { x: 30, y: 30 } });
  await app.waitFor("text:press 60,60");
  await app.waitFor("text:touch 60,60");
});

test("a mouse over a scaled view is where it is in the view", async () => {
  const app = await open("./TransformedPositions.tsx");
  await app.hover("id:spot");
  await app.waitFor("text:move 60,60 page 120,120");
  await app.wheel("id:spot", { x: 0, y: 1 });
  await app.waitFor("text:wheel 60,60");
  await app.rightClick("id:spot");
  await app.waitFor("text:menu 60,60");
});
