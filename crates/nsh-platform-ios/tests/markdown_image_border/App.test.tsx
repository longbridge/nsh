// A bordered Markdown image is decoded at the size it shows, not at the few
// points its border gave it before its size was known (#6542). Run with
// `nsh test crates/nsh-platform-ios/tests/markdown_image_border --target ios`.
import { inflateSync } from "zlib";
import { expect, open, test } from "nsh/test";

const black = (r: number, g: number, b: number) => r < 40 && g < 40 && b < 40;
const red = (r: number, g: number, b: number) => r > 215 && g < 40 && b < 40;

/**
 * How many pixels the image's black half takes to turn red, along the
 * middle of the rows of 8-bit RGB or RGBA PNG `png` that show both; `null`
 * before it shows. Sharp, a few (the screen's scale, filtering); decoded at
 * 6 pixels and scaled up, about a sixth of the image's width. Rows are
 * unfiltered a few at a time, with a pause between (`pause`), and only down
 * to the image: a whole screen at once is more than a JS call may take.
 */
async function edge(png: Uint8Array, pause: () => Promise<void>): Promise<number | null> {
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  let pos = 8;
  let width = 0;
  let height = 0;
  let channels = 0;
  const idat: Uint8Array[] = [];
  while (pos < png.length) {
    const len = view.getUint32(pos);
    const type = String.fromCharCode(...png.subarray(pos + 4, pos + 8));
    const body = png.subarray(pos + 8, pos + 8 + len);
    if (type === "IHDR") {
      width = view.getUint32(pos + 8);
      height = view.getUint32(pos + 12);
      channels = body[9] === 6 ? 4 : 3;
    } else if (type === "IDAT") idat.push(body);
    pos += 12 + len;
  }
  const joined = new Uint8Array(idat.reduce((n, b) => n + b.length, 0));
  let at = 0;
  for (const b of idat) {
    joined.set(b, at);
    at += b.length;
  }
  const raw = new Uint8Array(inflateSync(joined));
  const stride = width * channels;
  let prev = new Uint8Array(stride);
  const both: Uint8Array[] = [];
  for (let row = 0; row < height; row++) {
    if (row % 24 === 23) await pause();
    const filter = raw[row * (stride + 1)];
    const line = raw.slice(row * (stride + 1) + 1, (row + 1) * (stride + 1));
    for (let i = 0; i < stride; i++) {
      const a = i >= channels ? line[i - channels] : 0;
      const b = prev[i];
      const c = i >= channels ? prev[i - channels] : 0;
      let add = 0;
      if (filter === 1) add = a;
      else if (filter === 2) add = b;
      else if (filter === 3) add = (a + b) >> 1;
      else if (filter === 4) {
        const p = a + b - c;
        const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
        add = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      }
      line[i] = (line[i] + add) & 0xff;
    }
    prev = line;
    let sawBlack = false;
    let sawRed = false;
    for (let i = 0; i < stride; i += channels) {
      if (black(line[i], line[i + 1], line[i + 2])) sawBlack = true;
      else if (red(line[i], line[i + 1], line[i + 2])) sawRed = true;
    }
    if (sawBlack && sawRed) both.push(line);
    else if (both.length > 0) break;
  }
  if (both.length === 0) return null;
  const line = both[both.length >> 1];
  const isRed = (x: number) => red(line[x * channels], line[x * channels + 1], line[x * channels + 2]);
  const isBlack = (x: number) => black(line[x * channels], line[x * channels + 1], line[x * channels + 2]);
  let firstRed = 0;
  while (firstRed < width && !isRed(firstRed)) firstRed++;
  let lastBlack = firstRed - 1;
  while (lastBlack >= 0 && !isBlack(lastBlack)) lastBlack--;
  return lastBlack < 0 ? null : firstRed - lastBlack - 1;
}

test("a bordered Markdown image is sharp once it shows at its size", async () => {
  const app = await open("./App.tsx");
  let width: number | null = null;
  for (let i = 0; i < 40; i++) {
    width = await edge(await app.screenshot(), () => app.wait(0));
    if (width !== null && width < 12) break;
    await app.wait(250);
  }
  expect(width ?? Infinity).toBeLessThan(12);
}, 120_000);
