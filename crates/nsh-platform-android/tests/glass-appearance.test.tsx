// Run with --target android (API 33+): regular glass takes the material of the appearance the app shows, and changes
// with it at once; clear glass is the same in both. The colors are iOS's over black.
import { type App, open, test } from "nsh/test";
import { middles } from "./pixels";

async function shows(app: App, regular: number, clear: number) {
  let last: number[][] = [];
  const near = () => last.length > 0 && [regular, clear].every((want, i) => last[i].every((c) => Math.abs(c - want) <= 4));
  for (let i = 0; i < 10 && !near(); i++) {
    if (i > 0) await app.wait(50);
    last = await middles(app, ["regular", "clear"]);
  }
  if (!near()) throw new Error(`regular shows ${last[0]}, not ${regular}; clear ${last[1]}, not ${clear}`);
}

test("glass follows the app's appearance", async () => {
  const app = await open("./GlassAppearance.tsx");
  await app.press("id:light");
  await shows(app, 131, 28);
  await app.press("id:dark");
  await shows(app, 32, 28);
  await app.press("id:light");
  await shows(app, 131, 28);
});
