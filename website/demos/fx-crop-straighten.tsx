// Cropping and straightening in one place. Three hands' worth of gestures (a corner, the
// picture, the dial) feed one shader as they are, and the shader itself keeps the rule
// that the picture always fills the frame: it finds the least size and the nearest place
// that do, in the same frame as the finger. `compose` is the same rule for the moment a
// hand lets go; from there frame and picture move on one curve, as one thing.
//
// What to take: `createCropper` holds the crop, its gestures and undo; `CropStage` shows
// the picture with the frame, `StraightenDial` the dial under it. Put your own picture in
// the shader `PICTURE`, or sample one there.

import {
  createAnimatedValue,
  effect,
  computed,
  Easing,
  mount,
  type PanEvent,
  reduceMotion,
  setColorScheme,
  Shader,
  signal,
  Text,
  untracked,
  View,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

/** The picture: its shape, and the pixels it stands for. */
const PHOTO = { ratio: 4 / 3, width: 4032 };
const RATIOS = [
  { name: "Free", ratio: 0 },
  { name: "1:1", ratio: 1 },
  { name: "4:5", ratio: 4 / 5 },
  { name: "3:2", ratio: 3 / 2 },
  { name: "16:9", ratio: 16 / 9 },
];
const MOST = 45;
/** Points of the dial to a degree. */
const DEGREE = 9;
const SMALLEST = 72;
/** Closest: this many points for the picture's width, as a multiple of the frame's. */
const CLOSEST = 8;
const HEADER = 60;
const TOOLS = 190;

/** The picture: a coast at dusk, held a little crooked. `p` is in widths, `px` a pixel. */
const PICTURE = /* wgsl */ `
fn hash(p: vec2f) -> f32 { return fract(sin(dot(p, vec2f(127.1, 311.7))) * 43758.5453); }
fn noise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let w = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), w.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), w.x), w.y);
}
fn clouds(p: vec2f) -> f32 {
  return 0.5 * noise(p) + 0.25 * noise(p * 2.1 + vec2f(3.1, 1.7)) + 0.125 * noise(p * 4.3 + vec2f(8.2, 2.9)) + 0.0625 * noise(p * 8.9);
}
fn block(p: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn picture(at: vec2f, px: f32) -> vec3f {
  let c0 = cos(0.0628);
  let s0 = sin(0.0628);
  let p = vec2f(c0 * at.x + s0 * at.y, c0 * at.y - s0 * at.x);
  let sea = 0.085;
  let sun = vec2f(-0.17, 0.052);

  // The sky.
  let up = clamp((sea - p.y) / 0.50, 0.0, 1.0);
  var c = mix(vec3f(0.985, 0.720, 0.470), vec3f(0.905, 0.560, 0.480), smoothstep(0.0, 0.20, up));
  c = mix(c, vec3f(0.520, 0.470, 0.590), smoothstep(0.14, 0.50, up));
  c = mix(c, vec3f(0.225, 0.310, 0.470), smoothstep(0.42, 1.0, up));
  let bank = clouds(vec2f(p.x * 3.2 + 4.0, p.y * 13.0));
  let veil = smoothstep(0.44, 0.66, bank) * smoothstep(0.02, 0.22, up);
  c = mix(c, mix(vec3f(0.960, 0.610, 0.480), vec3f(0.400, 0.400, 0.540), smoothstep(0.15, 0.75, up)), veil * 0.62);
  let to_sun = length((p - sun) * vec2f(1.0, 1.15));
  c += vec3f(0.38, 0.24, 0.09) * exp(-to_sun * 7.5);
  c = mix(c, vec3f(1.0, 0.945, 0.800), 1.0 - smoothstep(0.0225 - px, 0.0225 + px, distance(p, sun)));

  // Far hills, then the sea.
  let ridge = sea - 0.020 - 0.026 * noise(vec2f(p.x * 7.0 + 2.0, 0.5)) * smoothstep(-0.05, 0.35, p.x) + 0.02 * smoothstep(0.02, -0.10, p.x);
  c = mix(c, vec3f(0.600, 0.450, 0.500), smoothstep(-px, px, p.y - ridge) * 0.8);
  if (p.y > sea) {
    let depth = (p.y - sea) / 0.42;
    var w = mix(vec3f(0.800, 0.560, 0.480), vec3f(0.150, 0.220, 0.320), smoothstep(0.0, 0.75, depth));
    let far = 1.0 / (depth + 0.045);
    let ripple = noise(vec2f(p.x * 26.0 * (0.3 + far * 0.16), far * 9.0)) * 0.6 + noise(vec2f(p.x * 70.0 * (0.3 + far * 0.12), far * 21.0)) * 0.4;
    w += (ripple - 0.5) * vec3f(0.12, 0.10, 0.10) * smoothstep(0.0, 0.05, depth);
    let lane = exp(-pow((p.x - sun.x) / (0.020 + depth * 0.075), 2.0));
    w += vec3f(0.95, 0.58, 0.28) * lane * smoothstep(0.42, 0.72, ripple + 0.12) * (1.0 - 0.6 * depth);
    c = mix(c, w, smoothstep(0.0, 2.0 * px, p.y - sea));
  }

  // A small sail.
  let b = p - vec2f(-0.315, sea + 0.010);
  let sail = max(max(b.y, -b.x - 0.001), (b.x * 0.052 + (b.y + 0.052) * -0.020) / 0.0557);
  c = mix(c, vec3f(0.985, 0.860, 0.760), 1.0 - smoothstep(-px, px, sail));
  let hull = max(abs(b.y - 0.0045) - 0.0035, abs(b.x - 0.006) - 0.017 + (b.y - 0.001) * 0.9);
  c = mix(c, vec3f(0.200, 0.170, 0.230), 1.0 - smoothstep(-px, px, hull));

  // The headland, with its lighthouse.
  let rough = 0.010 * noise(vec2f(p.x * 34.0, 2.0)) + 0.004 * noise(vec2f(p.x * 110.0, 7.0));
  let land = 0.150 - 0.190 * smoothstep(0.06, 0.29, p.x) + 0.022 * smoothstep(0.36, 0.55, p.x) - rough;
  let foot = 0.128 + 0.12 * smoothstep(0.02, 0.56, p.x) + 0.006 * noise(vec2f(p.x * 60.0, 1.0));
  let ground = max(land - p.y, max(p.y - foot, 0.055 - p.x));
  let rock = clouds(vec2f(p.x * 16.0 + p.y * 34.0, p.y * 11.0 - p.x * 24.0)) * 1.07;
  var stone = mix(vec3f(0.215, 0.180, 0.225), vec3f(0.385, 0.265, 0.265), smoothstep(0.25, 0.80, rock) * smoothstep(0.42, 0.10, p.x));
  stone = mix(stone, vec3f(0.330, 0.330, 0.250), smoothstep(0.020, 0.0, p.y - land) * 0.7);
  c = mix(c, vec3f(0.930, 0.800, 0.740), (1.0 - smoothstep(0.0, 0.006, abs(p.y - foot))) * step(0.07, p.x) * 0.45 * noise(vec2f(p.x * 80.0, 3.0)));
  c = mix(c, stone, 1.0 - smoothstep(-px, px, ground));

  let l = p - vec2f(0.330, -0.046);
  let house = block(l - vec2f(0.052, -0.013), vec2f(0.026, 0.015), 0.001);
  c = mix(c, mix(vec3f(0.930, 0.750, 0.640), vec3f(0.560, 0.450, 0.480), smoothstep(-0.02, 0.02, l.x - 0.052)), 1.0 - smoothstep(-px, px, house));
  let roof = max(abs(l.x - 0.052) - 0.031 + (-0.028 - l.y) * 1.1, abs(l.y + 0.034) - 0.0065);
  c = mix(c, vec3f(0.460, 0.210, 0.190), 1.0 - smoothstep(-px, px, roof));
  let h = clamp(-l.y / 0.170, 0.0, 1.0);
  let half = mix(0.0185, 0.0120, h);
  let tower = max(abs(l.x) - half, abs(l.y + 0.080) - 0.090);
  var white = mix(vec3f(0.985, 0.850, 0.740), vec3f(0.520, 0.440, 0.510), smoothstep(-0.7, 0.9, l.x / half));
  let red = mix(vec3f(0.800, 0.290, 0.210), vec3f(0.380, 0.150, 0.180), smoothstep(-0.7, 0.9, l.x / half));
  let stripe = smoothstep(-px, px, 0.0165 - abs(l.y + 0.055)) + smoothstep(-px, px, 0.0165 - abs(l.y + 0.121));
  white = mix(white, red, stripe);
  c = mix(c, white, 1.0 - smoothstep(-px, px, tower));
  c = mix(c, vec3f(0.220, 0.180, 0.230), 1.0 - smoothstep(-px, px, block(l - vec2f(0.0, -0.171), vec2f(0.0175, 0.0028), 0.001)));
  c = mix(c, vec3f(1.0, 0.900, 0.640), 1.0 - smoothstep(-px, px, block(l - vec2f(0.0, -0.183), vec2f(0.0088, 0.0095), 0.001)));
  c = mix(c, vec3f(0.220, 0.180, 0.230), 1.0 - smoothstep(-px, px, abs(l.x) - 0.0008 + 100.0 * step(0.0095, abs(l.y + 0.183))));
  let cap = max(abs(l.x) - 0.0125 + (-0.192 - l.y) * 0.95, abs(l.y + 0.198) - 0.0060);
  c = mix(c, red, 1.0 - smoothstep(-px, px, cap));
  c += vec3f(0.30, 0.20, 0.09) * exp(-length(l - vec2f(0.0, -0.183)) * 42.0);

  c *= 1.0 - 0.30 * smoothstep(0.35, 0.72, length(at));
  return c;
}`;

const STAGE = /* wgsl */ `
struct Uniforms {
  middle: vec2f, room: vec2f, ratio: f32,
  frame: vec4f, corner: vec2f, pull: vec2f,
  photo: vec3f, turned: f32, angle: f32, shift: vec2f, pinch: f32, focus: vec2f,
  hand: f32, fine: f32,
}
${PICTURE}

fn rot(v: vec2f, a: f32) -> vec2f {
  let c = cos(a);
  let s = sin(a);
  return vec2f(c * v.x - s * v.y, s * v.x + c * v.y);
}

fn shade(uv: vec2f) -> vec4f {
  let q = uv * nsh.size - uniforms.middle;
  let u = uniforms.corner;

  // The frame, with the corner that is being pulled.
  var at = uniforms.frame.xy;
  var half = uniforms.frame.zw;
  if (abs(u.x) > 0.5) {
    let fixed = at - u * half;
    let to = clamp(at + u * half + uniforms.pull, -uniforms.room, uniforms.room);
    var size = max(u * (to - fixed), vec2f(${SMALLEST}.0));
    if (uniforms.ratio > 0.0) {
      let most = u * (u * uniforms.room - fixed);
      let wide = min(max(size.x, size.y * uniforms.ratio), min(most.x, most.y * uniforms.ratio));
      size = vec2f(wide, wide / uniforms.ratio);
    }
    half = size * 0.5;
    at = fixed + u * half;
  }

  // The picture under it: moved, pinched and turned, then made to fill the frame.
  let angle = radians(uniforms.angle);
  let width = min(uniforms.photo.z * uniforms.pinch, ${CLOSEST}.0 * uniforms.room.x);
  var place = uniforms.photo.xy + uniforms.shift;
  place = uniforms.focus + (place - uniforms.focus) * width / uniforms.photo.z;
  place = at + rot(place - at, angle - radians(uniforms.turned));
  let reach = vec2f(abs(cos(angle)) * half.x + abs(sin(angle)) * half.y, abs(sin(angle)) * half.x + abs(cos(angle)) * half.y);
  let s = max(width, 2.0 * max(reach.x, reach.y * ${PHOTO.ratio}));
  let free = max(vec2f(s, s / ${PHOTO.ratio}) * 0.5 - reach, vec2f(0.0));
  let off = clamp(rot(at - place, -angle), -free, free);
  let p = (rot(q - at, -angle) + off) / s;

  // Outside the frame the rest of the picture waits, clearer while a hand is down.
  let page = vec3f(0.071, 0.075, 0.082);
  let dot_ = 1.0 / nsh.scale;
  let edge = block(p, vec2f(0.5, 0.5 / ${PHOTO.ratio}), 0.0) * s;
  var c = page;
  if (edge < 1.0) {
    let inside = block(q - at, half, 0.0);
    let photo = clamp(picture(p, 0.75 * dot_ / s), vec3f(0.0), vec3f(1.0));
    let seen = mix(mix(0.10, 0.36, uniforms.hand), 1.0, 1.0 - smoothstep(-0.5 * dot_, 0.5 * dot_, inside));
    c = mix(page, photo, seen * (1.0 - smoothstep(-dot_, 0.0, edge)));
  }

  // The grid: thirds, and closer lines for the dial.
  let g = (q - at) / half;
  if (max(abs(g.x), abs(g.y)) < 1.0) {
    let cell = half * 2.0 / vec2f(3.0);
    let d = abs(fract((q - at + half) / cell + 0.5) - 0.5) * cell;
    let close = abs(fract((q - at + half) / cell * 3.0 + 0.5) - 0.5) * cell / 3.0;
    let line = (1.0 - smoothstep(0.3, 0.3 + dot_, min(d.x, d.y))) * 0.62;
    let thin = (1.0 - smoothstep(0.2, 0.2 + dot_, min(close.x, close.y))) * 0.30 * uniforms.fine;
    c = mix(c, vec3f(1.0), max(line, thin) * uniforms.hand);
  }

  // The frame's line, and its corners.
  let line = abs(block(q - at, half + vec2f(0.5), 0.0)) - 0.5;
  c = mix(c, vec3f(1.0), 0.85 * (1.0 - smoothstep(0.0, dot_, line)));
  let into = half + vec2f(3.0) - abs(q - at);
  let arm = max(max(min(into.x, into.y) - 3.0, -min(into.x, into.y)), max(into.x, into.y) - 22.0);
  let held = step(0.5, abs(u.x)) * step(0.0, (q.x - at.x) * u.x) * step(0.0, (q.y - at.y) * u.y);
  c = mix(c, mix(vec3f(1.0), vec3f(1.0, 0.80, 0.42), held), 1.0 - smoothstep(-0.5 * dot_, 0.5 * dot_, arm));
  return vec4f(c, 1.0);
}`;

const DIAL = /* wgsl */ `
struct Uniforms { angle: f32 }

fn shade(uv: vec2f) -> vec4f {
  let x = (uv.x - 0.5) * nsh.size.x;
  let y = uv.y * nsh.size.y;
  let at = x / ${DEGREE}.0 + uniforms.angle;
  let mark = round(at);
  let far = abs(at - mark) * ${DEGREE}.0;
  let ten = 1.0 - step(0.5, abs(mark - round(mark / 10.0) * 10.0));
  let five = 1.0 - step(0.5, abs(mark - round(mark / 5.0) * 5.0));
  let tall = mix(mix(8.0, 12.0, five), 18.0, ten);
  let on = (1.0 - smoothstep(0.4, 0.4 + 1.0 / nsh.scale, far)) * step(abs(mark), ${MOST}.5) * step(nsh.size.y - tall, y);
  let zero = 1.0 - step(0.5, abs(mark));
  let fade = smoothstep(nsh.size.x * 0.5, nsh.size.x * 0.32, abs(x));
  return vec4f(vec3f(1.0), on * fade * mix(mix(0.42, 0.72, ten), 1.0, zero));
}`;

/** Near level the dial holds on a little. */
const RAW = [-MOST - 1, -MOST, -2, -0.7, 0.7, 2, MOST, MOST + 1];
const ANGLE = [-MOST, -MOST, -2, -0.06, 0.06, 2, MOST, MOST];
const along = (v: number, from: number[], to: number[]) => {
  const i = Math.max(1, from.findIndex((edge, k) => k > 0 && edge >= v));
  return to[i - 1] + ((v - from[i - 1]) / (from[i] - from[i - 1])) * (to[i] - to[i - 1]);
};
const limit = (v: number, least: number, most: number) => Math.min(Math.max(v, least), most);
const angleOf = (raw: number) => along(limit(raw, -MOST, MOST), RAW, ANGLE);
const rawOf = (angle: number) => (Math.abs(angle) >= MOST ? angle : along(angle, ANGLE.slice(1, 7), RAW.slice(1, 7)));

/** All from the middle of the stage, in points: the frame's middle and half sizes, the picture's middle and width. */
interface Crop {
  x: number;
  y: number;
  w: number;
  h: number;
  px: number;
  py: number;
  size: number;
  angle: number;
}
interface Room {
  w: number;
  h: number;
}
interface Hand {
  corner?: [number, number];
  x?: number;
  y?: number;
  pinch?: number;
  focus?: [number, number];
  turn?: number;
}

const turn = (x: number, y: number, degrees: number) => {
  const a = (degrees * Math.PI) / 180;
  return [Math.cos(a) * x - Math.sin(a) * y, Math.sin(a) * x + Math.cos(a) * y];
};

/** Where a hand has brought the crop, by the shader's rule. */
function compose(crop: Crop, hand: Hand, room: Room, ratio: number): Crop {
  let { x, y, w, h } = crop;
  if (hand.corner) {
    const [ux, uy] = hand.corner;
    const fx = x - ux * w;
    const fy = y - uy * h;
    let wide = Math.max(ux * (limit(x + ux * w + (hand.x ?? 0), -room.w, room.w) - fx), SMALLEST);
    let high = Math.max(uy * (limit(y + uy * h + (hand.y ?? 0), -room.h, room.h) - fy), SMALLEST);
    if (ratio > 0) {
      wide = Math.min(Math.max(wide, high * ratio), room.w - ux * fx, (room.h - uy * fy) * ratio);
      high = wide / ratio;
    }
    w = wide / 2;
    h = high / 2;
    x = fx + ux * w;
    y = fy + uy * h;
  }
  const angle = crop.angle + (hand.turn ?? 0);
  const size = Math.min(crop.size * (hand.pinch ?? 1), CLOSEST * room.w);
  const [cx, cy] = hand.focus ?? [0, 0];
  const px = cx + ((crop.px + (hand.corner ? 0 : (hand.x ?? 0)) - cx) * size) / crop.size;
  const py = cy + ((crop.py + (hand.corner ? 0 : (hand.y ?? 0)) - cy) * size) / crop.size;
  const [dx, dy] = turn(px - x, py - y, angle - crop.angle);
  return { x, y, w, h, px: x + dx, py: y + dy, size, angle };
}

/** The picture as it is seen: at least as large as the frame needs, and over all of it. */
function filled(crop: Crop): Crop {
  const a = (crop.angle * Math.PI) / 180;
  const c = Math.abs(Math.cos(a));
  const s = Math.abs(Math.sin(a));
  const rx = c * crop.w + s * crop.h;
  const ry = s * crop.w + c * crop.h;
  const size = Math.max(crop.size, 2 * Math.max(rx, ry * PHOTO.ratio));
  const [ox, oy] = turn(crop.x - crop.px, crop.y - crop.py, -crop.angle);
  const freeX = Math.max(size / 2 - rx, 0);
  const freeY = Math.max(size / PHOTO.ratio / 2 - ry, 0);
  const [bx, by] = turn(limit(ox, -freeX, freeX), limit(oy, -freeY, freeY), crop.angle);
  return { ...crop, size, px: crop.x - bx, py: crop.y - by };
}

/** The same crop, its frame as large as there is room for, in the middle. */
function fitted(crop: Crop, room: Room): Crop {
  const k = Math.min(room.w / crop.w, room.h / crop.h);
  return { ...crop, x: 0, y: 0, w: crop.w * k, h: crop.h * k, px: (crop.px - crop.x) * k, py: (crop.py - crop.y) * k, size: crop.size * k };
}

function whole(room: Room): Crop {
  return fitted({ x: 0, y: 0, w: 0.5, h: 0.5 / PHOTO.ratio, px: 0, py: 0, size: 1, angle: 0 }, room);
}

/** The crop, everything a hand can do to it, and what the drawing follows. */
function createCropper(room: () => Room) {
  const ratio = signal(0);
  /** The crop at rest, or where it is on its way to. */
  const crop = signal(whole(untracked(room)));
  const past = signal<{ crop: Crop; ratio: number; by: string }[]>([]);
  const degrees = signal(0);
  let first = untracked(room);

  // The crop as it is drawn, and what the hands add to it.
  const fields = ["x", "y", "w", "h", "px", "py", "size", "angle"] as const;
  const now = Object.fromEntries(fields.map((f) => [f, createAnimatedValue(crop()[f])])) as Record<
    (typeof fields)[number],
    ReturnType<typeof createAnimatedValue>
  >;
  const dial = createAnimatedValue(0);
  const dialled = createAnimatedValue(0);
  const cornerX = createAnimatedValue(0);
  const cornerY = createAnimatedValue(0);
  const pullX = createAnimatedValue(0);
  const pullY = createAnimatedValue(0);
  const shiftX = createAnimatedValue(0);
  const shiftY = createAnimatedValue(0);
  const pinch = createAnimatedValue(1);
  const focusX = createAnimatedValue(0);
  const focusY = createAnimatedValue(0);
  const hand = createAnimatedValue(0);
  const fine = createAnimatedValue(0);
  const angle = dial.add(dialled.mul(-1 / DEGREE)).interpolate({ inputRange: RAW, outputRange: ANGLE, extrapolate: "clamp" });

  const put = (to: Crop) => {
    for (const f of fields) now[f].set(to[f]);
    dial.set(rawOf(to.angle));
  };
  /** Frame and picture together, on one curve: what is in the frame stays in it. */
  const settle = (to: Crop, duration = 340) => {
    crop.set(to);
    degrees.set(to.angle);
    if (reduceMotion()) {
      put(to);
      return;
    }
    const easing = Easing.out(Easing.cubic);
    for (const f of fields) now[f].timing(to[f], { duration, easing });
    dial.timing(rawOf(to.angle), { duration, easing });
  };
  const remember = (by = "") => {
    if (by && past().at(-1)?.by === by) return;
    past.set([...past().slice(-49), { crop: crop(), ratio: ratio(), by }]);
  };

  // A hand that comes down stops what is moving, and goes on from what is seen.
  let base: Promise<Crop> = Promise.resolve(crop());
  let resting = crop();
  const stopped = async (fill: boolean) => {
    const values = await Promise.all(fields.map((f) => now[f].stop()));
    const seen = Object.fromEntries(fields.map((f, i) => [f, values[i].value])) as unknown as Crop;
    dial.stop();
    if (!fill) return seen;
    const full = filled(seen);
    now.px.set(full.px);
    now.py.set(full.py);
    now.size.set(full.size);
    return full;
  };
  let dragged = false;
  const down = (what: "corner" | "picture" | "dial") => {
    dragged = false;
    resting = crop();
    base = stopped(what !== "dial");
    fine.set(what === "dial" ? 1 : 0);
    hand.timing(1, { duration: 120 });
  };
  const up = () => hand.timing(0, { duration: 220 });
  const clear = () => {
    for (const v of [cornerX, cornerY, pullX, pullY, shiftX, shiftY, dialled]) v.set(0);
    pinch.set(1);
  };
  /** A touch that moved nothing lets what it stopped go on. */
  const lift = () => {
    if (dragged) return;
    up();
    cornerX.set(0);
    cornerY.set(0);
    settle(crop(), 200);
  };
  /** The hand is gone: what it did becomes the crop, and the crop finds its best size. */
  const finish = (from: Crop, did: Crop, fling = [0, 0]) => {
    up();
    put(did);
    clear();
    past.set([...past().slice(-49), { crop: resting, ratio: ratio(), by: "" }]);
    const on = fitted(did, room());
    // A cubic that ends after 0.34 s begins at 3 / 0.34 of its way a second.
    settle(filled({ ...on, px: on.px + (fling[0] * 0.34) / 3, py: on.py + (fling[1] * 0.34) / 3 }));
  };

  const cornerEnd = async (corner: [number, number], e: PanEvent) => {
    const from = await base;
    finish(from, filled(compose(from, { corner, x: e.value?.x ?? 0, y: e.value?.y ?? 0 }, room(), ratio())));
  };
  // One and two fingers are one gesture on the picture: it ends when both have.
  let panning = false;
  let pinching = false;
  let moved = { x: 0, y: 0, pinch: 1, vx: 0, vy: 0 };
  let focus: [number, number] = [0, 0];
  const pictureEnd = async () => {
    if (panning || pinching) return;
    const did = moved;
    moved = { x: 0, y: 0, pinch: 1, vx: 0, vy: 0 };
    const from = await base;
    finish(
      from,
      filled(compose(from, { x: did.x, y: did.y, pinch: did.pinch, focus }, room(), ratio())),
      did.pinch === 1 ? [did.vx, did.vy] : [0, 0],
    );
  };
  const zoom = async (by: number, x = 0, y = 0) => {
    remember("zoom");
    const from = filled(crop());
    settle(filled(compose(from, { pinch: Math.exp(by), focus: [x, y] }, room(), ratio())), 160);
  };

  let dialFrom = { page: 0, raw: 0 };
  const rawAt = (dx: number) => limit(dialFrom.raw - dx / DEGREE, -MOST, MOST);
  const dialEnd = async (e: PanEvent) => {
    const from = await base;
    const to = Math.round(angleOf(rawAt(e.value?.x ?? 0)) * 10) / 10;
    const did = compose(from, { turn: to - from.angle }, room(), ratio());
    up();
    put(did);
    clear();
    past.set([...past().slice(-49), { crop: resting, ratio: ratio(), by: "" }]);
    crop.set(did);
    degrees.set(to);
  };
  const step = (by: number) => {
    remember("turn");
    const to = limit(Math.round((crop().angle + by) * 10) / 10, -MOST, MOST);
    settle(compose(crop(), { turn: to - crop().angle }, room(), ratio()), 160);
  };

  const choose = (to: number) => {
    if (to === ratio()) return;
    remember();
    ratio.set(to);
    if (to === 0) return;
    // As much of the picture as before, in the new shape.
    const seen = filled(crop());
    const w = Math.sqrt(seen.w * seen.h * to);
    const next = { ...seen, w, h: w / to };
    settle(filled(fitted(filled(next), room())));
  };
  const undo = () => {
    const last = past().at(-1);
    if (!last) return;
    past.set(past().slice(0, -1));
    ratio.set(last.ratio);
    settle(last.crop);
  };
  const changed = computed(() => past().length > 0);
  const reset = () => {
    remember();
    ratio.set(0);
    settle(whole(room()));
  };

  effect(() => {
    const next = room();
    untracked(() => {
      if (next.w === first.w && next.h === first.h) return;
      first = next;
      past.set(past().map((p) => ({ ...p, crop: fitted(p.crop, next) })));
      crop.set(fitted(crop(), next));
      put(crop());
    });
  });

  const pixels = computed(() => {
    const seen = filled(crop());
    const side = (half: number) => Math.round(((2 * half) / seen.size) * PHOTO.width);
    return `${side(seen.w)} × ${side(seen.h)}`;
  });

  return {
    room, ratio, crop, degrees, pixels, changed, undo, reset, choose,
    // For the stage and the dial.
    now, angle, dialled, cornerX, cornerY, pullX, pullY, shiftX, shiftY, pinch, focusX, focusY, hand, fine,
    down, lift, cornerEnd, zoom, step,
    /** A key moved a corner, or without one the picture. */
    nudge(x: number, y: number, corner?: [number, number]) {
      remember(corner ? "corner" : "move");
      const moved = filled(compose(filled(crop()), { corner, x, y }, room(), ratio()));
      settle(corner ? filled(fitted(moved, room())) : moved, corner ? 200 : 120);
    },
    /** What was touched is now dragged. */
    drag: () => (dragged = true),
    /** One and two fingers on the picture. */
    fingers: {
      busy: () => panning || pinching,
      two(x: number, y: number) {
        if (pinching) return;
        focus = [x, y];
        focusX.set(x);
        focusY.set(y);
      },
      panStart: () => (panning = dragged = true),
      panEnd(e: PanEvent) {
        panning = false;
        moved = { ...moved, x: e.value?.x ?? 0, y: e.value?.y ?? 0, vx: e.velocity.x, vy: e.velocity.y };
        pictureEnd();
      },
      pinchStart: () => (pinching = dragged = true),
      pinchEnd(scale: number) {
        pinching = false;
        moved = { ...moved, pinch: scale };
        pictureEnd();
      },
    },
    turning: {
      start(page: number) {
        down("dial");
        dialFrom = { page, raw: rawOf(crop().angle) };
      },
      move: (page: number) => degrees.set(Math.round(angleOf(rawAt(page - dialFrom.page)) * 10) / 10),
      end: dialEnd,
    },
  };
}
type Cropper = ReturnType<typeof createCropper>;

/** The picture with its frame, over the whole width between the header and the tools. `middle` is the stage's, on the page. */
function CropStage(props: { cropper: Cropper; middle: number[]; label: string }) {
  const { room, ratio, crop, pixels, now, angle, cornerX, cornerY, pullX, pullY, shiftX, shiftY, pinch, focusX, focusY, hand, fine } =
    props.cropper;
  const { down, lift, drag, cornerEnd, zoom, nudge, fingers } = props.cropper;
  const local = (x: number, y: number): [number, number] => [x - props.middle[0], y - props.middle[1]];
  return (
    <>
      <Shader
        source={STAGE}
        uniforms={{
          middle: [props.middle[0], props.middle[1] - HEADER],
          room: [room().w, room().h],
          ratio: ratio(),
          frame: [now.x, now.y, now.w, now.h],
          corner: [cornerX, cornerY],
          pull: [pullX, pullY],
          photo: [now.px, now.py, now.size],
          turned: now.angle,
          angle,
          shift: [shiftX, shiftY],
          pinch,
          focus: [focusX, focusY],
          hand,
          fine,
        }}
        style={{ position: "absolute", left: 0, right: 0, top: HEADER, bottom: TOOLS }}
      />

      <View
        role="image"
        focusable
        accessibilityLabel={`${props.label}. Arrow keys move it, plus and minus change its size`}
        pan={{ x: shiftX, y: shiftY }}
        pinch={{ scale: pinch }}
        onTouchStart={(e) => {
          if (!fingers.busy()) down("picture");
          const touches = e.nativeEvent.touches;
          // Two fingers hold the point between them.
          if (touches.length === 2)
            fingers.two(...local((touches[0].pageX + touches[1].pageX) / 2, (touches[0].pageY + touches[1].pageY) / 2));
        }}
        onTouchEnd={lift}
        onPanStart={fingers.panStart}
        onPanEnd={fingers.panEnd}
        onPinchStart={fingers.pinchStart}
        onPinchEnd={(e) => fingers.pinchEnd(e.scale)}
        onWheel={(e) => {
          const [x, y] = local(e.pagePosition.x, e.pagePosition.y);
          zoom(-e.delta.y * (e.deltaMode === "lines" ? 0.05 : 0.004), x, y);
        }}
        onKeyDown={(e) => {
          const by: Record<string, [number, number]> = { ArrowLeft: [-12, 0], ArrowRight: [12, 0], ArrowUp: [0, -12], ArrowDown: [0, 12] };
          if (by[e.key]) nudge(...by[e.key]);
          else if (e.key === "+" || e.key === "=") zoom(0.12);
          else if (e.key === "-") zoom(-0.12);
        }}
        class="focus-visible:outline-2 focus-visible:-outline-offset-4 focus-visible:outline-white"
        style={{ position: "absolute", left: 0, right: 0, top: HEADER, bottom: TOOLS, cursor: "grab" }}
      />

      {([[-1, -1], [1, -1], [1, 1], [-1, 1]] as [number, number][]).map((corner) => (
        <View
          role="adjustable"
          focusable
          accessibilityLabel={`${corner[1] < 0 ? "Top" : "Bottom"} ${corner[0] < 0 ? "left" : "right"} corner. Arrow keys move it`}
          accessibilityValue={{ text: pixels() }}
          pan={{ x: pullX, y: pullY }}
          onTouchStart={() => {
            down("corner");
            cornerX.set(corner[0]);
            cornerY.set(corner[1]);
          }}
          onPanStart={drag}
          onPanEnd={(e) => cornerEnd(corner, e)}
          onTouchEnd={lift}
          onKeyDown={(e) => {
            const by: Record<string, [number, number]> = {
              ArrowLeft: [-16, 0],
              ArrowRight: [16, 0],
              ArrowUp: [0, -16],
              ArrowDown: [0, 16],
            };
            if (by[e.key]) nudge(...by[e.key], corner);
          }}
          class="focus-visible:outline-2 focus-visible:outline-white"
          style={{
            position: "absolute",
            left: props.middle[0] + crop().x + corner[0] * crop().w - 26,
            top: props.middle[1] + crop().y + corner[1] * crop().h - 26,
            width: 52,
            height: 52,
            borderRadius: 10,
            cursor: corner[0] === corner[1] ? "nwse-resize" : "nesw-resize",
          }}
        />
      ))}
    </>
  );
}

/** The dial that straightens the picture, by a tenth of a degree. */
function StraightenDial(props: { cropper: Cropper; width: number }) {
  const { crop, degrees, dialled, angle, lift, drag, step, turning } = props.cropper;
  return (
    <View
      testID="dial"
      role="adjustable"
      focusable
      accessibilityLabel="Straighten"
      accessibilityValue={{ min: -MOST, max: MOST, now: degrees(), text: `${degrees().toFixed(1)} degrees` }}
      accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
      onAccessibilityAction={(e) => step(e.actionName === "increment" ? 0.5 : -0.5)}
      onKeyDown={(e) => {
        const by: Record<string, number> = { ArrowRight: 0.1, ArrowUp: 0.1, ArrowLeft: -0.1, ArrowDown: -0.1, PageUp: 1, PageDown: -1 };
        if (by[e.key]) step(by[e.key]);
        else if (e.key === "Home") step(-crop().angle);
      }}
      pan={{ x: dialled }}
      onTouchStart={(e) => turning.start(e.nativeEvent.pageX)}
      onTouchMove={(e) => turning.move(e.nativeEvent.pageX)}
      onPanStart={drag}
      onPanEnd={turning.end}
      onTouchEnd={lift}
      class="focus-visible:outline-2 focus-visible:outline-white"
      style={{ width: props.width, height: 84, borderRadius: 12, alignItems: "center", cursor: "ew-resize" }}
    >
      <Text style={{ marginTop: 10, fontSize: 17, lineHeight: 24, fontWeight: "600", color: "#f2f2f3", fontVariant: ["tabular-nums"] }}>
        {`${degrees() > 0 ? "+" : degrees() < 0 ? "−" : ""}${Math.abs(degrees()).toFixed(1)}°`}
      </Text>
      <View style={{ position: "absolute", left: 0, right: 0, bottom: 12, height: 24 }}>
        <Shader source={DIAL} uniforms={{ angle }} style={{ flex: 1 }} />
      </View>
      <View
        style={{
          position: "absolute",
          left: "50%",
          marginLeft: -1,
          bottom: 8,
          width: 2,
          height: 32,
          borderRadius: 1,
          backgroundColor: "#ffcc6b",
        }}
      />
    </View>
  );
}

function App() {
  setColorScheme("dark");
  const room = computed(() => ({
    w: Math.min(windowSize().width / 2 - 24, 400),
    h: Math.max((windowSize().height - HEADER - TOOLS) / 2 - 14, 80),
  }));
  const middle = computed(() => [windowSize().width / 2, HEADER + (windowSize().height - HEADER - TOOLS) / 2]);

  const cropper = createCropper(room);
  const { ratio, pixels, changed, undo, reset, choose } = cropper;
  const quiet = "focus-visible:outline-2 focus-visible:outline-white active:scale-97 hover:bg-white/8";

  return (
    <View style={{ flex: 1, backgroundColor: "#121315", overflow: "hidden", userSelect: "none" }}>
      <CropStage cropper={cropper} middle={middle()} label="Picture: a lighthouse at dusk" />

      <View style={{ height: HEADER, flexDirection: "row", alignItems: "center", paddingHorizontal: 12, justifyContent: "space-between" }}>
        <Button
          disabled={!changed()}
          onPress={undo}
          class={quiet}
          style={{ height: 44, minWidth: 72, paddingHorizontal: 14, borderRadius: 12, alignItems: "center", justifyContent: "center" }}
        >
          <Text style={{ fontSize: 16, fontWeight: "500", color: changed() ? "#f2f2f3" : "#6d7076" }}>Undo</Text>
        </Button>
        <Text style={{ fontSize: 14, color: "#a9acb3", fontVariant: ["tabular-nums"] }}>{pixels()}</Text>
        <Button
          disabled={!changed()}
          onPress={reset}
          class={quiet}
          style={{ height: 44, minWidth: 72, paddingHorizontal: 14, borderRadius: 12, alignItems: "center", justifyContent: "center" }}
        >
          <Text style={{ fontSize: 16, fontWeight: "500", color: changed() ? "#f2f2f3" : "#6d7076" }}>Reset</Text>
        </Button>
      </View>

      <View style={{ flex: 1, pointerEvents: "none" }} />

      <View style={{ height: TOOLS, alignItems: "center" }}>
        <StraightenDial cropper={cropper} width={Math.min(windowSize().width - 32, 440)} />

        <View style={{ flexDirection: "row", gap: 6, marginTop: 14 }}>
          {RATIOS.map((r) => (
            <Button
              onPress={() => choose(r.ratio)}
              accessibilityState={{ pressed: ratio() === r.ratio }}
              class="focus-visible:outline-2 focus-visible:outline-white active:scale-97"
              style={{
                width: 62,
                height: 44,
                borderRadius: 12,
                alignItems: "center",
                justifyContent: "center",
                backgroundColor: ratio() === r.ratio ? "#f2f2f3" : "#212327",
              }}
            >
              <Text style={{ fontSize: 15, fontWeight: "500", color: ratio() === r.ratio ? "#17181b" : "#d8dade" }}>{r.name}</Text>
            </Button>
          ))}
        </View>
      </View>
    </View>
  );
}

mount(App);
