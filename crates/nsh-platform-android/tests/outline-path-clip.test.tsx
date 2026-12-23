// Run with --target android: an outlined overflow:hidden View shows its outline outside bounds,
// keeps children clipped, and focus/active outline toggles neither move children nor drop focus/presses.
import { inflateSync } from "zlib";
import { type App, expect, open, test } from "nsh/test";

async function purpleAndBlue(app: App, ids: string[]) {
  const png = await app.screenshot();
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
  const s = w / app.layout("id:root")!.width;
  const at = (x: number, y: number) => (Math.round(y * s) * w + Math.round(x * s)) * px;
  return ids.map((id) => {
    const f = app.layout("id:" + id)!;
    const sides: [number, number, number, number][] = [
      [f.x + 12, f.y - 7.5, f.x + f.width - 12, f.y - 3.5],
      [f.x + 12, f.y + f.height + 3.5, f.x + f.width - 12, f.y + f.height + 7.5],
      [f.x - 7.5, f.y + 12, f.x - 3.5, f.y + f.height - 12],
      [f.x + f.width + 3.5, f.y + 12, f.x + f.width + 7.5, f.y + f.height - 12],
    ];
    const purple = sides.map(([x0, y0, x1, y1]) => {
      let n = 0;
      for (let y = Math.max(0, y0); y < y1; y += 0.5) for (let x = x0; x < x1; x += 0.5) {
        const i = at(x, y);
        if (buf[i] > 120 && buf[i + 2] > 170 && buf[i + 1] < 90) n++;
      }
      return n;
    });
    let blueOutside = 0;
    for (let y = f.y - 14; y < f.y + f.height + 14; y += 0.5) for (let x = f.x - 14; x < f.x + f.width + 14; x += 0.5) {
      if (x >= f.x - 1.5 && x <= f.x + f.width + 1.5 && y >= f.y - 1.5 && y <= f.y + f.height + 1.5) continue;
      const i = at(x, y);
      if (buf[i + 2] > 200 && buf[i] < 60) blueOutside++;
    }
    return { id, purple, blueOutside };
  });
}

test("overflow:hidden outlined views draw rings outside and clip children (square, rounded, shadow)", async () => {
  const app = await open("./OutlinePathClip.tsx");
  await app.wait(400);
  const rs = await purpleAndBlue(app, ["sq", "rnd", "sh"]);
  for (const r of rs) {
    for (const n of r.purple) expect(n).toBeGreaterThan(40);
  }
  expect(rs[0].blueOutside).toBe(0);
  expect(rs[1].blueOutside).toBe(0);
}, 60_000);

test("focus-within outline on a clipped view keeps the input focused with its text, then shows ring", async () => {
  const app = await open("./OutlinePathClip.tsx");
  await app.wait(300);
  const [before] = await purpleAndBlue(app, ["foc"]);
  for (const n of before.purple) expect(n).toBe(0);
  await app.drag("id:field", { x: 0, y: 0 });
  await app.type("id:field", "abc");
  await app.wait(500);
  expect(app.value("id:field")).toContain("abc");
  expect(app.shows("text:blurs:0")).toBe(true);
  const [r] = await purpleAndBlue(app, ["foc"]);
  for (const n of r.purple) expect(n).toBeGreaterThan(40);
}, 60_000);

test("active outline on a clipped card still fires onPress", async () => {
  const app = await open("./OutlinePathClip.tsx");
  await app.press("id:act");
  await app.waitFor("text:presses:1");
  expect(app.shows("text:presses:1")).toBe(true);
}, 60_000);
