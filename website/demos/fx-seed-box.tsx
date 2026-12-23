// A gardener's seed tin. Paper packets stand in it in the order of the year,
// between cards with the months on their tabs, and those to sow this month
// stand a finger higher than the rest. A drag tips them over one by one, a
// throw runs on to the next tab, and a press takes one out: its back has the
// sowing calendar and how deep and how far apart the seeds go.
//
// The tin is one shader, ray traced from a few flat and bent sheets. The words
// on the paper are ordinary text and views, laid out where nobody sees them:
// the shader reads them as a picture and prints them on the packets.
//
// Inspired by Record crate you flip through by Mehdi · Motionary (@mehdi_made): https://kitesmotion.com/a/record-crate-you-flip-through-867777

import {
  announce,
  Canvas,
  createAnimatedValue,
  Easing,
  mount,
  reduceMotion,
  safeArea,
  Scroll,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  View,
  type ViewRef,
  type ViewStyle,
  untracked,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

/** Months are counted from 0; a span that ends past 11 goes on in the next year. */
type Span = [from: number, to: number];
interface Seed {
  name: string;
  sow: Span;
  out?: Span;
  pick: Span;
  /** Centimetres: how deep a seed goes, and how far apart the plants stand. */
  deep: number;
  apart: number;
  /** Seeds in a full packet, and in one row of the bed. */
  full: number;
  row: number;
  paper: string;
  ink: string;
}

const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
/** In the order of the year: by the first month they are sown in. */
const SEEDS: Seed[] = [
  { name: "Tomato", sow: [1, 2], out: [4, 5], pick: [6, 9], deep: 1, apart: 45, full: 24, row: 6, paper: "#efd3bf", ink: "#5c2118" },
  { name: "Garden pea", sow: [2, 4], pick: [5, 7], deep: 4, apart: 6, full: 120, row: 30, paper: "#dbe3bd", ink: "#26401f" },
  { name: "Radish", sow: [2, 7], pick: [3, 8], deep: 1, apart: 3, full: 200, row: 40, paper: "#f2d3d2", ink: "#6a1b38" },
  { name: "Carrot", sow: [2, 6], pick: [5, 9], deep: 1, apart: 5, full: 240, row: 48, paper: "#2d5a58", ink: "#f8f0de" },
  { name: "Beetroot", sow: [3, 6], pick: [5, 9], deep: 2, apart: 10, full: 90, row: 18, paper: "#e6d0dc", ink: "#4c1734" },
  { name: "Sweetcorn", sow: [3, 4], out: [5, 5], pick: [7, 8], deep: 3, apart: 40, full: 30, row: 6, paper: "#33506e", ink: "#f8f0de" },
  { name: "Nasturtium", sow: [3, 4], pick: [5, 9], deep: 2, apart: 25, full: 36, row: 9, paper: "#f1e0ac", ink: "#66340f" },
  { name: "Kale", sow: [3, 5], out: [6, 6], pick: [9, 13], deep: 1, apart: 45, full: 80, row: 10, paper: "#cfdddd", ink: "#1d4147" },
  { name: "Squash", sow: [4, 4], out: [5, 5], pick: [8, 9], deep: 3, apart: 90, full: 12, row: 2, paper: "#6a4a5e", ink: "#f8f0de" },
  { name: "Runner bean", sow: [4, 5], pick: [7, 9], deep: 5, apart: 20, full: 40, row: 10, paper: "#efe5d0", ink: "#7a2119" },
  { name: "Corn salad", sow: [7, 8], pick: [9, 13], deep: 1, apart: 10, full: 150, row: 25, paper: "#d79c7e", ink: "#3d1a10" },
  { name: "Broad bean", sow: [9, 10], pick: [16, 17], deep: 5, apart: 20, full: 40, row: 10, paper: "#3c5842", ink: "#f8f0de" },
];
const LAST = SEEDS.length - 1;
/** The months with a card of their own in the tin. */
const TABS = [...new Set(SEEDS.map((seed) => seed.sow[0]))];
/** Whether a month of any year is in a span: it may begin in one year and end in the next, or be all in the next. */
const within = ([from, to]: Span, month: number) => (month - from + 24) % 12 <= to - from;
const short = (month: number) => MONTHS[month % 12].slice(0, 3);

/** Points of dragging per packet, and to turn one over. */
const STEP = 54;
const TURN = 210;

// The tin's measures that a press needs too; a packet is 1 high.
const D = 0.148; // from one foot to the next
const RISE = 0.2; // how much higher those to sow stand
const EYE = 7;
const DIP = [0.6428, 0.766]; // sine and cosine of how far the eye looks down
const SIDE = [0.4226, 0.9063]; // and of how far the tin is turned
/** A packet's place in the tin, the cards counted; and the packets that come right after a card. */
const SLOTS = SEEDS.map((seed, i) => i + TABS.indexOf(seed.sow[0]) + 1);
const STARTS = TABS.map((month) => SEEDS.findIndex((seed) => seed.sow[0] === month));
const INK = "#22332c";
const QUIET = "#5d6b63";
const GREEN = "#1f4d3e";
const SHEET = "#fbfaf5";
const ACTION: ViewStyle = { height: 50, borderRadius: 25, alignItems: "center", justifyContent: "center" };
const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: GREEN, outlineOffset: 2 };

// Where the words lie in the shader's picture, in points.
const CELL = { width: 106, height: 24, top: 0 };
const TAB = { width: 26, height: 14, top: 98 };
const BIG = { width: 252, height: 57, top: 114 };
const BACK = { width: 248, height: 400, top: 172 };

const WIDTH = BACK.width - 40;
const MONTH = WIDTH / 12;
/** Points per centimetre in the drawing of a row: down, and along it. */
const DEPTH = 9;
const SPACE = 2;

