// UIKit regression: run this directory with `nsh test --target ios`. A large
// title keeps the system's leading margin when the page shown before it hid
// the header, so that the bar slides in with the page: it starts where it
// does over a page whose header was there all along. The test reads where
// the title starts from the window's picture: dark on a white page.
import { inflateSync } from "zlib";
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

/** Below the status bar's clock on every iPhone, in points. */
const STATUS_BAR = 64;
/** Below the large title, in the empty page. */
const BELOW = 220;

/** Presses `button` and waits for `page` to rest. */
async function go(app: App, button: string, page: string) {
  await app.press(`text:${button}`);
  await app.waitFor(`text:Page ${page}`);
  await app.wait(1000);
}

/** How far the large title starts from the left edge of the screen, in
 * points; -1 without one. The page is white below the status bar, so the
 * title is all the dark there is down to `BELOW`. */
async function titleStart(app: App): Promise<number> {
  const png = await app.screenshot();
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  const w = view.getUint32(16);
  const pixel = ((png[25] === 6 ? 4 : 3) * png[24]) / 8;
  const parts: Uint8Array[] = [];
  for (let at = 8; at < png.length; at += 12 + view.getUint32(at)) {
    const type = String.fromCharCode(...png.subarray(at + 4, at + 8));
    if (type === "IDAT") parts.push(png.subarray(at + 8, at + 8 + view.getUint32(at)));
  }
  const joined = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let end = 0;
  for (const part of parts) {
    joined.set(part, end);
    end += part.length;
  }
  const raw = new Uint8Array(inflateSync(joined));
  const scale = w / app.layout("id:window")!.width;
  const stride = w * pixel;
  const prev = new Uint8Array(stride);
  let start = w;
  for (let row = 0; row < BELOW * scale; row++) {
    // A whole screen at once is more than a JS call may take.
    if (row % 24 === 23) await app.wait(0);
    const filter = raw[row * (stride + 1)];
    const line = raw.subarray(row * (stride + 1) + 1, (row + 1) * (stride + 1));
    for (let i = 0; i < stride; i++) {
      const a = i >= pixel ? line[i - pixel] : 0;
      const b = prev[i];
      const c = i >= pixel ? prev[i - pixel] : 0;
      if (filter === 1) line[i] += a;
      else if (filter === 2) line[i] += b;
      else if (filter === 3) line[i] += (a + b) >> 1;
      else if (filter === 4) {
        const p = a + b - c;
        const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
        line[i] += pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      }
    }
    prev.set(line);
    if (row < STATUS_BAR * scale) continue;
    for (let x = 0; x < start; x++) if (line[x * pixel] < 128) start = x;
  }
  return start === w ? -1 : start / scale;
}

/** Where the title starts over a page whose header was there. */
async function reference(app: App): Promise<number> {
  await go(app, "Show Large", "Large");
  const start = await titleStart(app);
  expect(start).toBeGreaterThan(8);
  return start;
}

test("a large title that replaces a page without a header keeps its margin", async () => {
  const app = await open("./Margin.tsx", { colorScheme: "light" });
  const expected = await reference(app);
  await go(app, "Show Bare", "Bare");
  await go(app, "Show Large", "Large");
  expect(await titleStart(app)).toBe(expected);
}, 120_000);

test("a large title pushed over a page without a header keeps its margin", async () => {
  const app = await open("./Margin.tsx", { colorScheme: "light" });
  const expected = await reference(app);
  await go(app, "Show Bare", "Bare");
  await go(app, "Push Large", "Large");
  expect(await titleStart(app)).toBe(expected);
}, 120_000);

test("a large title popped back to from a page without a header keeps its margin", async () => {
  const app = await open("./Margin.tsx", { colorScheme: "light" });
  const expected = await reference(app);
  await go(app, "Push Bare", "Bare");
  await go(app, "Pop", "Large");
  expect(await titleStart(app)).toBe(expected);
}, 120_000);
