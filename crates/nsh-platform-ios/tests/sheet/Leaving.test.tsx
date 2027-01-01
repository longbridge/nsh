// UIKit regression: run this directory with `nsh test --target ios`.
// JS releases a dialog the app closes at once, with all in it, before UIKit
// starts to slide its sheet down: the sheet must keep what it shows until it
// is gone. An alert over the sheet keeps it up until it is answered, so the
// window's picture then is that of a sheet on its way.
import { inflateSync } from "zlib";
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

/** The color `down` of the window's height, at the window's left edge: of
 * the filters' rows only that column is worked out. */
function colorAt(png: Uint8Array, down: number): "sheet" | "page" | "bare" {
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  const idat: Uint8Array[] = [];
  let w = 0, h = 0, pixel = 0, depth = 1;
  for (let pos = 8; pos < png.length;) {
    const len = view.getUint32(pos);
    const type = String.fromCharCode(...png.subarray(pos + 4, pos + 8));
    const body = png.subarray(pos + 8, pos + 8 + len);
    if (type === "IHDR") {
      w = view.getUint32(pos + 8);
      h = view.getUint32(pos + 12);
      depth = body[8] / 8;
      pixel = (body[9] === 6 ? 4 : 3) * depth;
    } else if (type === "IDAT") idat.push(body);
    pos += 12 + len;
  }
  const joined = new Uint8Array(idat.reduce((n, b) => n + b.length, 0));
  idat.reduce((at, b) => (joined.set(b, at), at + b.length), 0);
  const raw = new Uint8Array(inflateSync(joined));
  // The first pixel of a row has none to its left: Sub adds nothing, Average
  // half of the one above, Up and Paeth the one above.
  const color = [0, 0, 0];
  for (let row = 0; row <= Math.floor(h * down); row++) {
    const at = row * (w * pixel + 1);
    const filter = raw[at];
    for (let c = 0; c < 3; c++) {
      const above = filter === 2 || filter === 4 ? color[c] : filter === 3 ? color[c] >> 1 : 0;
      color[c] = (raw[at + 1 + c * depth] + above) & 0xff;
    }
  }
  const [r, g, b] = color;
  if (r > 2 * g && r > 2 * b) return "sheet";
  return g > 2 * r && g > 2 * b ? "page" : "bare";
}

async function show(app: App, name: string) {
  await app.press(`id:${name}`);
  await app.waitFor("Sheet body");
  await app.wait(900);
  expect(colorAt(await app.screenshot(), 0.7)).toBe("sheet");
}

for (const name of ["plain", "pages"]) {
  test(`a sheet the app closes keeps its content until it is gone (${name})`, async () => {
    const app = await open("./Leaving.tsx");
    await show(app, name);
    let leaving = "";
    app.onDialog(async () => {
      // Not `app.wait`: a step asks again about a dialog still open.
      await new Promise((resolve) => setTimeout(resolve, 1500));
      leaving = colorAt(await app.screenshot(), 0.7);
      return "OK";
    });
    await app.press("id:ask");
    await app.waitFor("text:closed:1 taps:0 answer:ok");
    expect(leaving).toBe("sheet");
    expect(app.shows("Sheet body")).toBe(false);

    // Nothing of it stays, and it opens and closes again.
    await app.wait(600);
    expect(colorAt(await app.screenshot(), 0.7)).toBe("page");
    await app.press("id:under");
    await show(app, name);
    await app.press("id:close");
    await app.waitFor("text:closed:2 taps:1 answer:ok");
    await app.wait(600);
    expect(colorAt(await app.screenshot(), 0.7)).toBe("page");
    await app.press("id:under");
    expect(app.shows("text:closed:2 taps:2 answer:ok")).toBe(true);
  }, 40_000);
}
