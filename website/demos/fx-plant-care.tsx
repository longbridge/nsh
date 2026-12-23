// House plants in glass, on one shelf. The soil is the calendar: it is dark as far down as it is still wet, so a look
// tells how long a plant can wait. Holding a plant waters it: the dark edge sinks, the leaves rise and the next date
// moves on. Under the soil lie stones. Water that reaches them is too much, and the pour waits there for a moment, so
// that is seen before it happens. Letting go is what counts, and it can be taken back.
//
// The four plants are one WGSL program: leaves are curves with a width, laid over each other from back to front. Two
// native values, `water` and `perk`, move everything in it. The app's code only steps the date, once per day gained.
//
// What to take: `createPlant` is the watering, with its limits and its undo, and knows nothing of the drawing. PLANT
// draws a plant from its two values.
import { announce, cleanup, createAnimatedValue, mount, reduceMotion, Scroll, Shader, signal, Text, View, windowSize } from "nsh";
import { Button } from "nsh/base";

const ui = { wall: "#ece5d8", text: "#2b2a25", mid: "#5f5a4f", late: "#96421f", wet: "#2d5f73" };
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2b2a25]";

// ---------------------------------------------------------------- the drawing

/** The wall the shelf hangs on, with the light of a window across it. */
const WALL = /* wgsl */ `
fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let h = nsh.size.y;
  let wall = vec3f(0.925, 0.898, 0.847);
  let q = vec2f(p.x + (p.y - h * 0.4) * 0.45 - nsh.size.x * 0.46, p.y - h * 0.42) / h;
  let pane = vec2f(abs(q.x) - 0.31, abs(q.y) - 0.37);
  let soft = 0.045;
  var light = (1.0 - smoothstep(-soft, soft, pane.x)) * (1.0 - smoothstep(-soft, soft, pane.y));
  light *= smoothstep(0.0, 0.035, abs(q.x)) * smoothstep(0.0, 0.035, abs(q.y + 0.06));
  var c = wall + vec3f(0.040, 0.036, 0.020) * light;
  // The shelf: its top edge in the light, its front, and its shadow on the wall.
  let y = p.y - (h - 34.0);
  let grain = sin(p.x * 0.021 + sin(p.x * 0.007) * 2.0 + y * 0.9) * 0.012;
  let under = smoothstep(14.0, 34.0, y);
  c = mix(c, mix(vec3f(0.80, 0.765, 0.70), wall, under), step(14.0, y));
  c = mix(c, vec3f(0.745, 0.590, 0.425) + grain, step(0.0, y) * step(y, 14.0));
  c = mix(c, vec3f(0.840, 0.700, 0.535) + grain, step(0.0, y) * step(y, 4.0));
  return vec4f(c, 1.0);
}`;

