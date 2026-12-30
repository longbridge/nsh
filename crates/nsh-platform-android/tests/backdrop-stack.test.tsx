// Run with --target android (API 31+): 30 blurred views over one another. Each held the ones before it, and the
// RenderThread walked them again for each: the memory of the first frame ended the app (#8715).
import { type App, open, test } from "nsh/test";
import { middles } from "./pixels";

/** The last blur comes to show `color`. */
async function shows(app: App, color: number[], tolerance = 25) {
  let last: number[] = [];
  for (let i = 0; i < 20; i++) {
    [last] = await middles(app, ["top"]);
    if (last.every((c, k) => Math.abs(c - color[k]) <= tolerance)) return;
    await app.wait(100);
  }
  throw new Error(`the blur shows ${last}, not ${color}`);
}

// Two tests: decoding the screenshots takes most of a test's 30 s on a busy machine.
test("a stack of blurred views shows a color in it as it changes and is filtered", async () => {
  const app = await open("./BackdropStack.tsx");
  await shows(app, [255, 0, 0]);
  await app.press("id:blue");
  await shows(app, [0, 0, 255]);
  await app.press("id:gray");
  await shows(app, [18, 18, 18]);
});

test("a stack of blurred views shows a glass view in it, and a WebView behind it", async () => {
  const app = await open("./BackdropStack.tsx");
  await app.press("id:glass");
  await shows(app, [0, 160, 0], 40);
  await app.press("id:show");
  await shows(app, [255, 255, 255], 40);
  await app.press("id:web");
  await shows(app, [0, 255, 0], 40);
});
