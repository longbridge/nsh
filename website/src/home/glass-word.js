// A word in the glass of the mark: one piece whose color runs from the brand's green to sky, with a deeper edge, a white
// line of light at the upper left and a paler answer at the lower right.
const GLASS = {
  light: { body: ["#90ec57", "#5fd3fd"], rim: ["#39b80f", "#1590e6"] },
  dark: { body: ["#80e443", "#45ccfb"], rim: ["#30a50a", "#0a7fe0"] },
};
const parse = (hex) => [1, 3, 5].map((i) => (parseInt(hex.slice(i, i + 2), 16) / 255) ** 2.2);
const smooth = (a, b, x) => { const t = Math.min(1, Math.max(0, (x - a) / (b - a))); return t * t * (3 - 2 * t); };

// How far each point inside the letters is from their edge, in pixels: the exact transform, by columns and then rows.
function depths(alpha, w, h) {
  const far = new Float32Array(w * h), size = Math.max(w, h), f = new Float32Array(size), v = new Int32Array(size), z = new Float32Array(size + 1);
  for (let i = 0; i < far.length; i++) far[i] = alpha[i * 4 + 3] > 127 ? 1e9 : 0;
  const pass = (start, step, n) => {
    for (let q = 0; q < n; q++) f[q] = far[start + q * step];
    let k = 0; v[0] = 0; z[0] = -Infinity; z[1] = Infinity;
    for (let q = 1; q < n; q++) {
      let s = (f[q] + q * q - f[v[k]] - v[k] * v[k]) / (2 * q - 2 * v[k]);
      while (s <= z[k]) { k--; s = (f[q] + q * q - f[v[k]] - v[k] * v[k]) / (2 * q - 2 * v[k]); }
      v[++k] = q; z[k] = s; z[k + 1] = Infinity;
    }
    for (let q = 0, j = 0; q < n; q++) { while (z[j + 1] < q) j++; far[start + q * step] = (q - v[j]) ** 2 + f[v[j]]; }
  };
  for (let x = 0; x < w; x++) pass(x, w, h);
  for (let y = 0; y < h; y++) pass(y * w, 1, w);
  let from = far.map(Math.sqrt), to = new Float32Array(w * h);
  // the edge is a staircase of whole pixels; two small blurs make its slope even
  for (let n = 0; n < 2; n++) {
    for (const step of [1, w]) {
      for (let i = 2 * step; i < from.length - 2 * step; i++) to[i] = (from[i - 2 * step] + from[i - step] + from[i] + from[i + step] + from[i + 2 * step]) / 5;
      [from, to] = [to, from];
    }
  }
  return from;
}

/** Draws `word` in glass across the middle of `ink`'s canvas. */
export function glassWord(ink, word, font, light) {
  const { width: w, height: h } = ink.canvas, sheet = document.createElement("canvas"), pen = sheet.getContext("2d", { willReadFrequently: true });
  sheet.width = w; sheet.height = h;
  pen.letterSpacing = "-0.02em"; pen.textAlign = "center"; pen.lineJoin = "round";
  pen.font = `600 100px ${font}`;
  const big = Math.floor((100 * w * 0.82) / pen.measureText(word).width), stem = big * 0.076;
  pen.font = `600 ${big}px ${font}`;
  // the round stroke gives the letters the mark's round ends
  pen.lineWidth = big * 0.035;
  pen.strokeText(word, w / 2, h / 2 + big * 0.35); pen.fillText(word, w / 2, h / 2 + big * 0.35);
  const image = pen.getImageData(0, 0, w, h), px = image.data, deep = depths(px, w, h), { body, rim } = GLASS[light ? "light" : "dark"], [from, to] = body.map(parse), [edgeFrom, edgeTo] = rim.map(parse);
  for (let y = 1; y < h - 1; y++) for (let x = 1; x < w - 1; x++) {
    const i = y * w + x, o = i * 4;
    if (!px[o + 3]) continue;
    const run = smooth(0.12, 0.88, x / w + (y / h - 0.5) * 0.12);
    const d = deep[i] / stem, gx = deep[i - 1] - deep[i + 1], gy = deep[i - w] - deep[i + w], len = Math.hypot(gx, gy) || 1;
    const facing = (gx * -0.62 + gy * -0.78) / len; // 1 where the edge looks at the light, at the upper left
    const clear = smooth(0.08, 0.62, d), line = Math.exp(-(((d - 0.27) / 0.085) ** 2));
    const white = line * smooth(0.15, 0.85, facing), answer = line * (0.28 + 0.5 * smooth(0.1, 0.9, -facing)) * (1 - white);
    const edge = 1 - 0.16 * smooth(0.1, 0, d), middle = 0.1 * smooth(0.5, 1, d);
    for (let c = 0; c < 3; c++) {
      const inside = from[c] + (to[c] - from[c]) * run, outside = edgeFrom[c] + (edgeTo[c] - edgeFrom[c]) * run;
      let v = (outside + (inside - outside) * clear) * edge;
      v += (1 - v) * (middle + answer * 0.55); v += (1 - v) * white * 0.96;
      px[o + c] = 255 * v ** (1 / 2.2);
    }
  }
  pen.putImageData(image, 0, 0);
  // the short, pale cast of colored light under the glass
  ink.save(); ink.filter = `blur(${big * 0.03}px)`; ink.globalAlpha = light ? 0.2 : 0.26;
  if (ink.filter !== "none" && ink.filter) ink.drawImage(sheet, 0, big * 0.045);
  ink.restore();
  ink.drawImage(sheet, 0, 0);
}