const PLANT = /* wgsl */ `
struct Uniforms { kind: f32, water: f32, perk: f32 }
var<private> px: f32;
var<private> out: vec4f;

fn hash(p: vec2f) -> f32 { return fract(sin(dot(p, vec2f(127.1, 311.7))) * 43758.5453); }
fn noise(p: vec2f) -> f32 {
  let i = floor(p); let f = fract(p); let s = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), s.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), s.x), s.y);
}
fn over(c: vec3f, a: f32) { out = vec4f(mix(out.rgb, c, a / max(a + out.a * (1.0 - a), 0.0001)), a + out.a * (1.0 - a)); }
fn fill(d: f32) -> f32 { return clamp(0.5 - d / px, 0.0, 1.0); }

/** The nearest point of the curve a, b, c: its distance, where along the curve it is, and on which side p lies. */
fn curve(p: vec2f, a: vec2f, b: vec2f, c: vec2f) -> vec3f {
  let e = b - a; let f = a - 2.0 * b + c + vec2f(0.001, 0.0); let g = e * 2.0; let d = a - p;
  let kk = 1.0 / dot(f, f);
  let kx = kk * dot(e, f); let ky = kk * (2.0 * dot(e, e) + dot(d, f)) / 3.0; let kz = kk * dot(d, e);
  let m = ky - kx * kx; let n = kx * (2.0 * kx * kx - 3.0 * ky) + kz;
  let h = n * n + 4.0 * m * m * m;
  var t: f32;
  if (h >= 0.0) {
    let s = sqrt(h); let x = (vec2f(s, -s) - n) * 0.5;
    let v = sign(x) * pow(abs(x), vec2f(1.0 / 3.0));
    t = clamp(v.x + v.y - kx, 0.0, 1.0);
  } else {
    let z = sqrt(-m); let v = acos(clamp(n / (m * z * 2.0), -1.0, 1.0)) / 3.0;
    let co = cos(v); let si = sin(v) * 1.732050808;
    let r = clamp(vec2f(co + co, -si - co) * z - kx, vec2f(0.0), vec2f(1.0));
    let q0 = d + (g + f * r.x) * r.x; let q1 = d + (g + f * r.y) * r.y;
    t = select(r.y, r.x, dot(q0, q0) < dot(q1, q1));
  }
  let q = d + (g + f * t) * t;
  let along = e + f * t;
  return vec3f(length(q), t, sign(along.x * q.y - along.y * q.x));
}

/** How yellow the leaves are: after too much water, a little. */
fn tired(c: vec3f) -> vec3f { return mix(c, vec3f(0.72, 0.66, 0.30), 0.42 * smoothstep(1.0, 1.35, uniforms.water)); }

/** Lays a shape over what is there, which it shades a little around its edge. */
fn lay(d: f32, c: vec3f) {
  out = vec4f(out.rgb * mix(0.80, 1.0, smoothstep(0.0, 7.0, d)), out.a);
  over(tired(c), fill(d));
}

/** A stalk or a trunk. */
fn stalk(p: vec2f, a: vec2f, b: vec2f, c: vec2f, w: f32, color: vec3f) {
  let k = curve(p, a, b, c);
  over(tired(color * (1.0 + 0.08 * k.z)), fill(k.x - w));
}

fn snake(p: vec2f, y: f32) {
  let slack = 1.0 - uniforms.perk;
  let blades = array<vec4f, 8>(
    vec4f(-9.0, -34.0, 118.0, 8.0), vec4f(10.0, 38.0, 106.0, 8.0), vec4f(3.0, 10.0, 158.0, 9.5), vec4f(-6.0, -17.0, 142.0, 9.5),
    vec4f(8.0, 24.0, 134.0, 9.5), vec4f(-15.0, -45.0, 78.0, 8.0), vec4f(17.0, 47.0, 66.0, 7.5), vec4f(0.0, -3.0, 98.0, 9.5));
  for (var i = 0; i < 8; i++) {
    let b = blades[i];
    let lean = b.y * (1.0 + 0.55 * slack);
    let root = vec2f(b.x, y - 3.0);
    let k = curve(p, root, vec2f(b.x + lean * 0.10, y + b.z * 0.55), vec2f(b.x + lean, y + b.z * (1.0 - 0.07 * slack)));
    let w = b.w * (0.66 + 0.34 * sin(3.14 * min(k.y * 1.15, 1.0))) * sqrt(1.0 - pow(k.y, 3.4));
    let depth = f32(i) / 7.0;
    let band = smoothstep(0.35, 0.75, noise(vec2f(k.y * b.z * 0.17 + f32(i) * 9.0, k.x * k.z * 0.10 + 4.0)));
    var c = mix(vec3f(0.165, 0.325, 0.255), vec3f(0.235, 0.420, 0.315), depth);
    c = mix(c, c * 1.30 + vec3f(0.02, 0.04, 0.02), band * 0.55) * (1.0 + 0.05 * k.z);
    c = mix(c, vec3f(0.845, 0.815, 0.525) * (0.86 + 0.14 * depth), smoothstep(-2.6 - px * 0.5, -2.2 + px * 0.5, k.x - w));
    lay(k.x - w, c);
  }
}

fn pilea(p: vec2f, y: f32) {
  let slack = 1.0 - uniforms.perk;
  let heart = vec2f(0.0, y + 26.0);
  stalk(p, vec2f(0.0, y - 4.0), vec2f(2.0, y + 14.0), heart + vec2f(0.0, 12.0), 2.8, vec3f(0.46, 0.38, 0.27));
  // Angle from upright, reach, size of the disc.
  let discs = array<vec3f, 13>(
    vec3f(-0.30, 100.0, 14.5), vec3f(0.36, 97.0, 14.5), vec3f(-0.92, 82.0, 15.5), vec3f(0.98, 80.0, 15.5), vec3f(0.03, 84.0, 17.5),
    vec3f(-1.46, 60.0, 14.5), vec3f(1.52, 58.0, 14.5), vec3f(-0.56, 68.0, 18.5), vec3f(0.64, 66.0, 18.5), vec3f(-1.18, 44.0, 16.0),
    vec3f(1.22, 42.0, 15.5), vec3f(0.26, 45.0, 18.0), vec3f(-0.42, 37.0, 16.5));
  for (var i = 0; i < 13; i++) {
    let l = discs[i];
    let side = select(-1.0, 1.0, l.x > 0.0);
    let a = l.x + side * slack * (0.16 + 0.30 * abs(l.x) * 0.6);
    let start = heart + vec2f(0.0, 12.0 - f32(i) * 1.3);
    let to = heart + vec2f(sin(a), cos(a)) * l.y;
    let bend = heart + vec2f(sin(l.x * 0.72), cos(l.x * 0.72)) * l.y * 0.62;
    let depth = f32(i) / 12.0;
    stalk(p, start, bend, to, 1.05, mix(vec3f(0.46, 0.55, 0.33), vec3f(0.62, 0.68, 0.42), depth));
    // The disc hangs a little from where its stalk meets it.
    let c = to + vec2f(sin(a) * 0.22, -0.16 - 0.10 * slack) * l.z;
    let r = (p - c) / vec2f(1.0, 0.95 - 0.10 * slack);
    let q = (p - to) / l.z;
    var g = mix(vec3f(0.250, 0.455, 0.300), vec3f(0.430, 0.625, 0.385), depth);
    g += 0.045 * smoothstep(-1.0, 1.0, (r.y - r.x * 0.5) / l.z);
    g = mix(g, vec3f(0.80, 0.86, 0.62), 1.0 - smoothstep(0.09, 0.13, length(q)));
    lay(length(r) - l.z, g);
  }
}

fn rubber(p: vec2f, y: f32) {
  let slack = 1.0 - uniforms.perk;
  stalk(p, vec2f(-2.0, y - 4.0), vec2f(6.0, y + 62.0), vec2f(-1.0, y + 136.0), 2.6, vec3f(0.42, 0.31, 0.25));
  // Height on the trunk, angle from upright, length, width.
  let leaves = array<vec4f, 9>(
    vec4f(128.0, 0.30, 44.0, 11.0), vec4f(112.0, -0.62, 62.0, 16.0), vec4f(98.0, 0.86, 66.0, 17.5), vec4f(78.0, -1.02, 68.0, 18.5),
    vec4f(62.0, 1.14, 68.0, 18.5), vec4f(44.0, -1.28, 62.0, 17.0), vec4f(30.0, 1.40, 56.0, 15.5), vec4f(84.0, 0.16, 52.0, 15.0), vec4f(50.0, -0.36, 48.0, 14.0));
  for (var i = 0; i < 9; i++) {
    let l = leaves[i];
    let side = select(-1.0, 1.0, l.y > 0.0);
    let a = l.y + side * slack * 0.42;
    let root = vec2f(2.4 * sin(l.x / 136.0 * 3.14) - 1.0, y + l.x);
    let to = root + vec2f(sin(a), cos(a)) * l.z;
    let bend = root + vec2f(sin(a - side * 0.30), cos(a - side * 0.30)) * l.z * 0.55;
    let k = curve(p, root, bend, to);
    let t = clamp((k.y - 0.10) / 0.90, 0.0, 1.0);
    let w = max(1.1 * (1.0 - smoothstep(0.2, 0.9, k.y)), l.w * pow(sin(3.14159 * pow(t, 0.86)), 0.72));
    let depth = f32(i) / 8.0;
    var c = mix(vec3f(0.120, 0.265, 0.215), vec3f(0.180, 0.350, 0.270), depth);
    c *= select(0.90, 1.13, k.z * side < 0.0);
    c = mix(c, vec3f(0.70, 0.55, 0.42), (1.0 - smoothstep(0.55, 0.55 + px, k.x)) * smoothstep(0.98, 0.80, k.y));
    lay(k.x - w + 0.25, c);
  }
  // The next leaf, still rolled up.
  let k = curve(p, vec2f(-1.0, y + 132.0), vec2f(-2.0, y + 152.0), vec2f(-6.0, y + 172.0));
  lay(k.x - 3.4 * sqrt(1.0 - k.y * k.y) - 0.3, vec3f(0.690, 0.330, 0.270) * (1.0 + 0.08 * k.z));
}

fn spider(p: vec2f, y: f32) {
  let slack = 1.0 - uniforms.perk;
  // Where it peaks and where it ends, from the middle of the plant.
  let leaves = array<vec4f, 15>(
    vec4f(-26.0, 126.0, -58.0, 92.0), vec4f(30.0, 122.0, 64.0, 84.0), vec4f(-8.0, 138.0, -22.0, 128.0), vec4f(12.0, 134.0, 32.0, 116.0),
    vec4f(-44.0, 104.0, -84.0, 44.0), vec4f(46.0, 98.0, 86.0, 36.0), vec4f(-54.0, 74.0, -88.0, 0.0), vec4f(56.0, 70.0, 84.0, -8.0),
    vec4f(-24.0, 98.0, -50.0, 70.0), vec4f(26.0, 92.0, 54.0, 58.0), vec4f(-46.0, 54.0, -66.0, -14.0), vec4f(46.0, 50.0, 64.0, -20.0),
    vec4f(4.0, 104.0, 12.0, 92.0), vec4f(-22.0, 66.0, -44.0, 34.0), vec4f(22.0, 62.0, 42.0, 26.0));
  for (var i = 0; i < 15; i++) {
    let l = leaves[i];
    let far = abs(l.z) / 88.0;
    let to = vec2f(l.z * (1.0 - 0.10 * slack), y + l.w - slack * (12.0 + 26.0 * far));
    let bend = vec2f(l.x * (1.0 + 0.10 * slack), y + l.y * (1.0 - 0.17 * slack));
    let k = curve(p, vec2f(l.x * 0.10, y - 3.0), bend, to);
    let w = 4.7 * (0.55 + 0.45 * sin(3.14 * min(k.y * 1.2, 1.0))) * sqrt(1.0 - pow(k.y, 2.6)) + 0.15;
    let depth = f32(i) / 14.0;
    var c = mix(vec3f(0.290, 0.460, 0.270), vec3f(0.450, 0.625, 0.330), depth) * (1.0 + 0.05 * k.z);
    c = mix(c, vec3f(0.900, 0.905, 0.735) * (0.88 + 0.12 * depth), 1.0 - smoothstep(w * 0.36 - px * 0.5, w * 0.36 + px * 0.5, k.x));
    lay(k.x - w, c);
  }
}

fn shade(uv: vec2f) -> vec4f {
  let unit = min(nsh.size.x / 190.0, nsh.size.y / 276.0);
  px = 1.0 / (unit * nsh.scale) * 1.2;
  let p = vec2f((uv.x - 0.5) * nsh.size.x, (1.0 - uv.y) * nsh.size.y) / unit;
  let kind = i32(uniforms.kind + 0.5);
  // The glass: its height, how wide it is at the foot and at the rim, and its belly.
  let glasses = array<vec4f, 4>(vec4f(80.0, 35.0, 35.0, 0.0), vec4f(70.0, 30.0, 34.0, 11.0), vec4f(86.0, 29.0, 40.0, 0.0), vec4f(72.0, 36.0, 32.0, 7.0));
  let g = glasses[kind];
  let up = clamp(p.y / g.x, 0.0, 1.0);
  let wide = mix(g.y, g.z, up) + g.w * sin(3.14159 * up);
  let e = vec2f(abs(p.x) - wide + 7.0, abs(p.y - g.x * 0.5) - g.x * 0.5 + 7.0);
  let glass = min(max(e.x, e.y), 0.0) + length(max(e, vec2f(0.0))) - 7.0;
  let bed_top = 20.0;
  let top = g.x - 11.0 + 1.6 * sin(p.x * 0.09 + uniforms.kind * 2.0);
  let level = g.x - 11.0;

  out = vec4f(0.0);
  // Its shadow on the shelf and on the wall behind.
  let s = (p - vec2f(7.0, 1.0)) / vec2f(wide + 14.0, 5.0);
  over(vec3f(0.25, 0.17, 0.10), 0.34 * (1.0 - smoothstep(0.3, 1.0, length(s))) );
  over(vec3f(0.93, 0.95, 0.93), 0.42 * fill(glass));

  if (kind == 0) { snake(p, level); }
  else if (kind == 1) { pilea(p, level); }
  else if (kind == 2) { rubber(p, level); }
  else { spider(p, level); }

  // In front of the roots: soil, dark as far down as it is wet, and the stones under it.
  let inside = glass + 3.6;
  let front = level + 4.0 - uniforms.water * (level + 4.0 - bed_top);
  let creep = (noise(vec2f(p.x * 0.085, uniforms.kind * 7.0)) - 0.5) * 8.0 * smoothstep(0.0, 0.15, uniforms.water)
    * smoothstep(1.0, 0.85, uniforms.water);
  let wet = smoothstep(-2.2, 2.2, p.y - front + creep);
  let crumb = noise(p * 0.55) * 0.6 + noise(p * 1.3) * 0.4;
  var soil = mix(vec3f(0.690, 0.555, 0.425), vec3f(0.300, 0.215, 0.165), wet);
  soil *= 0.93 + 0.14 * crumb;
  over(soil, fill(max(inside, p.y - top)) * step(bed_top - 3.0, p.y));

  // Each stone is the cell around a point.
  let cell = p / vec2f(10.5, 8.0);
  var near = 9.0; var next = 9.0; var which = vec2f(0.0);
  for (var j = -1; j <= 1; j++) { for (var i = -1; i <= 1; i++) {
    let c = floor(cell) + vec2f(f32(i), f32(j));
    let d = length(cell - c - 0.5 - (vec2f(hash(c), hash(c + 17.0)) - 0.5) * 0.55);
    if (d < near) { next = near; near = d; which = c; } else if (d < next) { next = d; }
  } }
  let shades = mix(vec3f(0.700, 0.680, 0.640), vec3f(0.865, 0.845, 0.800), hash(which + 5.0));
  let round = min(next - near, 0.62 - near);
  let stone = mix(vec3f(0.430, 0.375, 0.320), shades * (0.90 + 0.16 * smoothstep(0.0, 0.5, round)), smoothstep(0.05, 0.13, round));
  let edge = bed_top + (noise(vec2f(p.x * 0.22, 3.0)) - 0.5) * 3.0;
  let bed = fill(max(inside, p.y - edge));
  over(stone, bed);
  // Water that has nowhere to go stands between them.
  let pool = max(uniforms.water - 1.0, 0.0) / 0.35 * (bed_top + 5.0) + 3.0;
  over(vec3f(0.215, 0.440, 0.525), 0.62 * fill(max(inside, p.y - pool)) * smoothstep(1.0, 1.02, uniforms.water));

  // The glass in front: its wall, its rim, one long reflection.
  let rim = fill(abs(glass + 1.0) - 1.0);
  over(vec3f(0.985, 0.990, 0.975), 0.72 * rim);
  over(vec3f(0.35, 0.40, 0.38), 0.30 * fill(abs(glass) - 0.35));
  let shine = max(abs(p.x + wide * 0.74) - 1.7, abs(p.y - g.x * 0.52) - g.x * 0.27);
  over(vec3f(1.0), 0.34 * fill(shine - 1.0));
  return out;
}`;