const TIN = /* wgsl */ `
struct Uniforms {
  pos: f32, scale: f32, middle: f32, floor: f32, aside: f32,
  who: f32, pull: f32, turn: f32, drop: f32, tip: f32, thick: f32, shift: f32,
  was: array<vec4f, 3>, now: array<vec4f, 3>, left: array<vec4f, 3>,
  paper: array<vec4f, 12>, ink: array<vec4f, 12>,
}

const N = 18;
const D = ${D};        // from one foot to the next
const W = 0.31;         // half a packet's width; its height is 1
const TW = 0.375;       // half the tin's width
const L0 = -0.72;       // the tin's ends
const L1 = 2.86;
const H = 0.44;         // the tin's height
const R = 0.075;        // its corners
const RISE = ${RISE};      // how much higher those to sow stand
const EYE = ${EYE}.0;
const NEAR = 4.05;     // how near the packet in the hand comes
const DIP = vec2f(${DIP[0]}, ${DIP[1]});    // sine and cosine of how far the eye looks down
const SIDE = vec2f(${SIDE[0]}, ${SIDE[1]});   // and of how far the tin is turned

var<private> KIND: array<i32, 18> = array<i32, 18>(-1, 0, -2, 1, 2, 3, -3, 4, 5, 6, 7, -4, 8, 9, -5, 10, -6, 11);
var<private> SLOT: array<f32, 12> = array<f32, 12>(1.0, 3.0, 4.0, 5.0, 7.0, 8.0, 9.0, 10.0, 12.0, 13.0, 15.0, 17.0);
var<private> SUN: vec3f = vec3f(-0.52, 0.78, -0.35);   // in the tin's own directions: across, up, along

var<private> acc: vec4f;
var<private> px: f32;    // a pixel at the distance 1

fn lin(c: vec3f) -> vec3f { return pow(max(c, vec3f(0.0)), vec3f(2.2)); }
fn unlin(c: vec3f) -> vec3f { return pow(max(c, vec3f(0.0)), vec3f(1.0 / 2.2)); }
fn put(c: vec3f, a: f32) { let k = clamp(a, 0.0, 1.0) * (1.0 - acc.a); acc += vec4f(c * k, k); }
fn hash(p: vec2f) -> f32 {
  var q = bitcast<vec2u>(vec2i(floor(p)));
  q = q * vec2u(1597334673u, 3812015801u);
  var n = (q.x ^ q.y) * 1597334673u;
  n = n ^ (n >> 15u);
  return f32(n & 0xffffffu) / 16777215.0;
}
fn noise(p: vec2f) -> f32 {
  let i = floor(p); let f = fract(p); let u = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), u.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), u.x), u.y);
}
fn at3(list: array<vec4f, 3>, i: i32) -> f32 { return list[i / 4][i % 4]; }
fn box(p: vec2f, b: vec2f, r: f32) -> f32 { let q = abs(p) - b + r; return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r; }

// ---- The plants: flat shapes, in a field from -1 to 1 across and about -1.2 to 1.2 up

var<private> art: vec3f;
var<private> fine: f32;
fn ink(d: f32, c: vec3f) { art = mix(art, c, clamp(0.5 - d / fine, 0.0, 1.0)); }
fn rot(p: vec2f, a: f32) -> vec2f { let c = cos(a); let s = sin(a); return vec2f(c * p.x + s * p.y, c * p.y - s * p.x); }
fn ell(p: vec2f, c: vec2f, r: vec2f) -> f32 { let q = (p - c) / r; let k = length(q); return (k - 1.0) * k / max(length(q / r), 0.001); }
fn seg(p: vec2f, a: vec2f, b: vec2f, ra: f32, rb: f32) -> f32 {
  let h = clamp(dot(p - a, b - a) / dot(b - a, b - a), 0.0, 1.0);
  return length(p - mix(a, b, h)) - mix(ra, rb, h);
}
// A leaf from a to b, w wide at its middle.
fn leaf(p: vec2f, a: vec2f, b: vec2f, w: f32) -> f32 {
  let m = (a + b) * 0.5; let h = length(b - a) * 0.5; let u = (b - a) / (2.0 * h);
  let q = vec2f(abs(dot(p - m, vec2f(-u.y, u.x))), abs(dot(p - m, u)));
  let r = (h * h + w * w) / (2.0 * w);
  return select(length(q + vec2f(r - w, 0.0)) - r, length(q - vec2f(0.0, h)), q.y > h);
}
fn veined(p: vec2f, a: vec2f, b: vec2f, w: f32, c: vec3f, v: vec3f) {
  let shape = leaf(p, a, b, w);
  let u = normalize(b - a); let q = p - a; let side = dot(q, vec2f(-u.y, u.x)); let up = dot(q, u);
  ink(shape, c);
  ink(max(shape, side), c * 0.86);
  // Fine veins, off the middle one and up.
  let long = length(b - a);
  let k = (up - abs(side) * 0.9) / (long * 0.17);
  let line = abs(fract(k) - 0.5) * long * 0.17 * 0.74 - 0.006;
  ink(max(max(line, shape + 0.03), max(0.5 - k, k - 4.5) * 0.1), mix(c, v, 0.55));
  ink(seg(p, a, mix(a, b, 0.86), 0.020, 0.006), v);
}

// A leaf that wraps something: a darker side, and lines that run its length.
fn husk(p: vec2f, a: vec2f, b: vec2f, w: f32, c: vec3f, v: vec3f) {
  let shape = leaf(p, a, b, w); let u = normalize(b - a); let side = dot(p - a, vec2f(-u.y, u.x));
  ink(shape, c);
  ink(max(shape, side), c * 0.86);
  for (var i = -1; i < 2; i++) { ink(max(abs(leaf(p, a, b, max(abs(f32(i)) * w * 0.52, 0.004))) - 0.006, select(-side * f32(i), abs(side) - 0.006, i == 0)), mix(c, v, 0.55)); }
}

fn plant(id: i32, p: vec2f) {
  let green = vec3f(0.30, 0.50, 0.27); let deep = vec3f(0.17, 0.36, 0.22); let pale = vec3f(0.62, 0.73, 0.40);
  if (id == 0) {
    ink(seg(p, vec2f(-0.10, 1.15), vec2f(0.02, 0.35), 0.035, 0.03), deep);
    ink(seg(p, vec2f(0.0, 0.42), vec2f(-0.38, 0.16), 0.03, 0.025), deep);
    ink(seg(p, vec2f(0.02, 0.36), vec2f(0.36, -0.12), 0.03, 0.025), deep);
    veined(p, vec2f(-0.05, 0.80), vec2f(0.62, 1.02), 0.15, green, deep);
    for (var i = 0; i < 3; i++) {
      var c = vec2f(-0.40, -0.12); var r = 0.36;
      if (i == 1) { c = vec2f(0.38, -0.42); r = 0.38; }
      if (i == 2) { c = vec2f(-0.20, -0.82); r = 0.31; }
      ink(ell(p, c, vec2f(r * 1.06, r)), vec3f(0.80, 0.22, 0.15));
      ink(max(ell(p, c, vec2f(r * 1.06, r)), -ell(p, c + vec2f(-0.07, 0.07), vec2f(r * 1.06, r))), vec3f(0.66, 0.15, 0.12));
      ink(max(abs(ell(p, c + vec2f(0.02, 0.0), vec2f(r * 0.52, r * 0.98))) - 0.006, 0.02 - (p.x - c.x)), vec3f(0.93, 0.42, 0.32));
      ink(ell(rot(p - c - vec2f(-0.17, 0.12), 0.7), vec2f(0.0), vec2f(0.032, 0.080)), vec3f(0.96, 0.62, 0.50));
      for (var k = 0; k < 5; k++) {
        let a = f32(k) * 1.2566 + 0.3;
        ink(leaf(p, c + vec2f(0.0, r * 0.80), c + vec2f(0.0, r * 0.80) + vec2f(cos(a), sin(a) * 0.55) * 0.20, 0.035), deep);
      }
    }
  } else if (id == 1) {
    // Its tendril, wound up at the end.
    var last = vec2f(-0.60, 0.84);
    for (var i = 1; i < 25; i++) {
      let u = f32(i) / 24.0; let a = 2.5 - 9.6 * u; let r = mix(0.50, 0.055, sqrt(u));
      let to = mix(vec2f(-0.20, 0.545), vec2f(0.34, 0.78), smoothstep(0.0, 0.55, u)) + vec2f(cos(a), sin(a)) * r;
      ink(seg(p, last, to, 0.017, 0.017), green);
      last = to;
    }
    let q = rot(p - vec2f(0.0, -0.12), 0.62);
    veined(p, vec2f(-0.75, 0.42), vec2f(-0.15, 1.05), 0.20, pale, green);
    let pod = leaf(q, vec2f(0.0, -1.08), vec2f(0.0, 1.08), 0.36);
    ink(pod, green);
    ink(max(pod, -q.x), green * 0.84);
    ink(abs(leaf(q, vec2f(0.0, -1.02), vec2f(0.0, 1.02), 0.295)) - 0.007, pale);
    ink(leaf(q, vec2f(0.0, -0.94), vec2f(0.0, 0.94), 0.23), deep);
    for (var i = 0; i < 5; i++) {
      let r = 0.185 - 0.018 * abs(f32(i) - 2.0) * abs(f32(i) - 2.0);
      let c = vec2f(0.0, (f32(i) - 2.0) * 0.315);
      ink(length(q - c) - r, pale * 0.86);
      ink(max(length(q - c) - r, length(q - c - vec2f(-0.045, 0.045)) - r * 0.98), pale);
      ink(length(q - c - vec2f(-0.05, 0.05)) - r * 0.30, vec3f(0.80, 0.87, 0.60));
    }
    ink(seg(q, vec2f(0.0, 1.05), vec2f(0.0, 1.22), 0.03, 0.025), deep);
  } else if (id == 2) {
    veined(p, vec2f(-0.04, 0.02), vec2f(-0.55, 0.98), 0.21, green, pale);
    veined(p, vec2f(0.04, 0.02), vec2f(0.56, 0.90), 0.20, green, pale);
    veined(p, vec2f(0.0, 0.0), vec2f(0.03, 1.16), 0.21, deep, pale);
    ink(seg(p, vec2f(0.0, -0.72), vec2f(0.10, -1.24), 0.07, 0.006), vec3f(0.97, 0.93, 0.90));
    let body = ell(p, vec2f(0.0, -0.36), vec2f(0.50, 0.48));
    ink(body, vec3f(0.80, 0.20, 0.36));
    ink(max(body, -ell(p, vec2f(-0.08, -0.28), vec2f(0.52, 0.52))), vec3f(0.66, 0.12, 0.29));
    ink(max(body, p.y + 0.70 + 0.03 * sin(p.x * 14.0)), vec3f(0.97, 0.93, 0.90));
    ink(max(max(body + 0.03, abs(p.y + 0.655 + 0.03 * sin(p.x * 14.0)) - 0.006), abs(p.x) - 0.30), vec3f(0.95, 0.60, 0.68));
    ink(seg(p, vec2f(0.02, -0.92), vec2f(0.13, -0.99), 0.008, 0.003), vec3f(0.97, 0.93, 0.90));
    ink(ell(rot(p - vec2f(-0.22, -0.18), 0.6), vec2f(0.0), vec2f(0.045, 0.13)), vec3f(0.95, 0.60, 0.68));
  } else if (id == 3) {
    for (var i = 0; i < 5; i++) {
      let a = (f32(i) - 2.0) * 0.30;
      let u = vec2f(sin(a), cos(a)); let n = vec2f(-u.y, u.x);
      let root = vec2f(0.0, 0.28); let long = 0.94 - 0.10 * abs(f32(i) - 2.0);
      let c = select(vec3f(0.56, 0.74, 0.46), vec3f(0.42, 0.63, 0.40), i % 2 == 1);
      ink(seg(p, root, root + u * long, 0.022, 0.008), c);
      for (var k = 0; k < 5; k++) {
        let q = root + u * long * (0.38 + 0.13 * f32(k)); let w = 0.145 - 0.018 * f32(k);
        ink(min(leaf(p, q, q + (u * 0.8 + n) * w, 0.026), leaf(p, q, q + (u * 0.8 - n) * w, 0.026)), c);
      }
      ink(leaf(p, root + u * long * 0.92, root + u * (long + 0.10), 0.026), c);
    }
    let body = seg(p, vec2f(0.0, 0.16), vec2f(0.03, -1.16), 0.27, 0.015);
    ink(body, vec3f(0.93, 0.50, 0.18));
    ink(max(body, -seg(p, vec2f(-0.07, 0.16), vec2f(-0.02, -1.16), 0.27, 0.015)), vec3f(0.82, 0.38, 0.12));
    ink(seg(p, vec2f(-0.13, 0.20), vec2f(-0.06, -0.52), 0.016, 0.006), vec3f(0.98, 0.70, 0.40));
    for (var i = 0; i < 5; i++) {
      let y = 0.12 - f32(i) * 0.21; let s = select(-1.0, 1.0, i % 2 == 0);
      ink(seg(p, vec2f(s * (0.19 - f32(i) * 0.028), y), vec2f(s * 0.04, y - 0.02), 0.013, 0.005), vec3f(0.76, 0.34, 0.11));
    }
  } else if (id == 4) {
    let red = vec3f(0.66, 0.16, 0.32);
    veined(p, vec2f(-0.03, 0.05), vec2f(-0.62, 0.92), 0.21, green, red);
    veined(p, vec2f(0.03, 0.05), vec2f(0.60, 0.98), 0.21, green, red);
    veined(p, vec2f(0.0, 0.0), vec2f(-0.03, 1.18), 0.22, deep, red);
    ink(seg(p, vec2f(0.0, -0.70), vec2f(-0.12, -1.24), 0.08, 0.006), vec3f(0.44, 0.09, 0.24));
    let body = ell(p, vec2f(0.0, -0.36), vec2f(0.53, 0.47));
    ink(body, vec3f(0.44, 0.09, 0.24));
    ink(max(body, -ell(p, vec2f(-0.08, -0.29), vec2f(0.54, 0.50))), vec3f(0.34, 0.06, 0.19));
    ink(ell(p, vec2f(0.0, -0.37), vec2f(0.40, 0.35)), vec3f(0.60, 0.15, 0.33));
    ink(abs(ell(p, vec2f(0.0, -0.37), vec2f(0.28, 0.24))) - 0.018, vec3f(0.80, 0.40, 0.54));
    ink(abs(ell(p, vec2f(0.0, -0.37), vec2f(0.15, 0.125))) - 0.016, vec3f(0.80, 0.40, 0.54));
  } else if (id == 5) {
    let cob = ell(p, vec2f(0.0, 0.10), vec2f(0.34, 0.95));
    ink(cob, vec3f(0.86, 0.62, 0.20));
    let r = floor((p.y + 2.0) / 0.135);
    let k = vec2f((fract((p.x / sqrt(max(1.0 - pow((p.y - 0.10) / 0.97, 2.0), 0.05))) / 0.17 + 0.5 * (r % 2.0)) - 0.5) * 0.17, (fract((p.y + 2.0) / 0.135) - 0.5) * 0.135);
    ink(max(cob + 0.025, box(k, vec2f(0.068, 0.054), 0.035)), vec3f(0.97, 0.80, 0.34));
    ink(max(cob, -ell(p, vec2f(-0.09, 0.12), vec2f(0.34, 0.95))), vec3f(0.86, 0.60, 0.20));
    husk(p, vec2f(0.05, -1.14), vec2f(-0.66, 0.66), 0.27, green, pale);
    husk(p, vec2f(-0.05, -1.14), vec2f(0.66, 0.44), 0.27, vec3f(0.40, 0.60, 0.33), pale);
    husk(p, vec2f(0.0, -1.18), vec2f(0.05, -0.02), 0.22, pale, green);
  } else if (id == 6) {
    for (var i = 0; i < 2; i++) {
      var c = vec2f(-0.42, -0.62); var r = 0.40;
      if (i == 1) { c = vec2f(0.50, 0.80); r = 0.32; }
      ink(seg(p, c, vec2f(0.05, 0.0), 0.02, 0.02), deep);
      ink(length(p - c) - r, vec3f(0.44, 0.61, 0.36));
      ink(max(length(p - c) - r, r * 0.92 - length(p - c - vec2f(-0.05, 0.05))), vec3f(0.35, 0.52, 0.30));
      for (var k = 0; k < 7; k++) { let a = f32(k) * 0.8976 + 0.2; ink(seg(p, c, c + vec2f(cos(a), sin(a)) * r * 0.86, 0.012, 0.004), vec3f(0.74, 0.82, 0.54)); }
    }
    for (var i = 0; i < 5; i++) {
      let a = f32(i) * 1.2566 + 1.5708; let u = vec2f(cos(a), sin(a));
      let q = p - vec2f(0.12, 0.05);
      let c = vec3f(0.92, 0.44, 0.13) * (1.0 - 0.10 * f32(i % 2));
      let petal = min(length(q - u * 0.34) - 0.235, leaf(q, vec2f(0.0), u * 0.5, 0.13));
      ink(petal, c);
      ink(max(petal, dot(q, vec2f(-u.y, u.x))), c * 0.90);
      ink(max(abs(petal + 0.045) - 0.006, 0.36 - dot(q, u)), vec3f(0.99, 0.68, 0.34));
      ink(min(leaf(q, u * 0.10, u * 0.34 + vec2f(-u.y, u.x) * 0.05, 0.018), leaf(q, u * 0.10, u * 0.34 - vec2f(-u.y, u.x) * 0.05, 0.018)), vec3f(0.55, 0.14, 0.08));
    }
    ink(length(p - vec2f(0.12, 0.05)) - 0.075, vec3f(0.98, 0.80, 0.30));
  } else if (id == 7) {
    let teal = vec3f(0.18, 0.42, 0.36);
    for (var i = 0; i < 3; i++) {
      var q = rot(p - vec2f(0.0, -1.0), select(select(0.0, 0.42, i == 0), -0.42, i == 1));
      let big = select(0.86, 1.0, i == 2);
      q = q / big;
      let c = q - vec2f(0.0, 1.22);
      let a = atan2(c.x, c.y);
      let e = ell(c, vec2f(0.0), vec2f(0.40, 0.78)) - 0.045 * sin(a * 21.0) - 0.03 * sin(a * 9.0 + 1.0);
      let tone = select(vec3f(0.27, 0.52, 0.43), teal, i == 2);
      ink(e * big * 0.7, tone);
      ink(max(e * big * 0.7, q.x), tone * 0.86);
      ink(abs(e * big * 0.7 + 0.045) - 0.006, mix(tone, vec3f(0.78, 0.85, 0.70), 0.45));
      ink(seg(q, vec2f(0.0, 0.0), vec2f(0.0, 1.80), 0.05, 0.010) * big, vec3f(0.78, 0.85, 0.70));
      for (var k = 0; k < 4; k++) {
        let y = 0.72 + 0.26 * f32(k);
        ink(seg(vec2f(abs(q.x), q.y), vec2f(0.0, y), vec2f(0.25 - 0.025 * f32(k), y + 0.20), 0.017, 0.005) * big, vec3f(0.55, 0.71, 0.58));
      }
    }
  } else if (id == 8) {
    veined(p, vec2f(0.05, 0.42), vec2f(0.78, 0.86), 0.20, vec3f(0.45, 0.62, 0.38), pale);
    ink(seg(p, vec2f(0.0, 0.25), vec2f(-0.13, 0.66), 0.085, 0.06), vec3f(0.42, 0.52, 0.30));
    let o = vec3f(0.89, 0.50, 0.20);
    for (var s = -1; s < 2; s += 2) {
      ink(ell(p, vec2f(f32(s) * 0.46, -0.30), vec2f(0.38, 0.52)), o * 0.80);
      ink(ell(p, vec2f(f32(s) * 0.26, -0.31), vec2f(0.36, 0.60)), o * 0.91);
    }
    ink(ell(p, vec2f(0.0, -0.32), vec2f(0.25, 0.64)), o);
    ink(max(abs(ell(p, vec2f(0.0, -0.32), vec2f(0.25, 0.64))) - 0.007, p.y - 0.22), o * 0.72);
    ink(max(max(abs(ell(p, vec2f(0.0, -0.31), vec2f(0.61, 0.60))) - 0.007, 0.26 - abs(p.x)), abs(p.y + 0.30) - 0.40), o * 0.70);
    ink(ell(p, vec2f(-0.10, 0.0), vec2f(0.026, 0.16)), vec3f(0.97, 0.74, 0.46));
    ink(seg(p, vec2f(0.03, 0.30), vec2f(-0.10, 0.64), 0.008, 0.006), pale);
  } else if (id == 9) {
    ink(seg(p, vec2f(-0.08, 1.16), vec2f(0.02, 0.30), 0.03, 0.026), deep);
    for (var i = 0; i < 3; i++) {
      let x = (f32(i) - 1.0) * 0.36;
      let long = 1.20 - 0.16 * abs(f32(i) - 1.0);
      let y0 = 0.34;
      let bow = vec2f(p.x - x - 0.05 * sin((p.y - y0) * 2.0) * sign(x + 0.1), p.y);
      ink(seg(p, vec2f(0.02, 0.48), vec2f(x, y0), 0.02, 0.02), deep);
      let pod = leaf(bow, vec2f(0.0, y0), vec2f(0.0, y0 - long - 0.24), 0.125);
      let tone = select(vec3f(0.42, 0.60, 0.32), green, i == 1);
      ink(pod, tone);
      ink(max(pod, -bow.x), tone * 0.84);
      ink(max(abs(pod + 0.026) - 0.005, bow.x), pale);
      for (var k = 0; k < 5; k++) { ink(ell(bow, vec2f(0.0, y0 - 0.26 - f32(k) * long * 0.19), vec2f(0.040, 0.066)), pale); }
    }
    for (var i = 0; i < 4; i++) {
      let c = vec2f(select(-0.20, 0.20, i % 2 == 0) - 0.03, 1.10 - 0.16 * f32(i));
      ink(seg(p, vec2f(-0.03 + 0.017 * f32(i), c.y - 0.16), c, 0.014, 0.014), deep);
      ink(min(ell(p, c, vec2f(0.15, 0.095)), length(p - c + vec2f(0.0, 0.07)) - 0.07), vec3f(0.82, 0.22, 0.17));
      ink(length(p - c + vec2f(0.0, 0.05)) - 0.028, vec3f(0.97, 0.70, 0.58));
    }
  } else if (id == 10) {
    for (var i = 0; i < 11; i++) {
      let ring = select(0.0, 1.0, i > 6);
      let a = select(f32(i) * 0.8976 + 0.2, f32(i - 7) * 1.5708 + 0.6, i > 6);
      let q = rot(p - vec2f(0.0, -0.08), a);
      let far = mix(0.62, 0.32, ring);
      let c = mix(vec3f(0.25, 0.45, 0.24), vec3f(0.42, 0.60, 0.32), ring) * (1.0 + 0.08 * f32(i % 2));
      ink(min(ell(q, vec2f(0.0, far), vec2f(mix(0.23, 0.17, ring), mix(0.31, 0.22, ring))), leaf(q, vec2f(0.0, -0.05), vec2f(0.0, far + 0.2), 0.12)), c);
      ink(max(min(ell(q, vec2f(0.0, far), vec2f(mix(0.23, 0.17, ring), mix(0.31, 0.22, ring))), leaf(q, vec2f(0.0, -0.05), vec2f(0.0, far + 0.2), 0.12)), q.x), c * 0.86);
      ink(seg(q, vec2f(0.0, 0.05), vec2f(0.0, far + 0.16), 0.014, 0.004), pale);
      ink(min(seg(vec2f(abs(q.x), q.y), vec2f(0.0, far - 0.08), vec2f(0.11, far + 0.05), 0.007, 0.003), seg(vec2f(abs(q.x), q.y), vec2f(0.0, far + 0.04), vec2f(0.09, far + 0.15), 0.007, 0.003)), mix(c, pale, 0.6));
    }
  } else {
    veined(p, vec2f(0.10, 0.60), vec2f(0.72, 1.10), 0.19, vec3f(0.55, 0.70, 0.45), deep);
    ink(seg(p, vec2f(0.10, 0.78), vec2f(-0.02, 1.16), 0.05, 0.035), vec3f(0.55, 0.70, 0.45));
    ink(seg(p, vec2f(0.12, 0.66), vec2f(-0.10, -0.92), 0.30, 0.27), vec3f(0.60, 0.74, 0.46));
    ink(max(seg(p, vec2f(0.12, 0.66), vec2f(-0.10, -0.92), 0.30, 0.27), -seg(p, vec2f(0.07, 0.69), vec2f(-0.15, -0.89), 0.30, 0.27)), vec3f(0.48, 0.63, 0.37));
    ink(seg(p, vec2f(0.11, 0.62), vec2f(-0.09, -0.88), 0.215, 0.19), vec3f(0.86, 0.91, 0.74));
    ink(abs(seg(p, vec2f(0.115, 0.64), vec2f(-0.095, -0.90), 0.255, 0.23)) - 0.006, deep);
    for (var i = 0; i < 4; i++) {
      let c = mix(vec2f(0.10, 0.58), vec2f(-0.08, -0.84), f32(i) / 3.0);
      ink(ell(rot(p - c, 0.25), vec2f(0.0), vec2f(0.165, 0.195)), vec3f(0.62, 0.72, 0.44));
      ink(max(ell(rot(p - c, 0.25), vec2f(0.0), vec2f(0.165, 0.195)), ell(rot(p - c - vec2f(-0.035, 0.03), 0.25), vec2f(0.0), vec2f(0.165, 0.195))), vec3f(0.73, 0.82, 0.54));
      ink(ell(rot(p - c - vec2f(-0.05, 0.10), 0.25), vec2f(0.0), vec2f(0.055, 0.020)), deep);
    }
  }
}

// ---- Paper

fn words(at: vec2f, cell: vec4f) -> f32 {
  if (at.x < 0.0 || at.x > 1.0 || at.y < 0.0 || at.y > 1.0) { return 0.0; }
  return sample_content((cell.xy + at * cell.zw) / nsh.size).a;
}

// The front of a packet at x (from its middle) and y (from its foot).
fn front(id: i32, x: f32, y: f32, wide: f32, big: bool) -> vec3f {
  let paper = uniforms.paper[id].rgb;
  art = paper;
  fine = wide / W;
  let q = vec2f(x, y - 0.43) / W;
  if (y < 0.86) { plant(id, q * select(1.06, 1.16, id == 10 || id == 7)); }
  // The top is folded over to the front, and its edge stands off a little.
  let fold = 0.842 + 0.004 * sin(x * 9.0 + f32(id));
  let on = clamp((y - fold) / wide + 0.5, 0.0, 1.0);
  var c = mix(art, paper * 1.0 + 0.035, on);
  let below = max(fold - y, 0.0);
  c *= 1.0 - (1.0 - on) * (0.34 * exp(-below / 0.0055) + 0.13 * exp(-below / 0.035));
  c = mix(c, vec3f(1.0), 0.42 * on * smoothstep(0.0065, 0.0025, y - fold));
  let at = vec2f(x / 0.56 + 0.5, (0.985 - y) / 0.1268);
  var t = 0.0;
  if (big) { t = words(at, vec4f(${(320 - BIG.width) / 2}.0, ${BIG.top}.0, ${BIG.width}.0, ${BIG.height}.0)); }
  else { t = words(at, vec4f(f32(id % 3) * ${CELL.width}.0, f32(id / 3) * ${CELL.height}.0, ${CELL.width}.0, ${CELL.height}.0)); }
  return mix(c, uniforms.ink[id].rgb, t);
}

fn fibre(p: vec2f, id: f32) -> f32 { return 0.975 + 0.035 * noise(p * vec2f(38.0, 30.0) + id * 7.0) + 0.02 * noise(p * vec2f(190.0, 170.0)); }

// How a sheet takes the light, by its normal in the tin's directions.
fn light(n: vec3f) -> f32 { return 0.60 + 0.46 * max(dot(n, SUN), 0.0); }

// Meets n = k y^2 + m y, both along the sheet's own axes, between its foot and its top. A bent sheet
// seen along its edge is met twice; the nearer counts. 1e5: it is missed.
fn meet(o: vec3f, d: vec3f, k: f32, m: f32) -> f32 {
  let a = k * d.y * d.y;
  let b = 2.0 * k * o.y * d.y + m * d.y - d.z;
  let c = k * o.y * o.y + m * o.y - o.z;
  let root = b * b - 4.0 * a * c;
  if (root < 0.0) { return 1e5; }
  let s = b + select(-1.0, 1.0, b > 0.0) * sqrt(root);
  let t = vec2f(-2.0 * c / s, select(1e5, -0.5 * s / a, abs(a) > 1e-6));
  let y = o.y + d.y * t;
  let ok = vec2<bool>(t.x > 0.0 && abs(y.x - 0.5) < 0.52, t.y > 0.0 && abs(y.y - 0.5) < 0.52);
  return min(select(1e5, t.x, ok.x), select(1e5, t.y, ok.y));
}

struct Look { shade: f32, gap: f32, far: f32, under: f32, big: bool, n: vec3f, u: vec3f, across: vec3f }

// One packet. o and d: the ray in its own axes (across, up, out of its front).
fn packet(id: i32, o: vec3f, d: vec3f, bend: f32, thick: f32, look: Look) {
  let m = thick * 4.0;
  // Its side, where the two sheets meet.
  let sx = select(W, -W, d.x > 0.0);
  let ts = (sx - o.x) / d.x;
  let ys = o.y + ts * d.y; let ns = o.z + ts * d.z;
  let lo = bend * ys * ys; let hi = lo + m * ys * (1.0 - ys) + 0.006;
  let gs = px * ts / max(abs(d.x), 0.08);

  let fore = meet(o, d, bend - m, m); let aft = meet(o, d, bend, 0.0);
  let t = min(fore, aft);
  let p = o + d * t;
  let facing = fore <= aft && d.z < (2.0 * (bend - m) * p.y + m) * d.y;
  let slope = select(2.0 * bend * p.y, 2.0 * (bend - m) * p.y + m, facing);
  let into = max(abs(d.z - slope * d.y), 0.04);
  let gx = px * t * length(vec2f(d.x, into)) / into;
  let gy = px * t * length(vec2f(d.y, into)) / into;
  let uneven = 0.004 * sin(p.x * 11.0 + f32(id) * 2.3);
  let inside = clamp((W - abs(p.x)) / gx + 0.5, 0.0, 1.0) * clamp((1.0 + uneven - p.y) / gy + 0.5, 0.0, 1.0) * clamp(p.y / gy + 0.5, 0.0, 1.0);
  if (t < 1e4 && inside > 0.0) {
    // The seeds inside round the paper: most in the lower half.
    let hx = p.x / W;
    let full = smoothstep(0.004, 0.05, thick);
    let round = full * vec2f(-0.34 * hx * hx * hx, 0.0);
    let s = select(-1.0, 1.0, facing);
    let n = normalize(look.n * s - look.u * slope * s - look.across * round.x * s);
    var c = vec3f(0.0);
    if (facing) { c = front(id, p.x, p.y, max(gx, gy * 0.6), look.big); }
    else {
      c = mix(uniforms.paper[id].rgb, vec3f(0.965, 0.945, 0.90), 0.86);
      // The top comes over from the front.
      let over = clamp((p.y - 0.925) / gy + 0.5, 0.0, 1.0);
      c *= 1.0 - 0.20 * (1.0 - over) * exp(-max(0.925 - p.y, 0.0) / 0.008);
      c = mix(c, uniforms.paper[id].rgb, over);
      if (look.big) {
        let at = vec2f(0.5 - p.x / (2.0 * W), 1.0 - p.y);
        let w = sample_content((vec2f(${(320 - BACK.width) / 2}.0, ${BACK.top}.0) + at * vec2f(${BACK.width}.0, ${BACK.height}.0)) / nsh.size);
        c = mix(c, w.rgb, w.a);
      }
    }
    c = lin(c) * fibre(p.xy, f32(id)) * light(n) * look.shade;
    // What the one in front keeps from it of the light.
    c *= 1.0 - 0.52 * smoothstep(0.02, -0.34, p.y - look.gap) * look.far;
    c *= 1.0 - 0.10 * smoothstep(0.90, 1.0, abs(hx));
    if (!facing) {
      // The one that lies on it keeps the light off, and the cut edge of the paper catches it.
      c *= 1.0 - 0.30 * look.under * smoothstep(1.0, 0.62, p.y);
      c = mix(c, vec3f(0.90, 0.88, 0.82), 0.85 * clamp((p.y - (1.0 + uneven - max(1.7 * gy, 0.010))) / gy + 0.5, 0.0, 1.0));
    }
    put(c, inside);
  }
  let side = clamp((hi - ns) / gs + 0.5, 0.0, 1.0) * clamp((ns - lo + 0.004) / gs + 0.5, 0.0, 1.0) * step(0.0, ys) * step(ys, 1.0);
  if (ts > 0.0 && side > 0.0 && acc.a < 0.997) {
    let c = mix(uniforms.paper[id].rgb, vec3f(0.95, 0.92, 0.86), 0.45);
    put(lin(c) * light(look.across * sign(sx)) * look.shade * (0.86 + 0.14 * smoothstep(0.0, 0.01, hi - ns)) * mix(1.0, 0.62, smoothstep(0.02, -0.4, ys - look.gap) * look.far), side);
  }
}

// A card with a month's tab.
fn card(id: i32, o: vec3f, d: vec3f, look: Look) {
  let t = -o.z / d.z;
  let p = o + d * t;
  if (t < 0.0) { return; }
  let into = max(abs(d.z), 0.04);
  let gx = px * t * length(vec2f(d.x, into)) / into;
  let gy = px * t * length(vec2f(d.y, into)) / into;
  let c = 0.196 + 0.022 * f32(id % 2);
  let body = max(abs(p.x) - W - 0.012, p.y - 0.90);
  let tab = box(p.xy - vec2f(c, 1.08), vec2f(0.093, 0.20), 0.030);
  let g = max(gx, gy) * 0.8;
  let a = clamp(0.5 - min(body, tab) / g, 0.0, 1.0) * step(0.0, p.y);
  if (a <= 0.0) { return; }
  var col = vec3f(0.90, 0.80, 0.60);
  let at = vec2f((p.x - c) / 0.168 + 0.5, (1.262 - p.y) / 0.0905) + select(vec2f(0.0), vec2f(9.0), d.z > 0.0);
  col = mix(col, vec3f(0.20, 0.17, 0.12), words(at, vec4f(f32(id) * ${TAB.width}.0, ${TAB.top}.0, ${TAB.width}.0, ${TAB.height}.0)));
  var l = lin(col) * fibre(p.xy, 40.0 + f32(id)) * light(select(-look.n, look.n, d.z < 0.0)) * look.shade;
  l *= 1.0 - 0.50 * smoothstep(0.02, -0.34, p.y - look.gap) * look.far;
  if (d.z > 0.0) { l *= 1.0 - 0.30 * look.under * smoothstep(1.0, 0.62, p.y); }
  put(l, a);
}

// ---- The tin and the bench

fn enamel(p: vec3f, n: vec3f, v: vec3f, across: f32) -> vec3f {
  let band = p.y - (H - 0.040);
  let along = select(p.z, p.x, abs(n.z) > 0.7);
  let g = px * 7.0;
  var base = vec3f(0.105, 0.290, 0.225);
  // Rolled over at the top: the cream rim.
  let rim = clamp(band / g + 0.5, 0.0, 1.0);
  var nn = n;
  nn.y += rim * (band / 0.040 - 0.45) * 1.5 + (1.0 - rim) * 0.35 * smoothstep(0.03, 0.0, p.y);
  nn = normalize(nn);
  base = mix(base, vec3f(0.925, 0.895, 0.815), rim);
  // Knocks: the enamel is gone down to the iron.
  let q = vec2f(along, p.y);
  let k = noise(q * 17.0 + 3.0) * 0.62 + noise(q * 43.0) * 0.38 + 0.16 * smoothstep(0.055, 0.0, abs(band)) + 0.10 * smoothstep(0.03, 0.0, p.y) - 0.955;
  base = mix(base, vec3f(0.36, 0.27, 0.20), smoothstep(-0.012, 0.004, k));
  base = mix(base, vec3f(0.17, 0.15, 0.14), smoothstep(0.004, 0.018, k));
  var c = lin(base) * (0.50 + 0.62 * max(dot(nn, SUN), 0.0));
  // The sky, broad and soft in the glaze.
  let r = reflect(v, nn);
  c += vec3f(0.80, 0.90, 0.92) * (0.030 + 0.16 * smoothstep(0.15, 0.95, r.y)) * step(k, 0.0);
  c *= 1.0 - 0.45 * exp(-p.y / 0.03);
  c *= 1.0 - 0.34 * (1.0 - rim) * exp(-abs(band) / 0.010);
  return c;
}

struct Wall { t: f32, c: vec3f, a: f32 }

// The nearest of the tin's outside and its rim.
fn outside(o: vec3f, d: vec3f) -> Wall {
  var w = Wall(1e5, vec3f(0.0), 0.0);
  var n = vec3f(0.0);
  // Front and right, the two sides that face the eye, then the three round corners in view.
  let tf = (L0 - o.z) / d.z; let pf = o + d * tf;
  if (abs(pf.x) <= TW - R) { w.t = tf; n = vec3f(0.0, 0.0, -1.0); }
  let tr = (TW - o.x) / d.x; let pr = o + d * tr;
  if (d.x < 0.0 && pr.z >= L0 + R && pr.z <= L1 - R && tr < w.t) { w.t = tr; n = vec3f(1.0, 0.0, 0.0); }
  var rim = 0.0;
  for (var i = 0; i < 3; i++) {
    let c = vec2f(select(TW - R, -TW + R, i == 1), select(L0 + R, L1 - R, i == 2));
    let e = o.xz - c; let a = dot(d.xz, d.xz); let b = dot(e, d.xz); let k = b * b - a * (dot(e, e) - R * R);
    if (k > 0.0) {
      let t = (-b - sqrt(k)) / a; let q = e + d.xz * t;
      if (sign(q.x) == sign(c.x) && (q.y < 0.0) == (i != 2) && t < w.t) { w.t = t; n = vec3f(q.x, 0.0, q.y) / R; }
    }
  }
  if (w.t < 1e4) {
    let p = o + d * w.t;
    let g = px * w.t;
    w.a = clamp((H - p.y) / g + 0.5, 0.0, 1.0) * clamp(p.y / g + 0.5, 0.0, 1.0);
    if (w.a > 0.0) {
      w.c = enamel(p, n, d, 0.0);
      if (n.z < -0.9) {
        let at = vec2f(p.x / 0.40 + 0.5, (0.29 - p.y) / 0.145);
        let s = words(at, vec4f(162.0, ${TAB.top - 2}.0, 76.0, 18.0));
        w.c = mix(w.c, lin(vec3f(0.90, 0.87, 0.78)) * 0.86, s * 0.94);
      }
    }
  }
  // The rim from above.
  let th = (H - o.y) / d.y; let q = o + d * th;
  let ring = abs(box(vec2f(q.x, q.z - (L0 + L1) * 0.5), vec2f(TW - 0.008, (L1 - L0) * 0.5 - 0.008), R)) - 0.016;
  let a = clamp(0.5 - ring / (px * th * 1.4), 0.0, 1.0);
  if (a > 0.0 && a >= w.a) {
    var c = vec3f(0.945, 0.920, 0.850);
    let k = noise(q.xz * 19.0) * 0.6 + noise(q.xz * 47.0) * 0.4 - 0.81;
    c = mix(c, vec3f(0.24, 0.20, 0.17), smoothstep(-0.01, 0.012, k));
    w = Wall(th, lin(c) * (0.92 + 0.16 * smoothstep(0.016, -0.016, ring)), a);
  }
  return w;
}

fn bench(p: vec3f, world: vec2f, g: f32) -> vec3f {
  // Boards painted long ago, worn to the wood along their edges.
  let wide = 0.86;
  let k = world.y / wide + 0.36; let id = floor(k); let f = fract(k);
  let seam = min(f, 1.0 - f) * wide;
  let along = world.x + hash(vec2f(id, 9.0)) * 11.0;
  let grain = noise(vec2f(along * 1.6, f * 42.0 + id * 5.0)) * 0.6 + noise(vec2f(along * 5.0, f * 120.0)) * 0.4;
  var c = vec3f(0.800, 0.820, 0.790) + 0.018 * (hash(vec2f(id, 3.0)) - 0.5);
  c *= 0.955 + 0.075 * grain;
  let worn = smoothstep(0.60, 0.80, noise(vec2f(along * 2.6, f * 9.0 + id * 3.0)) * 0.55 + grain * 0.35 + 0.30 * smoothstep(0.07, 0.0, seam));
  c = mix(c, vec3f(0.700, 0.640, 0.545) * (0.90 + 0.16 * grain), worn * 0.40);
  c *= 1.0 - 0.52 * smoothstep(0.007 + g, 0.001, seam);
  var l = lin(c) * 1.02;
  // The tin's shadow: close under it, and long and soft away from the light.
  let mid = vec2f(0.0, (L0 + L1) * 0.5); let half = vec2f(TW, (L1 - L0) * 0.5);
  let near = box(p.xz - mid, half, R);
  let shed = box(p.xz - mid - vec2f(0.24, 0.10), half + vec2f(0.05, 0.0), 0.12);
  l *= 1.0 - 0.50 * exp(-max(near, 0.0) / 0.035);
  l *= mix(vec3f(0.56, 0.60, 0.64), vec3f(1.0), smoothstep(-0.16, 0.26, shed));
  return l;
}

fn shade(uv: vec2f) -> vec4f {
  let point = uv * nsh.size;
  // The sheet below covers the rest.
  if (point.y > uniforms.floor) { return vec4f(0.80, 0.82, 0.79, 1.0); }
  let pull = uniforms.pull;
  let rise = smoothstep(0.0, 0.55, pull); let come = smoothstep(0.30, 1.0, pull);
  let at = (point - vec2f(nsh.size.x * 0.5, uniforms.middle)) / uniforms.scale;
  acc = vec4f(0.0);
  let ahead = vec3f(0.0, -DIP.x, -DIP.y); let up = vec3f(0.0, DIP.y, -DIP.x);
  // Into the tin's own directions: across it, up, and along it to its far end.
  let X = vec3f(SIDE.y, 0.0, SIDE.x); let L = vec3f(SIDE.x, 0.0, -SIDE.y);
  let pos = clamp(uniforms.pos, 0.0, 11.0);
  let lead = i32(floor(pos)); let part = pos - floor(pos);
  let here = mix(SLOT[lead], SLOT[min(lead + 1, 11)], part) * D;
  let ow = -ahead * EYE;
  let o = vec3f(dot(ow, X), ow.y + 0.50, dot(ow, L) + here);
  px = 1.0 / (uniforms.scale * nsh.scale * EYE);

  // The packet that is taken out: up along its own way first, then to the eye, turning to face it.
  let who = i32(uniforms.who + 0.5);
  var shadow = 0.0;
  if (pull > 0.0) {
    let ray = ahead * EYE + vec3f(at.x, 0.0, 0.0) - up * at.y;
    let dw = normalize(ray); let d = vec3f(dot(dw, X), dw.y, dot(dw, L));
    let c = cos(0.17); let s = sin(0.17);
    // From the way it stands in the tin to the way the eye looks, a little aslant so its thickness shows.
    let right = vec3f(X.x, 0.0, L.x); let over = vec3f(dot(up, X), up.y, dot(up, L)); let eye = -vec3f(dot(ahead, X), ahead.y, dot(ahead, L));
    var au = normalize(mix(vec3f(1.0, 0.0, 0.0), normalize(right + over * 0.045), come));
    let u0 = mix(vec3f(0.0, c, s), normalize(over - eye * 0.10), come);
    var U = normalize(u0 - au * dot(au, u0));
    var fu = -cross(au, U);
    let a1 = au; let c2 = cos(uniforms.tip); let s2 = sin(uniforms.tip);
    au = a1 * c2 - U * s2; U = U * c2 + a1 * s2;
    let yaw = 0.24 * come + uniforms.turn;
    let a0 = au;
    au = a0 * cos(yaw) - fu * sin(yaw);
    fu = fu * cos(yaw) + a0 * sin(yaw);
    let high = mix(at3(uniforms.was, who), at3(uniforms.now, who), uniforms.shift) * RISE;
    let foot0 = vec3f(0.0, 0.0, SLOT[who] * D) + vec3f(0.0, c, s) * (high + rise * 1.05);
    let foot1 = o - eye * NEAR - U * 0.5 + over * (0.03 - uniforms.drop / uniforms.scale * NEAR / EYE) + right * 0.145 * uniforms.aside;
    let foot = mix(foot0, foot1, come);
    let e = o - foot;
    let lo = vec3f(dot(e, au), dot(e, U), dot(e, fu)); let ld = vec3f(dot(d, au), dot(d, U), dot(d, fu));
    if (pull > 0.28) { packet(who, lo, ld, 0.03 * (1.0 - come), uniforms.thick, Look(1.0, 2.0, 0.0, 0.0, true, fu, U, au)); }
    // Its shadow falls behind it, wider and softer the farther it is up.
    let h = 0.03 + 0.10 * rise + 0.36 * come;
    let off = (lo + ld * ((-h * sign(-ld.z) - lo.z) / ld.z)).xy - vec2f(0.0, 0.5) - vec2f(0.30 * sign(-ld.z), -0.42) * h;
    let soft = 0.03 + 0.34 * h;
    shadow = smoothstep(soft, -soft, box(off, vec2f(W, 0.5), 0.02)) * smoothstep(0.02, 0.28, pull);
  }

  // Behind the packet in the hand everything steps aside, a little darker and softer.
  let hand = acc;
  if (hand.a > 0.997) { return vec4f(unlin(hand.rgb) + (hash(point * nsh.scale) - 0.5) / 255.0, 1.0); }
  acc = vec4f(0.0);
  px *= 1.0 + 1.6 * come;
  let seen = at + vec2f(0.24 * uniforms.aside * come, 0.0);
  let dw = normalize(ahead * EYE + vec3f(seen.x, 0.0, 0.0) - up * seen.y);
  let d = vec3f(dot(dw, X), dw.y, dot(dw, L));

  let wall = outside(o, d);
  var walled = false;
  let td = (0.0 - o.y) / d.y;
  let tu = (1.40 - o.y) / d.y;
  let near = o.z + d.z * tu; let far = o.z + d.z * td;
  // The last one that is tipped or on its way; those lie on each other, so the nearest comes first.
  let top = i32(SLOT[lead]) - 1 + select(0, i32(SLOT[min(lead + 1, 11)]) - i32(SLOT[lead]), part > 0.0);
  // A card behind the packet on its way comes after it, until the packet shows its back.
  let way = mix(-0.17, 1.0, part * part * (3.0 - 2.0 * part));
  let swap = top == i32(SLOT[lead]) + 1 && part > 0.0 && d.y * sin(way) + d.z * cos(way) > 0.0;
  let press = 1.0 - 0.020 * pos;
  var gap = 0.62; var open = 0.38; var under = 0.0;
  if (acc.a < 0.997 && abs(o.x + d.x * tu) < 1.7) {
    for (var i = 0; i < N; i++) {
      if (acc.a > 0.997) { break; }
      let j = select(select(i, top - i, i <= top), top - 1 + i, swap && i < 2);
      let kind = KIND[j];
      var turn = 0.0; var high = 0.0; var id = kind;
      if (kind >= 0) {
        turn = clamp(pos - f32(kind), 0.0, 1.0);
        high = mix(at3(uniforms.was, kind), at3(uniforms.now, kind), uniforms.shift) * RISE;
      } else {
        id = -1 - kind;
        // It follows the packet in front of it a little late, so the two never cross.
        turn = clamp((pos - f32(KIND[j + 1]) + 1.0 - 0.10) / 0.90, 0.0, 1.0);
      }
      let e = turn * turn * (3.0 - 2.0 * turn);
      let foot = f32(j) * D * mix(1.0, press, e);
      if (j == top + 1) { gap = 0.62; open = 0.38; }
      let mine = gap; let lit = open; let covered = under;
      gap = select(0.90, 1.0 + high, kind >= 0); open = 1.0; under = e;
      if (foot < min(near, far) - 0.40 || foot > max(near, far) + 1.25) { continue; }
      if (kind >= 0 && kind == who && pull > 0.0 && pull > 0.28) { open = 0.45; gap = 0.62; continue; }
      // Tipped, a card slides down until its tab ends with the packets.
      high = high * (1.0 - e) - select(0.27 * e, 0.0, kind >= 0);
      let uneven = 0.028 * (hash(vec2f(f32(j), 5.0)) - 0.5) * (1.0 - e);
      let lean = mix(-0.17 + uneven, 1.0, e);
      let c = cos(lean); let s = sin(lean);
      // Up along the packet, and out of its front.
      let U = vec3f(0.0, c, -s); let F = vec3f(0.0, -s, -c);
      let q = o - vec3f(0.018 * (hash(vec2f(f32(j), 8.0)) - 0.5), 0.0, foot) - U * high;
      let lo = vec3f(q.x, dot(q, U), dot(q, F)); let ld = vec3f(d.x, dot(d, U), dot(d, F));
      if (kind >= 0 && kind == who && pull > 0.0) {
        packet(id, lo - vec3f(0.0, rise * 1.05, 0.0), ld, 0.03, uniforms.thick, Look(1.0, mine - rise, lit, 0.0, false, F, U, vec3f(1.0, 0.0, 0.0)));
        continue;
      }
      let t = -lo.z / ld.z;
      let on = lo + ld * t;
      if (!walled && wall.a > 0.0 && t > wall.t && abs(on.x) < W + 0.08 && on.y > -0.05 && on.y < 1.35) { put(wall.c, wall.a); walled = true; if (acc.a > 0.997) { break; } }
      let look = Look(1.0, mine - high, lit * (1.0 - e), covered, false, F, U, vec3f(1.0, 0.0, 0.0));
      let bow = 0.035 * (1.0 - e) - 0.09 * sin(3.1416 * turn);
      if (kind >= 0) { packet(id, lo, ld, bow, select(at3(uniforms.left, id), uniforms.thick, id == who) * (1.0 - 0.72 * e), look); }
      else { card(id, lo, ld, look); }
    }
  }
  if (!walled && wall.a > 0.0) { put(wall.c, wall.a); }

  if (acc.a < 0.997) {
    // Inside: the far side and end, and the floor.
    let th = (H - o.y) / d.y; let q = o + d * th;
    let mid = vec2f(0.0, (L0 + L1) * 0.5);
    if (box(q.xz - mid, vec2f(TW, (L1 - L0) * 0.5), R) < 0.0) {
      let tl = (-TW + 0.01 - o.x) / d.x; let te = (L1 - 0.01 - o.z) / d.z;
      let ti = min(min(select(1e5, tl, tl > th), te), td);
      let p = o + d * ti;
      let l = select(0.72, 0.52, ti == te) * (0.24 + 0.76 * smoothstep(0.0, H, p.y));
      put(lin(vec3f(0.845, 0.835, 0.770)) * l, 1.0);
    } else {
      let p = o + d * td;
      let world = vec2f(p.x * SIDE.y + p.z * SIDE.x, p.x * SIDE.x - p.z * SIDE.y);
      put(bench(p, world, px * td * 1.5), 1.0);
    }
  }
  var behind = acc.rgb / max(acc.a, 0.001);
  behind = mix(behind, behind * vec3f(0.50, 0.52, 0.52), come) * (1.0 - 0.52 * shadow);
  var c = unlin(hand.rgb + behind * (1.0 - hand.a));
  c += (hash(point * nsh.scale) - 0.5) / 255.0;
  return vec4f(c, 1.0);
}`;

