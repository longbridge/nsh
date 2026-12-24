// Inspired by Film Develop Upload by Yanis Lebzar: https://memorabl.es/work/film-develop-upload
//
// A contact sheet for a shared album. Pictures come up on their strips of film
// while they upload, several at a time, and the ones to keep are marked with a
// grease pencil right away, without waiting. Hold to look closer: a loupe
// follows the pointer. The upload is simulated, and a picture of the visitor's
// own never leaves the page.
//
// What to take: `createUploads` is the queue (progress, failure, retry) and
// `createRoll` the choice; neither knows the screen. `Picture` shows progress
// in the picture itself. `createLoupe` and `Loupe` look closer at anything that
// can be drawn larger.
import {
  type AnimatedValue,
  announce,
  cleanup,
  createAnimatedValue,
  Easing,
  effect,
  Image,
  mount,
  Picker,
  platform,
  reduceMotion,
  Scroll,
  setColorScheme,
  Shader,
  ShaderEffect,
  signal,
  type Signal,
  Text,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button, Toggle } from "nsh/base";

// ---- Pictures --------------------------------------------------------------

/** Four landscapes, drawn per point. `p` is 1.6 wide and 1 high. */
const SCENES = /* wgsl */ `
fn hash2(c: vec2f) -> vec2f {
  var n = bitcast<vec2u>(vec2i(c)) * vec2u(1597334673u, 3812015801u);
  let h = (n.x ^ n.y) * 1597334673u;
  let k = vec2u(h, h * 48271u) ^ (vec2u(h, h * 48271u) >> vec2u(15u));
  return vec2f(k & vec2u(65535u)) / 65535.0;
}

fn noise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = p - i;
  let u = f * f * (3.0 - 2.0 * f);
  return mix(
    mix(hash2(i).x, hash2(i + vec2f(1.0, 0.0)).x, u.x),
    mix(hash2(i + vec2f(0.0, 1.0)).x, hash2(i + vec2f(1.0, 1.0)).x, u.x), u.y);
}

fn fbm(p: vec2f) -> f32 {
  var q = p;
  var a = 0.5;
  var s = 0.0;
  for (var i = 0; i < 5; i++) {
    s += a * noise(q);
    q = vec2f(q.x * 1.6 + q.y * 1.2, q.y * 1.6 - q.x * 1.2) + vec2f(7.3, 2.9);
    a *= 0.5;
  }
  return s;
}

// 1 below the line y = edge, softened over one pixel of a large print.
fn below(y: f32, edge: f32) -> f32 { return smoothstep(-0.0016, 0.0016, y - edge); }

fn clouds(p: vec2f, cover: f32) -> f32 {
  return smoothstep(cover, cover + 0.36, fbm(vec2f(p.x * 1.7, p.y * 5.2) + vec2f(3.0, 1.0)));
}

// A bay on a clear morning, seen from the grass of a headland.
fn bay(p: vec2f) -> vec3f {
  let horizon = 0.40;
  var c = mix(vec3f(0.36, 0.60, 0.80), vec3f(0.86, 0.91, 0.90), smoothstep(-0.05, horizon, p.y));
  c = mix(c, vec3f(0.97, 0.96, 0.93), clouds(p, 0.46) * 0.75);
  // The sea: darker far out, with bands of wind, turquoise over the shallows.
  let depth = max(p.y - horizon, 0.0) + 0.004;
  let shore = 0.475 + 0.42 * pow(max(1.72 - p.x, 0.0) / 1.1, 1.9) + 0.03 * (fbm(vec2f(p.x * 5.0, 2.0)) - 0.5);
  let near = smoothstep(0.20, 0.0, shore - p.y);
  var sea = mix(vec3f(0.07, 0.31, 0.46), vec3f(0.10, 0.44, 0.54), smoothstep(0.0, 0.34, depth));
  sea = mix(sea, vec3f(0.35, 0.68, 0.66), near * 0.85);
  let swell = fbm(vec2f(p.x * 5.0 / (depth + 0.12), 2.6 / depth));
  sea *= 0.86 + 0.30 * swell;
  sea += vec3f(0.30, 0.30, 0.27) * smoothstep(0.62, 0.86, swell) * smoothstep(0.5, 0.0, abs(p.x - 1.05)) * 0.8;
  c = mix(c, sea, below(p.y, horizon));
  // Two far capes, paler with distance.
  let far = horizon - 0.055 * smoothstep(1.02, 1.60, p.x) - 0.020 * fbm(vec2f(p.x * 9.0, 4.0)) * smoothstep(0.96, 1.2, p.x);
  c = mix(c, vec3f(0.47, 0.60, 0.67), below(p.y, far) * (1.0 - below(p.y, horizon + 0.002)) * step(0.98, p.x));
  // Surf along the sand.
  let foam = fbm(vec2f(p.x * 16.0, p.y * 30.0));
  let surf = smoothstep(0.030, 0.0, abs(shore - p.y - 0.022 + (foam - 0.5) * 0.034));
  c = mix(c, vec3f(0.96, 0.97, 0.95), surf * 0.9);
  let sand = mix(vec3f(0.86, 0.76, 0.60), vec3f(0.72, 0.60, 0.45), fbm(p * 14.0));
  c = mix(c, sand, below(p.y, shore));
  // The headland on the left: lit from the right, scrub on top, rock below.
  let top = 0.26 + 0.48 * smoothstep(0.10, 1.00, p.x) + 0.17 * p.x * p.x - 0.05 * fbm(vec2f(p.x * 6.0, 9.0)) - 0.012 * noise(vec2f(p.x * 70.0, 3.0));
  let rock = fbm(vec2f(p.x * 9.0 + p.y * 5.0, p.y * 4.0 - p.x * 6.0));
  let scrub = fbm(p * vec2f(44.0, 58.0));
  let fold = fbm(vec2f(p.x * 4.0 + p.y * 3.0, p.y * 2.4 - p.x * 2.0) + vec2f(2.0));
  var land = mix(vec3f(0.25, 0.32, 0.17), vec3f(0.47, 0.50, 0.27), smoothstep(0.30, 0.70, scrub * 0.45 + fold * 0.55));
  land = mix(land, mix(vec3f(0.42, 0.35, 0.27), vec3f(0.68, 0.57, 0.44), smoothstep(0.35, 0.65, rock)), smoothstep(0.50, 0.66, rock) * smoothstep(0.05, 0.20, p.y - top) * 0.6);
  land *= 0.72 + 0.42 * smoothstep(0.0, 0.9, p.x + 0.3 * fold);
  c = mix(c, land, below(p.y, top));
  // Grass in front, close and dark, so the eye goes over it.
  let blades = noise(vec2f(p.x * 150.0 + p.y * 40.0, 1.0)) * 0.05 + noise(vec2f(p.x * 46.0 - p.y * 20.0, 5.0)) * 0.05;
  let bank = 0.99 - 0.10 * smoothstep(0.7, 0.0, p.x) - 0.10 * smoothstep(0.9, 1.6, p.x) - blades;
  let grass = mix(vec3f(0.15, 0.19, 0.10), vec3f(0.38, 0.38, 0.19), noise(vec2f(p.x * 120.0 + p.y * 36.0, p.y * 9.0)) * smoothstep(0.0, 0.10, p.y - bank + 0.05));
  c = mix(c, grass, below(p.y, bank));
  // A lighthouse on the slope.
  let l = p - vec2f(0.335, 0.262);
  let wall = 0.0135 + 0.05 * max(l.y + 0.11, 0.0) * 0.5;
  let tower = (1.0 - smoothstep(wall - 0.001, wall + 0.001, abs(l.x))) * step(-0.108, l.y) * step(l.y, 0.055);
  c = mix(c, mix(vec3f(0.98, 0.96, 0.92), vec3f(0.62, 0.68, 0.76), smoothstep(0.004, -0.012, l.x)), tower);
  let lamp = (1.0 - smoothstep(0.0105, 0.0125, abs(l.x))) * step(-0.134, l.y) * step(l.y, -0.108);
  c = mix(c, vec3f(0.24, 0.29, 0.33), lamp);
  let roof = (1.0 - smoothstep(-0.001, 0.001, abs(l.x) - 0.016 * (l.y + 0.158) / 0.024)) * step(-0.158, l.y) * step(l.y, -0.133);
  return mix(c, vec3f(0.72, 0.20, 0.14), roof);
}

// A peak over a lake after sunset; the lower half is its reflection.
fn lake(p: vec2f) -> vec3f {
  let line = 0.60;
  let wet = step(line, p.y);
  let ripple = (noise(vec2f(p.x * 14.0, p.y * 190.0)) - 0.5) * 0.016 * wet * smoothstep(line, 1.0, p.y);
  let q = vec2f(p.x + ripple * 1.4, mix(p.y, line - (p.y - line) * 0.92 + ripple, wet));
  var c = mix(vec3f(0.36, 0.42, 0.58), vec3f(0.95, 0.70, 0.56), smoothstep(0.02, 0.50, q.y));
  c = mix(c, vec3f(0.98, 0.83, 0.68), smoothstep(0.36, 0.60, q.y) * 0.7);
  c = mix(c, vec3f(0.93, 0.62, 0.55), clouds(q, 0.50) * 0.45 * smoothstep(0.55, 0.1, q.y));
  let x = q.x - 0.93;
  let peak = 0.17 + 0.60 * pow(abs(x) + 0.012, 0.86) - 0.05 * exp(-x * x * 400.0) * 0.3 + (fbm(vec2f(q.x * 9.0, 1.0)) - 0.5) * 0.05;
  let gully = fbm(vec2f(x / (q.y - 0.05) * 3.4, q.y * 2.2 + 5.0));
  let snow = smoothstep(0.045, -0.045, q.y - 0.34 - (gully - 0.5) * 0.26);
  var hill = mix(vec3f(0.27, 0.29, 0.40), vec3f(0.47, 0.42, 0.49), smoothstep(-0.14, 0.12, x + (gully - 0.5) * 0.24));
  hill = mix(hill, mix(vec3f(0.55, 0.60, 0.75), vec3f(0.99, 0.84, 0.77), smoothstep(-0.05, 0.05, x + (gully - 0.5) * 0.18)), snow);
  hill = mix(hill, vec3f(0.80, 0.62, 0.58), smoothstep(0.34, 0.60, q.y) * 0.55);
  c = mix(c, hill, below(q.y, peak));
  let ridge = 0.505 - 0.07 * fbm(vec2f(q.x * 2.6, 7.0)) + 0.02 * q.x;
  c = mix(c, mix(vec3f(0.30, 0.31, 0.40), vec3f(0.56, 0.47, 0.50), smoothstep(0.45, 0.60, q.y)), below(q.y, ridge));
  let trees = 0.590 - 0.030 * noise(vec2f(q.x * 5.0, 2.0)) - 0.024 * noise(vec2f(q.x * 95.0, 4.0));
  c = mix(c, vec3f(0.10, 0.13, 0.17), below(q.y, trees));
  c = mix(c, c * vec3f(0.74, 0.78, 0.88) + vec3f(0.02, 0.03, 0.05), wet);
  c += vec3f(0.26, 0.17, 0.12) * wet * smoothstep(0.012, 0.0, p.y - line) * 0.6;
  // Reeds at the near shore.
  let shore = 1.02 - 0.16 * smoothstep(0.75, 0.0, p.x) - 0.05 * noise(vec2f(p.x * 6.0, 8.0));
  let reed = noise(vec2f(p.x * 130.0 - p.y * 16.0, 2.0)) * 0.10 * smoothstep(0.95, 0.1, p.x);
  return mix(c, mix(vec3f(0.07, 0.08, 0.10), vec3f(0.44, 0.27, 0.16), noise(vec2f(p.x * 170.0 - p.y * 20.0, 6.0)) * smoothstep(0.12, 0.0, p.y - shore + reed)), below(p.y, shore - reed));
}

// How high the spruces of one row reach at x.
fn spruces(x: f32, every: f32, tall: f32, seed: f32) -> f32 {
  var high = 0.0;
  let cell = floor(x / every);
  for (var i = -1; i <= 1; i++) {
    let h = hash2(vec2f(cell + f32(i), seed));
    let at = abs(x / every - cell - f32(i) - 0.25 - 0.5 * h.x) * every;
    let size = tall * (0.45 + 0.75 * h.y);
    let bough = abs(fract(at / size * 26.0 + h.x) - 0.5);
    high = max(high, size * (1.0 - pow(at / (size * 0.21), 0.82)) - bough * size * 0.085);
  }
  return high;
}

// Spruce slopes, row behind row, in the fog of an early morning.
fn forest(p: vec2f) -> vec3f {
  var c = mix(vec3f(0.74, 0.79, 0.77), vec3f(0.93, 0.89, 0.79), smoothstep(0.9, 0.1, distance(p, vec2f(1.12, 0.14))));
  for (var i = 0; i < 6; i++) {
    let k = f32(i) / 5.0;
    let ground = 0.26 + 0.70 * k * k * 0.72 + 0.20 * k + 0.17 * (fbm(vec2f(p.x * (1.1 + k) + 3.7 * f32(i), f32(i))) - 0.5) + (0.10 - 0.2 * fract(f32(i) * 0.5) * 2.0 * 0.5) * (p.x - 0.8) * (1.0 - 0.4 * k);
    let edge = ground - spruces(p.x + k * 0.37, 0.020 + 0.075 * k * k, 0.045 + 0.26 * k * k, 11.0 + f32(i));
    var tone = mix(vec3f(0.62, 0.70, 0.69), vec3f(0.055, 0.115, 0.105), pow(k, 0.62));
    tone *= 0.88 + 0.24 * fbm(p * vec2f(20.0, 44.0) + vec2f(k * 9.0));
    let fog = smoothstep(-0.02, 0.24, p.y - ground) * (1.0 - 0.72 * k) * (0.62 + 0.5 * fbm(vec2f(p.x * 2.4 + k * 5.0, p.y * 5.0)));
    c = mix(c, mix(tone, vec3f(0.84, 0.85, 0.80), clamp(fog, 0.0, 1.0)), below(p.y, edge));
  }
  return c;
}

// Dunes in low sun: every crest has a lit side and a side in shadow.
fn dunes(p: vec2f) -> vec3f {
  var c = mix(vec3f(0.25, 0.45, 0.66), vec3f(0.88, 0.80, 0.70), smoothstep(-0.10, 0.46, p.y));
  for (var i = 0; i < 4; i++) {
    let k = f32(i) / 3.0;
    let f = 1.25 - 0.45 * k;
    let s = p.x * f + 1.9 * f32(i) + 0.4;
    let wave = 0.5 + 0.5 * sin(s * 3.1 + 0.8 * sin(s * 1.7));
    let crest = 0.36 + 0.46 * k - (0.07 + 0.17 * k) * pow(wave, 1.5);
    let down = p.y - crest;
    // The shadow falls from the summit along a curving ridge line.
    let ridge = sin(s * 3.1 + 0.8 * sin(s * 1.7) + down * (5.0 - 2.0 * k) + 0.25 * (noise(vec2f(down * 14.0, k * 7.0)) - 0.5));
    let turn = cos(s * 3.1 + 0.8 * sin(s * 1.7) + down * (5.0 - 2.0 * k));
    let lit = smoothstep(-0.05, 0.05, turn + 0.06 * ridge);
    let grain = sin((p.y * 95.0 + p.x * 18.0 + 5.0 * fbm(p * 4.0)) * (1.6 - 0.8 * k)) * smoothstep(0.25, 0.9, k);
    var sand = mix(vec3f(0.34, 0.19, 0.15), vec3f(0.91, 0.59, 0.33), lit);
    sand *= 0.94 + 0.12 * fbm(p * vec2f(9.0, 20.0)) + 0.035 * grain;
    sand = mix(sand, vec3f(0.89, 0.74, 0.62), (1.0 - k) * 0.50);
    c = mix(c, sand, below(p.y, crest));
  }
  return c;
}

fn scene_color(scene: f32, uv: vec2f) -> vec3f {
  let p = vec2f(uv.x * 1.6, uv.y);
  if (scene < 0.5) { return bay(p); }
  if (scene < 1.5) { return lake(p); }
  if (scene < 2.5) { return forest(p); }
  return dunes(p);
}
`;