// ---------------------------------------------------------------- the plants

type Kind = { id: string; name: string; days: number; left: number };

/** `days`: how long a full watering lasts. `left`: the days until the next one, negative when it is late. */
const PLANTS: Kind[] = [
  { id: "snake", name: "Snake plant", days: 21, left: 13 },
  { id: "pilea", name: "Pilea", days: 7, left: 0 },
  { id: "rubber", name: "Rubber plant", days: 10, left: 4 },
  { id: "spider", name: "Spider plant", days: 6, left: -2 },
];

/** From dry to the stones, the wait there, and from there to as much as the glass takes. */
const POUR = 1700;
const WAIT = 800;
const SPILL = 1100;
const MOST = 1.35;

const DAY = 86_400_000;
const date = (left: number) => new Date(Date.now() + left * DAY).toDateString().slice(0, 10).replace(/^(\w+) /, "$1, ").replace(" 0", " ");
const soon = (left: number) => (left === 1 ? "Tomorrow" : `In ${left} days`);

/** How upright the leaves are at a level of water. */
const upright = (water: number, left: number) => (left < 0 ? 0 : water > 1 ? 1 - (water - 1) * 1.6 : Math.min(1, 0.3 + water * 1.2));

type Stage = "rest" | "pouring" | "enough" | "over";

