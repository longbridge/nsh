// Run with --target android: a video fades with the view it is in, also with one that has an outer shadow or an
// outline. Their opacity reaches the video's own layer, which showed over black instead of over what is behind it.
import { inflateSync } from "zlib";
import { type App, expect, open, test } from "nsh/test";

function pngPixels(png: Uint8Array) {
  const v = new DataView(png.buffer, png.byteOffset, png.byteLength);
  const w = v.getUint32(16), h = v.getUint32(20), px = png[25] === 6 ? 4 : 3;
  const parts: Uint8Array[] = [];
  for (let a = 8; a < png.length; a += 12 + v.getUint32(a))
    if (String.fromCharCode(...png.subarray(a + 4, a + 8)) === "IDAT") parts.push(png.subarray(a + 8, a + 8 + v.getUint32(a)));
  const all = new Uint8Array(parts.reduce((s, p) => s + p.length, 0));
  let off = 0;
  for (const p of parts) { all.set(p, off); off += p.length; }
  const raw = new Uint8Array(inflateSync(all)), stride = w * px, prev = new Uint8Array(stride), buf = new Uint8Array(w * h * px);
  for (let y = 0; y < h; y++) {
    const f = raw[y * (stride + 1)], line = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    for (let i = 0; i < stride; i++) {
      const a = i >= px ? line[i - px] : 0, b = prev[i], c = i >= px ? prev[i - px] : 0;
      const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
      line[i] += f === 1 ? a : f === 2 ? b : f === 3 ? (a + b) >> 1 : f === 4 ? (pa <= pb && pa <= pc ? a : pb <= pc ? b : c) : 0;
    }
    buf.set(line, y * stride);
    prev.set(line);
  }
  return { w, h, px, buf };
}

/** The color in the middle of each view. */
async function middles(app: App, ids: string[]) {
  const { w, px, buf } = pngPixels(await app.screenshot());
  const s = w / app.layout("id:root")!.width;
  return ids.map((id) => {
    const f = app.layout("id:" + id)!;
    const i = (Math.round((f.y + f.height / 2) * s) * w + Math.round((f.x + f.width / 2) * s)) * px;
    return [buf[i], buf[i + 1], buf[i + 2]];
  });
}

test("a video fades with a card that has a shadow or an outline", async () => {
  const app = await open("./VideoOpacity.tsx");
  await app.waitFor("text:playing 4", { timeout: 10_000 });
  const shown = await middles(app, ["full", "shadow", "outline", "plain"]);
  // Over white: half of the red alone where the card fades as one picture, and over the card's own half of its yellow
  // where each thing in it fades by itself.
  const expected = [[255, 0, 0], [255, 115, 64], [255, 115, 64], [255, 128, 128]];
  const right = shown.every((color, i) => color.every((c, k) => Math.abs(c - expected[i][k]) <= 12));
  expect(right ? "" : JSON.stringify(shown)).toBe("");
});
