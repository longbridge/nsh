// Run with --target android (API 33+): regular glass takes the material of the appearance the app shows, and changes
// with it at once; clear glass is the same in both. The colors are iOS's, over black and (clear) over #a0a0a0; tinted
// clear glass has its own colors over black.
import { type App, open, test } from "nsh/test";
import { middles } from "./pixels";

const GLASS = ["regular", "clear", "clearOnGray", "blueOnClear", "whiteOnClear"];
const TINTED = [[16, 49, 111], [141, 141, 141]];

async function shows(app: App, ...grays: number[]) {
  const wants = [...grays.map((gray) => [gray, gray, gray]), ...TINTED];
  let last: number[][] = [];
  const near = () => last.length > 0 && wants.every((want, i) => last[i].every((c, k) => Math.abs(c - want[k]) <= 4));
  for (let i = 0; i < 10 && !near(); i++) {
    if (i > 0) await app.wait(50);
    last = await middles(app, GLASS);
  }
  if (!near()) throw new Error(wants.map((want, i) => `${GLASS[i]} shows ${last[i]}, not ${want}`).join("; "));
}

test("glass follows the app's appearance", async () => {
  const app = await open("./GlassAppearance.tsx");
  await app.press("id:light");
  await shows(app, 131, 32, 185);
  await app.press("id:dark");
  await shows(app, 32, 32, 185);
  await app.press("id:light");
  await shows(app, 131, 32, 185);
});