function createPlant(kind: Kind, onWatered: (plant: Plant, before: number) => void) {
  const level = (left: number) => Math.max(0, left / kind.days);
  const left = signal(kind.left);
  /** The days as they were last let go of: what the rest of the app goes by. */
  const kept = signal(kind.left);
  const stage = signal<Stage>("rest");
  const hint = signal(false);
  const water = createAnimatedValue(level(kind.left));
  const perk = createAnimatedValue(upright(level(kind.left), kind.left));
  let before = kind.left;
  let from = 0;
  let since = 0;
  let next: ReturnType<typeof setTimeout> | undefined;
  let forget: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => (clearTimeout(next), clearTimeout(forget)));

  /** What the pour has come to, from the clock it runs by. */
  const poured = () => {
    const t = Date.now() - since;
    const full = Math.max(0, 1 - from) * POUR;
    if (from > 1) return Math.min(MOST, from + (Math.max(0, t - WAIT) / SPILL) * (MOST - 1));
    return t < full ? from + t / POUR : 1 + (Math.min(SPILL, Math.max(0, t - full - WAIT)) / SPILL) * (MOST - 1);
  };
  const settle = (to: number) => {
    left.set(to);
    kept.set(to);
    stage.set("rest");
    water.spring(level(to), { stiffness: 120, damping: 22 });
    const target = upright(level(to), to);
    if (reduceMotion()) perk.set(target);
    else perk.spring(target, { stiffness: 38, damping: 9 });
  };
  /** Steps the date, once for each day the water has gained, and starts what comes after the stones are reached. */
  const step = () => {
    const now = poured();
    const days = Math.floor(now * kind.days + 0.02);
    if (days > left()) left.set(days);
    const t = Date.now() - since;
    const full = Math.max(0, 1 - from) * POUR;
    if (t < full) stage.set("pouring");
    else if (t < full + WAIT) {
      if (stage() !== "enough") announce("Enough. Let go.");
      stage.set("enough");
      next = setTimeout(step, full + WAIT - t + 4);
      return;
    } else if (stage() !== "over") {
      stage.set("over");
      water.timing(MOST, { duration: SPILL * ((MOST - Math.max(1, from)) / (MOST - 1)), easing: "linear" });
      perk.timing(upright(MOST, 1), { duration: SPILL, easing: "easeOut" });
    }
    if (now < MOST) next = setTimeout(step, Math.max(16, t < full ? Math.min(((days + 1) / kind.days - now) * POUR, full - t) : 60));
  };

  const plant = {
    ...kind, left, kept, stage, hint, water, perk,
    wet: () => stage() === "over" || left() > kind.days,
    press() {
      clearTimeout(next);
      clearTimeout(forget);
      hint.set(false);
      before = left();
      from = level(before);
      since = Date.now();
      if (from < 1) {
        water.timing(1, { duration: (1 - from) * POUR, easing: "linear" });
        perk.timing(1, { duration: (1 - from) * POUR + 300, easing: "easeOut" });
      }
      step();
    },
    /** Ends the pour; false when it was too short to count. */
    release(): boolean {
      clearTimeout(next);
      if (stage() === "rest") return false;
      const days = Math.round(poured() * kind.days);
      // A tap is not a watering: it takes nothing and says what does.
      if (Date.now() - since < 220 || days <= before) {
        settle(before);
        hint.set(true);
        forget = setTimeout(() => hint.set(false), 2400);
        return false;
      }
      settle(days);
      onWatered(plant, before);
      return true;
    },
    /** For keys and screen readers, which need not hold: just enough. */
    fillUp() {
      clearTimeout(next);
      if (left() >= kind.days) {
        announce(`${kind.name} has enough`);
        return;
      }
      clearTimeout(forget);
      hint.set(false);
      before = left();
      settle(kind.days);
      onWatered(plant, before);
    },
    restore: (days: number) => settle(days),
  };
  return plant;
}
type Plant = ReturnType<typeof createPlant>;