/** Where a point of the tin (across, up, along from the packet in front) is in the picture, in units from its middle. */
function project(x: number, y: number, along: number): [number, number] {
  const world = [x * SIDE[1] + along * SIDE[0], y - 0.5, x * SIDE[0] - along * SIDE[1]];
  const depth = EYE - world[1] * DIP[0] - world[2] * DIP[1];
  const up = world[1] * DIP[1] - world[2] * DIP[0];
  return [(world[0] * EYE) / depth, (-up * EYE) / depth];
}

/** Whether a point is in a shape with corners in order. */
const inside = ([x, y]: [number, number], corners: [number, number][]) => {
  const side = corners.map(([ax, ay], i) => {
    const [bx, by] = corners[(i + 1) % corners.length];
    return (bx - ax) * (y - ay) - (by - ay) * (x - ax) > 0;
  });
  return side.every((s) => s === side[0]);
};

const span = ([from, to]: Span) => (from === to ? MONTHS[from % 12] : `${MONTHS[from % 12]} to ${MONTHS[to % 12]}`);
const four = (value: (i: number) => number) => [0, 4, 8].map((k) => [0, 1, 2, 3].map((i) => value(k + i)));

/** The tin: which packet stands in front, which are up for the month, and the one that is taken out. */
function createTin(start: number) {
  const first = SEEDS.findIndex((seed) => within(seed.sow, start));
  const drag = createAnimatedValue(first * STEP);
  const pull = createAnimatedValue(0);
  const hand = { x: createAnimatedValue(0), y: createAnimatedValue(0) };
  const shift = createAnimatedValue(1);
  const thick = createAnimatedValue(0);
  const tip = createAnimatedValue(0);
  const at = signal(first);
  const month = signal(start);
  const out = signal(false);
  const face = signal<"front" | "back">("front");
  const seeds = signal(SEEDS.map((seed, i) => seed.full - (i % 3) * seed.row));
  const sown = signal(0); // rows, since the packet was taken out
  const up = (of: number): number[] => SEEDS.map((seed) => (within(seed.sow, of) ? 1 : 0));
  const was = signal(up(start));
  const now = signal(up(start));
  /** How thick a packet is with the seeds it has. */
  const fill = (i: number) => 0.003 + 0.085 * (seeds()[i] / SEEDS[i].full);
  thick.set(untracked(() => fill(first)));

  const still = () => reduceMotion();
  const flick = (index: number, velocity?: number) => {
    const to = Math.min(Math.max(index, 0), LAST);
    at.set(to);
    thick.set(fill(to));
    if (still()) drag.set(to * STEP);
    else drag.spring(to * STEP, { stiffness: 170, damping: 25, velocity });
  };
  const turn = (to: number, velocity?: number) => {
    face.set(Math.abs(to) % 2 === 1 ? "back" : "front");
    if (still()) hand.x.set(to * TURN);
    else hand.x.spring(to * TURN, { stiffness: 150, damping: 21, velocity });
  };
  let half = 0; // how often it has been turned over
  const seed = () => SEEDS[at()];
  const change = (rows: number) => {
    const i = at();
    seeds.set(seeds().map((n, k) => (k === i ? n - rows * SEEDS[i].row : n)));
    sown.set(sown() + rows);
    if (still()) thick.set(fill(i));
    else {
      thick.timing(fill(i), { duration: 520, easing: Easing.out(Easing.cubic) });
      if (rows > 0) tip.keyframes([0, 0.075, 0.05, 0], { duration: 620, easing: "easeInOut" });
    }
  };

  return {
    drag, pull, hand, shift, thick, tip, at, month, out, face, seeds, sown, was, now, seed, fill, flick,
    /** Lets go of the row at `y`, with the finger's speed: it settles on a packet, a throw runs on to one behind a tab. */
    drop(y: number, velocity: number) {
      const to = (y + velocity * 0.14) / STEP;
      const near = Math.round(to);
      if (Math.abs(velocity) < 900 || Math.abs(near - at()) < 2) return flick(near, velocity);
      const on = STARTS.filter((i) => (velocity > 0 ? i > at() : i < at()));
      flick(on.length ? on.reduce((a, b) => (Math.abs(b - to) < Math.abs(a - to) ? b : a)) : velocity > 0 ? LAST : 0, velocity);
    },
    take() {
      if (out()) return;
      out.set(true);
      sown.set(0);
      half = 0;
      face.set("front");
      hand.x.set(0);
      hand.y.set(0);
      tip.set(0);
      pull.timing(1, { duration: still() ? 1 : 640, easing: Easing.bezier(0.3, 0, 0.15, 1) });
    },
    back() {
      if (!out()) return;
      out.set(false);
      const full = Math.round(half / 2) * 2 * TURN;
      pull.timing(0, { duration: still() ? 1 : 520, easing: Easing.bezier(0.45, 0, 0.2, 1) });
      hand.x.timing(full, { duration: still() ? 1 : 380, easing: Easing.out(Easing.cubic) });
      hand.y.timing(0, { duration: still() ? 1 : 520, easing: Easing.bezier(0.45, 0, 0.2, 1) });
      face.set("front");
    },
    over(by = 1) {
      half += by;
      turn(half);
    },
    /** Lets go of the packet in the hand: down puts it back, sideways turns it over. */
    letGo(x: number, y: number, vx: number, vy: number) {
      if (y + vy * 0.12 > 110 && Math.abs(y) > Math.abs(x - half * TURN)) return this.back();
      half = Math.min(Math.max(Math.round((x + vx * 0.12) / TURN), half - 1), half + 1);
      turn(half, vx);
      if (still()) hand.y.set(0);
      else hand.y.spring(0, { stiffness: 220, damping: 26, velocity: vy });
    },
    sow() {
      if (seeds()[at()] < seed().row) return;
      change(1);
      announce(`One row sown, ${seeds()[at()]} seeds left`);
    },
    undo() {
      if (sown() === 0) return;
      change(-1);
      announce(`Taken back, ${seeds()[at()]} seeds left`);
    },
    async choose(to: number) {
      if (to === month()) return;
      month.set(to);
      const { value } = await shift.stop();
      if (month() !== to) return;
      was.set(was().map((from, i) => from + (now()[i] - from) * value));
      now.set(up(to));
      shift.set(0);
      if (still()) shift.set(1);
      else shift.spring(1, { stiffness: 210, damping: 22 });
      const begins = SEEDS.findIndex((s) => s.sow[0] === to);
      const next = begins >= 0 ? begins : SEEDS.findIndex((s) => within(s.sow, to));
      if (next >= 0) flick(next);
      const names = SEEDS.filter((s) => within(s.sow, to)).map((s) => s.name);
      announce(`${MONTHS[to]}: ${names.length ? `sow ${names.join(", ")}` : "nothing to sow"}`);
    },
  };
}
type Tin = ReturnType<typeof createTin>;