/** One frame: paper on which the picture comes up as `load` goes from 0 to 1. */
const PICTURE = /* wgsl */ `
struct Uniforms { scene: f32, x: f32, y: f32, zoom: f32, load: f32 }
${SCENES}
fn shade(uv: vec2f) -> vec4f {
  var color = vec3f(0.0);
  if (uniforms.scene < 0.0) {
    let half = vec2f(0.5) / (nsh.size * nsh.scale);
    color = sample_content(clamp(uv, half, vec2f(1.0) - half)).rgb;
  } else {
    color = scene_color(uniforms.scene, vec2f(uniforms.x, uniforms.y) + (uv - vec2f(0.5)) * vec2f(0.9375, 1.0) / uniforms.zoom);
  }
  if (uniforms.load >= 1.0) { return vec4f(color, 1.0); }
  // The dense parts come first, and not everywhere at the same pace.
  let tone = dot(color, vec3f(0.30, 0.56, 0.14));
  let bath = fbm(uv * vec2f(3.0, 2.0) + vec2f(uniforms.x * 9.0, uniforms.scene * 5.0)) - 0.5;
  let shown = smoothstep(0.0, 1.0, uniforms.load * 1.75 - 0.62 * tone - 0.10 + bath * 0.30 * (1.0 - uniforms.load));
  let paper = vec3f(0.80, 0.775, 0.735) - vec3f(0.035) * (bath + 0.5);
  return vec4f(mix(paper, color * mix(vec3f(1.10, 0.98, 0.90), vec3f(1.0), uniforms.load), shown), 1.0);
}`;

