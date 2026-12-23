// Inspired by Liquid Glass tab bar with expanding status menu by rit3zh: https://kitesmotion.com/a/liquid-glass-tab-bar-with-expanding-status-menu-930074
//
// A bar of clear glass at the foot of a long read: how far it is, the chapter on
// the page and the minutes left. A tap or a pull upwards grows the same piece of
// glass into the list of chapters. One shader draws it: it reads the page behind
// (`sample_backdrop`), bends it at the rim as a lens does, and lays the bar's own
// text (`sample_content`) over it. The finger moves one animated value and a
// spring finishes the move, so the glass can be caught and turned back on its way.
//
// The glass is light over a light page and dark over a dark one, and its text
// turns with it, always at a contrast of 4.5 to 1 or more. A chapter is there at
// once: pages of text do not fly past.
//
// What to take: GLASS is the shader of the bar; it needs the page behind it and
// the bar's text, in white, as its child. The rest of the bar is in `App`.
import {
  Canvas,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  mount,
  Path2D,
  reduceMotion,
  Scroll,
  type ScrollRef,
  setColorScheme,
  ShaderEffect,
  shadersAvailable,
  signal,
  Text,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

const BAR = 60;
const ROW = 48;
const PAD = 32; // how far around its box the shader draws: the shadow
const EDGE = 8; // the space around the chapters

const PAPER = "#f8f3e9";
const TEXT = "#231d17";
const BODY = "#3d352c";
const MUTED = "#6f6558";
// The shader takes only the opacity of what lies on the glass, and gives it its own ink.
// Where a device draws no shaders, a dark plate stands in for the glass.
const PLAIN = shadersAvailable() ? undefined : "#23282f";
const ON_GLASS = "#ffffff";

const GLASS = /* wgsl */ `
struct Uniforms { open: f32, read: f32, bar: f32, pad: f32 }
const LUMA = vec3f(0.2126, 0.7152, 0.0722);
const RADIUS = 30.0;
// The rim is rounded over BEZEL points and moves what is behind by up to BEND.
const BEZEL = 17.0;
const BEND = 30.0;
const LIGHT = vec2f(-0.5, -0.866);
// The luminance at which black and white text are equally readable, 4.6 to 1.
const TURN = 0.18;

fn rounded(p: vec2f, center: vec2f, half: vec2f, radius: f32) -> f32 {
  let r = min(radius, min(half.x, half.y));
  let q = abs(p - center) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn height() -> f32 { return mix(uniforms.bar, nsh.size.y, clamp(uniforms.open, 0.0, 1.0)); }

// The piece of glass: the bar, growing upwards.
fn glass(p: vec2f) -> f32 {
  let size = nsh.size;
  let tall = height();
  return rounded(p, vec2f(size.x * 0.5, size.y - tall * 0.5), vec2f(size.x, tall) * 0.5, RADIUS);
}

fn behind(p: vec2f) -> vec3f {
  let c = sample_backdrop(p / nsh.size);
  return mix(vec3f(0.97, 0.95, 0.91), c.rgb, c.a);
}

fn luminance(c: vec3f) -> f32 { return dot(pow(max(c, vec3f(0.0)), vec3f(2.2)), LUMA); }

// The same color at another luminance.
fn relit(c: vec3f, l: f32) -> vec3f {
  let k = pow(l / max(luminance(c), 0.0005), 1.0 / 2.2);
  let lit = c * k;
  // What would be brighter than a channel can be turns to white instead.
  let over = max(max(lit.r, lit.g), lit.b);
  if (over <= 1.0) { return lit; }
  let grey = vec3f(pow(l, 1.0 / 2.2));
  return mix(grey, lit, (1.0 - grey.r) / max(over - grey.r, 0.001));
}

// What is behind the whole glass: how light (0 makes it dark glass, 1 light), and how colorful.
// The same for every pixel, yet worked out at each: a shader has no step that runs once a frame.
fn surroundings() -> vec2f {
  let tall = height();
  var light = 0.0;
  var color = 0.0;
  for (var x = 0; x < 9; x++) {
    for (var y = 0; y < 4; y++) {
      let c = behind(vec2f((f32(x) + 0.5) / 9.0 * nsh.size.x, nsh.size.y - tall * (f32(y) + 0.5) / 4.0));
      light += luminance(c);
      color += max(max(c.r, c.g), c.b) - min(min(c.r, c.g), c.b);
    }
  }
  return vec2f(smoothstep(0.285, 0.335, light / 36.0), smoothstep(0.08, 0.3, color / 36.0));
}

// A disc of samples on a golden spiral, turned by a different angle at every
// pixel: what is too fine for the samples becomes an even grain, not dots.
fn frosted(p: vec2f, radius: f32, turn: f32) -> vec3f {
  var sum = vec4f(0.0);
  for (var i = 0; i < 36; i++) {
    let t = (f32(i) + 0.5) / 36.0;
    let a = f32(i) * 2.39996 + turn;
    sum += vec4f(behind(p + vec2f(cos(a), sin(a)) * sqrt(t) * radius), 1.0) * exp(-2.0 * t);
  }
  return sum.rgb / sum.a;
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let aa = 0.7 / nsh.scale;
  let d = glass(p);
  let inside = 1.0 - smoothstep(-aa, aa, d);

  // Outside: a soft shadow, a little lower than the glass.
  let fade = 1.0 - smoothstep(uniforms.pad * 0.5, uniforms.pad, d);
  let shadow = (0.12 * exp(-max(glass(p - vec2f(0.0, 7.0)), 0.0) / 11.0) + 0.07 * exp(-max(d, 0.0) / 2.0)) * fade;
  if (inside <= 0.0) { return vec4f(0.0, 0.0, 0.0, shadow); }

  let open = clamp(uniforms.open, 0.0, 1.0);
  let pixel = p * nsh.scale;
  let turn = 6.2832 * fract(52.9829189 * fract(dot(pixel, vec2f(0.06711056, 0.00583715))));
  let g = 0.5;
  var n = vec2f(glass(p + vec2f(g, 0.0)) - glass(p - vec2f(g, 0.0)), glass(p + vec2f(0.0, g)) - glass(p - vec2f(0.0, g)));
  n /= max(length(n), 0.001);
  let depth = max(-d, 0.0);

  // The rim is a lens: round as a quarter of a circle, so it bends most at the outline.
  let x = 1.0 - clamp(depth / BEZEL, 0.0, 1.0);
  let lens = 1.0 - sqrt(max(1.0 - x * x, 0.0));
  let flat = smoothstep(0.0, 1.0, clamp(depth / BEZEL, 0.0, 1.0));
  let through = frosted(p - n * lens * BEND, mix(mix(1.5, 7.0, open), mix(6.0, 15.0, open), flat), turn);

  // The material lifts what is behind towards light, or sinks it towards dark, and
  // keeps its colors strong, as colored glass does; least at the rim.
  let around = surroundings();
  let light = around.x;
  let y = dot(through, LUMA);
  let hue = through - vec3f(y);
  let veil = mix(mix(0.36, 0.5, open), mix(0.52, 0.66, open), flat);
  // Over a page of text light glass is milkier, so that the lines stay faint under it.
  let lifted = vec3f(mix(y, 1.0, mix(0.84, veil, around.y))) + hue * mix(0.95, 0.8, open);
  let sunk = vec3f(mix(y, 0.05, veil * 0.7)) + hue * 0.85;
  var color = clamp(mix(sunk, lifted, light), vec3f(0.0), vec3f(1.0));

  // The ink turns where black and white read equally well. Towards that point the
  // glass grows more even, so the turn is a small step and the text always reads.
  let dark_ink = light >= 0.5;
  let ink = select(vec3f(1.0), vec3f(0.0), dark_ink);
  let sure = smoothstep(0.0, 1.0, abs(light * 2.0 - 1.0));
  var content = sample_content(uv);
  // The chapters come out from under the upper rim as it passes them.
  if (p.y < nsh.size.y - uniforms.bar) { content.a *= smoothstep(1.0, 12.0, depth); }
  // Up to a fifth of the ink is a tint of the glass (the chosen row), the rest is text.
  color = mix(color, ink, min(content.a, 0.2) * mix(1.0, 0.6, light));
  var l = mix(TURN, luminance(color), max(mix(0.45, 1.0, sure), 1.0 - flat));
  let safe = select(min(l, TURN - 0.012), max(l, TURN + 0.012), dark_ink);
  l = mix(l, safe, flat);
  color = relit(clamp(color, vec3f(0.0), vec3f(1.0)), l);

  // The light comes from the upper left: a thin line there, a weaker one across.
  let facing = dot(n, LIGHT);
  let line = smoothstep(1.3, 0.25, depth) * (0.08 + 0.8 * pow(max(facing, 0.0), 1.6) + 0.42 * pow(max(-facing, 0.0), 2.2));
  color = mix(color, vec3f(1.0), line);

  // How much is read: a ring, filled from the top.
  let q = p - vec2f(30.0, nsh.size.y - uniforms.bar * 0.5);
  let ring = 1.0 - smoothstep(-aa, aa, abs(length(q) - 9.5) - 1.5);
  let angle = fract(atan2(q.x, -q.y) / 6.2831853 + 1.0);
  let done = 1.0 - smoothstep(-0.008, 0.008, angle - clamp(uniforms.read, 0.0, 1.0) * 1.016 + 0.008);
  color = mix(color, ink, ring * mix(0.24, 1.0, done));

  color = mix(color, ink, clamp((content.a - 0.2) / 0.8, 0.0, 1.0));
  return vec4f(color, inside + (1.0 - inside) * shadow);
}`;

// ---- The page: a sample story ----

const MINUTES = 8;
const CHAPTERS: { title: string; text: string[] }[] = [
  {
    title: "Leaving late",
    text: [
      "The bus to the coast goes twice a day, and we missed the first one on purpose. The second leaves at four, when the market has packed up and the driver has time to talk.",
      "By the last houses the light had turned the color of weak tea. Nobody had a book open. People looked out, as you do at a fire.",
    ],
  },
  {
    title: "The salt path",
    text: [
      "From the stop it is an hour on foot. The path keeps to the old dike, a hand wider than it needs to be, with the marsh on one side and the fields on the other.",
      "You hear the bay before you see it. It is not a roar. It is closer to someone turning over in the next room.",
      "Halfway there is a bench with a view of nothing in particular. We sat on it for longer than we had walked.",
    ],
  },
  {
    title: "A room with one window",
    text: [
      "The house takes four guests and had two. Our room had a bed, a chair and one window, and the window had all the furniture one could want: a slope of grass, a strip of sand, the water.",
      "There was no key. When we asked, our host thought about it and said that there had been one, once.",
    ],
  },
  {
    title: "What the tide leaves",
    text: [
      "In the morning the bay was gone. The sea goes out here for two miles, and in its place lies a floor of ribbed sand with the sky in it.",
      "We walked out on it in borrowed boots and came back with our pockets full: a cork, a green stone, half a plate with a blue rim.",
      "Everything the tide leaves is worn to the same softness. It seemed a good way to be found.",
    ],
  },
  {
    title: "Supper at Ada's",
    text: [
      "There is one table and it is Ada's. You eat what she has made, and she has made it for whoever comes, so there is always too much.",
      "She told us which boats had been whose. Outside it went from blue to a deeper blue, and somebody lit the lamp without being asked.",
    ],
  },
  {
    title: "The first bus back",
    text: [
      "The first bus leaves at seven. We were at the stop at half past six, which is the only time in our lives we have been early for anything.",
      "The driver was the same. He looked at the boots, which we had forgotten to give back, and said that they all come back for that reason.",
    ],
  },
];
const LIST = CHAPTERS.length * ROW + EDGE * 2;

// ---- Its pictures ----

type Draw = (cx: CanvasRenderingContext2D, w: number, h: number) => void;

/** Fills from one color above to another below. */
const fade = (cx: CanvasRenderingContext2D, top: number, low: number, ...colors: string[]) => {
  const paint = cx.createLinearGradient(0, top, 0, low);
  colors.forEach((color, i) => paint.addColorStop(i / (colors.length - 1), color));
  return paint;
};
/** Land under a soft line through points from the left edge to the right, down to the foot. */
const land = (cx: CanvasRenderingContext2D, w: number, h: number, line: number[], fill: CanvasRenderingContext2D["fillStyle"]) => {
  const at = (i: number) => (i / (line.length - 1)) * w;
  cx.fillStyle = fill;
  cx.beginPath();
  cx.moveTo(0, line[0] * h);
  for (let i = 1; i < line.length; i++) {
    const middle = (at(i - 1) + at(i)) / 2;
    cx.bezierCurveTo(middle, line[i - 1] * h, middle, line[i] * h, at(i), line[i] * h);
  }
  cx.lineTo(w, h);
  cx.lineTo(0, h);
  cx.fill();
};
const disc = (cx: CanvasRenderingContext2D, x: number, y: number, r: number, fill: string, flat = 1) => {
  cx.fillStyle = fill;
  cx.beginPath();
  cx.ellipse(x, y, r, r * flat, 0, 0, Math.PI * 2);
  cx.fill();
};
/** A stroke lying on water. */
const glint = (cx: CanvasRenderingContext2D, x: number, y: number, width: number, height: number, fill: string) => {
  cx.fillStyle = fill;
  cx.beginPath();
  cx.roundRect(x - width / 2, y - height / 2, width, height, height / 2);
  cx.fill();
};
const boat = (cx: CanvasRenderingContext2D, x: number, y: number, size: number, hull: string, sail: string) => {
  cx.save();
  cx.translate(x, y);
  cx.scale(size, size);
  cx.fillStyle = sail;
  cx.beginPath();
  cx.moveTo(-1, -46);
  cx.quadraticCurveTo(24, -22, 22, -6);
  cx.lineTo(-1, -6);
  cx.closePath();
  cx.fill();
  cx.globalAlpha = 0.75;
  cx.beginPath();
  cx.moveTo(-5, -38);
  cx.lineTo(-5, -6);
  cx.lineTo(-20, -6);
  cx.closePath();
  cx.fill();
  cx.globalAlpha = 1;
  cx.fillStyle = hull;
  cx.beginPath();
  cx.moveTo(-28, -2);
  cx.lineTo(28, -2);
  cx.quadraticCurveTo(22, 12, 12, 12);
  cx.lineTo(-14, 12);
  cx.quadraticCurveTo(-24, 10, -28, -2);
  cx.fill();
  cx.restore();
};

const evening: Draw = (cx, w, h) => {
  const sun = w * 0.64;
  cx.fillStyle = fade(cx, 0, h * 0.5, "#3f4f9e", "#c0588f", "#ff9a62", "#ffd08a");
  cx.fillRect(0, 0, w, h);
  disc(cx, sun, h * 0.41, 46, "#fff0c2");
  land(cx, w, h, [0.36, 0.33, 0.4, 0.45, 0.47, 0.46, 0.43], "#a9508d");
  land(cx, w, h, [0.41, 0.4, 0.44, 0.485, 0.49, 0.485, 0.46], "#6f3d86");
  cx.fillStyle = fade(cx, h * 0.485, h, "#f58f6b", "#c65d8a", "#3a6fa8", "#146a86");
  cx.fillRect(0, h * 0.485, w, h);
  for (let i = 0; i < 15; i++) {
    const t = i / 14;
    glint(
      cx,
      sun + Math.sin(i * 2.3) * (6 + 22 * t),
      h * (0.505 + 0.47 * t),
      84 - 10 * Math.cos(i * 1.7) + 46 * t,
      4 + 9 * t,
      i % 3 ? "#ffc27a" : "#fff0c2",
    );
  }
  for (let i = 0; i < 9; i++)
    glint(cx, w * ((i * 0.37 + 0.07) % 1), h * (0.6 + 0.045 * i), 60 + 9 * i, 3 + 0.6 * i, i % 2 ? "#5b9cc4" : "#8a5aa6");
  boat(cx, w * 0.27, h * 0.72, 1.25, "#7c1f3f", "#fff4dc");
  boat(cx, w * 0.86, h * 0.57, 0.6, "#4a2a62", "#ffd9b0");
  land(cx, w, h, [0.86, 0.9, 0.955, 1.0, 1.03, 1.04, 1.04], "#0f4a4a");
  for (let i = 0; i < 26; i++) {
    const x = (i / 26) * w * 0.52;
    const foot = h * (0.9 + 0.16 * (x / w));
    cx.strokeStyle = i % 3 ? "#1d6b57" : "#58a05a";
    cx.lineWidth = 3;
    cx.lineCap = "round";
    cx.beginPath();
    cx.moveTo(x, foot + 20);
    cx.quadraticCurveTo(x + 2, foot - 16, x + 10 + (i % 4) * 3, foot - 30 - (i % 5) * 7);
    cx.stroke();
    if (i % 4 === 1) disc(cx, x + 12, foot - 40, 5, "#ff5d6c");
  }
};

const marsh: Draw = (cx, w, h) => {
  cx.fillStyle = fade(cx, 0, h * 0.5, "#39b0c9", "#c9f0e4");
  cx.fillRect(0, 0, w, h);
  disc(cx, w * 0.2, h * 0.2, 52, "#ffffff", 0.42);
  disc(cx, w * 0.31, h * 0.22, 40, "#ffffff", 0.4);
  land(cx, w, h, [0.42, 0.38, 0.41, 0.36, 0.39], "#2f8f8b");
  land(cx, w, h, [0.47, 0.45, 0.46, 0.47, 0.44], "#f2c230");
  land(cx, w, h, [0.55, 0.53, 0.5, 0.52, 0.55], "#7cb342");
  land(cx, w, h, [0.68, 0.7, 0.62, 0.58, 0.6], "#3f8f3f");
  cx.fillStyle = "#fbeecb";
  cx.beginPath();
  cx.moveTo(w * 0.6, h * 0.515);
  cx.bezierCurveTo(w * 0.42, h * 0.62, w * 0.78, h * 0.68, w * 0.52, h * 0.8);
  cx.bezierCurveTo(w * 0.4, h * 0.88, w * 0.3, h * 0.92, w * 0.26, h);
  cx.lineTo(w * 0.6, h);
  cx.bezierCurveTo(w * 0.62, h * 0.9, w * 0.84, h * 0.8, w * 0.8, h * 0.72);
  cx.bezierCurveTo(w * 0.76, h * 0.62, w * 0.55, h * 0.6, w * 0.625, h * 0.515);
  cx.fill();
  disc(cx, w * 0.14, h * 0.8, w * 0.16, "#2a9fb8", 0.32);
  disc(cx, w * 0.93, h * 0.9, w * 0.17, "#2a9fb8", 0.34);
  disc(cx, w * 0.12, h * 0.79, w * 0.09, "#9fe0e0", 0.22);
};

const slope: Draw = (cx, w, h) => {
  cx.fillStyle = fade(cx, 0, h * 0.36, "#ffcf5c", "#fff0bd");
  cx.fillRect(0, 0, w, h);
  cx.fillStyle = fade(cx, h * 0.3, h * 0.62, "#1f5fd0", "#26b3d6");
  cx.fillRect(0, h * 0.3, w, h);
  for (let i = 0; i < 8; i++)
    glint(cx, w * ((i * 0.29 + 0.1) % 1), h * (0.34 + 0.03 * i), 40 + 8 * i, 3 + 0.4 * i, i % 2 ? "#6fd3ea" : "#3f86e6");
  boat(cx, w * 0.72, h * 0.39, 0.7, "#c9302c", "#ffffff");
  land(cx, w, h, [0.5, 0.56, 0.6, 0.61, 0.66], "#fbdc9a");
  land(cx, w, h, [0.6, 0.64, 0.72, 0.78, 0.86], "#e2562f");
  land(cx, w, h, [0.7, 0.72, 0.82, 0.9, 0.98], "#0f7d5c");
  land(cx, w, h, [0.86, 0.84, 0.93, 1.0, 1.05], "#0a5a48");
};

const tide: Draw = (cx, w, h) => {
  cx.fillStyle = fade(cx, 0, h * 0.4, "#ff8fa3", "#ffd6b8");
  cx.fillRect(0, 0, w, h);
  disc(cx, w * 0.3, h * 0.24, 30, "#fffbe8");
  cx.fillStyle = fade(cx, h * 0.38, h, "#e98a5c", "#b4487a", "#5d2f7a");
  cx.fillRect(0, h * 0.38, w, h);
  for (let i = 0; i < 9; i++) {
    const y = h * (0.42 + 0.0072 * i * (i + 5));
    glint(cx, w * ((i * 0.41 + 0.25) % 1), y, w * (0.44 + 0.05 * i), 5 + 2.4 * i, i % 2 ? "#ffd6b8" : "#4fc4cf");
    glint(cx, w * ((i * 0.41 + 0.8) % 1), y + 6 + i, w * 0.3, 3 + 1.2 * i, "#ff8fa3");
  }
  disc(cx, w * 0.78, h * 0.86, 15, "#1f9d78", 0.7);
  disc(cx, w * 0.87, h * 0.9, 8, "#fff0c2", 0.7);
};

const night: Draw = (cx, w, h) => {
  cx.fillStyle = fade(cx, 0, h * 0.62, "#0b1240", "#243a94", "#5a5fc0");
  cx.fillRect(0, 0, w, h);
  for (let i = 0; i < 34; i++) disc(cx, w * ((i * 0.617) % 1), h * 0.42 * ((i * 0.377) % 1), i % 5 ? 1 : 1.8, "#dfe6ff");
  disc(cx, w * 0.78, h * 0.18, 24, "#fff3cf");
  disc(cx, w * 0.78 + 10, h * 0.18 - 5, 21, "#142060");
  land(cx, w, h, [0.6, 0.54, 0.58, 0.63, 0.6], "#111a52");
  const x = w * 0.36;
  const y = h * 0.6;
  cx.fillStyle = "#070c2e";
  cx.beginPath();
  cx.moveTo(x - 62, y);
  cx.lineTo(x, y - 46);
  cx.lineTo(x + 62, y);
  cx.fill();
  cx.fillRect(x - 50, y - 4, 100, 50);
  for (const dx of [-32, 12]) {
    cx.fillStyle = "#ffc247";
    cx.beginPath();
    cx.roundRect(x + dx, y + 8, 20, 22, 3);
    cx.fill();
  }
  land(cx, w, h, [0.68, 0.69, 0.7, 0.71, 0.7], "#0d3a5e");
  for (let i = 0; i < 9; i++)
    glint(cx, x + (i % 2 ? 12 : -12), h * (0.73 + 0.031 * i), 34 + 7 * i, 4 + 0.7 * i, i % 3 ? "#ff9d3c" : "#ffd98a");
  for (let i = 0; i < 6; i++) glint(cx, w * (0.7 + 0.24 * ((i * 0.37) % 1)), h * (0.76 + 0.04 * i), 50, 4, "#3f7fd0");
};

/** The picture before each chapter that has one, after the first. */
const PICTURES: { at: number; label: string; draw: Draw }[] = [
  { at: 1, label: "Picture: a pale path through the marsh", draw: marsh },
  { at: 2, label: "Picture: the slope, the sand and the water", draw: slope },
  { at: 3, label: "Picture: pools left on the sand by the tide", draw: tide },
  { at: 4, label: "Picture: a house at night with the lamps lit", draw: night },
];

/** Line icons in a box of 20 points. */
const ICONS = {
  "chevron-up": "M5 12.5 10 7.5 15 12.5",
  "chevron-down": "M5 7.5 10 12.5 15 7.5",
};
type IconName = keyof typeof ICONS;

function Icon(props: { name: IconName; size: number; tint: string }) {
  return (
    <Canvas
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.strokeStyle = props.tint;
        cx.lineWidth = 1.6;
        cx.lineCap = cx.lineJoin = "round";
        cx.stroke(new Path2D(ICONS[props.name]));
      }}
    />
  );
}