function Label(props: { plant: Plant }) {
  const p = props.plant;
  const top = () =>
    p.stage() === "enough"
      ? "Enough, let go"
      : p.stage() === "over"
        ? "Too much"
        : p.left() < 0
          ? `${-p.left()} days late`
          : p.left() === 0
            ? "Water today"
            : date(p.left());
  const under = () => {
    if (p.hint()) return p.left() >= p.days ? "It has enough" : "Hold to water";
    if (p.stage() === "enough") return "The stones stay dry";
    if (p.wet()) return "Let it dry out first";
    return p.left() > 0 ? soon(p.left()) : `Lasts ${p.days} days`;
  };
  const color = () => (p.wet() || (p.left() < 0 && p.stage() === "rest") ? ui.late : p.stage() === "enough" ? ui.wet : ui.text);
  return (
    <View style={{ alignItems: "center", height: 76 }}>
      <Text style={{ fontSize: 14, lineHeight: 20, color: ui.mid }}>{p.name}</Text>
      <Text style={{ fontSize: 21, lineHeight: 28, fontWeight: "600", color: color() }}>{top()}</Text>
      <Text style={{ fontSize: 14, lineHeight: 20, color: ui.mid }}>{under()}</Text>
    </View>
  );
}

function Potted(props: { plant: Plant; index: number; width: number; height: number }) {
  const p = props.plant;
  // A finger or a mouse touches before it presses. A press without a touch is a key or a screen reader: when it is
  // short it asks for just enough, and Space can also be held like a finger.
  let touched = false;
  let pointed = false;
  let watered = false;
  return (
    <View onTouchStart={() => (touched = true)}>
      <Button
        accessibilityLabel={`${p.name}, ${p.left() < 0 ? `${-p.left()} days late` : p.left() === 0 ? "water today" : `next water ${date(p.left())}`}`}
        accessibilityHint="Hold Space to water. Return gives just enough."
        onPressDown={() => {
          pointed = touched;
          touched = false;
          watered = false;
          p.press();
        }}
        onPressUp={() => (watered = p.release())}
        onPress={() => {
          if (!watered && !pointed) p.fillUp();
        }}
        class={`rounded-2xl ${FOCUS}`}
        style={{ width: props.width, paddingTop: 12, userSelect: "none" }}
      >
        <Label plant={p} />
        <Shader
          source={PLANT}
          paused
          uniforms={{ kind: props.index, water: p.water, perk: p.perk }}
          style={{ width: props.width, height: props.height }}
        />
      </Button>
    </View>
  );
}