/** A loop of red grease pencil around a frame, drawn as `drawn` goes to 1. */
const PENCIL = /* wgsl */ `
struct Uniforms { drawn: f32, seed: f32, zoom: f32 }
${SCENES}
fn loop_at(t: f32, half: vec2f) -> vec2f {
  let s = uniforms.seed;
  let a = -2.45 + 0.35 * sin(s * 5.0) + t * 6.95;
  let c = vec2f(cos(a), sin(a));
  let round = pow(pow(abs(c.x), 3.4) + pow(abs(c.y), 3.4), -1.0 / 3.4);
  let drift = 1.0 - 0.055 * t + 0.022 * sin(a * 2.0 + s * 3.0);
  return c * round * drift * half + vec2f(sin(s * 7.0), cos(s * 9.0)) * 1.5;
}

fn shade(uv: vec2f) -> vec4f {
  let size = nsh.size / uniforms.zoom;
  let p = (uv - vec2f(0.5)) * size;
  let half = size * 0.5 - vec2f(6.0);
  var near = 1000.0;
  var along = 0.0;
  var a = loop_at(0.0, half);
  for (var i = 1; i <= 84; i++) {
    let t = f32(i) / 84.0;
    if (t - 1.0 / 84.0 > uniforms.drawn) { break; }
    let b = loop_at(min(t, uniforms.drawn), half);
    let ab = b - a;
    let k = clamp(dot(p - a, ab) / max(dot(ab, ab), 0.0001), 0.0, 1.0);
    let d = distance(p, a + ab * k);
    if (d < near) { near = d; along = t; }
    a = b;
  }
  let wide = 1.9 + 0.7 * noise(vec2f(along * 14.0, uniforms.seed * 9.0));
  let edge = 0.6 / (nsh.scale * uniforms.zoom);
  let wax = 0.78 + 0.22 * smoothstep(0.22, 0.55, noise(p * 1.7 + vec2f(uniforms.seed * 40.0)));
  let on = smoothstep(edge, -edge, near - wide) * wax * step(0.001, uniforms.drawn);
  return vec4f(vec3f(0.93, 0.23, 0.15) * (0.92 + 0.12 * wax), on);
}`;

