// Run with --target android (API 33+): regular glass takes the material of the appearance the app shows, and changes
// with it at once; clear glass is the same in both. The colors are iOS's, over black and (clear) over #a0a0a0; tinted
// clear glass has its own colors over black.
import { type App, open, test } from "nsh/test";
import { middles } from "./pixels";

/** Waits until the middle of each view has its color, or its gray, by `testID`. */
async function shows(app: App, colors: Record<string, number | number[]>) {
  const ids = Object.keys(colors);
  const wants = Object.values(colors).map((c) => (typeof c === "number" ? [c, c, c] : c));
  let last: number[][] = [];
  const near = () => last.length > 0 && wants.every((want, i) => last[i].every((c, k) => Math.abs(c - want[k]) <= 4));
  for (let i = 0; i < 10 && !near(); i++) {
    if (i > 0) await app.wait(50);
    last = await middles(app, ids);
  }
  if (!near()) throw new Error(ids.map((id, i) => `${id} shows ${last[i]}, not ${wants[i]}`).join("; "));
}

test("glass follows the app's appearance", async () => {
  const app = await open("./GlassAppearance.tsx");
  const clear = { clear: 32, clearOnGray: 185, blueOnClear: [16, 49, 111], whiteOnClear: [141, 141, 141] };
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
