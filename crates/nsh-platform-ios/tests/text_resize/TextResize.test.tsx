// UIKit regression: run this directory with `nsh test --target ios`. A text
// whose box changes size in a layout animation is laid out once, at its new
// size, and moves there with its box: its letters keep their shape on the
// way, at the side of the box its lines are flush with. UIKit finds views by
// where their animations end, so the test reads the window's pictures.
import { inflateSync } from "zlib";
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

/** Where a color shows, in points. */
interface Box {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

// The simulator's pictures are in Display P3: magenta is about (234, 51,
// 247), cyan (117, 250, 254), blue (0, 0, 245), red (234, 51, 35), green
// (117, 251, 76) and yellow (255, 255, 84).
const colors = {
  box: (r: number, g: number, b: number) => r < 40 && g < 40 && b < 40,
  start: (r: number, g: number, b: number) => r > 180 && g < 120 && b > 180,
  center: (r: number, g: number, b: number) => r < 160 && g > 200 && b > 200,
  right: (r: number, g: number, b: number) => r < 80 && g < 80 && b > 180,
  hebrew: (r: number, g: number, b: number) => r > 180 && g < 120 && b < 120,
  turned: (r: number, g: number, b: number) => r < 160 && g > 200 && b < 120,
  padded: (r: number, g: number, b: number) => r > 200 && g > 200 && b < 120,
};
type Boxes = Record<keyof typeof colors, Box>;

/** Where each color shows below the toggle. The rows of the picture (8- or
 * 16-bit RGB(A) PNG) are read a few at a time: a whole screen at once is
 * more than a JS call may take. */
async function look(app: App): Promise<Boxes> {
  const png = await app.screenshot();
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  let w = 0, channels = 0, depth = 1;
  const idat: Uint8Array[] = [];
  for (let pos = 8; pos < png.length;) {
    const len = view.getUint32(pos);
    const type = String.fromCharCode(...png.subarray(pos + 4, pos + 8));
    const body = png.subarray(pos + 8, pos + 8 + len);
    if (type === "IHDR") {
      w = view.getUint32(pos + 8);
      depth = body[8] / 8;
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
  const scale = w / app.layout("id:root")!.width;
  const pixel = channels * depth;
  const stride = w * pixel;
  const names = Object.keys(colors) as (keyof typeof colors)[];
  const found: Partial<Boxes> = {};
  let prev = new Uint8Array(stride);
  for (let row = 0; row < 320 * scale; row++) {
    if (row % 24 === 23) await app.wait(0);
    const filter = raw[row * (stride + 1)];
    const line = raw.slice(row * (stride + 1) + 1, (row + 1) * (stride + 1));
    for (let i = 0; i < stride; i++) {
      const a = i >= pixel ? line[i - pixel] : 0;
      const b = prev[i];
      const c = i >= pixel ? prev[i - pixel] : 0;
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
    // Not the toggle's words, which are black too.
    if (row < 105 * scale) continue;
    // A 16-bit sample's high byte comes first.
    for (let x = 0, i = 0; x < w; x++, i += pixel) {
      const [r, g, b] = [line[i], line[i + depth], line[i + 2 * depth]];
      if (r > 240 && g > 240 && b > 240) continue;
      const name = names.find((n) => colors[n](r, g, b));
      if (!name) continue;
      const box = (found[name] ??= { left: x / scale, right: 0, top: row / scale, bottom: 0 });
      box.left = Math.min(box.left, x / scale);
      box.right = Math.max(box.right, (x + 1) / scale);
      box.bottom = (row + 1) / scale;
    }
  }
  const show = (b?: Box) => b && [b.left, b.right, b.top, b.bottom].map((n) => n.toFixed(1)).join(" ");
  console.log(names.map((n) => `${n} ${show(found[n])}`).join(", "));
  return found as Boxes;
}

const width = ({ left, right }: Box) => right - left;
const height = ({ top, bottom }: Box) => bottom - top;
const middle = ({ left, right }: Box) => (left + right) / 2;
/** Within a point, which the edges of the letters fade over. */
const isSame = (a: number, b: number) => Math.abs(a - b) <= 1;

for (const way of ["larger", "smaller"]) {
  test(`texts keep their letters' shape while their boxes get ${way}`, async () => {
    const app = await open("./App.tsx", { host: { params: { large: way === "smaller" } } });
    const rest = await look(app);
    await app.press("id:toggle");
    await app.wait(4000);
    const moving = await look(app);
    // On the way, and not where it was or will be.
    expect(width(moving.box)).toBeGreaterThan(110);
    expect(width(moving.box)).toBeLessThan(330);
    const names = ["start", "center", "right", "hebrew", "padded"] as const;
    for (const name of [...names, "turned"] as const) {
      const [was, is] = [rest[name], moving[name]];
      const isKept = isSame(width(is), width(was)) && isSame(height(is), height(was));
      expect({ name, isKept }).toEqual({ name, isKept: true });
      expect({ name, isAtTop: isSame(is.top, was.top) }).toEqual({ name, isAtTop: true });
    }
    // Each stays at its side of the box.
    const side = (at: Boxes) => ({
      start: at.start.left - at.box.left,
      center: middle(at.center) - middle(at.box),
      right: at.box.right - at.right.right,
      hebrew: at.box.right - at.hebrew.right,
      padded: at.padded.left - at.box.left,
    });
    const [was, is] = [side(rest), side(moving)];
    for (const name of names)
      expect({ name, isAtSide: isSame(is[name], was[name]) }).toEqual({ name, isAtSide: true });
    // The same letters as the line that was at its new side all along.
    const beside = way === "larger" ? "right" : "start";
    const isBeside = isSame(moving.turned.left, moving[beside].left);
    expect({ beside, isBeside }).toEqual({ beside, isBeside: true });
  }, 120_000);
}