const MB = 1024 * 1024;
const LARGEST = 25 * MB;
const RATIO = 1.5;

type Status = "waiting" | "uploading" | "failed" | "unreadable" | "done";

interface Frame {
  name: string;
  bytes: number;
  /** One of the drawn landscapes, or -1 for a picture at `src`. */
  scene: number;
  /** The part of the landscape: its middle, and how close. */
  part: [x: number, y: number, zoom: number];
  src?: string;
  status: Signal<Status>;
  /** 0 to 1. */
  sent: Signal<number>;
  marked: Signal<boolean>;
  kept: Signal<boolean>;
  /** Simulates a connection that drops once, this far in. */
  drops?: number;
  /** What is drawn: `sent`, without its steps, and the pencil's way around. */
  load: AnimatedValue;
  drawn: AnimatedValue;
}

const frame = (name: string, megabytes: number, scene: number, part: Frame["part"], more?: Partial<Frame>): Frame => ({
  name, bytes: megabytes * MB, scene, part, status: signal<Status>("waiting"), sent: signal(0), marked: signal(false), kept: signal(false),
  load: createAnimatedValue(0), drawn: createAnimatedValue(0), ...more,
});

/** Every motif twice, as on any roll: one of them has to be chosen. */
const sampleRoll = () => [
  frame("Headland.jpg", 4.2, 0, [0.47, 0.5, 1]),
  frame("Headland, closer.jpg", 3.8, 0, [0.33, 0.385, 1.7]),
  frame("Lake, last light.jpg", 5.1, 1, [0.52, 0.5, 1]),
  frame("Lake, the peak.jpg", 4.6, 1, [0.58, 0.36, 1.75]),
  frame("Fog.jpg", 3.4, 2, [0.5, 0.5, 1]),
  frame("Fog, the far slope with the first sun.jpg", 6.2, 2, [0.64, 0.36, 1.6], { drops: 0.55 }),
  frame("Dunes.jpg", 4.9, 3, [0.5, 0.5, 1]),
  frame("Dunes, one crest.jpg", 3.1, 3, [0.38, 0.6, 1.7]),
];

// ---- Uploading -------------------------------------------------------------

/**
 * A few uploads at a time, the rest wait. Replace the timer by the progress
 * events of real requests; everything else stays.
 */
