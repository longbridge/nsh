// Recreated from Record crate you flip through by Mehdi · Motionary (@mehdi_made): https://kitesmotion.com/a/record-crate-you-flip-through-867777
//
// A wooden crate of records on a sunny floor. Drag to flick through them, tap
// to pull one out: it rises from the row, comes forward and its disc slides
// out.
//
// One shader draws the room by casting a ray per point against the crate's
// boards, thirteen sleeves and the disc, and another toward the sun through a
// window. Two animated values run it: how far the row is flicked (the finger
// moves it directly) and a clock for the pull. No code runs per frame. The
// shader's children are never seen: they are the words it prints on sleeves.
//
// What to take: ROOM draws everything and takes the words for the sleeves from
// its children. `App` turns the drag and the keys into its two values.
import {
  cleanup,
  createAnimatedValue,
  Easing,
  effect,
  mount,
  reduceMotion,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

const STEP = 31; // points of dragging per record
const PULL = 1.9; // seconds from the row to the disc's rest

const RECORDS = [
  { title: "Low Tide", artist: "Marlow Vance", ink: "#1d0d08" },
  { title: "Stairwell", artist: "Ida Kestrel", ink: "#f6ead2" },
  { title: "Glasshouse", artist: "Osei & Lund", ink: "#f8ecd6" },
  { title: "Slow Traffic", artist: "Tin Parade", ink: "#17120e" },
  { title: "Violet Hours", artist: "Mina Falk", ink: "#2b1658" },
  { title: "Perigee", artist: "Nocturne Unit", ink: "#f3e9d8" },
  { title: "Half Past", artist: "Dora Quill", ink: "#fdf0d8" },
  { title: "Brass Season", artist: "Long Avenue", ink: "#fbe3c0" },
  { title: "Alpine Radio", artist: "Fern & Slate", ink: "#0e2f30" },
  { title: "Night Bus", artist: "Eastbound Trio", ink: "#f4dcae" },
  { title: "Open Water", artist: "Sol Arden", ink: "#fbf1dd" },
  { title: "Ampersand", artist: "June & Harlow", ink: "#fff1dc" },
  { title: "Last Orange", artist: "Cass Oriel", ink: "#fff2dc" },
];
const LAST = RECORDS.length - 1;

/** Wall, floor and wood of a room, the writing on its wall, its swatch and the haze at the picture's foot. */
const ROOMS = [
  { name: "WALNUT", wall: "#4a352b", floor: "#8d5c41", wood: "#6a4028", text: "#f5e8da", top: "#3a2620", low: "#a8765a", mist: "#6d4c3b" },
  { name: "GALLERY", wall: "#e9e8e4", floor: "#cfcec9", wood: "#c9ab84", text: "#1c1a18", top: "#e6e4df", low: "#cfcdc8", mist: "#e9e8e4" },
  { name: "CLUB", wall: "#94292b", floor: "#8f8d8c", wood: "#57402f", text: "#fdeee2", top: "#94292b", low: "#9a9897", mist: "#a8a5a3" },
  { name: "DAYLIGHT", wall: "#f1e3cf", floor: "#d8b283", wood: "#a36d36", text: "#1c1712", top: "#f1ebe0", low: "#c9ad83", mist: "#f1e0c9" },
];

// Where the words lie in the shader's children, in points.
const CELL = { width: 190, height: 58 };
const GLYPH = { top: 412, size: 230 };

const ROOM = /* wgsl */ `
struct Uniforms {
  pos: f32, pull: f32, who: f32, spin: f32, turn: f32, scale: f32,
  was: array<vec4f, 4>, now: array<vec4f, 4>,
}

const N = ${RECORDS.length};
// The camera: where it is, how far it looks down (its sine and cosine), its lens.
const EYE = vec3f(0.0, 4.3014, 4.2611);
const DIP = vec2f(0.5308, 0.8475);
const LENS = 1520.44;
const SUN = vec3f(-0.5887, 0.6791, 0.4390);

const WALL = -3.6905;
const HALF = 0.6654;      // the crate: half its width,
const FRONT = -0.8141;    // its front and back boards
const BACK = -1.8685;
const BOARD = 0.0475;
const LOW = 0.1722;       // and the heights of the front, the sides, the back
const SIDE = 0.3932;
const HIGH = 0.4989;
const BED = 0.03;
const FIRST = -0.9862;    // the first sleeve's foot, and the way to the next
const GAP = 0.0550;
const THICK = 0.015;
const DISC = 0.457;

struct Hit { p: vec3f, u: f32, v: f32, w: f32, gu: f32, gv: f32, t: f32 }

var<private> ro: vec3f;
var<private> rd: vec3f;
var<private> px: f32;     // a pixel's width one unit away
var<private> acc: vec4f;
var<private> fw: f32;     // a pixel's width on the sleeve being printed
var<private> lift: vec4f; // the pulled sleeve: its foot (x, y, z) and its lean
var<private> slid: f32;   // how far its disc is out
var<private> flat: f32;   // how far it has come forward
var<private> who: i32;
var<private> lead: i32;   // the sleeve that is flipping, and its lean
var<private> lean: f32;

fn put(c: vec3f, a: f32) {
  let k = a * (1.0 - acc.a);
  acc += vec4f(c * k, k);
}
fn lin(c: vec3f) -> vec3f { return c * c * (0.25 + 0.75 * c * 0.98); }
fn unlin(c: vec3f) -> vec3f {
  // The inverse of lin by two Newton steps from a good guess.
  let y = max(c, vec3f(0.0));
  var x = pow(y, vec3f(0.44));
  x -= (lin(x) - y) / max(x * (0.5 + 2.205 * x), vec3f(0.02));
  x -= (lin(x) - y) / max(x * (0.5 + 2.205 * x), vec3f(0.02));
  return x;
}
fn hash(p: vec2f) -> f32 {
  var q = bitcast<vec2u>(vec2i(floor(p)));
  q = q * vec2u(1597334677u, 3812015801u);
  var n = (q.x ^ q.y) * 1597334677u;
  n = n ^ (n >> 15u);
  return f32(n & 0xffffffu) / 16777215.0;
}
fn noise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let s = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), s.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), s.x), s.y);
}
/** Long grain: x runs along the board. */
fn grain(p: vec2f) -> f32 {
  let bend = noise(p * vec2f(1.3, 5.0)) * 0.9;
  let a = noise(vec2f(p.x * 2.2, p.y * 46.0 + bend * 9.0));
  let b = noise(vec2f(p.x * 5.0 + 7.0, p.y * 150.0 + bend * 14.0));
  return a * 0.62 + b * 0.38 - 0.5;
}

/** Where the ray meets the plane through o with the axes U and V. */
fn meet(o: vec3f, U: vec3f, V: vec3f) -> Hit {
  let n = cross(U, V);
  let k = dot(rd, n);
  let t = dot(o - ro, n) / k;
  let p = ro + rd * t;
  let q = p - o;
  let s = px * t;
  return Hit(p, dot(q, U), dot(q, V), t, s * length(U - n * dot(U, rd) / k), s * length(V - n * dot(V, rd) / k), k);
}
fn edge(d: f32, g: f32) -> f32 { return clamp(d / g + 0.5, 0.0, 1.0); }
fn span(h: Hit, u0: f32, u1: f32, v0: f32, v1: f32) -> f32 {
  if (h.w <= 0.0) { return 0.0; }
  return edge(h.u - u0, h.gu) * edge(u1 - h.u, h.gu) * edge(h.v - v0, h.gv) * edge(v1 - h.v, h.gv);
}

/** The sunlight the window lets through, by where its ray meets the wall. */
fn window(p: vec3f) -> f32 {
  let t = (p.z - WALL) / 0.6438;
  let x = p.x + 0.8635 * t;
  let s = p.y - 0.996 * t + 0.70 * x;
  let soft = 0.034 + 0.006 * t;
  // Two rows of panes, and columns 2.17 apart.
  let col = abs(fract((x - 0.985) / 2.17 + 0.5) - 0.5) * 2.17 - 0.085;
  let row = min(abs(s - 0.205) - 0.066, min(s + 2.065, 2.35 - s));
  let far = min(col, 5.24 - x);
  let q = min(vec2f(far, row) - vec2f(0.05), vec2f(0.0));
  let inside = min(far, row) - max(0.0, length(q) - max(-q.x, -q.y));
  return smoothstep(-soft, soft, inside);
}

fn sleeve(i: i32) -> vec4f {
  // The foot and the lean; x is a hair off, as nobody files records with a ruler.
  let x = (hash(vec2f(f32(i) * 3.0 + 1.0, 5.0)) - 0.5) * 0.017;
  let z = FIRST - GAP * f32(i);
  if (i == lead) { return vec4f(x, BED, z, lean); }
  return vec4f(x, BED, z, select(-0.1281, 0.5181, i < lead));
}

fn block(p: vec3f, o: vec3f, U: vec3f, V: vec3f, n: vec3f, r: vec4f) -> f32 {
  let k = dot(SUN, n);
  if (abs(k) < 0.0001) { return 1.0; }
  let t = dot(o - p, n) / k;
  if (t < 0.006) { return 1.0; }
  let q = p + SUN * t - o;
  let u = dot(q, U);
  let v = dot(q, V);
  let w = 0.004 + 0.016 * t;
  let d = min(min(u - r.x, r.y - u), min(v - r.z, r.w - v));
  return 1.0 - smoothstep(-w, w, d);
}
/** The sun at a point: through the window and past the crate and its records. */
fn sun(p: vec3f, self_: i32) -> f32 {
  var s = window(p);
  if (s < 0.004) { return 0.0; }
  let out = lift.w > -9.0;
  let hi = vec3f(0.80, select(1.06, 2.2, out), select(-0.45, 0.5, out));
  let a = (vec3f(-0.80, 0.0, -1.95) - p) / SUN;
  let b = (hi - p) / SUN;
  let near = max(max(min(a.x, b.x), min(a.y, b.y)), min(a.z, b.z));
  let far = min(min(max(a.x, b.x), max(a.y, b.y)), max(a.z, b.z));
  if (far < max(near, 0.0)) { return s; }
  let X = vec3f(1.0, 0.0, 0.0);
  let Y = vec3f(0.0, 1.0, 0.0);
  let Z = vec3f(0.0, 0.0, 1.0);
  s *= block(p, vec3f(0.0, 0.0, FRONT), X, Y, Z, vec4f(-HALF, HALF, 0.0, LOW));
  s *= block(p, vec3f(0.0, 0.0, BACK), X, Y, Z, vec4f(-HALF, HALF, 0.0, HIGH));
  s *= block(p, vec3f(-HALF, 0.0, 0.0), Z, Y, X, vec4f(BACK, FRONT - BOARD, 0.0, SIDE));
  s *= block(p, vec3f(HALF - 0.055, 0.0, 0.0), Z, Y, X, vec4f(BACK, FRONT - BOARD, 0.0, SIDE));
  for (var i = 0; i < N; i++) {
    if (s < 0.004) { return 0.0; }
    if (i == self_ || (out && i == who)) { continue; }
    let a4 = sleeve(i);
    let c = cos(a4.w);
    let k = sin(a4.w);
    s *= block(p, a4.xyz, X, vec3f(0.0, c, k), vec3f(0.0, -k, c), vec4f(-0.5, 0.5, 0.0, 1.0));
  }
  if (out && self_ != who) {
    let c = cos(lift.w);
    let k = sin(lift.w);
    let V = vec3f(0.0, c, k);
    let n = vec3f(0.0, -k, c);
    s *= block(p, lift.xyz, X, V, n, vec4f(-0.5, 0.5, 0.0, 1.0));
    if (slid > 0.0) {
      let t = dot(lift.xyz - p, n) / dot(SUN, n);
      let q = p + SUN * t - lift.xyz;
      let d = DISC - length(vec2f(dot(q, X) - slid, dot(q, V) - 0.5));
      if (t > 0.006) { let w = 0.004 + 0.016 * t; s *= 1.0 - smoothstep(-w, w, d); }
    }
  }
  return s;
}
fn lit(albedo: vec3f, n: vec3f, s: f32) -> vec3f {
  let sky = 0.69 + 0.33 * n.y;
  return albedo * (sky * vec3f(0.98, 1.0, 1.03) + s * max(dot(n, SUN), 0.0) * vec3f(1.03, 1.0, 0.95)) * 0.82;
}

// ---- The sleeves ----

fn cut(d: f32) -> f32 { return clamp(0.5 - d / fw, 0.0, 1.0); }
fn rgb(h: u32) -> vec3f { return vec3f(f32(h >> 16u), f32((h >> 8u) & 255u), f32(h & 255u)) / 255.0; }
fn bar(x: f32, a: f32, b: f32) -> f32 { return cut(max(a - x, x - b)); }
fn box(p: vec2f, a: vec2f, b: vec2f) -> f32 { return bar(p.x, a.x, b.x) * bar(p.y, a.y, b.y); }

fn art(i: i32, p: vec2f) -> vec3f {
  switch i {
    case 0: {
      // A sun going down, and its light on the water.
      var c = rgb(0xe0391fu);
      let d = length(p - vec2f(0.56, 0.52)) - 0.33;
      c = mix(c, rgb(0xf5dfb4u), cut(max(d, p.y - 0.52)));
      let y = p.y - 0.52;
      let k = floor(y / 0.047);
      let w = 0.33 * (1.0 - 0.012 * k * k) - 0.03 * k * hash(vec2f(k, 3.0));
      let x = abs(p.x - 0.56 - 0.05 * (hash(vec2f(k, 8.0)) - 0.5) * k) - w;
      let thin = abs(y - (k + 0.5) * 0.047) - 0.0165 + 0.0016 * k;
      if (y > 0.0 && k < 4.0) { c = mix(c, rgb(0xf5dfb4u), cut(max(x, thin))); }
      return mix(c, rgb(0x1d0d08u), cut(length(p - vec2f(0.27, 0.27)) - 0.115));
    }
    case 1: {
      // Steps going up.
      var c = rgb(0x0d3f6bu);
      let k = floor((p.x - 0.13) / 0.148);
      let top = 0.72 - 0.112 * k;
      if (k >= 0.0 && k < 5.0) {
        c = mix(c, rgb(0xf2b632u), bar(p.x, 0.13, 0.87) * cut(top - p.y) * cut(p.y - 0.72));
        c = mix(c, rgb(0xd9572fu), bar(p.x, 0.13, 0.87) * bar(p.y, top, min(top + 0.036, 0.72)));
      }
      return mix(c, rgb(0xf6ead2u), box(p, vec2f(0.055, 0.075), vec2f(0.275, 0.135)));
    }
    case 2: {
      // Leaves, one way and the other.
      let g = vec2f(p.x, p.y + 0.045) * 4.0;
      let id = floor(g);
      var q = fract(g);
      if ((id.x + id.y) % 2.0 > 0.5) { q.x = 1.0 - q.x; }
      let leaf = max(length(q - vec2f(1.0, 0.0)), length(q - vec2f(0.0, 1.0))) - 0.985;
      var c = rgb(0x1a7d47u);
      let tone = hash(id + vec2f(2.0, 9.0));
      let ink = select(select(rgb(0xf6dfbcu), rgb(0x0c5235u), tone < 0.45), rgb(0xef9d3cu), tone > 0.88);
      if (id.y < 2.5) { c = mix(c, ink, cut(leaf / 4.0)); }
      return c;
    }
    case 3: {
      // Lanes that bend.
      let y = p.y + 0.055 * sin(p.x * 9.4) + 0.32 * p.x;
      let k = floor(y / 0.105);
      let m = (k + 8.0) % 4.0;
      var c = rgb(0xf0cd24u);
      let band = cut(abs(fract(y / 0.105) - 0.5) * 0.105 - 0.030);
      c = mix(c, select(rgb(0x17120eu), rgb(0xe54a2bu), m < 1.5), band * step(0.5, m % 2.0));
      return mix(c, rgb(0xf0cd24u), cut(0.700 - p.y));
    }
    case 4: {
      // Quarter discs.
      let g = vec2f(p.x, p.y + 0.045) * 4.0;
      let id = floor(g);
      var q = fract(g);
      let h = hash(id + vec2f(11.0, 4.0));
      if (h > 0.5) { q.x = 1.0 - q.x; }
      if (fract(h * 7.0) > 0.5) { q.y = 1.0 - q.y; }
      var c = rgb(0xcdb4eau);
      let ink = select(select(rgb(0x5b2fa8u), rgb(0x2b1658u), h < 0.3), rgb(0xf2794fu), h > 0.86);
      if (id.y < 2.5) {
        c = mix(c, ink, cut((length(q) - 0.94) / 4.0));
        c = mix(c, rgb(0xcdb4eau), cut((length(q) - 0.46) / 4.0));
      }
      return c;
    }
    case 5: {
      // Orbits.
      var c = rgb(0x15110fu);
      let q = p - vec2f(0.5, 0.42);
      let r = length(q);
      let k = clamp(round(r / 0.052), 2.0, 7.0);
      c = mix(c, rgb(0xf3e9d8u), cut(abs(r - k * 0.052) - 0.0022));
      c = mix(c, rgb(0xf3e9d8u), cut(r - 0.066));
      c = mix(c, rgb(0x15110fu), cut(length(p - vec2f(0.763, 0.17)) - 0.075));
      return mix(c, rgb(0xe0391fu), cut(length(p - vec2f(0.763, 0.17)) - 0.054));
    }
    case 6: {
      // A disc in slices, each slid along.
      var c = rgb(0xee9a3fu);
      let k = floor((p.y - 0.09) / 0.0775);
      let x = p.x - 0.5 - 0.085 * sin(k * 2.2 + 0.6);
      let y = (k + 0.5) * 0.0775 + 0.09;
      let half_ = sqrt(max(0.31 * 0.31 - (p.y - 0.40) * (p.y - 0.40), 0.0));
      let gap = cut(0.0345 - (0.03875 - abs(p.y - y)) - 0.0325);
      if (k >= 0.0 && k < 8.0) { c = mix(c, select(rgb(0x2a7f6cu), rgb(0xfdf0d8u), k == 3.0), cut(abs(x) - half_) * gap); }
      return mix(c, rgb(0xfdf0d8u), box(p, vec2f(0.055, 0.075), vec2f(0.225, 0.120)));
    }
    case 7: {
      // Rays from the corner.
      var c = rgb(0x8c1524u);
      let q = p - vec2f(0.93, 0.70);
      let r = length(q);
      let a = atan2(-q.y, -q.x) / 3.14159265;
      let ray = (abs(fract(a * 13.0) - 0.5) - 0.25) * r * 0.2417;
      c = mix(c, rgb(0xf0a08au), cut(max(ray, q.y)) * cut(0.24 - r));
      c = mix(c, rgb(0xf6c14cu), cut(max(r - 0.20, q.y)));
      return c;
    }
    case 8: {
      // Peaks.
      var c = rgb(0xa9dccbu);
      c = mix(c, rgb(0xf4714fu), cut(length(p - vec2f(0.70, 0.23)) - 0.095));
      let a = p - vec2f(0.34, 0.20);
      let b = p - vec2f(0.72, 0.36);
      let l = vec2f(0.80, 0.60);
      c = mix(c, select(rgb(0x12474au), rgb(0x2d7a74u), b.x < 0.0), cut(max(abs(b.x) * l.x - b.y * l.y, p.y - 0.70)));
      c = mix(c, select(rgb(0x0e2f30u), rgb(0x1b5c5cu), a.x < 0.0), cut(max(abs(a.x) * l.x - a.y * l.y, p.y - 0.70)));
      c = mix(c, rgb(0xfbf1ddu), cut(max(abs(a.x) * l.x - a.y * l.y, a.y - 0.115 - abs(fract(a.x * 9.0) - 0.5) * 0.09)));
      return c;
    }
    case 9: {
      // A street at night.
      var c = rgb(0x1a1640u);
      let g = (p - vec2f(0.075, 0.075)) / vec2f(0.1062, 0.128);
      let id = floor(g);
      let q = (fract(g) - 0.5) * vec2f(0.1062, 0.128);
      let on = hash(id + vec2f(21.0, 3.0));
      let ink = select(select(rgb(0x2c2768u), rgb(0x3f3a8cu), on > 0.4), select(rgb(0xf5b23du), rgb(0xf6dd9au), on > 0.9), on > 0.62);
      if (id.x >= 0.0 && id.x < 8.0 && id.y >= 0.0 && id.y < 5.0) { c = mix(c, ink, cut(max(abs(q.x) - 0.036, abs(q.y) - 0.047))); }
      return c;
    }
    case 10: {
      // Swell.
      var c = rgb(0x1660a8u);
      let g = p.y / 0.098;
      for (var j = 0; j < 7; j++) {
        let f = f32(j);
        let crest = 0.10 + 0.092 * f + 0.034 * sin(p.x * 6.2832 * 1.5 + f * 1.15);
        let ink = select(select(rgb(0x1660a8u), rgb(0xfbf1ddu), j % 2 == 0), rgb(0x0b3a75u), j == 6);
        c = mix(c, ink, cut(crest - p.y));
      }
      return c;
    }
    case 11: {
      var c = rgb(0xf290a7u);
      let q = (p - vec2f(0.5, 0.415)) * ${(GLYPH.size / 0.86).toFixed(2)} + vec2f(${GLYPH.size / 2}.0, ${GLYPH.size / 2}.0);
      if (all(q > vec2f(0.0)) && all(q < vec2f(${GLYPH.size}.0))) {
        c = mix(c, rgb(0x1a4a8au), ink_at(vec2f(80.0, ${GLYPH.top}.0) + q));
      }
      return mix(c, rgb(0xfff1dcu), box(p, vec2f(0.055, 0.075), vec2f(0.275, 0.135)));
    }
    default: {
      // An orange, cut.
      var c = rgb(0xe8604au);
      let q = p - vec2f(0.5, 0.40);
      let r = length(q);
      c = mix(c, rgb(0xf6b03cu), cut(r - 0.325));
      c = mix(c, rgb(0xfff2dcu), cut(r - 0.295));
      let a = (atan2(q.y, q.x) / 6.2831853 + 0.5) * 10.0 + 0.25;
      let side = (0.5 - abs(fract(a) - 0.5)) * 0.628 * r;
      let wedge = max(0.0135 - side, max(r - 0.268, 0.045 - r));
      c = mix(c, select(rgb(0xf08a2bu), rgb(0x1f6e66u), floor(a) == 3.0), cut(wedge));
      return c;
    }
  }
}

fn ink_at(at: vec2f) -> f32 { return sample_content(at / nsh.size).a; }
fn inked(i: i32) -> vec3f {
  switch i {
${RECORDS.map((r, i) => `    case ${i}: { return rgb(0x${r.ink.slice(1)}u); }`).join("\n")}
    default: { return vec3f(1.0); }
  }
}
/** The sleeve i at p: its print, its words, and the ring its disc has worn. */
fn print(i: i32, p: vec2f) -> vec3f {
  var c = art(i, p);
  let q = p * 280.0;
  let cell = vec2f(f32(i % 2) * ${CELL.width}.0, f32(i / 2) * ${CELL.height}.0);
  let a = (q - vec2f(19.0, 204.0)) * vec2f(1.52, 1.25);
  if (a.x > 0.0 && a.x < ${CELL.width - 2}.0 && a.y > 0.0 && a.y < 38.0) { c = mix(c, inked(i), ink_at(cell + a) * 0.94); }
  let b = (q - vec2f(19.0, 241.0)) * 1.25;
  if (b.x > 0.0 && b.x < ${CELL.width - 2}.0 && b.y > 0.0 && b.y < 18.0) { c = mix(c, inked(i), ink_at(cell + vec2f(0.0, 38.0) + b)); }
  let ring = length(p - vec2f(0.5)) - DISC;
  let worn = exp(-pow(ring / 0.004, 2.0)) * noise(p * 5.0 + f32(i));
  c += worn * worn * 0.16 + 0.004 * smoothstep(0.0, -0.004, ring);
  return c * (0.99 + 0.02 * noise(p * 260.0));
}
fn spindle(i: i32) -> vec3f {
  let k = i % 6;
  if (k == 0) { return rgb(0xf5dfb4u); }
  if (k == 1) { return rgb(0xf2b632u); }
  if (k == 2) { return rgb(0xe54a2bu); }
  if (k == 3) { return rgb(0xefe0c2u); }
  if (k == 4) { return rgb(0x5b9c8cu); }
  return rgb(0x1f57a0u);
}

/** Draws a sleeve standing at o, leaning by a. */
fn stand(i: i32, at: vec4f, dim: f32) {
  let c = cos(at.w);
  let k = sin(at.w);
  let X = vec3f(1.0, 0.0, 0.0);
  let V = vec3f(0.0, c, k);
  let n = vec3f(0.0, -k, c);
  let h = meet(at.xyz, X, V);
  let a = span(h, -0.5, 0.5, 0.0, 1.0);
  if (a > 0.0) {
    fw = max(sqrt(h.gu * h.gv), h.gu);
    let q = vec2f(clamp(h.u + 0.5, 0.0, 1.0), clamp(1.0 - h.v, 0.0, 1.0));
    let s = sun(h.p + n * 0.001, i);
    // Held up to the eye the print's varnish shines a little, and pales it.
    let shine = s * pow(max(dot(normalize(SUN - rd), n), 0.0), 13.0);
    var col = lit(lin(print(i, q)), n, s) * dim * (1.0 - 0.50 * shine);
    col += vec3f(0.084, 0.080, 0.076) * shine;
    // The board's fold catches the light along its rim.
    let rim = min(min(h.u + 0.5, 0.5 - h.u), min(h.v, 1.0 - h.v));
    col *= 1.0 + 0.16 * smoothstep(0.006, 0.0, rim);
    put(col, a);
  }
  if (acc.a > 0.996) { return; }
  let e = meet(at.xyz + V, X, -n);
  if (dot(rd, V) < 0.0) {
    let b = span(e, -0.5, 0.5, -0.03, THICK);
    if (b > 0.0) {
      let line = 1.0 - 0.35 * smoothstep(0.2, 0.0, abs(e.v / THICK - 0.5));
      put(lit(lin(vec3f(0.99, 0.94, 0.86)) * line, V, sun(e.p + V * 0.002, i)) * mix(dim, 1.0, 0.6), b);
    }
  }
}

fn vinyl() {
  let c = cos(lift.w);
  let k = sin(lift.w);
  let V = vec3f(0.0, c, k);
  let n = vec3f(0.0, -k, c);
  let h = meet(lift.xyz + V * 0.5 - n * 0.012 + vec3f(slid, 0.0, 0.0), vec3f(1.0, 0.0, 0.0), V);
  let q = vec2f(h.u, h.v);
  let r = length(q);
  let a = edge(DISC - r, h.gu);
  if (a <= 0.0) { return; }
  fw = h.gu;
  let s = mix(0.35, 1.0, sun(h.p + n * 0.02, who));
  let turned = atan2(q.y, q.x) + uniforms.spin * 6.2831853;
  var col = vec3f(0.0030, 0.0024, 0.0018);
  // Grooves throw the light back in a line across the disc; between the
  // tracks, where they run apart, it spreads along them.
  let wob = 0.02 * sin(turned * 2.0 + r * 9.0);
  let off = atan2(q.y, q.x) + 0.475 + wob;
  let across = off - 3.14159265 * round(off / 3.14159265);
  let band = fract((r - 0.17) / 0.0475);
  let track = exp(-pow((band - 0.5) / 0.05, 2.0));
  let fine = 0.72 + 0.28 * noise(vec2f(r * 620.0, turned * 1.5));
  let beam = exp(-pow(across * r / 0.0052, 2.0)) * 0.9 + 0.05 * exp(-abs(across) / 0.10);
  let flare = track * exp(-abs(across) / 0.12) * 0.42;
  let grooves = smoothstep(0.158, 0.172, r) * smoothstep(DISC - 0.004, DISC - 0.016, r);
  col += vec3f(1.0, 0.96, 0.90) * (beam * fine + flare) * grooves * s;
  col += vec3f(0.003) * noise(vec2f(r * 300.0, 1.0)) * grooves;
  col += vec3f(0.045) * exp(-pow((r - DISC + 0.005) / 0.0025, 2.0)) * (0.35 + 0.65 * smoothstep(-0.4, 1.0, q.x - q.y));
  let lab = cut(r - 0.146);
  if (lab > 0.0) {
    let w = vec2f(cos(turned), sin(turned)) * r;
    var paper = spindle(who);
    paper = mix(paper, paper * 0.35, cut(abs(r - 0.128) - 0.0016));
    paper = mix(paper, paper * 0.30, box(w, vec2f(-0.07, 0.052), vec2f(0.07, 0.066)));
    paper = mix(paper, paper * 0.30, box(w, vec2f(-0.045, -0.070), vec2f(0.045, -0.063)));
    paper = mix(paper, vec3f(0.12, 0.1, 0.08), cut(r - 0.012));
    col = mix(col, lit(lin(paper), n, s) , lab);
  }
  // The sleeve's mouth shades it.
  col *= 0.35 + 0.65 * smoothstep(0.0, 0.09, h.u + slid - 0.5);
  put(col, a);
}

fn timber(p: vec2f, tone: f32) -> vec3f {
  let base = lin(mix(uniforms.was[2].rgb, uniforms.now[2].rgb, uniforms.turn));
  return base * tone * (1.0 + 0.40 * grain(p));
}

fn boards() {
  let X = vec3f(1.0, 0.0, 0.0);
  let Y = vec3f(0.0, 1.0, 0.0);
  let Z = vec3f(0.0, 0.0, 1.0);
  // The sides: each one's end, its inner face and its top.
  for (var j = 0; j < 2; j++) {
    let m = f32(j) * 2.0 - 1.0;
    let e = meet(vec3f(m * HALF, 0.0, FRONT - BOARD - 0.02), X * m, Y);
    let ea = span(e, -0.055, 0.0, 0.0, SIDE);
    if (ea > 0.0) { put(lit(timber(vec2f(e.v * 0.6, e.u + 3.0), 1.0), Z, sun(e.p + Z * 0.002, -1)), ea); }
    let t = meet(vec3f(m * HALF, SIDE, 0.0), X * m, -Z);
    let ta = span(t, -0.055, 0.0, -FRONT + BOARD, -BACK);
    if (ta > 0.0) { put(lit(timber(vec2f(t.v, t.u + f32(j) + 5.0), 1.08), Y, sun(t.p + Y * 0.002, -1)), ta); }
    let i = meet(vec3f(m * (HALF - 0.055), 0.0, 0.0), -Z, Y);
    if (dot(rd, X) * m > 0.0 && i.w < 9.0) {
      let ia = span(i, -FRONT + BOARD + 0.02, -BACK, BED, SIDE + 0.03);
      if (ia > 0.0) {
        let deep = 0.62 + 0.30 * smoothstep(0.0, 0.34, i.v);
        put(lit(timber(vec2f(i.u, i.v + f32(j) * 3.0), 0.92), X * -m, sun(i.p - X * m * 0.002, -1)) * deep, ia);
      }
    }
  }
  // The back board and the bed.
  let bt = meet(vec3f(0.0, HIGH, BACK), X, -Z);
  let ba = span(bt, -HALF, HALF, -0.04, 0.05);
  let bf = meet(vec3f(0.0, 0.0, BACK), X, Y);
  let bb = span(bf, -HALF, HALF, BED, HIGH);
  if (bb > 0.0) { put(lit(timber(vec2f(bf.u, bf.v + 9.0), 0.94), Z, sun(bf.p + Z * 0.002, -1)) * (0.7 + 0.3 * smoothstep(0.0, 0.4, bf.v)), bb); }
  if (ba > 0.0) { put(lit(timber(vec2f(bt.u, bt.v + 12.0), 1.05), Y, sun(bt.p + Y * 0.002, -1)), ba); }
  let g = meet(vec3f(0.0, BED, 0.0), X, -Z);
  let ga = span(g, -HALF + 0.05, HALF - 0.05, -FRONT, -BACK);
  if (ga > 0.0) {
    let wall_ = min(HALF - 0.055 - abs(g.u), -g.v - BACK);
    let deep = 0.72 + 0.28 * smoothstep(0.0, 0.16, wall_);
    put(lit(timber(vec2f(g.u, g.v + 15.0), 1.04), Y, sun(g.p + Y * 0.002, -1)) * deep, ga);
  }
}

fn front() {
  let X = vec3f(1.0, 0.0, 0.0);
  let Y = vec3f(0.0, 1.0, 0.0);
  let Z = vec3f(0.0, 0.0, 1.0);
  let f = meet(vec3f(0.0, 0.0, FRONT), X, Y);
  let fa = span(f, -HALF, HALF, 0.0, LOW);
  if (fa > 0.0) {
    var c = lit(timber(vec2f(f.u, f.v + 20.0), 1.0), Z, sun(f.p + Z * 0.002, -1));
    c *= 1.0 + 0.22 * smoothstep(0.008, 0.0, LOW - f.v);
    put(c * (0.80 + 0.20 * smoothstep(0.0, 0.03, f.v)), fa);
  }
  let t = meet(vec3f(0.0, LOW, FRONT), X, -Z);
  let ta = span(t, -HALF, HALF, -0.05, BOARD);
  if (ta > 0.0) { put(lit(timber(vec2f(t.u, t.v + 24.0), 1.1), Y, sun(t.p + Y * 0.002, -1)), ta); }
}

fn house() {
  let X = vec3f(1.0, 0.0, 0.0);
  let Y = vec3f(0.0, 1.0, 0.0);
  let Z = vec3f(0.0, 0.0, 1.0);
  let g = meet(vec3f(0.0), X, -Z);
  let foot = WALL + 0.03;
  let on = edge(g.p.z - foot, g.gv) * step(0.0, g.w);
  if (on > 0.0) {
    let k = (0.2523 - g.p.z) / 0.7956;
    let id = floor(k);
    let seam = min(fract(k), 1.0 - fract(k)) * 0.7956;
    let base = lin(mix(uniforms.was[1].rgb, uniforms.now[1].rgb, uniforms.turn));
    var c = base * (0.96 + 0.09 * hash(vec2f(id, 4.0)));
    c *= 1.0 + 0.10 * grain(vec2f(g.u * 0.55 + id * 3.7, fract(k) * 0.62 + id));
    c *= 1.0 - 0.42 * smoothstep(0.0045 + g.gv * 0.7, 0.001, seam);
    c = lit(c, Y, sun(g.p, -1));
    // What the crate and the wall keep from it of the room's light.
    let q = vec2f(abs(g.u) - HALF, abs(g.p.z - (FRONT + BACK) * 0.5) - (FRONT - BACK) * 0.5);
    let d = length(max(q, vec2f(0.0)));
    c *= 1.0 - 0.42 * exp(-d / 0.045) - 0.14 * exp(-d / 0.22);
    c *= 1.0 - 0.20 * exp((foot - g.p.z) / 0.10);
    put(c, on);
  }
  let s = meet(vec3f(0.0, 0.0, foot), X, Y);
  let base = lin(mix(uniforms.was[0].rgb, uniforms.now[0].rgb, uniforms.turn));
  let sa = edge(0.176 - s.v, s.gv);
  if (sa > 0.0 && acc.a < 1.0) {
    var c = lit(base * 1.02, Z, sun(s.p, -1));
    c *= 0.93 + 0.07 * smoothstep(0.0, 0.05, s.v);
    c *= 1.0 + 0.09 * smoothstep(0.020, 0.012, abs(s.v - 0.160));
    put(c, sa);
  }
  if (acc.a < 0.999) {
    let w = meet(vec3f(0.0, 0.0, WALL), X, Y);
    var c = lit(base * (0.99 + 0.02 * noise(vec2f(w.u, w.v) * 3.0)), Z, sun(w.p, -1));
    c *= 1.0 - 0.07 * smoothstep(0.06, 0.0, w.v - 0.18);
    put(c, 1.0);
  }
}

fn soften(x: f32) -> f32 { let t = clamp(x, 0.0, 1.0); return t * t * t * (t * (t * 6.0 - 15.0) + 10.0); }

fn shade(uv: vec2f) -> vec4f {
  let at = (uv - 0.5) * nsh.size / uniforms.scale;
  ro = EYE;
  let right = vec3f(1.0, 0.0, 0.0);
  let up = vec3f(0.0, DIP.y, -DIP.x);
  let ahead = vec3f(0.0, -DIP.x, -DIP.y);
  rd = normalize(ahead + (right * at.x - up * at.y) / LENS);
  let fine = 1.0 / (LENS * uniforms.scale * nsh.scale);
  px = fine;
  acc = vec4f(0.0);

  let pos = clamp(uniforms.pos, 0.0, f32(N - 1));
  lead = i32(floor(pos));
  // Past its balance a sleeve falls by itself: slow, then fast, then it lands.
  let f = fract(pos);
  lean = mix(-0.1281, 0.5181, f * f * (3.0 - 2.0 * f));

  who = i32(uniforms.who + 0.5);
  lift = vec4f(0.0, 0.0, 0.0, -10.0);
  let clock = uniforms.pull;
  if (clock > 0.0) {
    let home = sleeve(who);
    let rise = soften(pow(clamp(clock / 0.48, 0.0, 1.0), 0.62));
    flat = soften((clock - 0.58) / 0.50);
    let e = soften(pow(clamp((clock - 1.26) / 0.64, 0.0, 1.0), 0.66));
    slid = 0.386 * e;
    let high = vec4f(0.0, 1.061, -0.9876, -0.093);
    var a = vec4f(mix(home.x, high.x, rise), mix(home.y, high.y, rise), mix(home.z, high.z, rise * rise), mix(home.w, high.w, rise));
    a = mix(a, vec4f(0.0, 0.985, -0.070, -0.5596), flat);
    a.x -= 0.171 * e;
    lift = a;
  }

  let away = lift.w > -9.0;
  let above = clock > 0.52;
  // While a record is held up to the eye, the room behind is a little out of focus.
  let blur = fine * (1.0 + 3.4 * flat);
  if (above) {
    stand(who, lift, 1.0);
    if (slid > 0.0 && acc.a < 0.997) { vinyl(); }
  }
  px = blur;
  let core = abs(at.x) < 190.0 && at.y > select(-140.0, -330.0, away) && at.y < 260.0;
  if (core && acc.a < 0.997) { front(); }
  if (core) {
    for (var i = 0; i < N; i++) {
      if (acc.a > 0.997) { break; }
      if (away && i == who) {
        if (!above) { stand(who, lift, 1.0); }
        continue;
      }
      let a = sleeve(i);
      stand(i, a, mix(1.0, 0.62, smoothstep(-0.1281, 0.5181, a.w)));
    }
    if (acc.a < 0.997) { boards(); }
  }
  if (acc.a < 0.997) { house(); }
  var c = unlin(acc.rgb / max(acc.a, 0.001));
  // Light mist at the top and the bottom of the picture, under the words there.
  let y = uv.y * nsh.size.y;
  let foot = nsh.size.y - y;
  let haze = mix(uniforms.was[0].rgb, uniforms.now[0].rgb, uniforms.turn);
  c = mix(c, min(haze * vec3f(1.0, 1.02, 1.05), vec3f(1.0)), 0.35 * smoothstep(230.0, 0.0, y / uniforms.scale));
  c = mix(c, mix(uniforms.was[3].rgb, uniforms.now[3].rgb, uniforms.turn), 0.68 * smoothstep(250.0, 0.0, foot / uniforms.scale));
  c += (hash(uv * nsh.size * nsh.scale) - 0.5) / 255.0;
  return vec4f(c, 1.0);
}`;

const SERIF = "Didot, 'Bodoni 72', 'Playfair Display', 'Times New Roman', serif";
const MONO = "ui-monospace, 'SF Mono', Menlo, monospace";

function App() {
  setColorScheme("light");
  const width = () => windowSize().width;
  const height = () => Math.max(windowSize().height, 660);
  const scale = () => Math.min(height() / 844, width() / 390);

  const drag = createAnimatedValue(0);
  const pos = drag.interpolate({ inputRange: [0, LAST * STEP], outputRange: [0, LAST] });
  const pull = createAnimatedValue(0);
  const spin = createAnimatedValue(0);
  const turn = createAnimatedValue(1);

  const at = signal(0);
  const out = signal(false);
  const away = signal(false); // the record is out of its place, coming or going
  const playing = signal(false);
  const room = signal(ROOMS.length - 1);
  const before = signal(ROOMS.length - 1);

  const flick = (index: number, velocity?: number) => {
    const to = Math.min(Math.max(index, 0), LAST);
    at.set(to);
    if (reduceMotion()) drag.set(to * STEP);
    else drag.spring(to * STEP, { stiffness: 210, damping: 27, velocity });
  };
  const take = async (up: boolean) => {
    if (up === out()) return;
    out.set(up);
    away.set(true);
    playing.set(false);
    const { value } = await pull.stop();
    const to = up ? PULL : 0;
    const { finished } = await pull.timing(to, {
      duration: reduceMotion() ? 1 : Math.abs(to - value) * (up ? 1000 : 720),
      easing: up ? Easing.linear : Easing.bezier(0.1, 0.35, 0.75, 0.7),
    });
    if (!finished || out() !== up) return;
    if (up) playing.set(true);
    else away.set(false);
  };
  const paint = (index: number) => {
    if (index === room()) return;
    before.set(room());
    room.set(index);
    turn.set(0);
    if (reduceMotion()) turn.set(1);
    else turn.timing(1, { duration: 480 });
  };
  effect(() => {
    if (playing() && !reduceMotion()) spin.keyframes([0, 1], { duration: 1800, iterations: "infinite", easing: "linear" });
    else spin.stop();
  });
  cleanup(() => spin.stop());

  const key = (name: string) => {
    if (away()) {
      if (name === "Escape" || name === "Enter" || name === " ") take(!out());
      return;
    }
    if (name === "ArrowDown" || name === "ArrowRight") flick(at() + 1);
    else if (name === "ArrowUp" || name === "ArrowLeft") flick(at() - 1);
    else if (name === "Home") flick(0);
    else if (name === "End") flick(LAST);
    else if (name === "Enter" || name === " ") take(true);
  };

  // A press takes the keyboard with it, so Escape and the arrows work after a pointer too.
  let stage: ViewRef | undefined;
  /** After a press, Escape closes what it has opened and brings no frame; any other key does. */
  const pressed = signal(false);
  let button: ViewRef | undefined;

  const colors = (index: number) => [ROOMS[index].wall, ROOMS[index].floor, ROOMS[index].wood, ROOMS[index].mist];
  const text = () => ROOMS[room()].text;
  const pill = () => (room() === 0 || room() === 2 ? "rgba(255,240,225,0.14)" : "rgba(60,45,25,0.10)");
  const line = (label: string) => (
    <View
      style={{
        alignSelf: "flex-start",
        height: 26,
        justifyContent: "center",
        borderRadius: 7,
        paddingHorizontal: 9,
        backgroundColor: pill(),
      }}
    >
      <Text style={{ fontFamily: MONO, fontSize: 11, color: text(), numberOfLines: 1 }}>{label}</Text>
    </View>
  );

  return (
    <View style={{ flex: 1, height: height(), overflow: "hidden", backgroundColor: ROOMS[room()].wall }}>
      <View
        ref={stage}
        role="adjustable"
        accessibilityLabel="Records in the crate"
        accessibilityValue={{ min: 1, max: RECORDS.length, now: at() + 1, text: `${RECORDS[at()].title} by ${RECORDS[at()].artist}` }}
        focusable
        class="group"
        onBlur={() => pressed.set(false)}
        onTouchStart={() => pressed.set(true)}
        onKeyDown={(e) => {
          if (e.key !== "Escape") pressed.set(false);
          key(e.key);
        }}
        pan={away() ? undefined : { y: drag }}
        onPanStart={() => stage?.focus()}
        onPanEnd={(e) => {
          if (away()) return;
          const y = Math.min(Math.max(e.value?.y ?? 0, 0), LAST * STEP);
          flick(Math.round((y + e.velocity.y * 0.11) / STEP), e.velocity.y);
        }}
        style={{ position: "absolute", left: 0, top: 0, width: width(), height: height(), cursor: "grab", outlineWidth: 0 }}
      >
        <ShaderEffect
          source={ROOM}
          uniforms={{ pos, pull, who: at(), spin, turn, scale: scale(), was: colors(before()), now: colors(room()) }}
          accessibilityElementsHidden
          importantForAccessibility="no-hide-descendants"
          style={{ position: "absolute", left: 0, top: 0, width: width(), height: height(), pointerEvents: "none" }}
        >
          <Each of={RECORDS}>
            {(record, i) => (
              <View
                style={{
                  position: "absolute",
                  left: (i() % 2) * CELL.width,
                  top: Math.floor(i() / 2) * CELL.height,
                  width: CELL.width,
                  height: CELL.height,
                }}
              >
                <Text
                  style={{
                    position: "absolute",
                    left: 0,
                    top: 0,
                    fontFamily: SERIF,
                    fontSize: 28,
                    lineHeight: 38,
                    color: "#000000",
                    numberOfLines: 1,
                  }}
                >
                  {record().title}
                </Text>
                <Text
                  style={{
                    position: "absolute",
                    left: 0,
                    top: 38,
                    fontSize: 14,
                    lineHeight: 18,
                    fontWeight: "700",
                    letterSpacing: 0.1,
                    color: "#000000",
                    numberOfLines: 1,
                  }}
                >
                  {record().artist.toUpperCase()}
                </Text>
              </View>
            )}
          </Each>
          <Text
            style={{
              position: "absolute",
              left: 80,
              top: GLYPH.top,
              width: GLYPH.size,
              height: GLYPH.size,
              textAlign: "center",
              fontFamily: "Georgia, serif",
              fontWeight: "700",
              fontSize: 236,
              lineHeight: GLYPH.size,
              color: "#000000",
            }}
          >
            &amp;
          </Text>
        </ShaderEffect>
        <View
          testID="crate"
          accessibilityElementsHidden
          focusable={false}
          onPress={() => {
            stage?.focus();
            take(!out());
          }}
          style={{
            position: "absolute",
            left: width() / 2 - 195 * scale(),
            top: height() / 2 - 150 * scale(),
            width: 390 * scale(),
            height: 370 * scale(),
          }}
        />
        {/* Where the keyboard is: a frame round the crate, as the stage itself is the whole window. */}
        <View
          class={pressed() ? "opacity-0" : "opacity-0 group-focus-visible:opacity-100"}
          style={{
            position: "absolute",
            left: width() / 2 - 165 * scale(),
            top: height() / 2 - 150 * scale(),
            width: 330 * scale(),
            height: 370 * scale(),
            borderRadius: 18,
            borderWidth: 2,
            borderColor: text(),
            pointerEvents: "none",
          }}
        />
      </View>

      <View style={{ position: "absolute", left: 21, top: 40, pointerEvents: "none" }}>
        <Text style={{ fontFamily: MONO, fontSize: 9, letterSpacing: 1.3, color: text(), opacity: 0.6 }}>SIDE ROOM</Text>
        <Text
          role="header"
          style={{ fontFamily: SERIF, fontSize: 27, lineHeight: 34, color: text(), transformOrigin: "left", transform: [{ scaleX: 0.78 }] }}
        >
          Record Crate
        </Text>
      </View>
      <View style={{ position: "absolute", left: 21, top: 97, right: 21, height: 26, pointerEvents: "none" }}>
        <Each of={RECORDS}>
          {(record, i) => (
            <View
              accessibilityElementsHidden
              style={{
                position: "absolute",
                left: 0,
                top: 0,
                opacity: playing()
                  ? 0
                  : pos.interpolate({ inputRange: [i() - 0.501, i() - 0.5, i() + 0.499, i() + 0.5], outputRange: [0, 1, 1, 0] }),
              }}
            >
              {line(`${i() + 1} / ${RECORDS.length} · ${record().artist} — ${record().title}`)}
            </View>
          )}
        </Each>
        <View
          accessible
          accessibilityLiveRegion="polite"
          accessibilityLabel={`${RECORDS[at()].title} by ${RECORDS[at()].artist}${out() ? ", pulled out" : ""}`}
          style={{ position: "absolute", opacity: playing() ? 1 : 0 }}
        >
          {line(`${RECORDS[at()].artist} — ${RECORDS[at()].title} · Side A · 33⅓ rpm`)}
        </View>
      </View>

      <View style={{ position: "absolute", right: 14, top: 36, alignItems: "flex-end" }}>
        <View role="radiogroup" accessibilityLabel="Room" style={{ flexDirection: "row", gap: 1 }}>
          <Each of={ROOMS}>
            {(item, i) => (
              <Button
                role="radio"
                accessibilityLabel={item().name.toLowerCase()}
                accessibilityState={{ checked: room() === i() }}
                onPress={() => paint(i())}
                class="focus-visible:outline-2 focus-visible:outline-current"
                style={{ width: 30, height: 30, borderRadius: 15, alignItems: "center", justifyContent: "center" }}
              >
                <View
                  style={{
                    position: "absolute",
                    left: 1.5,
                    top: 1.5,
                    width: 27,
                    height: 27,
                    borderRadius: 14,
                    borderWidth: 1.5,
                    borderColor: text(),
                    opacity: room() === i() ? 1 : 0,
                  }}
                />
                <View style={{ width: 19, height: 19, borderRadius: 10, overflow: "hidden", backgroundColor: item().low }}>
                  <View style={{ height: 9.5, backgroundColor: item().top }} />
                </View>
              </Button>
            )}
          </Each>
        </View>
        <Text style={{ fontFamily: MONO, fontSize: 8.5, letterSpacing: 1.1, marginTop: 3, marginRight: 7, color: text(), opacity: 0.6 }}>
          {ROOMS[room()].name}
        </Text>
      </View>

      <View
        onKeyDown={(e) => {
          if (e.key === "Escape" && out()) take(false);
        }}
        style={{ position: "absolute", left: 0, right: 0, bottom: 44, alignItems: "center", gap: 9, pointerEvents: "box-none" }}
      >
        <Text style={{ fontSize: 12, color: room() === 0 ? text() : "#1c1712", opacity: 0.62, pointerEvents: "none" }}>
          {out() ? "Tap to put it back" : "Drag down or up to flick through · tap to pull out"}
        </Text>
        <Button
          ref={button}
          onPress={() => {
            button?.focus();
            take(!out());
          }}
          class="bg-[#231f1c] hover:bg-[#38322d] active:bg-[#131110] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#231f1c]"
          style={{
            height: 32,
            borderRadius: 16,
            paddingHorizontal: 14,
            justifyContent: "center",
            boxShadow: "0 4px 10px rgba(40,25,10,0.28)",
          }}
        >
          <Text style={{ fontSize: 13, fontWeight: "600", color: "#ffffff" }}>{out() ? "Put back" : "Pull out"}</Text>
        </Button>
      </View>
    </View>
  );
}

mount(App);
