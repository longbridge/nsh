// Inspired by Peel-able sticker collection by Mehran (@AetherMaker): https://kitesmotion.com/a/peel-able-sticker-collection-078235
//
// A travel journal and its sheet of stickers. Pull one: it rolls off its backing
// after the finger, comes free, turns its face up, and is stuck down where it is
// let go. It can be peeled off the page the same way, moved, or put back.
//
// The page and its words are ordinary views. One transparent shader above them
// draws every sticker: a point's ray is met with the profile of the sheet that is
// held (a flat part, a bend, a flat part), so the finger only moves animated
// values. Nothing is drawn at rest. The shader's children are never seen: they are
// the stickers' prints.
//
// What to take: the shader `SCENE` with `STICKERS` and what prints them, and from
// `App` the part from "The one in the hand" to `carry`: peeling, coming free,
// sticking down. `layout` and `home` say where the page and the sheet are.

import {
  Canvas,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  Easing,
  type GestureResponderEvent,
  mount,
  Path2D,
  platform,
  reduceMotion,
  Scroll,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

type Ink = { d: string; fill?: string; line?: string; width?: number };
type Sticker = {
  name: string;
  /** The drawing's own size, without its white border. */
  box: [number, number];
  /** Its longer side on the page, in points, and how far it leans, in degrees. */
  size: number;
  lean: number;
  /** How far its edge lies from its middle in twelve directions 30 degrees apart, printed large. */
  reach: number[];
  /** Parts of the border that fill gaps in the drawing. */
  back?: string;
  art: Ink[];
};

const dot = (x: number, y: number, r: number) => `M${x - r} ${y}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0Z`;
const WHITE = "#fdfdfd";
const STICKERS: Sticker[] = [
  {
    name: "Slow whale", box: [140, 74], size: 78, lean: -5, reach: [114, 80, 65, 61, 84, 106, 110, 98, 75, 61, 101, 122],
    art: [
      { d: "M4 42C6 18 34 6 62 10C84 13 97 34 112 25C107 20 103 13 102 5C110 4 117 8 121 16C125 9 132 5 140 6C139 16 132 23 124 27C122 50 100 70 62 70C26 70 3 62 4 42Z", fill: "#23415f" },
      { d: "M10 50C26 56 48 56 64 50M18 59C32 64 46 63 58 59", line: WHITE, width: 2.6 },
      { d: dot(27, 37, 3), fill: WHITE },
    ],
  },
  {
    name: "Noon", box: [100, 100], size: 66, lean: 0, reach: [112, 112, 112, 112, 112, 112, 112, 112, 112, 112, 112, 112],
    art: [
      { d: dot(50, 50, 48), fill: "#eea52b" },
      { d: dot(50, 50, 17), fill: WHITE },
      {
        d: Array.from({ length: 12 }, (_, i) => {
          const a = (i * Math.PI) / 6;
          return `M${50 + 25 * Math.cos(a)} ${50 + 25 * Math.sin(a)}L${50 + (i % 2 ? 33 : 39) * Math.cos(a)} ${50 + (i % 2 ? 33 : 39) * Math.sin(a)}`;
        }).join(""),
        line: WHITE,
        width: 5,
      },
    ],
  },
  {
    name: "Passing rain", box: [110, 96], size: 70, lean: 4, reach: [105, 92, 101, 95, 111, 102, 105, 104, 94, 94, 88, 101],
    art: [
      { d: "M28 60C12 60 5 50 6 40C7 29 16 23 26 24C30 10 42 4 54 5C68 6 77 14 80 26C94 24 104 32 104 43C104 54 95 60 84 60Z", fill: "#6a93cf" },
      { d: "M34 72L28 88M56 72L50 88M78 72L72 88", line: "#6a93cf", width: 8 },
    ],
  },
  {
    name: "Good pear", box: [92, 112], size: 74, lean: -5, reach: [87, 111, 117, 113, 118, 111, 87, 54, 79, 110, 130, 118],
    art: [
      { d: "M44 34C54 34 60 41 62 51C65 64 85 68 85 87C85 102 69 109 46 109C23 109 7 102 7 87C7 68 25 64 28 51C30 41 35 34 44 34Z", fill: "#7f9a3c" },
      { d: "M49 27C48 12 61 3 81 5C82 21 68 31 49 27Z", fill: "#7f9a3c" },
    ],
  },
  {
    name: "Hello", box: [128, 58], size: 84, lean: -7, reach: [108, 99, 75, 52, 90, 111, 109, 91, 78, 51, 58, 93],
    back: "M20 34L34 26H50L92 36L100 46L20 48Z",
    art: [{ d: "M8 48C22 40 31 20 27 10C23 4 18 18 17 50C20 38 28 31 32 35C36 40 29 51 38 50C47 48 55 38 51 33C45 28 40 50 52 50C62 48 71 22 66 11C61 5 55 49 66 50C76 48 85 22 80 11C75 5 69 49 80 50C87 50 87 32 97 32C108 32 108 50 97 50C87 50 88 34 98 33C104 38 112 38 120 33", line: "#dd5440", width: 6.4 }],
  },
  {
    name: "Harbour", box: [84, 100], size: 70, lean: 6, reach: [102, 114, 107, 108, 108, 114, 102, 77, 104, 114, 104, 77],
    art: [
      { d: dot(42, 15, 9), line: "#dd5440", width: 7 },
      { d: "M42 25V90M24 38H60M8 60C10 80 24 91 42 91C60 91 74 80 76 60M8 60L4 72M8 60L19 68M76 60L80 72M76 60L65 68", line: "#dd5440", width: 8 },
    ],
  },
  {
    name: "Two peaks", box: [120, 84], size: 78, lean: -3, reach: [113, 133, 121, 82, 122, 133, 114, 68, 80, 76, 58, 68],
    art: [
      { d: "M4 80L46 8L68 44L80 26L116 80Z", fill: "#2f7a68", line: "#2f7a68", width: 5 },
      { d: "M46 14L32 38L40 44L47 34L55 44L60 36Z", fill: WHITE },
    ],
  },
  {
    name: "Late moon", box: [100, 100], size: 70, lean: -8, reach: [101, 114, 112, 106, 100, 95, 92, 91, 95, 104, 100, 105],
    art: [
      { d: "M58 6C33 8 12 26 12 52C12 78 32 95 56 95C72 95 86 87 93 74C72 78 50 66 48 42C47 26 51 14 58 6Z", fill: "#56589c" },
      { d: "M76 20L80 31L91 35L80 39L76 50L72 39L61 35L72 31Z", fill: "#56589c", line: "#56589c", width: 3 },
    ],
  },
];

// Prints are described large, with a white border of RIM points.
const RIM = 13;
const unit = (s: Sticker) => Math.min(206 / s.box[0], 212 / s.box[1]);
/** A sticker's size on the page beside its large print. */
const small = (s: Sticker) => s.size / (Math.max(s.box[0], s.box[1]) * unit(s) + 2 * RIM);
const boxOf = (s: Sticker) => [(s.box[0] * unit(s) + 2 * RIM) * small(s), (s.box[1] * unit(s) + 2 * RIM) * small(s)];

/** Where each print lies in the shader's picture, `fine` times its size on the page. */
const FINE = 2;
const CELLS = (() => {
  let x = 0, y = 0, tall = 0;
  return STICKERS.map((s) => {
    const [w, h] = boxOf(s).map((n) => n * FINE + 12);
    if (x + w > 356) [x, y, tall] = [0, y + tall, 0];
    const cell = { x: x + w / 2, y: y + h / 2, w, h };
    x += w;
    tall = Math.max(tall, h);
    return cell;
  });
})();
const PRINTS = { width: 356, height: Math.max(...CELLS.map((c) => c.y + c.h / 2)) };

const paths = new Map<string, Path2D>();
const path = (d: string) => paths.get(d) ?? (paths.set(d, new Path2D(d)), paths.get(d)!);

/** Prints a sticker around (0, 0), k times its open size. */
function print(cx: CanvasRenderingContext2D, s: Sticker, k: number) {
  const zoom = unit(s) * k;
  cx.save();
  cx.scale(zoom, zoom);
  cx.translate(-s.box[0] / 2, -s.box[1] / 2);
  cx.lineJoin = "round";
  cx.lineCap = "round";
  cx.fillStyle = cx.strokeStyle = "#fdfdfd";
  for (const ink of s.art) {
    cx.lineWidth = (ink.width ?? 0) + (2 * RIM) / unit(s);
    cx.stroke(path(ink.d));
    if (ink.fill) cx.fill(path(ink.d));
  }
  if (s.back) cx.fill(path(s.back));
  for (const ink of s.art) {
    if (ink.fill) {
      cx.fillStyle = ink.fill;
      cx.fill(path(ink.d));
    }
    if (ink.line) {
      cx.strokeStyle = ink.line;
      cx.lineWidth = ink.width ?? 1;
      cx.stroke(path(ink.d));
    }
  }
  cx.restore();
}

const BEND = 11; // the bend's radius, in points
/** The part of a sticker that has to come up before the rest lets go. */
const LOOSE = 0.72;
/** How far the finger pulls until then: the sheet folds back over itself. */
const freeAt = (length: number) => 2 * LOOSE * length - Math.PI * BEND;

const SCENE = /* wgsl */ `
struct Uniforms {
  scale: f32, who: f32,
  pull: vec2f,                // how far the finger has pulled, in points of the page
  way: vec2f,                 // the direction it came free in
  free: f32, land: f32,       // face up in the hand; stuck down again
  rise: f32,                  // how far above the finger it is held once free
  base: vec4f,                // where the held one was: middle, lean
  reach: array<vec4f, 3>,
  seat: array<vec4f, 8>,      // middle, lean, on the sheet
  home: array<vec4f, 8>,      // its place on the sheet: middle, lean
  order: array<vec4f, 2>,     // the stickers from the lowest to the topmost
  cell: array<vec4f, 8>,      // middle and half size of its print
}
const PI = 3.14159265;
const EYE = 900.0;            // how high the eye is
const LIGHT = vec2f(0.42, -0.62); // toward the light, per point of height
const SHADE = vec3f(0.13, 0.16, 0.19);

var<private> col: vec4f;      // straight alpha: the page shows through
var<private> px: f32;

fn turn(p: vec2f, a: f32) -> vec2f { let c = cos(a); let s = sin(a); return vec2f(p.x * c - p.y * s, p.x * s + p.y * c); }
fn put(c: vec3f, a_: f32) {
  let a = clamp(a_, 0.0, 1.0);
  let all = a + col.a * (1.0 - a);
  if (all > 0.0) { col = vec4f((c * a + col.rgb * col.a * (1.0 - a)) / all, all); }
}
/** The print of sticker i at p points from its middle. */
fn ink(i: i32, p: vec2f) -> vec4f {
  let cell = uniforms.cell[i];
  if (any(abs(p) * ${FINE}.0 > cell.zw - 1.0)) { return vec4f(0.0); }
  return sample_content((cell.xy + p * ${FINE}.0) / nsh.size);
}
/** Its shape, blurred over r points. */
fn soft(i: i32, p: vec2f, r: f32) -> f32 {
  let n = select(12, 32, r > 5.0);
  var a = 0.0;
  for (var j = 0; j < n; j++) {
    let f = f32(j) + 0.5;
    a += ink(i, p + r * sqrt(f / f32(n)) * vec2f(cos(f * 2.39996), sin(f * 2.39996))).a;
  }
  return a / f32(n);
}
/** Printed paper with a little gloss. tilt: how far it leans toward its bend. */
fn face(c: vec3f, p: vec2f, tilt: f32) -> vec3f {
  let wash = smoothstep(60.0, -60.0, dot(p, vec2f(0.45, 0.89)) + tilt * 40.0);
  return clamp(c * (0.955 - 0.13 * smoothstep(0.3, 1.5, tilt)) + 0.045 * wash, vec3f(0.0), vec3f(1.0));
}
fn under(tilt: f32) -> vec3f { return mix(vec3f(0.80, 0.81, 0.82), vec3f(0.945, 0.948, 0.945), smoothstep(1.4, 2.7, tilt)); }

/** The sheet seen from its side: flat from c on, bent by beta over the radius r, flat again; all leaning by omega. */
struct Side { c: f32, beta: f32, omega: f32, r: f32, move_: vec2f }
struct Meet { t: f32, u: f32, tilt: f32, a: f32, deep: f32 }

fn lean(p: vec2f, w: f32) -> vec2f { let c = cos(w); let s = sin(w); return vec2f(p.x * c + p.y * s, p.y * c - p.x * s); }
fn along(s: Side, u: f32) -> vec2f {
  let d = s.c - u;
  if (d <= 0.0) { return vec2f(u, 0.0); }
  let q = min(d / s.r, s.beta);
  return vec2f(s.c - s.r * sin(q), s.r - s.r * cos(q)) + vec2f(-cos(s.beta), sin(s.beta)) * max(d - s.r * s.beta, 0.0);
}
/** Where a ray meets the sheet, the nearest to the eye first. */
fn meet(s: Side, from_: vec2f, way: vec2f) -> array<Meet, 4> {
  let o = lean(from_ - s.move_, -s.omega);
  let d = lean(way, -s.omega);
  var m: array<Meet, 4>;
  for (var i = 0; i < 4; i++) { m[i] = Meet(-1e5, 0.0, 0.0, 0.0, 1.0); }
  if (abs(d.y) > 1e-4) {
    let t = -o.y / d.y;
    let x = o.x + d.x * t;
    if (x >= s.c) { m[0] = Meet(t, x, s.omega, 1.0, 1.0); }
  }
  let w = o - vec2f(s.c, s.r);
  let l = length(d);
  let far = abs(d.x * w.y - d.y * w.x) / l;
  if (far < s.r + px) {
    let half_ = sqrt(max(s.r * s.r - far * far, 0.0)) / l;
    let mid = -dot(w, d) / (l * l);
    for (var i = 0; i < 2; i++) {
      let t = mid + select(-half_, half_, i == 1);
      let q = w + d * t;
      var a = atan2(-q.x, -q.y);
      if (a < -1e-3) { a += 2.0 * PI; }
      if (a <= s.beta) { m[1 + i] = Meet(t, s.c - s.r * a, a + s.omega, 1.0 - sqrt(1.0 - clamp((s.r - far) / px + 0.5, 0.0, 1.0)), smoothstep(0.0, 11.0, s.r - far)); }
    }
  }
  let e = vec2f(s.c - s.r * sin(s.beta), s.r - s.r * cos(s.beta));
  let b = vec2f(-cos(s.beta), sin(s.beta));
  let k = d.x * b.y - d.y * b.x;
  if (abs(k) > 1e-4) {
    let q = e - o;
    let t = (q.x * b.y - q.y * b.x) / k;
    let on = dot(o + d * t - e, b);
    if (on > 0.0) { m[3] = Meet(t, s.c - s.r * s.beta - on, s.beta + s.omega, 1.0, 1.0); }
  }
  for (var i = 0; i < 3; i++) {
    for (var j = 0; j < 3 - i; j++) {
      if (m[j].t < m[j + 1].t) { let x = m[j]; m[j] = m[j + 1]; m[j + 1] = x; }
    }
  }
  return m;
}
fn reach(d: vec2f) -> f32 {
  let a = (atan2(d.y, d.x) / PI * 6.0 + 12.0) % 12.0;
  let i = i32(a) % 12;
  let j = (i + 1) % 12;
  return mix(uniforms.reach[i / 4][i % 4], uniforms.reach[j / 4][j % 4], fract(a));
}

fn rest(i: i32, p: vec2f) {
  put(SHADE, 0.34 * soft(i, p + vec2f(-0.6, -1.6), 2.6));
  let tx = ink(i, p);
  put(face(tx.rgb, p, 0.0), tx.a);
}

fn held(at: vec2f) {
  let U = uniforms;
  let i = i32(U.who);
  let p = turn((at - U.base.xy) / U.scale, -U.base.z);
  let pull = turn(U.pull - vec2f(0.0, U.rise * U.free), -U.base.z);
  let far = length(pull);
  let loose = U.free > 0.0 || U.land > 0.0;
  if (far < 0.3 && !loose) { rest(i, p); return; }

  // The fold runs across the pull; once free it keeps the direction it came off in.
  let d = select(pull / max(far, 0.001), turn(U.way, -U.base.z), loose);
  let n = vec2f(-d.y, d.x);
  let along_ = dot(pull, d);
  let across = dot(pull, n);
  let low = -reach(-d);
  let high = reach(d);
  // How much has come up for the edge to be under the finger.
  let most = (high - low) * ${LOOSE};
  let reached = select(far, 2.0 * most - PI * ${BEND}.0, loose);
  var s = (reached + PI * ${BEND}.0) * 0.5;
  if (reached <= PI * ${BEND}.0) {
    s = min(pow(6.0 * ${BEND * BEND}.0 * reached, 0.3333), PI * ${BEND}.0);
    for (var k = 0; k < 4; k++) { s -= (s - ${BEND}.0 * sin(s / ${BEND}.0) - reached) / max(1.0 - cos(s / ${BEND}.0), 0.02); }
  }
  var side = Side(low + s, PI, 0.0, ${BEND}.0, vec2f(0.0));
  if (loose) {
    let f = U.free;
    let l = U.land;
    side.c = mix(mix(side.c, high, smoothstep(0.0, 0.4, f)), low, l);
    side.beta = mix(PI, 0.42, smoothstep(0.0, 1.0, f));
    side.r = mix(${BEND}.0, 80.0, smoothstep(0.35, 1.0, f));
    // The held edge stays with the hand; stuck down, every point lies where it belongs.
    let edge = along(side, low);
    side.move_ = vec2f(mix(low + along_ - edge.x, along_, l), 7.0 * f * (1.0 - l));
  }
  let q = p - n * select(0.0, across, loose);
  let u = dot(q, d);
  let v = dot(q, n);

  // Its shadow: follow the light from this point up to the sheet.
  let light = turn(LIGHT, -U.base.z);
  let shade_ = meet(side, vec2f(u, 0.0), vec2f(dot(light, d), 1.0));
  var dark = 0.0;
  for (var k = 0; k < 4; k++) {
    let h = shade_[k];
    if (h.t < -1e4) { continue; }
    let up = max(h.t, 0.0);
    let a = soft(i, d * h.u + n * (v + dot(light, n) * up), 2.6 + 0.4 * up) * h.deep;
    // What lies flat has the small shadow of a sticker at rest, and casts none on itself.
    if (up > 0.5) { dark = max(dark, a * smoothstep(0.5, 6.0, up) * (0.34 - 0.14 * smoothstep(5.0, 40.0, up))); }
  }
  if (!loose || U.land > 0.0) {
    let flat = side.move_.x;
    if (u - flat + 1.6 > side.c) { put(SHADE, 0.34 * soft(i, d * (u - flat) + n * v + vec2f(-0.6, -1.6), 2.6)); }
  }
  put(SHADE, dark);

  // The sheet itself, the lowest part first.
  let hit = meet(side, vec2f(u, 0.0), vec2f(-u / EYE, 1.0));
  for (var k = 3; k >= 0; k--) {
    let h = hit[k];
    if (h.t < -1e4 || h.a <= 0.0) { continue; }
    let w = d * h.u + n * (v - v / EYE * h.t);
    let tx = ink(i, w);
    if (tx.a <= 0.0) { continue; }
    var c = under(h.tilt);
    if (dot(vec2f(sin(h.tilt), cos(h.tilt)), vec2f(-u / EYE, 1.0)) >= 0.0) {
      c = face(tx.rgb, w, h.tilt);
      if (h.t < 0.5) { c *= 1.0 - 0.9 * dark; }
    }
    put(c, tx.a * h.a);
  }
}

fn shade(uv: vec2f) -> vec4f {
  let U = uniforms;
  let at = uv * nsh.size;
  px = 1.0 / (nsh.scale * U.scale);
  col = vec4f(0.0);
  let who = i32(U.who);
  // The shapes the stickers leave on their sheet.
  for (var i = 0; i < 8; i++) {
    let p = turn((at - U.home[i].xy) / U.scale, -U.home[i].z);
    if (max(abs(p.x), abs(p.y)) > 48.0) { continue; }
    let a = ink(i, p).a;
    put(vec3f(0.80, 0.825, 0.84), a);
    put(vec3f(0.70, 0.73, 0.75), a * (1.0 - soft(i, p + vec2f(-0.5, -1.4), 2.0)));
  }
  for (var k = 0; k < 8; k++) {
    let i = i32(U.order[k / 4][k % 4]);
    if (i == who) { continue; }
    let p = turn((at - U.seat[i].xy) / U.scale, -U.seat[i].z);
    if (max(abs(p.x), abs(p.y)) > 52.0) { continue; }
    rest(i, p);
  }
  if (who >= 0) { held(at); }
  return col;
}`;

// ---------------------------------------------------------------------------

type Place = { x: number; y: number }; // of a middle on the page, 0 to 1 across and down
const ENTRIES = [
  { day: "Saturday", text: "Took the early ferry and walked the sea wall before the town woke up. Coffee at the net loft, then the long path to the light. A whale, very far out. Nobody believed me." },
  { day: "Sunday", text: "Rain until noon, so we read. In the evening it cleared and the whole bay turned pink." },
];
/** Free spots for a sticker that is placed without being dragged. */
const SPOTS: Place[] = [
  [0.2, 0.7],
  [0.5, 0.75],
  [0.8, 0.69],
  [0.22, 0.88],
  [0.52, 0.91],
  [0.82, 0.87],
  [0.62, 0.6],
  [0.87, 0.09],
].map(([x, y]) => ({ x, y }));

const PAGE = "#d3dcdd";
const PAPER = "#ffffff";
const TEXT = "#22292d";
const MUTED = "#59646a";
const QUICK = Easing.out(Easing.cubic);

function App() {
  setColorScheme("light");
  const width = () => windowSize().width;
  const height = () => Math.max(windowSize().height, 600);
  const wide = () => width() >= 820;
  const scale = () => (wide() ? Math.min(height() / 700, 1.3) : Math.min(width() / 390, height() / 800, 1.3));

  // The page and the sheet beside or below it.
  const layout = () => {
    const k = scale(), gap = 12 * k;
    if (wide()) {
      const page = { width: Math.min(560 * k, width() - 300 * k), height: height() - 48 };
      const sheet = { width: 214 * k, height: 470 * k };
      const left = (width() - page.width - sheet.width - 2 * gap) / 2;
      return {
        page: { ...page, left, top: 24 },
        sheet: { ...sheet, left: left + page.width + 2 * gap, top: (height() - sheet.height) / 2 },
        columns: 2,
      };
    }
    const sheet = { left: gap, width: width() - 2 * gap, height: 232 * k, top: height() - 232 * k - gap };
    return { page: { left: gap, top: gap, width: width() - 2 * gap, height: sheet.top - 2 * gap }, sheet, columns: 4 };
  };
  const home = (i: number) => {
    const { sheet, columns } = layout(), k = scale(), rows = STICKERS.length / columns, head = 44 * k;
    const w = (sheet.width - 12 * k) / columns, h = (sheet.height - head - 8 * k) / rows;
    return { x: sheet.left + 6 * k + ((i % columns) + 0.5) * w, y: sheet.top + head + (Math.floor(i / columns) + 0.5) * h };
  };

  /** Where each sticker is: a place on the page, or its own on the sheet. */
  const places = signal<(Place | null)[]>(STICKERS.map((_, i) => (i === 1 ? { x: 0.86, y: 0.09 } : null)));
  /** From the lowest to the topmost: the last one handled lies on the others. */
  const order = signal(STICKERS.map((_, i) => i));
  /** What Undo goes back to, the latest last. */
  const history = signal<(Place | null)[][]>([]);
  const at = (i: number) => {
    const p = places()[i], { page } = layout();
    return p ? { x: page.left + p.x * page.width, y: page.top + p.y * page.height } : home(i);
  };

  // The one in the hand.
  const who = signal(-1);
  const base = signal({ x: 0, y: 0 });
  const way = signal<[number, number]>([0, -1]);
  const pull = { x: createAnimatedValue(0), y: createAnimatedValue(0) };
  const free = createAnimatedValue(0);
  const land = createAnimatedValue(0);
  const rise = signal(0);
  let turn = 0; // which handling this is: a new one ends whatever the last still animates

  const angle = (i: number) => (STICKERS[i].lean * Math.PI) / 180;
  const lengthAlong = (i: number, x: number, y: number) => {
    const s = STICKERS[i], step = Math.round((Math.atan2(y, x) - angle(i)) / (Math.PI / 6)) + 24;
    return (s.reach[step % 12] + s.reach[(step + 6) % 12]) * small(s);
  };
  const take = (i: number) => {
    turn += 1;
    base.set(at(i));
    pull.x.set(0);
    pull.y.set(0);
    free.set(0);
    land.set(0);
    rise.set(0);
    who.set(i);
    order.set([...order().filter((n) => n !== i), i]);
    return turn;
  };
  const comeFree = (x: number, y: number) => {
    const far = Math.hypot(x, y) || 1;
    way.set([x / far, y / far]);
    if (reduceMotion()) free.set(1);
    else free.timing(1, { duration: 260, easing: QUICK });
  };
  const put = (i: number, place: Place | null) => {
    if (place === null && places()[i] === null) return;
    history.set([...history(), places()]);
    places.set(places().map((p, n) => (n === i ? place : p)));
  };
  /** Sticks the free one down at a point of the window. */
  const stick = async (i: number, to: { x: number; y: number }, mine: number) => {
    const ms = reduceMotion() ? 1 : 200;
    pull.x.timing((to.x - base().x) / scale(), { duration: ms, easing: QUICK });
    pull.y.timing((to.y - base().y) / scale() + rise(), { duration: ms, easing: QUICK });
    free.timing(1, { duration: ms, easing: QUICK });
    const { finished } = await land.timing(1, { duration: ms, easing: Easing.inOut(Easing.quad) });
    if (finished && mine === turn) who.set(-1);
  };
  const pageAt = (x: number, y: number): Place => {
    const { page } = layout(), inside = (n: number) => Math.min(Math.max(n, 0.04), 0.96);
    return { x: inside((x - page.left) / page.width), y: inside((y - page.top) / page.height) };
  };

  // A drag.
  let hold = { x: 0, y: 0, t: 0, turn: 0, loose: false, moved: false, dx: 0, dy: 0, vx: 0, vy: 0 };
  const grab = (i: number, e: GestureResponderEvent) => {
    hold = { x: e.pageX, y: e.pageY, t: e.timestamp, turn: 0, loose: false, moved: false, dx: 0, dy: 0, vx: 0, vy: 0 };
  };
  const drag = (i: number, e: GestureResponderEvent) => {
    const dx = (e.pageX - hold.x) / scale(), dy = (e.pageY - hold.y) / scale(), ms = Math.max(e.timestamp - hold.t, 1);
    if (!hold.moved) {
      hold.moved = true;
      hold.turn = take(i);
    }
    if (hold.turn !== turn) return;
    hold.vx = hold.vx * 0.5 + (((dx - hold.dx) / ms) * 1000) * 0.5;
    hold.vy = hold.vy * 0.5 + (((dy - hold.dy) / ms) * 1000) * 0.5;
    [hold.dx, hold.dy, hold.t] = [dx, dy, e.timestamp];
    pull.x.set(dx);
    pull.y.set(dy);
    if (!hold.loose && Math.hypot(dx, dy) > freeAt(lengthAlong(i, dx, dy))) {
      hold.loose = true;
      // A finger would cover it: held by touch, it floats above.
      if (!platform.desktop) rise.set(STICKERS[i].size * 0.5 + 16);
      comeFree(dx, dy);
    }
  };
  const release = async (i: number) => {
    if (!hold.moved || hold.turn !== turn) return;
    const mine = turn;
    if (hold.loose) {
      const x = base().x + hold.dx * scale(), y = base().y + (hold.dy - rise()) * scale(), { page } = layout();
      const over = x > page.left - 20 && x < page.left + page.width + 20 && y > page.top - 20 && y < page.top + page.height + 20;
      put(i, over ? pageAt(x, y) : null);
      stick(i, at(i), mine);
      return;
    }
    // Not enough has come up: it lies down again, with the hand's speed but never past flat.
    const back = (from: number, velocity: number) => {
      const most = -14 * from;
      return {
        stiffness: 220,
        damping: 30,
        velocity: reduceMotion() ? 0 : velocity * most > 0 && Math.abs(velocity) > Math.abs(most) ? most : velocity,
      };
    };
    pull.x.spring(0, back(hold.dx, hold.vx));
    const { finished } = await pull.y.spring(0, back(hold.dy, hold.vy));
    if (finished && mine === turn) who.set(-1);
  };

  /** Peels it and sticks it elsewhere without a hand: a press, a key, undo. */
  const carry = async (i: number, change: () => void) => {
    const mine = take(i), from = base();
    change();
    const to = at(i), x = (to.x - from.x) / scale(), y = (to.y - from.y) / scale(), far = Math.hypot(x, y);
    if (far < 1) return who.set(-1);
    const off = freeAt(lengthAlong(i, x, y)) + 1;
    if (!reduceMotion()) {
      pull.x.timing((x / far) * off, { duration: 150, easing: Easing.linear });
      const { finished } = await pull.y.timing((y / far) * off, { duration: 150, easing: Easing.linear });
      if (!finished || mine !== turn) return;
      way.set([x / far, y / far]);
      free.timing(1, { duration: 240, easing: QUICK });
      pull.x.timing(x, { duration: 240, easing: QUICK });
      const flown = await pull.y.timing(y, { duration: 240, easing: QUICK });
      if (!flown.finished || mine !== turn) return;
    } else way.set([x / far, y / far]);
    stick(i, to, mine);
  };
  const press = (i: number) => {
    if (places()[i]) return;
    const taken = places().filter((p) => p !== null);
    const spot = SPOTS.find((s) => taken.every((p) => Math.hypot((p.x - s.x) * 360, (p.y - s.y) * 540) > 60)) ?? SPOTS[i];
    carry(i, () => put(i, spot));
  };
  const takeOff = (i: number) => places()[i] && carry(i, () => put(i, null));
  const nudge = (i: number, dx: number, dy: number) => {
    if (!places()[i]) return;
    const { x, y } = at(i);
    who.set(-1);
    put(i, pageAt(x + dx * 8 * scale(), y + dy * 8 * scale()));
  };
  const undo = () => {
    const before = history()[history().length - 1];
    if (!before) return;
    const i = before.findIndex((p, n) => p !== places()[n]);
    carry(i, () => {
      places.set(before);
      history.set(history().slice(0, -1));
    });
  };

  const four = (list: number[]) => Array.from({ length: list.length / 4 }, (_, i) => list.slice(i * 4, i * 4 + 4));
  return (
    // It scrolls where the window is lower than the page with its sheet.
    <Scroll style={{ flex: 1, backgroundColor: PAGE }}>
      <View
        onKeyDown={(e) => {
          if (e.key === "z" && (e.modifiers.platform || e.modifiers.control)) undo();
        }}
        style={{ height: height(), overflow: "hidden", backgroundColor: PAGE }}
      >
        <View
          style={{
            position: "absolute",
            ...layout().page,
            borderRadius: 6,
            backgroundColor: PAPER,
            boxShadow: "0 1px 2px rgba(24,36,44,0.10), 0 10px 28px rgba(24,36,44,0.08)",
            paddingHorizontal: 24 * scale(),
            paddingTop: 24 * scale(),
          }}
        >
          <Text style={{ fontSize: 13 * scale(), lineHeight: 18 * scale(), color: MUTED }}>6 and 7 June</Text>
          <Text
            role="header"
            style={{
              marginTop: 2 * scale(),
              fontSize: 27 * scale(),
              lineHeight: 34 * scale(),
              fontWeight: "700",
              letterSpacing: -0.5,
              color: TEXT,
            }}
          >
            Low Harbour
          </Text>
          <Each of={ENTRIES}>
            {(entry) => (
              <View style={{ marginTop: 16 * scale() }}>
                <Text style={{ fontSize: 13 * scale(), lineHeight: 20 * scale(), fontWeight: "600", color: TEXT }}>{entry().day}</Text>
                <Text style={{ fontSize: 15 * scale(), lineHeight: 23 * scale(), color: "#3a444a" }}>{entry().text}</Text>
              </View>
            )}
          </Each>
          <Canvas
            style={{ flex: 1, marginTop: 14 * scale(), marginBottom: 14 * scale() }}
            draw={(cx, { width, height }) => {
              const step = 19 * scale();
              cx.fillStyle = "#d5dcdf";
              for (let y = step / 2; y < height; y += step) for (let x = 1; x < width; x += step) cx.fillRect(x, y, 1.5, 1.5);
            }}
          />
        </View>
        <View
          style={{
            position: "absolute",
            ...layout().sheet,
            borderRadius: 14,
            backgroundColor: "#eef2f3",
            boxShadow: "0 1px 2px rgba(24,36,44,0.10), 0 6px 18px rgba(24,36,44,0.07)",
          }}
        >
          <View
            style={{
              height: 44 * scale(),
              marginTop: 2,
              paddingLeft: 18,
              paddingRight: 6,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "space-between",
            }}
          >
            <Text style={{ fontSize: 14, lineHeight: 20, color: MUTED }}>
              {wide() ? "Pull one off" : "Pull one off and stick it on the page"}
            </Text>
            <If when={history().length}>
              <Button
                testID="undo"
                onPress={undo}
                class="active:opacity-60"
                focusVisibleStyle={{ outlineWidth: 2, outlineColor: TEXT, outlineOffset: -2 }}
                style={{ height: 40, paddingHorizontal: 12, borderRadius: 10, justifyContent: "center" }}
              >
                <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "600", color: TEXT }}>Undo</Text>
              </Button>
            </If>
          </View>
        </View>

        <ShaderEffect
          source={SCENE}
          uniforms={{
            scale: scale(), who: who(), pull: [pull.x, pull.y], way: way(), free, land, rise: rise(),
            base: [base().x, base().y, who() < 0 ? 0 : angle(who()), 0],
            reach: four(STICKERS[Math.max(who(), 0)].reach.map((n) => n * small(STICKERS[Math.max(who(), 0)]))),
            seat: STICKERS.map((_, i) => [at(i).x, at(i).y, angle(i), 0]),
            home: STICKERS.map((_, i) => [home(i).x, home(i).y, angle(i), 0]),
            order: four(order()),
            cell: CELLS.map((c) => [c.x, c.y, c.w / 2, c.h / 2]),
          }}
          accessibilityElementsHidden
          importantForAccessibility="no-hide-descendants"
          style={{ position: "absolute", left: 0, top: 0, width: width(), height: height(), pointerEvents: "none" }}
        >
          <Canvas
            style={{ position: "absolute", left: 0, top: 0, ...PRINTS }}
            draw={(cx) =>
              STICKERS.forEach((s, i) => {
                cx.save();
                cx.translate(CELLS[i].x, CELLS[i].y);
                print(cx, s, small(s) * FINE);
                cx.restore();
              })
            }
          />
        </ShaderEffect>

        <Each of={STICKERS}>
          {(sticker, i) => {
            const size = () => boxOf(sticker()).map((n) => Math.max(n, 44) * scale());
            return (
              <View
                testID={`sticker-${i()}`}
                role="button"
                focusable
                accessibilityLabel={
                  places()[i()]
                    ? `${sticker().name}, on the page. Arrow keys move it, Delete takes it off`
                    : `${sticker().name}, on the sheet. Stick it on the page`
                }
                onPress={() => press(i())}
                onStartShouldSetResponder={() => true}
                onResponderTerminationRequest={() => false}
                onResponderGrant={(e) => {
                  grab(i(), e);
                  return true;
                }}
                onResponderMove={(e) => drag(i(), e)}
                onResponderRelease={() => release(i())}
                captureKeys={["left", "right", "up", "down"]}
                onKeyDown={(e) => {
                  const step = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
                  if (step) nudge(i(), step[0], step[1]);
                  else if (e.key === "Delete" || e.key === "Backspace") takeOff(i());
                }}
                focusVisibleStyle={{ outlineWidth: 2, outlineColor: TEXT, outlineOffset: 2 }}
                style={{
                  position: "absolute",
                  left: at(i()).x - size()[0] / 2,
                  top: at(i()).y - size()[1] / 2,
                  width: size()[0],
                  height: size()[1],
                  borderRadius: 12,
                  cursor: "grab",
                  zIndex: order().indexOf(i()),
                }}
              />
            );
          }}
        </Each>
      </View>
    </Scroll>
  );
}

mount(App);