function createUploads(atOnce: number, onEnd: (frame: Frame) => void) {
  let queue: Frame[] = [];
  let active: Frame[] = [];
  let timer: ReturnType<typeof setInterval> | undefined;
  const PACE = 120;

  const progress = (f: Frame, to: number) => {
    f.sent.set(to);
    f.load.timing(to, { duration: reduceMotion() ? 0 : PACE * 1.4, easing: Easing.linear });
  };
  const step = () => {
    for (const f of [...active]) {
      const sent = Math.min(1, f.sent() + ((PACE / 1000) * 1.7 * MB * (0.5 + Math.random())) / f.bytes);
      const lost = f.drops !== undefined && sent >= f.drops;
      if (lost) f.drops = undefined;
      else progress(f, sent);
      if (!lost && sent < 1) continue;
      active = active.filter((other) => other !== f);
      f.status.set(lost ? "failed" : "done");
      onEnd(f);
    }
    next();
  };
  const next = () => {
    while (active.length < atOnce && queue.length) {
      const f = queue.shift()!;
      f.status.set("uploading");
      active.push(f);
    }
    if (active.length) timer ??= setInterval(step, PACE);
    else {
      clearInterval(timer);
      timer = undefined;
    }
  };
  const drop = (f: Frame) => {
    queue = queue.filter((other) => other !== f);
    active = active.filter((other) => other !== f);
  };
  cleanup(() => clearInterval(timer));

  return {
    /** Starts, or carries on where a failed or stopped one was. */
    add(frames: Frame[]) {
      for (const f of frames) {
        if (f.status() === "done" || f.status() === "unreadable" || queue.includes(f) || active.includes(f)) continue;
        f.status.set("waiting");
        queue.push(f);
      }
      next();
    },
    stop(frames: Frame[]) {
      frames.forEach(drop);
      next();
    },
    unreadable(f: Frame) {
      drop(f);
      f.status.set("unreadable");
      next();
    },
  };
}

// ---- The roll and what is kept of it ---------------------------------------

const count = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

function createRoll(album: string) {
  const frames = signal<Frame[]>([]);
  /** The last thing done, and how to take it back. */
  const said = signal<{ text: string; undo?: () => void; bad?: boolean } | undefined>(undefined);
  const say = (text: string, undo?: () => void, bad = false) => {
    said.set({ text, undo, bad });
    announce(text);
  };
  const uploads = createUploads(3, (f) => {
    if (f.status() === "failed") announce(`${f.name}: the connection was lost`);
    else if (frames().every((other) => other.status() === "done")) announce("All pictures are uploaded");
  });
  const draw = (f: Frame) => {
    const marked = f.marked();
    f.drawn.timing(marked ? 1 : 0, { duration: reduceMotion() ? 0 : marked ? 280 : 140, easing: Easing.out(Easing.quad) });
  };
  const set = (f: Frame, marked: boolean, kept: boolean) => {
    f.marked.set(marked);
    f.kept.set(kept);
    draw(f);
  };
  const chosen = () => frames().filter((f) => f.marked() && !f.kept());

  return {
    frames, said, say, chosen,
    unreadable: uploads.unreadable,
    retry: (f: Frame) => uploads.add([f]),
    add(more: Frame[]) {
      said.set(undefined);
      frames.set([...frames(), ...more]);
      uploads.add(more);
    },
    toggle(f: Frame) {
      if (f.status() === "unreadable") return;
      const { marked, kept } = { marked: f.marked(), kept: f.kept() };
      set(f, !marked, false);
      if (kept) say(`${f.name} is out of ${album}`, () => set(f, true, true));
      else if (said() && !said()!.bad) said.set(undefined);
    },
    /** What is still uploading joins the album as it arrives. */
    keep() {
      const kept = chosen();
      kept.forEach((f) => f.kept.set(true));
      say(`${count(kept.length, "picture")} added to ${album}`, () => kept.forEach((f) => f.kept.set(false)));
    },
    clear() {
      const old = frames();
      uploads.stop(old);
      frames.set([]);
      say("The roll is cleared", () => {
        frames.set([...old, ...frames()]);
        uploads.add(old);
      });
    },
  };
}

type Roll = ReturnType<typeof createRoll>;

// ---- The sheet's measures --------------------------------------------------

/** The parts of a strip, from its top: holes, picture, caption, holes. */
const HOLES = 15;
const CAPTION = 24;
const BETWEEN = 12;

function sheetOf(width: number, frames: number) {
  const columns = width >= 720 ? 4 : width >= 520 ? 3 : 2;
  const gap = width >= 520 ? 14 : 10;
  const wide = (width - gap * (columns + 1)) / columns;
  const high = wide / RATIO;
  const strip = HOLES * 2 + CAPTION + high;
  const rows = Math.max(1, Math.ceil(frames / columns));
  return {
    width, columns, wide, high, strip, rows,
    height: rows * strip + (rows - 1) * BETWEEN,
    top: (row: number) => row * (strip + BETWEEN),
    at: (i: number) => ({ x: gap + (i % columns) * (wide + gap), y: Math.floor(i / columns) * (strip + BETWEEN) + HOLES }),
  };
}

type Sheet = ReturnType<typeof sheetOf>;

// ---- The loupe -------------------------------------------------------------

/** Where it looks, as native values, and which frames it sees. */
function createLoupe(sheet: () => Sheet, radius: number, zoom: number) {
  const x = createAnimatedValue(0);
  const y = createAnimatedValue(0);
  /** How far above the finger it is, so that the finger hides nothing. */
  const above = createAnimatedValue(0);
  const shown = createAnimatedValue(0);
  const open = signal(false);
  const sees = signal("");
  const show = (to: number) => shown.timing(to, { duration: reduceMotion() ? 0 : to ? 130 : 110, easing: Easing.out(Easing.cubic) });
  return {
    x, y, above, shown, open, radius, zoom,
    sees: () => (sees() ? sees().split(",").map(Number) : []),
    look(to: { x: number; y: number }) {
      x.set(to.x);
      y.set(to.y);
      const { wide, high, rows, columns, at } = sheet();
      const reach = radius / zoom;
      const seen: number[] = [];
      for (let i = 0; i < rows * columns; i++) {
        const f = at(i);
        if (to.x > f.x - reach && to.x < f.x + wide + reach && to.y > f.y - reach && to.y < f.y + high + reach) seen.push(i);
      }
      sees.set(seen.join(","));
    },
    show(overFinger: boolean) {
      above.set(overFinger ? radius + 34 : 0);
      open.set(true);
      show(1);
    },
    hide() {
      open.set(false);
      show(0);
    },
  };
}

