// Run with --target android (API 33+): regular glass takes the material of the appearance the app shows, and changes
// with it at once; clear glass is the same in both. The colors are iOS's, over black and (clear) over #a0a0a0.
import { type App, open, test } from "nsh/test";
import { middles } from "./pixels";

/** Waits until the middle of each view is its gray, by `testID`. */
async function shows(app: App, wants: Record<string, number>) {
  const ids = Object.keys(wants);
  let last: number[][] = [];
  const near = () => last.length > 0 && ids.every((id, i) => last[i].every((c) => Math.abs(c - wants[id]) <= 4));
  for (let i = 0; i < 10 && !near(); i++) {
    if (i > 0) await app.wait(50);
    last = await middles(app, ids);
  }
  if (!near()) throw new Error(ids.map((id, i) => `${id} shows ${last[i]}, not ${wants[id]}`).join("; "));
}

test("glass follows the app's appearance", async () => {
  const app = await open("./GlassAppearance.tsx");
  const clear = { clear: 32, clearOnGray: 185 };
  await app.press("id:light");
  await shows(app, { regular: 131, ...clear });
  await app.press("id:dark");
  await shows(app, { regular: 32, ...clear });
  await app.press("id:light");
  await shows(app, { regular: 131, ...clear });
});

test("a view changes between regular and clear glass in either appearance", async () => {
  const app = await open("./GlassAppearance.tsx");
  await app.press("id:light");
  await shows(app, { swapped: 207 });
  await app.press("id:swap");
  await shows(app, { swapped: 185 });
  await app.press("id:dark");
  await shows(app, { swapped: 185 });
  await app.press("id:swap");
  await shows(app, { swapped: 152 });
  await app.press("id:light");
  await shows(app, { swapped: 207 });
});
