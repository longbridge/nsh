// UIKit regression: run this directory with `nsh test --target ios`.
// A shader view whose picture exceeds `nsh_engine::shader::MAX_SIDE` (4096 px)
// scales its `CGContext` down with the bitmap so `sample_content` and
// `sample_backdrop` cover the whole box instead of cropping the top-left
// corner, and a tall effect holding a WebView stays responsive (#9572).
import { inflateSync } from "zlib";
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

/** High-byte RGB at `(across, down)` fractions of an 8- or 16-bit RGB(A) PNG. */
async function colorAt(
  png: Uint8Array,
  across: number,
  down: number,
  pause: () => Promise<void>,
): Promise<string> {
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  const idat: Uint8Array[] = [];
  let w = 0, h = 0, channels = 0, depth = 1;
  for (let pos = 8; pos < png.length;) {
    const len = view.getUint32(pos);
    const type = String.fromCharCode(...png.subarray(pos + 4, pos + 8));
    const body = png.subarray(pos + 8, pos + 8 + len);
    if (type === "IHDR") {
      w = view.getUint32(pos + 8);
      h = view.getUint32(pos + 12);
      depth = body[8] / 8;
      channels = body[9] === 6 ? 4 : 3;
    } else if (type === "IDAT") {
      idat.push(body);
    }
    pos += 12 + len;
  }
  const joined = new Uint8Array(idat.reduce((n, b) => n + b.length, 0));
  let offset = 0;
  for (const b of idat) {
    joined.set(b, offset);
    offset += b.length;
  }
  const raw = new Uint8Array(inflateSync(joined));
  const pixel = channels * depth;
  const stride = w * pixel;
  const targetRow = Math.floor(h * down);
  const targetX = Math.floor(w * across);
  const limit = (targetX + 1) * pixel;
  let prev = new Uint8Array(limit);
  for (let row = 0; row <= targetRow; row++) {
    if (row % 32 === 31) await pause();
    const rowStart = row * (stride + 1);
    const filter = raw[rowStart];
    const line = raw.slice(rowStart + 1, rowStart + 1 + limit);
    for (let i = 0; i < limit; i++) {
      const a = i >= pixel ? line[i - pixel] : 0;
      const b = prev[i];
      const c = i >= pixel ? prev[i - pixel] : 0;
      let plus = 0;
      if (filter === 1) plus = a;
      else if (filter === 2) plus = b;
      else if (filter === 3) plus = (a + b) >> 1;
      else if (filter === 4) {
        const p = a + b - c;
        const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
        plus = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      }
      line[i] = (line[i] + plus) & 0xff;
    }
    prev = line;
  }
  const base = targetX * pixel;
  const [r, g, b] = [prev[base], prev[base + depth], prev[base + 2 * depth]];
  if (b > 180 && r < 100 && g < 100) return "blue";
  // Display P3 simulator screenshots map sRGB `#00ff00` to `rgb(117, 252, 76)`.
  if (g > 180 && r < 140 && b < 100) return "green";
  if (r > 180 && g < 100 && b < 100) return "red";
  return `rgb(${r},${g},${b})`;
}

async function settledTopLeftColor(app: App): Promise<string> {
  const root = app.layout("id:root")!;
  let last = "other";
  for (let i = 0; i < 16; i++) {
    last = await colorAt(await app.screenshot(), 80 / root.width, 60 / root.height, () =>
      app.wait(0),
    );
    if (last === "blue") return last;
    await app.wait(250);
  }
  return last;
}

test("sample_content covers the whole box when a shader effect exceeds MAX_SIDE", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("text:active:content");
  await app.waitFor("text:size:300x5000");
  await app.waitFor("text:shader-ready", { timeout: 20_000 });
  expect(await settledTopLeftColor(app)).toBe("blue");
  const root = app.layout("id:root")!;
  const png = await app.screenshot();
  const strip: string[] = [];
  for (const ptY of [240, 300, 360]) {
    strip.push(await colorAt(png, 80 / root.width, ptY / root.height, () => app.wait(0)));
  }
  expect(strip).toContain("green");
});

test("sample_backdrop covers the whole box when a backdrop reader exceeds MAX_SIDE", async () => {
  const app = await open("./App.tsx");
  await app.press("id:mode-backdrop");
  await app.waitFor("text:active:backdrop");
  await app.waitFor("text:size:300x5000");
  await app.waitFor("text:shader-ready", { timeout: 20_000 });
  expect(await settledTopLeftColor(app)).toBe("blue");
});

test("a tall shader effect holding a WebView stays alive and draws", async () => {
  const app = await open("./App.tsx");
  await app.press("id:mode-web");
  await app.waitFor("text:web-drawn", { timeout: 20_000 });
});