type LoupeState = ReturnType<typeof createLoupe>;

// ---- Parts -----------------------------------------------------------------

const PAGE = "#e8ebe7";
const INK = "#1c211d";
const MUTED = "#59615a";
const FILM = "#1a1715";
const AMBER = "#f3b765";
const DIM = "#b0a698";
const RED = "#a8281b";
const TOUCH = platform.desktop ? 36 : 44;
const FOCUS = { outlineWidth: 2, outlineColor: "#2b6fd6", outlineOffset: 2 } as const;

function Picture(props: { frame: Frame; width: number; onError?: () => void }) {
  const size = () => ({ width: props.width, height: props.width / RATIO });
  return (
    <ShaderEffect
      source={PICTURE}
      uniforms={{
        scene: props.frame.scene,
        x: props.frame.part[0],
        y: props.frame.part[1],
        zoom: props.frame.part[2],
        load: props.frame.load,
      }}
      style={size()}
    >
      <If when={props.frame.src}>
        <Image src={props.frame.src!} onError={props.onError} style={{ ...size(), objectFit: "cover" }} />
      </If>
    </ShaderEffect>
  );
}

/** Over the frame's edge on every side. */
function Pencil(props: { frame: Frame; seed: number; width: number; zoom: number }) {
  const over = () => 9 * props.zoom;
  return (
    <Shader
      source={PENCIL}
      uniforms={{ drawn: props.frame.drawn, seed: props.seed, zoom: props.zoom }}
      style={{
        position: "absolute",
        left: -over(),
        top: -over(),
        width: props.width + 2 * over(),
        height: props.width / RATIO + 2 * over(),
        pointerEvents: "none",
      }}
    />
  );
}

const state = (f: Frame) => {
  switch (f.status()) {
    case "waiting": return "Waiting";
    case "uploading": return `${Math.round(f.sent() * 100)}%`;
    case "failed": return "Lost";
    case "unreadable": return "Not readable";
    default: return f.kept() ? "In album" : f.bytes < 0.1 * MB ? `${Math.ceil(f.bytes / 1024)} KB` : `${(f.bytes / MB).toFixed(1)} MB`;
  }
};

/** The strips themselves, `zoom` times as large. */
function Strips(props: { sheet: Sheet; zoom: number }) {
  const holes = () => Math.floor((props.sheet.width - 8) / 17);
  const row = (top: number) => (
    <View style={{ position: "absolute", left: 0, right: 0, top: top * props.zoom, flexDirection: "row", justifyContent: "space-evenly" }}>
      <Each of={Array.from({ length: holes() }, (_, i) => i)}>
        {() => <View style={{ width: 8 * props.zoom, height: 6 * props.zoom, borderRadius: 1.5 * props.zoom, backgroundColor: PAGE }} />}
      </Each>
    </View>
  );
  return (
    <Each of={Array.from({ length: props.sheet.rows }, (_, i) => i)}>
      {(i) => (
        <View
          accessibilityElementsHidden
          style={{
            position: "absolute",
            left: 0,
            top: props.sheet.top(i()) * props.zoom,
            width: props.sheet.width * props.zoom,
            height: props.sheet.strip * props.zoom,
            borderRadius: 3 * props.zoom,
            backgroundColor: FILM,
            pointerEvents: "none",
          }}
        >
          {row(4.5)}
          {row(props.sheet.strip - 10.5)}
        </View>
      )}
    </Each>
  );
}

function Loupe(props: { loupe: LoupeState; sheet: Sheet; frames: Frame[] }) {
  const { x, y, above, shown, radius, zoom } = props.loupe;
  // The point it looks at stays in its middle, however large it shows it.
  const inside = (value: AnimatedValue) =>
    value.interpolate({ inputRange: [0, 1000], outputRange: [radius, radius - 1000 * zoom], extrapolate: "extend" });
  const place = (value: AnimatedValue) =>
    value.interpolate({ inputRange: [0, 1000], outputRange: [-radius, 1000 - radius], extrapolate: "extend" });
  return (
    <View
      accessibilityElementsHidden
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        width: radius * 2,
        height: radius * 2,
        borderRadius: radius,
        zIndex: 3,
        pointerEvents: "none",
        opacity: shown,
        boxShadow: "0 0 0 5px #f7f8f6, 0 0 0 6px #1c211d40, 0 14px 30px #1c211d59",
        transform: [
          { translateX: place(x) },
          { translateY: place(y).add(above.interpolate({ inputRange: [0, 1000], outputRange: [0, -1000] })) },
          { scale: shown.interpolate({ inputRange: [0, 1], outputRange: [0.94, 1] }) },
        ],
      }}
    >
      <View style={{ width: radius * 2, height: radius * 2, borderRadius: radius, overflow: "hidden", backgroundColor: PAGE }}>
        <View
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            width: props.sheet.width * zoom,
            height: props.sheet.height * zoom,
            transform: [{ translateX: inside(x) }, { translateY: inside(y) }],
          }}
        >
          <Strips sheet={props.sheet} zoom={zoom} />
          <Each of={props.loupe.sees().filter((i) => i < props.frames.length)}>
            {(i) => (
              <View style={{ position: "absolute", left: props.sheet.at(i()).x * zoom, top: props.sheet.at(i()).y * zoom }}>
                <Picture frame={props.frames[i()]!} width={props.sheet.wide * zoom} />
                <Pencil frame={props.frames[i()]!} seed={i()} width={props.sheet.wide * zoom} zoom={zoom} />
              </View>
            )}
          </Each>
        </View>
      </View>
    </View>
  );
}