/** Fills a phone from edge to edge and stands in the column of a wide window. */
function Picture(props: { label: string; draw: Draw; height: number }) {
  const wide = () => windowSize().width > 640;
  return (
    <Canvas
      accessibilityLabel={props.label}
      style={{ height: props.height, marginTop: 28, marginHorizontal: wide() ? 0 : -24, borderRadius: wide() ? 20 : 0, overflow: "hidden" }}
      draw={(cx, size) => props.draw(cx, size.width, size.height)}
    />
  );
}

function App() {
  setColorScheme("light");
  let scroller!: ScrollRef;
  let bar: ViewRef | undefined;
  const tops: number[] = [];
  const chapter = signal(0);
  const left = signal(MINUTES);
  const length = signal(1);
  const scrolled = createAnimatedValue(0);

  // How far the glass is pulled up: 0 the bar, -LIST the chapters.
  const pull = createAnimatedValue(0);
  const grown = pull.interpolate({ inputRange: [-LIST, 0], outputRange: [1, 0] });
  const open = signal(false);
  // The chapters stay until the glass has closed over them.
  const rows = signal(false);
  // Return, Space or Escape is on its way: no motion for the keyboard.
  let typed = false;

  const settle = async (next: boolean, velocity?: number) => {
    const still = reduceMotion() || typed;
    typed = false;
    open.set(next);
    if (next) {
      rows.set(true);
      // So that Escape closes it, however it was opened.
      bar?.focus();
    }
    const to = next ? -LIST : 0;
    if (still) pull.set(to);
    else await pull.spring(to, { stiffness: 700, damping: 53, velocity });
    if (!open()) rows.set(false);
  };
  // A chapter chosen in the list stays the one shown until the reader scrolls on.
  let chosen: number | undefined;
  const go = (index: number) => {
    chapter.set(index);
    chosen = index === 0 ? 0 : Math.min(tops[index] - 72, length());
    scroller.scrollTo({ y: chosen, animated: false });
    settle(false);
  };
  const follow = (y: number, content: number, height: number) => {
    length.set(Math.max(1, content - height));
    left.set(Math.ceil((1 - Math.min(1, Math.max(0, y / length()))) * MINUTES));
    if (chosen !== undefined && Math.abs(y - chosen) < 48) return;
    chosen = undefined;
    // The chapter whose heading has passed the middle of the window.
    let at = 0;
    tops.forEach((top, index) => {
      if (y + height / 2 >= top) at = index;
    });
    // The last chapter is short: it counts once the page is at its end.
    chapter.set(y >= length() - 1 ? CHAPTERS.length - 1 : at);
  };

  const width = () => Math.min(420, windowSize().width - 32);
  return (
    <View style={{ flex: 1, backgroundColor: PAPER }}>
      <Scroll
        ref={scroller}
        scrollValue={scrolled}
        scrollEventThrottle={50}
        onScroll={(e) => follow(e.offset.y, e.contentSize.height, e.size.height)}
        scrollbar={false}
        style={{ flex: 1 }}
        contentStyle={{ paddingHorizontal: 24, paddingTop: 44, paddingBottom: 220, alignItems: "center" }}
      >
        <View
          onLayout={({ bounds }) => length.set(Math.max(1, bounds.size.height + 264 - windowSize().height))}
          style={{ width: "100%", maxWidth: 560 }}
        >
          <Text style={{ fontSize: 14, color: MUTED }}>{`Field notes · ${MINUTES} min`}</Text>
          <Text role="header" style={{ fontSize: 32, lineHeight: 38, fontWeight: "700", letterSpacing: -0.7, color: TEXT, marginTop: 8 }}>
            The slow road to Marram Bay
          </Text>
          {/* As tall as the window leaves, so that the bar floats over it at first. */}
          <Picture label="Picture: the bay in the evening" draw={evening} height={Math.max(380, windowSize().height - 158)} />
          <Each of={CHAPTERS}>
            {(item, index) => (
              <>
                <Each of={PICTURES.filter((picture) => picture.at === index())}>
                  {(picture) => <Picture label={picture().label} draw={picture().draw} height={Math.min(420, windowSize().width * 0.92)} />}
                </Each>
                <View onLayout={({ bounds }) => (tops[index()] = bounds.origin.y + 44 + 36)} style={{ paddingTop: 36, gap: 16 }}>
                  <Text role="header" style={{ fontSize: 24, lineHeight: 30, fontWeight: "700", letterSpacing: -0.4, color: TEXT }}>
                    {item().title}
                  </Text>
                  <Each of={item().text}>{(text) => <Text style={{ fontSize: 18, lineHeight: 29, color: BODY }}>{text()}</Text>}</Each>
                </View>
              </>
            )}
          </Each>
        </View>
      </Scroll>

      {/* A press on the page closes the chapters. */}
      <If when={open()}>
        <View
          accessibilityLabel="Close the chapters"
          onPress={() => settle(false)}
          style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0 }}
        />
      </If>

      <View style={{ pointerEvents: "box-none", position: "absolute", left: 0, right: 0, bottom: 20, alignItems: "center" }}>
        <ShaderEffect
          source={GLASS}
          maxSampleOffset={PAD}
          uniforms={{ open: grown, read: scrolled.interpolate({ inputRange: [0, length()], outputRange: [0, 1] }), bar: BAR, pad: PAD }}
          onKeyDown={(e) => {
            typed = e.key === "Enter" || e.key === " " || e.key === "Escape";
            if (e.key === "Escape" && open()) settle(false);
          }}
          style={{ pointerEvents: "box-none", width: width(), height: BAR + LIST, justifyContent: "flex-end" }}
        >
          <View
            pan={{ y: pull }}
            onPanStart={() => {
              typed = false;
              rows.set(true);
            }}
            onPanEnd={(e) => settle((e.value?.y ?? 0) + e.velocity.y * 0.12 < -LIST / 2, e.velocity.y)}
            style={{ pointerEvents: "box-none", width: width(), height: BAR + LIST, justifyContent: "flex-end" }}
          >
            <If when={rows()}>
              <View
                accessibilityLabel="Chapters"
                style={{
                  position: "absolute",
                  left: 0,
                  right: 0,
                  top: 0,
                  height: LIST,
                  padding: EDGE,
                  borderRadius: 30,
                  backgroundColor: PLAIN,
                  pointerEvents: open() ? "auto" : "none",
                }}
              >
                <Each of={CHAPTERS}>
                  {(item, index) => (
                    <Button
                      testID={`chapter-${index()}`}
                      accessibilityState={{ selected: chapter() === index() }}
                      onPress={() => go(index())}
                      style={{
                        height: ROW,
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 12,
                        paddingHorizontal: 14,
                        borderRadius: 20,
                        backgroundColor: chapter() === index() ? "rgba(255,255,255,0.13)" : undefined,
                      }}
                      hoverStyle={{ backgroundColor: "rgba(255,255,255,0.07)" }}
                      activeStyle={{ backgroundColor: "rgba(255,255,255,0.16)" }}
                      focusVisibleStyle={{ outlineStyle: "solid", outlineWidth: 2, outlineColor: ON_GLASS, outlineOffset: -2 }}
                    >
                      <Text style={{ width: 16, fontSize: 15, color: ON_GLASS }}>{String(index() + 1)}</Text>
                      <Text
                        style={{
                          flex: 1,
                          fontSize: 16,
                          fontWeight: chapter() === index() ? "600" : "400",
                          color: ON_GLASS,
                          numberOfLines: 1,
                        }}
                      >
                        {item().title}
                      </Text>
                    </Button>
                  )}
                </Each>
              </View>
            </If>
            <Button
              ref={(view) => (bar = view)}
              testID="bar"
              accessibilityLabel={`Chapters. ${CHAPTERS[chapter()].title}, ${left() ? `${left()} ${left() === 1 ? "minute" : "minutes"} left` : "finished"}`}
              accessibilityState={{ expanded: open() }}
              onPress={() => settle(!open())}
              style={{
                height: BAR,
                flexDirection: "row",
                alignItems: "center",
                gap: 8,
                paddingLeft: 52,
                paddingRight: 16,
                borderRadius: 30,
                backgroundColor: PLAIN,
              }}
              focusVisibleStyle={{ outlineStyle: "solid", outlineWidth: 2, outlineColor: ON_GLASS, outlineOffset: -5 }}
            >
              <Text style={{ flex: 1, fontSize: 16, fontWeight: "600", color: ON_GLASS, numberOfLines: 1 }}>
                {CHAPTERS[chapter()].title}
              </Text>
              <Text style={{ fontSize: 14, color: ON_GLASS }}>{left() ? `${left()} min left` : "Finished"}</Text>
              <Icon name={open() ? "chevron-down" : "chevron-up"} size={18} tint={ON_GLASS} />
            </Button>
          </View>
        </ShaderEffect>
      </View>
    </View>
  );
}

mount(App);