function App() {
  setColorScheme("light");
  const tin = createTin(5);
  const { at, out, seed } = tin;
  const width = () => windowSize().width;
  const height = () => Math.max(windowSize().height, 600);
  const wide = () => width() >= 720;
  const panel = () => (wide() ? 168 : 178 + safeArea().bottom);
  /** The height the picture can be seen in. */
  const seen = () => height() - panel() - (wide() ? 24 : -22);
  const scale = () => Math.min(((wide() ? 1.35 : width() / 390) * 224), (seen() / (wide() ? 740 : 660)) * 224);
  const middle = () => seen() * (wide() ? 0.52 : 0.485);

  let stage: ViewRef | undefined;
  const back = () => {
    tin.back();
    setTimeout(() => stage?.focus(), 0);
  };
  /** The packet a press is on: tipped ones first, then those that stand, from the front. */
  const hit = (x: number, y: number) => {
    const point: [number, number] = [(x - width() / 2) / scale(), (y - middle()) / scale()];
    const order = [...SEEDS.keys()].slice(at()).concat([...SEEDS.keys()].slice(0, at()).reverse());
    return order.find((i) => {
      const tipped = i < at();
      const along = SLOTS[i] * D * (tipped ? 1 - 0.02 * at() : 1) - SLOTS[at()] * D;
      const [c, s] = tipped ? [Math.cos(1), Math.sin(1)] : [Math.cos(0.17), -Math.sin(0.17)];
      const high = tipped ? 0 : tin.now()[i] * RISE;
      const corner = (side: number, y: number) => project(side * 0.31, y * c, along - y * s);
      return inside(point, [corner(-1, high + 0.1), corner(1, high + 0.1), corner(1, high + 1), corner(-1, high + 1)]);
    });
  };
  const about = () => `${seed().name}. Sow ${span(seed().sow)}, ${seed().out ? `plant out ${span(seed().out!)}, ` : ""}harvest ${span(seed().pick)}. ${seed().deep} cm deep, ${seed().apart} cm apart. ${tin.seeds()[at()]} seeds left`;

  return (
    <Scroll style={{ flex: 1, backgroundColor: "#cdd1c8" }} scrollable={windowSize().height < height()}>
      <View
        captureKeys={out() ? ["escape"] : "none"}
        onKeyDown={(e) => e.key === "Escape" && out() && back()}
        style={{ height: height(), overflow: "hidden" }}
      >
        <View
          ref={(view: ViewRef) => (stage = view)}
          testID="tin"
          class="group"
          focusable
          role={out() ? "button" : "adjustable"}
          accessibilityLabel={out() ? `${about()}. Press to put it back` : "Seed packets"}
          accessibilityValue={out() ? undefined : { min: 1, max: SEEDS.length, now: at() + 1, text: `${seed().name}, ${within(seed().sow, tin.month()) ? "sow now" : `sow ${span(seed().sow)}`}` }}
          captureKeys={["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End"]}
          onKeyDown={(e) => {
            const by = e.key === "ArrowDown" || e.key === "ArrowRight" ? 1 : e.key === "ArrowUp" || e.key === "ArrowLeft" ? -1 : 0;
            if (out()) return void ((e.key === "ArrowLeft" || e.key === "ArrowRight") && tin.over(by));
            if (by) tin.flick(at() + by);
            else if (e.key === "Home") tin.flick(0);
            else if (e.key === "End") tin.flick(LAST);
          }}
          pan={out() ? { x: tin.hand.x, y: tin.hand.y } : { y: tin.drag }}
          onPanEnd={(e) => {
            const { x = 0, y = 0 } = e.value ?? {};
            if (out()) tin.letGo(x, y, e.velocity.x, e.velocity.y);
            else tin.drop(y, e.velocity.y);
          }}
          onPress={(e) => {
            stage?.focus();
            if (out()) return back();
            const on = e.clickCount === 0 ? at() : hit(e.position.x, e.position.y);
            if (on === at()) tin.take();
            else if (on !== undefined) tin.flick(on);
          }}
          style={{ position: "absolute", left: 0, top: 0, right: 0, height: height(), cursor: "grab", outlineWidth: 0 }}
        >
          <ShaderEffect
            source={TIN}
            uniforms={{
              pos: tin.drag.interpolate({ inputRange: [0, LAST * STEP], outputRange: [0, LAST] }),
              pull: tin.pull,
              turn: tin.hand.x.interpolate({ inputRange: [-20 * TURN, 20 * TURN], outputRange: [-20 * Math.PI, 20 * Math.PI] }),
              drop: tin.hand.y.interpolate({ inputRange: [-200, 0, 600], outputRange: [-40, 0, 600] }),
              tip: tin.tip,
              shift: tin.shift,
              thick: tin.thick,
              who: at(),
              scale: scale(),
              middle: middle(),
              floor: wide() ? height() : seen() + 2,
              aside: wide() ? 0.4 : 1,
              was: four((i) => tin.was()[i]),
              now: four((i) => tin.now()[i]),
              left: four(tin.fill),
              paper: SEEDS.map((s) => s.paper),
              ink: SEEDS.map((s) => s.ink),
            }}
            accessibilityElementsHidden
            importantForAccessibility="no-hide-descendants"
            style={{ position: "absolute", left: 0, top: 0, width: width(), height: height(), pointerEvents: "none" }}
          >
            <Print seed={seed()} left={tin.seeds()[at()]} />
          </ShaderEffect>
          {/* Where the keyboard is: light and dark, for the pale bench and the green tin. */}
          <View
            class="opacity-0 group-focus-visible:opacity-100"
            style={{ position: "absolute", left: 8, right: 8, top: 8, height: seen() - (wide() ? 0 : 38), borderRadius: 18, borderWidth: 2, borderColor: INK, boxShadow: "inset 0 0 0 2px #ffffff", pointerEvents: "none" }}
          />
        </View>
        <Sheet tin={tin} back={back} height={panel()} wide={wide()} />
      </View>
    </Scroll>
  );
}