function Cell(props: { frame: Frame; index: number; sheet: Sheet; roll: Roll; loupe: LoupeState; looked: () => boolean }) {
  const { loupe, roll } = props;
  const middle = () => ({
    x: props.sheet.at(props.index).x + props.sheet.wide / 2,
    y: props.sheet.at(props.index).y + props.sheet.high / 2,
  });
  return (
    <View
      onKeyDown={(e) => {
        if (e.key.toLowerCase() === "l" && !e.repeat) {
          loupe.look(middle());
          if (loupe.open()) loupe.hide();
          else loupe.show(false);
        }
        if (e.key === "Escape" || e.key === "Tab") loupe.hide();
      }}
      style={{ position: "absolute", left: props.sheet.at(props.index).x, top: props.sheet.at(props.index).y, width: props.sheet.wide }}
    >
      <Toggle
        onChange={() => {
          if (!props.looked()) roll.toggle(props.frame);
        }}
        pressed={props.frame.marked()}
        accessibilityLabel={`${props.frame.name}, ${state(props.frame)}`}
        accessibilityHint="Marks the picture to keep. L looks closer."
        focusVisibleStyle={FOCUS}
        style={{ width: props.sheet.wide, height: props.sheet.high, cursor: "pointer" }}
      >
        <Picture frame={props.frame} width={props.sheet.wide} onError={() => roll.unreadable(props.frame)} />
      </Toggle>
      <Pencil frame={props.frame} seed={props.index} width={props.sheet.wide} zoom={1} />
      <View style={{ height: CAPTION, flexDirection: "row", alignItems: "center", gap: 6 }}>
        <Text
          style={{ fontSize: 12, lineHeight: 16, fontWeight: "600", color: AMBER, fontVariant: ["tabular-nums"] }}
        >{`${props.index + 1}`}</Text>
        <Text style={{ flex: 1, fontSize: 12, lineHeight: 16, color: DIM, numberOfLines: 1 }}>{props.frame.name}</Text>
        <If
          when={props.frame.status() === "failed"}
          else={
            <Text
              style={{
                fontSize: 12,
                lineHeight: 16,
                color: props.frame.status() === "done" && !props.frame.kept() ? DIM : AMBER,
                fontVariant: ["tabular-nums"],
              }}
            >
              {state(props.frame)}
            </Text>
          }
        >
          <Button
            onPress={() => roll.retry(props.frame)}
            accessibilityLabel={`Retry ${props.frame.name}`}
            hitSlop={8}
            focusVisibleStyle={FOCUS}
            activeStyle={{ opacity: 0.7 }}
            style={{ paddingHorizontal: 7, height: 19, borderRadius: 4, justifyContent: "center", backgroundColor: AMBER }}
          >
            <Text style={{ fontSize: 12, lineHeight: 16, fontWeight: "600", color: FILM }}>Retry</Text>
          </Button>
        </If>
      </View>
    </View>
  );
}

function Action(props: { ref?: (ref: ViewRef) => void; children: string; onPress: () => void; solid?: boolean; disabled?: boolean }) {
  return (
    <Button
      ref={(r) => props.ref?.(r)}
      onPress={props.onPress}
      disabled={props.disabled}
      hoverStyle={{ backgroundColor: props.solid ? "#343c36" : "#d3d9d2" }}
      activeStyle={{ scale: 0.97 }}
      focusVisibleStyle={FOCUS}
      style={{
        height: TOUCH,
        paddingHorizontal: 14,
        borderRadius: 9,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.disabled ? "#d9ded8" : props.solid ? INK : "#dce1db",
        transitionProperty: "colors, transform",
        transitionDuration: 130,
      }}
    >
      <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "500", color: props.disabled ? MUTED : props.solid ? "#ffffff" : INK }}>
        {props.children}
      </Text>
    </Button>
  );
}

// ---- The app ---------------------------------------------------------------