// ---------------------------------------------------------------- the screen

function App() {
  const last = signal<{ plant: Plant; before: number } | null>(null);
  const plants = PLANTS.map((kind) =>
    createPlant(kind, (plant, before) => {
      last.set({ plant, before });
      announce(`${plant.name} watered. Next: ${date(plant.left())}`);
    }),
  );
  const wide = () => windowSize().width >= 760;
  const width = () => Math.min(windowSize().width - 24, wide() ? 1120 : 480);
  const rows = () => (wide() ? [plants] : [plants.slice(0, 2), plants.slice(2)]);
  const across = () => (wide() ? 4 : 2);
  const tall = () => (wide() ? Math.min(400, (width() / 4) * 1.46) : (width() / 2) * 1.42);
  const thirsty = () => plants.filter((p) => p.kept() <= 0).length;
  const title = () =>
    thirsty() ? `${thirsty()} to water today` : `Nothing to water until ${date(Math.min(...plants.map((p) => p.kept())))}`;
  return (
    <Scroll
      style={{ flex: 1, backgroundColor: ui.wall }}
      contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center", paddingVertical: 20 }}
    >
      <View style={{ width: width() }}>
        <View
          style={{
            height: 44,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            paddingHorizontal: 12,
            marginBottom: 8,
          }}
        >
          <Text role="header" style={{ fontSize: 20, lineHeight: 28, fontWeight: "600", color: ui.text }}>
            {title()}
          </Text>
          <If when={last()}>
            <Button
              accessibilityLabel={`Undo watering ${last()?.plant.name}`}
              onPress={() => {
                const was = last();
                last.set(null);
                was?.plant.restore(was.before);
              }}
              class={`h-11 justify-center rounded-full bg-[#2b2a25]/8 px-5 transition duration-150 hover:bg-[#2b2a25]/12 active:scale-[0.97] ${FOCUS}`}
            >
              <Text style={{ fontSize: 15, fontWeight: "600", color: ui.text }}>Undo</Text>
            </Button>
          </If>
        </View>
        <Each of={rows()} key={(_, i) => i}>
          {(row, r) => (
            <View style={{ width: width() }}>
              <Shader source={WALL} paused style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0 }} />
              <View style={{ flexDirection: "row", paddingBottom: 32 }}>
                <Each of={row()} key={(p) => p.id}>
                  {(p, i) => <Potted plant={p()} index={r() * across() + i()} width={width() / across()} height={tall()} />}
                </Each>
              </View>
            </View>
          )}
        </Each>
      </View>
    </Scroll>
  );
}

mount(App);