/** What is known of the packet in front, and below it the year, or what to do with the packet in the hand. */
function Sheet(props: { tin: Tin; back: () => void; height: number; wide: boolean }) {
  const { tin } = props;
  const { seed, at, out, month } = tin;
  const left = () => tin.seeds()[at()];
  let sowing: ViewRef | undefined;
  const undo = () => {
    tin.undo();
    // Undo goes with the last row; the keyboard goes on from the button that brings it back.
    if (tin.sown() === 0) sowing?.focus();
  };
  return (
    <View
      style={{
        position: "absolute",
        ...(props.wide ? { left: (windowSize().width - 460) / 2, width: 460, bottom: 24, borderRadius: 24 } : { left: 0, right: 0, bottom: 0, borderTopLeftRadius: 24, borderTopRightRadius: 24 }),
        height: props.height,
        paddingHorizontal: 20,
        paddingTop: 18,
        backgroundColor: SHEET,
        boxShadow: "0 0 0 1px rgba(30,50,40,0.05), 0 -10px 32px rgba(30,50,40,0.12)",
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", height: 52 }}>
        <View style={{ flex: 1, minWidth: 0 }}>
          <Text role="header" style={{ numberOfLines: 1, fontSize: 22, lineHeight: 28, fontWeight: "600", letterSpacing: -0.4, color: INK }}>{seed().name}</Text>
          <Text style={{ numberOfLines: 1, fontSize: 15, lineHeight: 21, color: QUIET }}>
            {tin.sown() > 0 && out() ? `${tin.sown()} ${tin.sown() === 1 ? "row" : "rows"} sown` : within(seed().sow, month()) ? `Sow now, until ${MONTHS[seed().sow[1] % 12]}` : `Sow ${span(seed().sow)}`}
          </Text>
        </View>
        <If when={out() && tin.sown() > 0}>
          <Button onPress={undo} style={{ height: 44, paddingHorizontal: 14, justifyContent: "center", borderRadius: 22 }} activeStyle={{ opacity: 0.6 }} focusVisibleStyle={{ ...FOCUS, outlineOffset: -2 }}>
            <Text style={{ fontSize: 15, fontWeight: "600", color: GREEN }}>Undo</Text>
          </Button>
        </If>
        <View role="image" accessible accessibilityLabel={`${left()} seeds left`} style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
          <Rolling value={left()} />
          <Text accessibilityElementsHidden style={{ fontSize: 15, lineHeight: 24, color: QUIET }}>seeds</Text>
        </View>
      </View>
      <If when={!out()} else={
        <View style={{ flexDirection: "row", gap: 8, marginTop: 20 }}>
          <Button accessibilityLabel="Put back" onPress={props.back} style={{ ...ACTION, width: 50, backgroundColor: "#e8ebe2" }} activeStyle={{ scale: 0.97 }} focusVisibleStyle={FOCUS}>
            <Canvas
              accessibilityElementsHidden
              style={{ width: 20, height: 20 }}
              draw={(cx) => {
                cx.strokeStyle = INK;
                cx.lineWidth = 2;
                cx.lineCap = "round";
                cx.lineJoin = "round";
                cx.beginPath();
                cx.moveTo(4.5, 7.5);
                cx.lineTo(10, 13);
                cx.lineTo(15.5, 7.5);
                cx.stroke();
              }}
            />
          </Button>
          <Button onPress={() => tin.over()} style={{ ...ACTION, flex: 1, backgroundColor: "#e8ebe2" }} activeStyle={{ scale: 0.97 }} focusVisibleStyle={FOCUS}>
            <Text style={{ fontSize: 16, fontWeight: "600", color: INK }}>Turn over</Text>
          </Button>
          <Button ref={(view: ViewRef) => (sowing = view)} onPress={tin.sow} accessibilityState={{ disabled: left() < seed().row }} style={{ ...ACTION, flex: 1, backgroundColor: left() < seed().row ? "#6d776f" : GREEN }} activeStyle={{ scale: 0.97 }} focusVisibleStyle={FOCUS}>
            <Text style={{ fontSize: 16, fontWeight: "600", color: "#ffffff" }}>{left() < seed().row ? "Packet empty" : "Sow a row"}</Text>
          </Button>
        </View>
      }>
        <View role="radiogroup" accessibilityLabel="Month" style={{ flexDirection: "row", marginTop: 18, marginHorizontal: -8 }}>
          {MONTHS.map((name, i) => {
            const many = SEEDS.filter((s) => within(s.sow, i)).length;
            return (
              <Button
                role="radio"
                accessibilityLabel={`${name}, ${many || "nothing"} to sow`}
                accessibilityState={{ checked: month() === i }}
                onPress={() => tin.choose(i)}
                style={{ flex: 1, height: 56, alignItems: "center", justifyContent: "center", gap: 6, borderRadius: 14, backgroundColor: month() === i ? GREEN : "transparent" }}
                activeStyle={{ opacity: 0.7 }}
                focusVisibleStyle={{ ...FOCUS, outlineOffset: month() === i ? 2 : -2 }}
              >
                <Text style={{ fontSize: 15, lineHeight: 18, fontWeight: "600", color: month() === i ? "#ffffff" : INK }}>{name[0]}</Text>
                {/* How much there is to sow. */}
                <View style={{ height: 4, width: Math.min(many * 2.5, 18), borderRadius: 2, backgroundColor: month() === i ? "#c3dcae" : "#9fb394" }} />
              </Button>
            );
          })}
        </View>
      </If>
    </View>
  );
}

/** A number whose digits roll to the next value. */
function Rolling(props: { value: number }) {
  const digit = (place: number) => Math.floor(props.value / 10 ** place) % 10;
  return (
    <View accessibilityElementsHidden style={{ flexDirection: "row", height: 24, overflow: "hidden" }}>
      {[2, 1, 0].map((place) => (
        <If when={place === 0 || props.value >= 10 ** place}>
          <View style={{ width: 10.5, transform: [{ translateY: -24 * digit(place) }], transitionProperty: "transform", transitionDuration: reduceMotion() ? 0 : 420, transitionTimingFunction: "ease-out" }}>
            {[0, 1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => (
              <Text style={{ height: 24, textAlign: "center", fontSize: 17, lineHeight: 24, fontWeight: "600", color: INK, fontVariant: ["tabular-nums"] }}>{n}</Text>
            ))}
          </View>
        </If>
      ))}
    </View>
  );
}

/** Everything that is written on paper, as the shader reads it: names, months, and the open packet's front and back. */
function Print(props: { seed: Seed; left: number }) {
  const s = () => props.seed;
  const word: ViewStyle & Record<string, unknown> = { textAlign: "center", color: "#000000" };
  const rows = () => [
    { label: "Sow", span: s().sow, color: "#3f7a4f" },
    { label: "Plant out", span: s().out, color: "#c48a2c" },
    { label: "Harvest", span: s().pick, color: "#b5482f" },
  ].filter((r) => r.span);
  return (
    <>
      {SEEDS.map((seed, i) => (
        <Text style={{ ...word, position: "absolute", left: (i % 3) * CELL.width, top: Math.floor(i / 3) * CELL.height, width: CELL.width, textAlign: "left", fontSize: 14.5, lineHeight: CELL.height, fontWeight: "600", letterSpacing: -0.2, numberOfLines: 1 }}>{seed.name}</Text>
      ))}
      {TABS.map((m, i) => (
        <Text style={{ ...word, position: "absolute", left: i * TAB.width, top: TAB.top, width: TAB.width, fontSize: 11, lineHeight: TAB.height, fontWeight: "700", numberOfLines: 1 }}>{short(m)}</Text>
      ))}
      <Text style={{ ...word, position: "absolute", left: 162, top: TAB.top - 2, width: 76, fontSize: 13, lineHeight: 18, fontWeight: "700", letterSpacing: 2.2, numberOfLines: 1 }}>SEEDS</Text>
      <Text style={{ ...word, position: "absolute", left: (320 - BIG.width) / 2, top: BIG.top, width: BIG.width, textAlign: "left", fontSize: 34, lineHeight: BIG.height, fontWeight: "600", letterSpacing: -0.5, numberOfLines: 1 }}>{s().name}</Text>
      <View style={{ position: "absolute", left: (320 - BACK.width) / 2, top: BACK.top, width: BACK.width, height: BACK.height, paddingHorizontal: 20, paddingTop: 42 }}>
        <Text style={{ fontSize: 21, lineHeight: 26, fontWeight: "600", letterSpacing: -0.3, color: INK }}>{s().name}</Text>
        <View style={{ flexDirection: "row", marginTop: 12 }}>
          {MONTHS.map((m) => (
            <Text style={{ width: MONTH, textAlign: "center", fontSize: 11, lineHeight: 14, fontWeight: "600", color: INK }}>{m[0]}</Text>
          ))}
        </View>
        <Each of={rows()}>
          {(r) => (
            <View style={{ marginTop: 7 }}>
              <View style={{ height: 9, backgroundColor: "#dcd6c6" }}>
                {MONTHS.map((_, i) => (within(r().span!, i) ? <View style={{ position: "absolute", left: i * MONTH, top: 0, width: MONTH, height: 9, backgroundColor: r().color }} /> : null))}
              </View>
              <Text style={{ marginTop: 2, fontSize: 12.5, lineHeight: 16, color: INK }}>{r().label}</Text>
            </View>
          )}
        </Each>
        {/* Depth and spacing, each to a scale of its own that is the same on every packet. */}
        <View style={{ position: "absolute", left: 20, right: 20, top: 246, height: 58, backgroundColor: "#8a6a4d" }}>
          <Each of={Array.from({ length: Math.floor((WIDTH - 20) / (s().apart * SPACE)) + 1 })}>
            {(_, i) => {
              const x = () => 10 + i() * s().apart * SPACE;
              const r = () => Math.min(3.5, (s().apart * SPACE) / 2 - 0.8);
              return (
                <>
                  <View style={{ position: "absolute", left: x() - r(), top: s().deep * DEPTH - r() + 3, width: r() * 2, height: r() * 2, borderRadius: r(), backgroundColor: "#f3e2b8" }} />
                  <If when={s().apart > 5}>
                    <View style={{ position: "absolute", left: x() - 0.75, top: -11, width: 1.5, height: 11, backgroundColor: "#3f7a4f" }} />
                    <View style={{ position: "absolute", left: x() - 4, top: -14, width: 8, height: 4, borderRadius: 2, backgroundColor: "#3f7a4f" }} />
                  </If>
                </>
              );
            }}
          </Each>
        </View>
        <View style={{ position: "absolute", left: 20, right: 20, top: 309, flexDirection: "row", justifyContent: "space-between" }}>
          <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "600", color: INK }}>{s().deep} cm deep</Text>
          <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "600", color: INK }}>{s().apart} cm apart</Text>
        </View>
        <View style={{ position: "absolute", left: 20, right: 20, top: 341, height: 1, backgroundColor: "#c9c1ae" }} />
        <View style={{ position: "absolute", left: 20, right: 20, top: 350, flexDirection: "row", justifyContent: "space-between" }}>
          <Text style={{ fontSize: 13, lineHeight: 18, color: INK }}>Seeds left</Text>
          <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "600", color: INK }}>{`${props.left} of ${s().full}`}</Text>
        </View>
      </View>
    </>
  );
}

mount(App);