function App() {
  setColorScheme("light");
  const ALBUM = "Coast walk";
  const roll = createRoll(ALBUM);
  const { frames, said, chosen } = roll;
  const width = () => Math.min(880, windowSize().width - (windowSize().width < 520 ? 20 : 48));
  const sheet = () => sheetOf(width(), frames().length);
  const loupe = createLoupe(sheet, 88, 2.6);

  // A roll that is on its way: two frames there, the rest coming.
  const start = () => {
    const sample = sampleRoll();
    for (const f of sample.slice(0, 2)) {
      f.status.set("done");
      f.sent.set(1);
      f.load.set(1);
    }
    roll.add(sample);
  };
  start();
  // A shorter sheet has other frames under the loupe.
  effect(() => {
    if (!frames().length) loupe.hide();
  });

  // Press marks; hold, or drag, looks closer.
  const HOLD = 200;
  let sheetRef: ViewRef | undefined;
  let origin = { x: 0, y: 0 };
  let last = { x: 0, y: 0 };
  let looked = false;
  let holding: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(holding));
  const dragX = createAnimatedValue(0);
  const dragY = createAnimatedValue(0);
  // Also before it shows, so that its pictures are drawn when it opens.
  const look = () => loupe.look({ x: last.x - origin.x, y: last.y - origin.y });
  const raise = () => {
    clearTimeout(holding);
    if (looked || !frames().length) return;
    looked = true;
    look();
    loupe.show(!platform.desktop);
  };
  const lower = () => {
    clearTimeout(holding);
    if (!looked) return;
    loupe.hide();
    // The press that ends here is not one that marks.
    setTimeout(() => (looked = false), 60);
  };

  const over = signal(false);
  const take = (files: { file: File | null; name: string; type: string }[]) => {
    const pictures = files.filter((f) => f.file && f.type.startsWith("image/"));
    const fine = pictures.filter((f) => f.file!.size <= LARGEST);
    if (fine.length) roll.add(fine.map((f) => frame(f.name, f.file!.size / MB, -1, [0.5, 0.5, 1], { src: URL.createObjectURL(f.file!) })));
    const no = files.length - fine.length;
    if (no)
      roll.say(
        pictures.length > fine.length
          ? `${count(no, "file")} left out: pictures up to 25 MB`
          : `${count(no, "file")} left out: only pictures`,
        undefined,
        true,
      );
  };
  const browse = async () =>
    take(await Picker.pickFiles({ multiple: true, filters: [{ name: "Images", extensions: ["jpg", "jpeg", "png", "webp"] }] }));

  // A button that goes away hands the keyboard on.
  let undoRef: ViewRef | undefined;
  let addRef: ViewRef | undefined;
  let clearRef: ViewRef | undefined;
  const then = (to: () => ViewRef | undefined) => setTimeout(() => to()?.focus(), 0);

  const left = () => frames().filter((f) => f.status() === "waiting" || f.status() === "uploading").length;
  const progress = () => {
    if (!frames().length) return "No pictures yet";
    if (left()) return `${count(left(), "picture")} on the way`;
    const lost = frames().filter((f) => f.status() === "failed").length;
    return lost ? `${count(lost, "picture")} lost on the way` : `${count(frames().length, "picture")}, all uploaded`;
  };

  return (
    <Scroll style={{ flex: 1, backgroundColor: PAGE }}>
      <View style={{ minHeight: windowSize().height, alignItems: "center", justifyContent: "center", paddingVertical: 20 }}>
        <View style={{ width: width(), gap: 16 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <View style={{ flex: 1 }}>
              <Text role="header" accessibilityLevel={1} style={{ fontSize: 20, lineHeight: 26, fontWeight: "600", color: INK }}>
                {ALBUM}
              </Text>
              <Text style={{ fontSize: 13, lineHeight: 18, color: MUTED, fontVariant: ["tabular-nums"] }}>{progress()}</Text>
            </View>
            <If when={frames().length}>
              <Action
                ref={(r) => (clearRef = r)}
                onPress={() => {
                  roll.clear();
                  then(() => undoRef);
                }}
              >
                New roll
              </Action>
              <Action onPress={browse}>Add pictures</Action>
            </If>
          </View>

          <View
            ref={(r) => (sheetRef = r)}
            onFileDragEnter={() => over.set(true)}
            onFileDragLeave={() => over.set(false)}
            onFileDrop={(e) => {
              over.set(false);
              take(e.files);
            }}
            pan={platform.desktop ? { x: dragX, y: dragY } : undefined}
            onTouchStart={(e) => {
              last = { x: e.pageX, y: e.pageY };
              sheetRef?.measure().then((m) => {
                if (!m) return;
                origin = m.pagePosition;
                look();
              });
              clearTimeout(holding);
              holding = setTimeout(raise, HOLD);
            }}
            onPanStart={platform.desktop ? raise : undefined}
            onTouchMove={(e) => {
              const moved = Math.abs(e.pageX - last.x) + Math.abs(e.pageY - last.y);
              if (!looked && !platform.desktop && moved > 6) clearTimeout(holding);
              last = { x: e.pageX, y: e.pageY };
              if (looked) look();
            }}
            onTouchEnd={lower}
            onTouchCancel={lower}
            onPanEnd={platform.desktop ? lower : undefined}
            style={{
              width: width(),
              height: sheet().height,
              borderRadius: 3,
              outlineWidth: over() ? 3 : 0,
              outlineColor: "#2b6fd6",
              outlineOffset: 6,
            }}
          >
            <Strips sheet={sheet()} zoom={1} />
            <Each of={frames()}>
              {(f, i) => <Cell frame={f()} index={i()} sheet={sheet()} roll={roll} loupe={loupe} looked={() => looked} />}
            </Each>
            <If when={!frames().length}>
              <View
                style={{
                  position: "absolute",
                  left: 0,
                  right: 0,
                  top: 0,
                  bottom: 0,
                  alignItems: "center",
                  justifyContent: "center",
                  gap: 12,
                }}
              >
                <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "500", color: "#ffffff" }}>Drop pictures here</Text>
                <View style={{ flexDirection: "row", gap: 8 }}>
                  <Action onPress={browse}>Choose files</Action>
                  <Action onPress={start}>Use a sample roll</Action>
                </View>
              </View>
            </If>
            <Loupe loupe={loupe} sheet={sheet()} frames={frames()} />
          </View>

          <View style={{ minHeight: TOUCH, flexDirection: "row", alignItems: "center", gap: 12 }}>
            <View style={{ flex: 1, flexDirection: "row", alignItems: "center", gap: 10 }}>
              <Text style={{ flexShrink: 1, fontSize: 14, lineHeight: 20, color: said()?.bad ? RED : said() ? INK : MUTED }}>
                {said()?.text ?? (frames().length ? "Press the ones to keep. Hold to look closer." : "")}
              </Text>
              <If when={said()?.undo}>
                <Button
                  ref={(r) => (undoRef = r)}
                  onPress={() => {
                    const undo = said()!.undo!;
                    said.set(undefined);
                    const empty = !frames().length;
                    undo();
                    then(() => (empty ? clearRef : addRef));
                  }}
                  hitSlop={10}
                  focusVisibleStyle={FOCUS}
                  activeStyle={{ opacity: 0.6 }}
                  style={{ borderRadius: 3 }}
                >
                  <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "600", color: INK, textDecorationLine: "underline" }}>Undo</Text>
                </Button>
              </If>
            </View>
            <If when={frames().length}>
              <Action
                ref={(r) => (addRef = r)}
                onPress={() => {
                  roll.keep();
                  then(() => undoRef);
                }}
                solid
                disabled={!chosen().length}
              >
                {chosen().length ? `Add ${chosen().length} to album` : "Add to album"}
              </Action>
            </If>
          </View>
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
