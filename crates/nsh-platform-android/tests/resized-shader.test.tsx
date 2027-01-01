// Run with --target android (API 29+): a shader effect's picture of its children keeps them when the effect changes
// size (`Pictures.take`). The renderer of the old size took the children's display lists with it, and the picture was empty.
import { open, test } from "nsh/test";
import { middles } from "./pixels";

const CYAN = [0, 255, 255];

test("a shader effect shows its children after it changes size", async () => {
  const app = await open("./ResizedShader.tsx");
  for (const to of [201, 150]) {
    await app.press(`id:to${to}`);
    await app.waitFor(`text:height ${to}`);
    let last: number[] = [];
    const near = () => last.every((c, i) => Math.abs(c - CYAN[i]) <= 12);
    // The frame of the new size comes a few frames later; one of the old size may still show until then.
    await app.wait(600);
    for (let i = 0; i < 3; i++) {
      [last] = await middles(app, ["child"]);
      if (near()) break;
      await app.wait(200);
    }
    if (!near()) throw new Error(`at ${to} the child shows ${last}, not ${CYAN}`);
  }
});
