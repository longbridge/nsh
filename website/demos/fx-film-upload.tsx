// Recreated from Film Develop Upload by Yanis Lebzar: https://memorabl.es/work/film-develop-upload
//
// A cover upload that develops like film. A photo picked up from the folder is
// a soft print under the finger; let go over the cover it settles there in
// black and white, and its colors come up while it uploads. The upload itself
// is simulated, and a file of the visitor's own never leaves the page.
//
// What to take: `createUploads` is the queue (progress, failure, retry,
// cancel) and knows nothing of the screen; `createPrint` and the PRINT shader
// are the sheet of paper, moved by native values only.
import { announce, type AnimatedValue, Animated, createAnimatedValue, createMotion, Easing, effect, Image, type JSX, mount, Picker, reduceMotion, Scroll, setColorScheme, Shader, ShaderEffect, signal, type Signal, Text, View, type ViewRef, windowSize } from "nsh";
import { Button, Input } from "nsh/base";
import { desktop, Icon } from "./palette";

// ---- Photos ----------------------------------------------------------------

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

const PHOTO = /* wgsl */ `
struct Uniforms { scene: f32 }
${SCENES}
fn shade(uv: vec2f) -> vec4f {
  // Cut to the box as a cover image is.
  let fit = nsh.size.x / nsh.size.y / 1.6;
  return vec4f(scene_color(uniforms.scene, (uv - vec2f(0.5)) * vec2f(min(fit, 1.0), min(1.0 / fit, 1.0)) + vec2f(0.5)), 1.0);
}`;

/** A sheet of photo paper anywhere on the stage: bent, shaded, developed. */
const PRINT = /* wgsl */ `
struct Uniforms {
  cx: f32, cy: f32, dx: f32, dy: f32, w: f32, h: f32, radius: f32,
  scene: f32, picture: vec2f,
  lift: f32, bend: f32, lean: f32, mono: f32, load: f32, alpha: f32,
}
${SCENES}
// The distance to the sheet's edge, in points, at q: -0.5 to 0.5 over it.
fn sheet(q: vec2f, size: vec2f, r: f32) -> f32 {
  let d = abs(q) * size - size * 0.5 + vec2f(r);
  return length(max(d, vec2f(0.0))) + min(max(d.x, d.y), 0.0) - r;
}

// From the flat stage to the bent sheet. Landing, its corners lag behind the
// middle; carried, it hangs in a shallow wave.
fn unbend(at: vec2f) -> vec2f {
  let b = uniforms.bend;
  let l = uniforms.lean;
  var q = at;
  q.y += l * (0.16 * q.x + 0.060 * sin(q.x * 5.4));
  q.x /= 1.0 - b * 0.15 * smoothstep(-0.4, 0.6, q.y) - l * 0.05 * q.y;
  q.y *= 1.0 + b * 0.44 * q.x * q.x;
  return q;
}

fn shade(uv: vec2f) -> vec4f {
  let size = vec2f(uniforms.w, uniforms.h);
  let at = (uv * nsh.size - vec2f(uniforms.cx + uniforms.dx, uniforms.cy + uniforms.dy)) / size;
  let reach = vec2f(0.62) + vec2f(46.0) / size;
  if (uniforms.alpha <= 0.0 || abs(at.x) > reach.x || abs(at.y) > reach.y) { return vec4f(0.0); }

  // The shadow falls lower and softer the higher the sheet is held.
  let lift = clamp(uniforms.lift, 0.0, 1.2);
  let below_sheet = sheet(unbend(at - vec2f(0.0, 9.0 * lift) / size), size, uniforms.radius);
  let shadow = 0.26 * lift * smoothstep(20.0, -12.0, below_sheet) + 0.14 * lift * smoothstep(5.0, -3.0, sheet(unbend(at - vec2f(0.0, 2.0) / size), size, uniforms.radius));

  let q = unbend(at);
  let edge = sheet(q, size, uniforms.radius);
  let cover = clamp(0.5 - edge * nsh.scale, 0.0, 1.0);
  if (cover <= 0.0) { return vec4f(0.05, 0.06, 0.05, shadow * uniforms.alpha); }

  let on = clamp(q + vec2f(0.5), vec2f(0.0), vec2f(1.0));
  var color = vec3f(0.0);
  if (uniforms.scene < 0.0) {
    let half = vec2f(0.5) / (uniforms.picture * nsh.scale);
    color = sample_content(clamp(on, half, vec2f(1.0) - half) * uniforms.picture / nsh.size).rgb;
  } else {
    color = scene_color(uniforms.scene, on);
  }

  // Silver first; past the middle of the upload the dyes come, in the dense
  // parts before the light ones.
  let tone = dot(color, vec3f(0.30, 0.56, 0.14));
  let grain = hash2(floor(on * uniforms.picture * 1.25)).x - 0.5;
  let silver = vec3f(smoothstep(-0.02, 0.92, tone)) * vec3f(0.90, 0.90, 0.885) + vec3f(0.045) + vec3f(grain * 0.085 * (1.0 - abs(tone - 0.5)));
  let dyes = smoothstep(0.0, 1.0, (uniforms.load - 0.47) / 0.30 * 1.5 - 0.5 * tone + grain * 0.10);
  color = mix(color, silver, uniforms.mono * (1.0 - dyes));

  // Light from above left on the bent paper.
  let slope = uniforms.lean * 0.17 * cos(q.x * 5.4) + uniforms.bend * (0.05 - 0.55 * q.x * q.x * smoothstep(-0.5, 0.5, q.y));
  color = color * (1.0 + min(slope, 0.0)) + vec3f(max(slope, 0.0) * 0.55);
  let under = shadow * (1.0 - cover);
  let alpha = cover + under;
  return vec4f(mix(vec3f(0.05, 0.06, 0.05), color, cover / max(alpha, 0.0001)), alpha * uniforms.alpha);
}`;

const MB = 1024 * 1024;
const LARGEST = 10 * MB;
/** How many files of the visitor's own the folder takes. */
const ROOM = 8;
const RATIO = 1.6;

type Status = "ready" | "waiting" | "uploading" | "failed" | "done";

interface Photo {
  id: string;
  name: string;
  bytes: number;
  /** One of the drawn landscapes, or -1 for a picture at `src`. */
  scene: number;
  src?: string;
  status: Signal<Status>;
  /** 0 to 1. */
  sent: Signal<number>;
  /** Simulates a connection that drops once, this far in. */
  drops?: number;
}

const photo = (name: string, bytes: number, scene: number, more?: Partial<Photo>): Photo => ({
  id: name, name, bytes, scene, status: signal<Status>("ready"), sent: signal(0), ...more,
});

const megabytes = (bytes: number) => (bytes < 0.1 * MB ? `${Math.max(1, Math.round(bytes / 1024))} KB` : `${(bytes / MB).toFixed(1)} MB`);

// ---- Uploading -------------------------------------------------------------

/**
 * One upload at a time, the rest wait. Replace `step` by the progress events
 * of a real request; everything else stays.
 */
function createUploads(onProgress: (photo: Photo) => void, onEnd: (photo: Photo) => void) {
  const queue: Photo[] = [];
  let active: Photo | undefined;
  let timer: ReturnType<typeof setInterval> | undefined;

  const end = (status: Status) => {
    clearInterval(timer);
    const ended = active!;
    active = undefined;
    ended.status.set(status);
    onEnd(ended);
    next();
  };
  const step = () => {
    const p = active!;
    const sent = Math.min(1, p.sent() + 0.029 * (0.55 + 0.9 * Math.random()));
    if (p.drops !== undefined && sent >= p.drops) {
      p.drops = undefined;
      return end("failed");
    }
    p.sent.set(sent);
    onProgress(p);
    if (sent === 1) end("done");
  };
  const next = () => {
    if (active || !queue.length) return;
    active = queue.shift()!;
    active.status.set("uploading");
    timer = setInterval(step, 100);
  };

  return {
    /** Starts, or carries on where a failed one stopped; `first`: before the ones that wait. */
    add(p: Photo, first = false) {
      if (p === active || p.status() === "done") return;
      const waiting = queue.indexOf(p);
      if (waiting >= 0) queue.splice(waiting, 1);
      if (first) queue.unshift(p);
      else queue.push(p);
      p.status.set("waiting");
      if (first && active) {
        // It gives way and carries on later.
        clearInterval(timer);
        active.status.set("waiting");
        queue.splice(1, 0, active);
        active = undefined;
      }
      next();
    },
    cancel(p: Photo) {
      if (p.status() === "done") return;
      const waiting = queue.indexOf(p);
      if (waiting >= 0) queue.splice(waiting, 1);
      if (p === active) {
        clearInterval(timer);
        active = undefined;
      }
      p.status.set("ready");
      p.sent.set(0);
      next();
    },
  };
}

// ---- The print -------------------------------------------------------------

interface Rect { x: number; y: number; width: number; height: number }

// Close to critical damping: everything arrives within 300 ms and nothing swings back.
const MOVE = { stiffness: 380, damping: 38 };
const SETTLE = { stiffness: 260, damping: 32 };

const go = (value: AnimatedValue, to: number, spring = MOVE) => (reduceMotion() ? value.set(to) : value.spring(to, spring));
const fade = (value: AnimatedValue, to: number, duration: number) => value.timing(to, { duration: reduceMotion() ? 0 : duration, easing: "easeOut" });

/** A sheet and the values that move it; `dx` and `dy` are the drag's own. */
function createPrint() {
  const v = {
    cx: createAnimatedValue(0), cy: createAnimatedValue(0), dx: createAnimatedValue(0), dy: createAnimatedValue(0),
    w: createAnimatedValue(80), h: createAnimatedValue(50), radius: createAnimatedValue(6),
    lift: createAnimatedValue(0), bend: createAnimatedValue(0), lean: createAnimatedValue(0),
    mono: createAnimatedValue(0), load: createAnimatedValue(0), alpha: createAnimatedValue(0),
  };
  const shows = signal<Photo | undefined>(undefined);
  let turn = 0;
  const to = (r: Rect, radius: number, spring = MOVE) => {
    go(v.cx, r.x + r.width / 2, spring);
    go(v.cy, r.y + r.height / 2, spring);
    go(v.w, r.width, spring);
    go(v.h, r.height, spring);
    go(v.radius, radius, spring);
  };
  return {
    ...v,
    shows,
    /** Puts `p` at `r`, without moving. */
    set(p: Photo, r: Rect, radius: number) {
      turn++;
      shows.set(p);
      v.cx.set(r.x + r.width / 2);
      v.cy.set(r.y + r.height / 2);
      v.dx.set(0);
      v.dy.set(0);
      v.w.set(r.width);
      v.h.set(r.height);
      v.radius.set(radius);
      v.bend.set(0);
      v.mono.set(p.status() === "done" ? 0 : p.sent() > 0 ? 1 : 0);
      v.load.set(p.sent());
      v.alpha.set(1);
    },
    /** Off its place, under the finger. */
    pick(r: Rect) {
      go(v.lift, 1);
      go(v.lean, 1);
      go(v.w, r.width * 1.16);
      go(v.h, r.width * 1.16 / RATIO);
    },
    /** The drag becomes the sheet's place, so what follows starts from there. */
    release(r: Rect, by: { x: number; y: number }) {
      v.cx.set(r.x + r.width / 2 + by.x);
      v.cy.set(r.y + r.height / 2 + by.y);
      v.dx.set(0);
      v.dy.set(0);
    },
    land(r: Rect, radius: number, develop: boolean) {
      to(r, radius);
      go(v.lift, 0);
      go(v.lean, 0);
      if (develop) fade(v.mono, 1, 340);
      if (reduceMotion()) return;
      Animated.sequence([
        Animated.timing(v.bend, { toValue: 1, duration: 90, easing: Easing.out(Easing.quad) }),
        Animated.spring(v.bend, { toValue: 0, ...SETTLE }),
      ]).start();
    },
    /** To another place on the page, flat. */
    to,
    /** Back to its place in the folder, then gone. */
    async home(r: Rect, done: () => void) {
      const mine = ++turn;
      to(r, 6);
      go(v.lift, 0, { stiffness: 120, damping: 22 });
      fade(v.mono, 0, 200);
      if (!reduceMotion()) {
        Animated.sequence([
          Animated.timing(v.lean, { toValue: 1, duration: 130, easing: Easing.out(Easing.quad) }),
          Animated.spring(v.lean, { toValue: 0, ...MOVE }),
        ]).start();
        await new Promise((resolve) => setTimeout(resolve, 430));
      }
      if (mine !== turn) return;
      v.alpha.set(0);
      shows.set(undefined);
      done();
    },
  };
}

type Print = ReturnType<typeof createPrint>;

function PrintView(props: { print: Print; stage: { width: number; height: number }; zIndex: number }) {
  const { print } = props;
  const picture = () => {
    const width = Math.min(props.stage.width, 640);
    return [width, width / RATIO] as [number, number];
  };
  return (
    <If when={print.shows()}>
      <ShaderEffect
        source={PRINT}
        uniforms={{
          cx: print.cx, cy: print.cy, dx: print.dx, dy: print.dy, w: print.w, h: print.h, radius: print.radius,
          scene: print.shows()?.scene ?? 0, picture: picture(),
          lift: print.lift, bend: print.bend, lean: print.lean, mono: print.mono, load: print.load, alpha: print.alpha,
        }}
        accessibilityElementsHidden
        style={{ position: "absolute", left: 0, top: 0, width: props.stage.width, height: props.stage.height, zIndex: props.zIndex, pointerEvents: "none" }}
      >
        <If when={print.shows()?.src}>
          <Image src={print.shows()!.src!} style={{ width: picture()[0], height: picture()[1], objectFit: "cover" }} />
        </If>
      </ShaderEffect>
    </If>
  );
}

// ---- The screen's parts ----------------------------------------------------

const INK = "#1b1d1b";
const MUTED = "#5e635d";
const PAPER = "#fbfcfa";
const SIDE = "#f3f4f0";
const FIELD = "#eeefea";
const TRAY = "#e9e7da";
const LINE = "#1b1d1b14";
const RED = "#b3261e";
const TOUCH = desktop ? 32 : 44;

const ease = (what: string) => ({ transitionProperty: what, transitionDuration: 160, transitionTimingFunction: "ease-out" }) as const;
const ring = { outlineWidth: 2, outlineColor: "#2f6fde", outlineOffset: 2 } as const;

function Action(props: { label: string; onPress: () => void; main?: boolean; disabled?: boolean; ref?: (r: ViewRef) => void }) {
  return (
    <Button
      ref={props.ref}
      onPress={props.onPress}
      disabled={props.disabled}
      hoverStyle={{ backgroundColor: props.main ? "#343734" : "#e3e5de" }}
      activeStyle={{ scale: 0.97 }}
      focusVisibleStyle={ring}
      style={{
        height: TOUCH, paddingHorizontal: 14, borderRadius: 9, alignItems: "center", justifyContent: "center",
        backgroundColor: props.main ? (props.disabled ? "#e0e2dc" : INK) : FIELD, ...ease("colors, transform"),
      }}
    >
      <Text style={{ fontSize: 13, fontWeight: "600", color: props.main ? (props.disabled ? "#666b65" : "#ffffff") : INK }}>{props.label}</Text>
    </Button>
  );
}

function Picture(props: { photo: Photo; style: { width: number | "100%"; height: number; borderRadius: number } }) {
  return (
    <If when={props.photo.src} else={<Shader source={PHOTO} uniforms={{ scene: props.photo.scene }} style={{ ...props.style, overflow: "hidden" }} />}>
      <Image src={props.photo.src!} style={{ ...props.style, objectFit: "cover" }} />
    </If>
  );
}

function Appear(props: { children: JSX.Element }) {
  const motion = createMotion({ enter: "fadeIn", duration: 180 });
  return <View style={motion.style}>{props.children}</View>;
}

function Label(props: { children: string }) {
  return <Text style={{ fontSize: 12, lineHeight: 16, color: MUTED }}>{props.children}</Text>;
}

// ---- The app ---------------------------------------------------------------

function App() {
  setColorScheme("light");

  const photos = signal<Photo[]>([
    photo("lighthouse-bay.jpg", 2.6 * MB, 0),
    photo("still-lake.jpg", 3.1 * MB, 1),
    photo("fog-line.jpg", 4.4 * MB, 2, { drops: 0.62 }),
    photo("dune-scan.png", 48 * MB, 3),
  ]);
  const title = signal("A slow week north");
  const cover = signal<Photo | undefined>(undefined);
  const saved = signal<{ title: string; cover: Photo } | undefined>(undefined);
  const published = signal(false);
  const problem = signal("");
  const justDone = signal(false);
  /** The cover lies in its place: what is written on it may show. */
  const landed = signal(false);
  let landing: ReturnType<typeof setTimeout> | undefined;
  /** The photo whose place in the folder is empty while it is carried or flies. */
  const away = signal<string | undefined>(undefined);

  const narrow = () => windowSize().width < 680;
  const stage = signal({ width: 390, height: 640 });
  const tray = signal<Rect>({ x: 0, y: 0, width: 1, height: 1 });
  const pane = signal<Rect>({ x: 0, y: 0, width: 1, height: 1 });
  let stageRef: ViewRef | undefined;
  let trayRef: ViewRef | undefined;
  let paneRef: ViewRef | undefined;
  let editRef: ViewRef | undefined;
  const thumbs = new Map<string, ViewRef>();

  // Two sheets: the cover, and the one carried to it or on its way back.
  const prints = [createPrint(), createPrint()];
  const front = signal(0);
  const sheet = () => prints[front()];
  const spare = () => prints[1 - front()];
  const fileOver = createAnimatedValue(0);

  const uploads = createUploads(
    (p) => {
      if (p === cover()) sheet().load.timing(p.sent(), { duration: 120, easing: "linear" });
    },
    (p) => {
      if (p.status() === "failed") announce(`${p.name}: the connection was lost`);
      if (p.status() !== "done") return;
      announce(`${p.name} uploaded`);
      if (p !== cover()) return;
      justDone.set(true);
      setTimeout(() => justDone.set(false), 1300);
    },
  );

  // ---- Where things are

  const rectOf = async (ref?: ViewRef): Promise<Rect | undefined> => {
    const [base, m] = await Promise.all([stageRef?.measure(), ref?.measure()]);
    if (!base || !m) return undefined;
    return { x: m.pagePosition.x - base.pagePosition.x, y: m.pagePosition.y - base.pagePosition.y, width: m.bounds.size.width, height: m.bounds.size.height };
  };
  const hero = (): Rect => ({ ...pane(), height: pane().width / RATIO });
  const place = () => (published() ? hero() : tray());
  /** After a change of size the cover stands where its place now is. */
  const settle = async () => {
    const [t, p] = await Promise.all([rectOf(trayRef), rectOf(paneRef)]);
    if (t) tray.set(t);
    if (p) pane.set(p);
    const p0 = cover();
    if (p0) sheet().set(p0, place(), published() ? 0 : 12);
  };

  // ---- What the visitor does

  const refuse = (message: string) => {
    problem.set(message);
    announce(message);
  };
  const tooLarge = (p: Photo) => `${p.name} is ${megabytes(p.bytes)}. A cover can be up to 10 MB.`;

  /** The current cover goes back to the folder. */
  const giveBack = async () => {
    const p = cover();
    if (!p) return;
    uploads.cancel(p);
    const print = sheet();
    cover.set(undefined);
    justDone.set(false);
    away.set(p.id);
    const r = await rectOf(thumbs.get(p.id));
    if (r) print.home(r, () => away() === p.id && away.set(undefined));
  };

  const arrive = () => {
    landed.set(false);
    clearTimeout(landing);
    landing = setTimeout(() => landed.set(true), reduceMotion() ? 0 : 280);
  };

  /** `print`, wherever it is, becomes the cover. */
  const accept = (p: Photo, print: Print) => {
    problem.set("");
    if (cover()) giveBack();
    front.set(prints.indexOf(print));
    cover.set(p);
    away.set(undefined);
    print.land(tray(), 12, p.status() !== "done");
    arrive();
    uploads.add(p, true);
  };

  /** From its place in the folder, without a drag: a click, or the keyboard. */
  const choose = async (p: Photo) => {
    if (p === cover()) return;
    if (published()) edit();
    if (p.bytes > LARGEST) return refuse(tooLarge(p));
    const r = await rectOf(thumbs.get(p.id));
    if (!r) return;
    const print = spare();
    print.set(p, r, 6);
    print.lift.set(0.6);
    accept(p, print);
  };

  let carried: { photo: Photo; at: Rect; print: Print } | undefined;
  const pickUp = async (p: Photo) => {
    const print = spare();
    problem.set("");
    const at = await rectOf(thumbs.get(p.id));
    if (!at) return;
    carried = { photo: p, at, print };
    print.shows.set(p);
    print.cx.set(at.x + at.width / 2);
    print.cy.set(at.y + at.height / 2);
    print.w.set(at.width);
    print.h.set(at.height);
    print.radius.set(6);
    print.mono.set(0);
    print.load.set(p.sent());
    print.bend.set(0);
    print.alpha.set(1);
    away.set(p.id);
    print.pick(at);
  };
  const letGo = (by: { x: number; y: number }, cancelled?: boolean) => {
    if (!carried) return;
    const { photo: p, at, print } = carried;
    carried = undefined;
    print.release(at, by);
    const t = tray();
    const x = at.x + at.width / 2 + by.x;
    const y = at.y + at.height / 2 + by.y;
    const inside = !published() && !cancelled && x > t.x && x < t.x + t.width && y > t.y && y < t.y + t.height;
    if (inside && p.bytes <= LARGEST) return accept(p, print);
    if (inside) refuse(tooLarge(p));
    print.home(at, () => away() === p.id && away.set(undefined));
  };

  /** Files of the visitor's own: the first becomes the cover, the others upload after it. */
  const take = (files: { file: File | null; name: string; type: string; size: number }[], at?: { x: number; y: number }) => {
    const problems: string[] = [];
    const good: Photo[] = [];
    let room = ROOM - photos().filter((p) => p.src).length;
    for (const f of files) {
      if (!/^image\/(jpeg|png)$/.test(f.type)) problems.push(`${f.name} is not a JPG or PNG.`);
      else if (!f.file || f.size > LARGEST) problems.push(`${f.name} is ${megabytes(f.size)}. A cover can be up to 10 MB.`);
      else if (room-- <= 0) problems.push(`The folder is full: ${f.name} was not added.`);
      else good.push(photo(f.name, f.size, -1, { id: `${f.name}-${Date.now()}-${good.length}`, src: URL.createObjectURL(f.file) }));
    }
    if (good.length) {
      if (published()) edit();
      photos.set([...photos(), ...good]);
      const t = tray();
      const print = spare();
      const x = at?.x ?? t.x + t.width / 2;
      const y = at?.y ?? t.y + t.height / 2;
      print.set(good[0], { x: x - 50, y: y - 31, width: 100, height: 100 / RATIO }, 6);
      print.lift.set(1);
      accept(good[0], print);
      good.slice(1).forEach((p) => uploads.add(p));
    }
    if (problems.length) refuse(problems.length > 1 ? `${problems[0]} ${problems.length - 1} more could not be added.` : problems[0]);
  };
  const browse = async () => take(await Picker.pickFiles({ multiple: true, limit: ROOM, maxSize: LARGEST, filters: [{ name: "Images", extensions: ["jpg", "jpeg", "png"] }] }));

  const remove = () => {
    problem.set("");
    giveBack();
  };
  const ready = () => cover()?.status() === "done" && title().trim() !== "";
  const save = () => {
    if (!ready()) return;
    saved.set({ title: title().trim(), cover: cover()! });
    title.set(title().trim());
    problem.set("");
    published.set(true);
    sheet().to(hero(), 0);
    arrive();
    announce("Published");
    setTimeout(() => editRef?.focus(), 60);
  };
  function edit() {
    published.set(false);
    sheet().to(tray(), 12);
    arrive();
  }
  /** Stops an upload; else drops what changed since the last save. */
  const cancel = () => {
    problem.set("");
    const p = cover();
    const last = saved();
    if (p && p.status() !== "done") {
      remove();
      return;
    }
    if (!last) {
      title.set("A slow week north");
      remove();
      return;
    }
    title.set(last.title);
    if (p !== last.cover) {
      cover.set(last.cover);
      sheet().set(last.cover, tray(), 12);
    }
    published.set(true);
    sheet().to(hero(), 0);
    arrive();
  };

  // ---- What shows

  /** 0 to 1 as the carried print, or a file from outside, comes over the cover. */
  const over = () => {
    const t = tray();
    const within = (value: AnimatedValue, by: AnimatedValue, a: number, b: number) =>
      value.add(by).interpolate({ inputRange: [a - 10, a + 10, b - 10, b + 10], outputRange: [0, 1, 1, 0] });
    const s = spare();
    return within(s.cx, s.dx, t.x, t.x + t.width).mul(within(s.cy, s.dy, t.y, t.y + t.height)).mul(s.lift).add(fileOver).interpolate({ inputRange: [0, 0.9], outputRange: [0, 1] });
  };
  const carrying = signal(false);
  const waiting = () => photos().filter((p) => p !== cover() && (p.status() === "waiting" || p.status() === "uploading")).length;
  const detail = (p: Photo) => {
    const size = megabytes(p.bytes);
    switch (p.status()) {
      case "failed": return `Connection lost at ${Math.round(p.sent() * 100)}%`;
      case "done": return `${size} · Uploaded`;
      case "waiting": return `${size} · Waiting`;
      default: return waiting() ? `${size} · Uploading, ${waiting()} more to go` : `${size} · Uploading`;
    }
  };

  const Thumb = (props: { photo: Photo }) => {
    const p = props.photo;
    const gone = () => cover() === p || away() === p.id;
    const label = () => {
      const state = cover() === p ? "the cover" : p.status() === "ready" ? megabytes(p.bytes) : p.status();
      return `${p.name}, ${state}`;
    };
    const width = () => (narrow() ? (Math.min(windowSize().width - 24, 420) - 32 - 24) / 4 : 73);
    return (
      <View
        ref={(r) => {
          thumbs.set(p.id, r);
        }}
        pan={gone() && !carrying() ? undefined : { x: spare().dx, y: spare().dy }}
        onPanStart={() => {
          if (gone()) return;
          carrying.set(true);
          pickUp(p);
        }}
        onPanEnd={(e) => {
          carrying.set(false);
          letGo(e.translation, e.cancelled);
        }}
        style={{ width: width(), height: width() / RATIO, opacity: gone() ? 0.32 : 1 }}
      >
        <Button
          accessibilityLabel={label()}
          accessibilityHint="Uses it as the cover"
          onPress={() => choose(p)}
          focusVisibleStyle={ring}
          activeStyle={{ scale: 0.97 }}
          style={{ width: width(), height: width() / RATIO, borderRadius: 6, cursor: gone() ? "default" : "grab", ...ease("transform") }}
        >
          <Picture photo={p} style={{ width: "100%", height: width() / RATIO, borderRadius: 6 }} />
          <If when={p !== cover() && (p.status() === "uploading" || p.status() === "waiting")}>
            <View style={{ position: "absolute", left: 5, right: 5, bottom: 5, height: 4, borderRadius: 2, backgroundColor: "#ffffffb0", overflow: "hidden" }}>
              <View style={{ width: `${Math.round(p.sent() * 100)}%`, height: 4, backgroundColor: INK }} />
            </View>
          </If>
        </Button>
      </View>
    );
  };

  const Folder = () => (
    <View style={{ width: narrow() ? "100%" : 187, padding: 16, gap: 12, backgroundColor: SIDE, borderRightWidth: narrow() ? 0 : 1, borderBottomWidth: narrow() ? 1 : 0, borderColor: LINE }}>
      <View style={{ flexDirection: "row", gap: 8, alignItems: "center" }}>
        <Icon name="folder" size={16} tint={MUTED} />
        <Text style={{ fontSize: 13, fontWeight: "600", color: INK, flex: 1, numberOfLines: 1 }}>Northern coast</Text>
        <Text style={{ fontSize: 12, color: MUTED, fontVariant: ["tabular-nums"] }}>{photos().length}</Text>
      </View>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        <Each of={photos()} key={(p) => p.id}>{(p) => <Thumb photo={p()} />}</Each>
      </View>
    </View>
  );

  const FileRow = (props: { photo: Photo }) => {
    const p = () => props.photo;
    const busy = () => p().status() === "uploading" || p().status() === "waiting";
    return (
      <View style={{ height: 52, justifyContent: "center" }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
          <Picture photo={p()} style={{ width: 34, height: 34, borderRadius: 7 }} />
          <View style={{ flex: 1, gap: 1 }}>
            <Text style={{ fontSize: 13, lineHeight: 17, fontWeight: "600", color: INK, numberOfLines: 1 }}>{p().name}</Text>
            <Text style={{ fontSize: 12, lineHeight: 16, color: p().status() === "failed" ? RED : MUTED, numberOfLines: 1 }}>{detail(p())}</Text>
          </View>
          <If when={busy()}>
            <Text style={{ fontSize: 12, color: MUTED, fontVariant: ["tabular-nums"] }}>{`${Math.round(p().sent() * 100)}%`}</Text>
          </If>
          <If when={p().status() === "failed"}>
            <Action label="Retry" onPress={() => uploads.add(p(), true)} />
          </If>
          <If when={p().status() === "done"}>
            <Action label="Replace" onPress={browse} />
          </If>
          <If when={!busy()}>
            <Button accessibilityLabel={`Remove ${p().name}`} onPress={remove} hitSlop={6} hoverStyle={{ backgroundColor: "#e3e5de" }} focusVisibleStyle={ring} style={{ width: 28, height: 28, borderRadius: 14, backgroundColor: FIELD, alignItems: "center", justifyContent: "center", ...ease("colors") }}>
              <Icon name="close" size={14} tint={INK} />
            </Button>
          </If>
        </View>
        <View style={{ position: "absolute", left: 0, right: 0, bottom: 0, height: 2, borderRadius: 1, overflow: "hidden", backgroundColor: LINE, opacity: p().status() === "done" ? 0 : 1, ...ease("opacity") }}>
          <View style={{ width: "100%", height: 2, transformOrigin: "left", backgroundColor: p().status() === "failed" ? RED : INK, transform: [{ scaleX: sheet().load }] }} />
        </View>
      </View>
    );
  };

  const Form = () => (
    <View style={{ padding: 16, gap: 14 }}>
      <View style={{ gap: 6 }}>
        <Label>Title</Label>
        <Input
          value={title()}
          onChange={({ value }) => title.set(value)}
          accessibilityLabel="Title"
          placeholder="Name this project"
          maxLength={60}
          class="focus:outline-2 focus:outline-[#2f6fde]"
          style={{ height: desktop ? 36 : 44, paddingHorizontal: 12, borderRadius: 9, fontSize: desktop ? 14 : 16, color: INK, backgroundColor: FIELD }}
        />
      </View>
      <View style={{ gap: 6 }}>
        <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
          <Label>Cover</Label>
          <Label>Shown at the top of the page</Label>
        </View>
        <View
          ref={(r) => (trayRef = r)}
          onLayout={settle}
          accessibilityLabel={cover() ? `Cover: ${cover()!.name}` : undefined}
          role={cover() ? "image" : undefined}
          onFileDragEnter={() => fade(fileOver, 1, 140)}
          onFileDragLeave={() => fade(fileOver, 0, 140)}
          onFileDrop={async (e) => {
            fade(fileOver, 0, 140);
            const base = await stageRef?.measure();
            take(e.files ?? [], e.pagePosition && base ? { x: e.pagePosition.x - base.pagePosition.x, y: e.pagePosition.y - base.pagePosition.y } : undefined);
          }}
          style={{ width: "100%", aspectRatio: RATIO, borderRadius: 12, borderWidth: 1, borderStyle: "dashed", borderColor: cover() ? "transparent" : "#8d8f80", backgroundColor: TRAY, alignItems: "center", justifyContent: "center", gap: 6 }}
        >
          <If when={!cover()}>
            <Icon name="image" size={22} tint={MUTED} />
            <Text style={{ fontSize: 14, lineHeight: 19, fontWeight: "600", color: INK }}>Drop an image here</Text>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
              <Label>or</Label>
              <Button onPress={browse} hitSlop={12} focusVisibleStyle={ring} activeStyle={{ opacity: 0.6 }} style={{ borderRadius: 3 }}>
                <Text style={{ fontSize: 12, lineHeight: 16, color: INK, textDecorationLine: "underline" }}>browse files</Text>
              </Button>
              <Label>· JPG or PNG, up to 10 MB</Label>
            </View>
          </If>
        </View>
      </View>
      <View style={{ height: 52, justifyContent: "center", marginTop: -6 }}>
        <If when={cover()} else={<If when={problem()}><Appear><Text style={{ fontSize: 13, lineHeight: 18, color: RED, numberOfLines: 2 }}>{problem()}</Text></Appear></If>}>
          <Appear><FileRow photo={cover()!} /></Appear>
        </If>
      </View>
      <View style={{ flexDirection: "row", justifyContent: "flex-end", alignItems: "center", gap: 8 }}>
        <View style={{ flex: 1 }}>
          <If when={cover() && problem()}>
            <Text style={{ fontSize: 12, lineHeight: 16, color: RED, numberOfLines: 2 }}>{problem()}</Text>
          </If>
        </View>
        <Action label="Cancel" onPress={cancel} />
        <Action label="Save" main disabled={!ready()} onPress={save} />
      </View>
    </View>
  );

  const Page = () => (
    <View>
      <View role="image" accessibilityLabel={`Cover: ${cover()?.name ?? ""}`} style={{ width: "100%", aspectRatio: RATIO }} />
      <View style={{ padding: 16, paddingTop: 20, gap: 8 }}>
        <Text style={{ fontSize: 11, lineHeight: 14, letterSpacing: 0.6, color: MUTED }}>HALDEN STUDIO · TRAVEL · 2026</Text>
        <Text role="header" accessibilityLevel={1} style={{ fontSize: 26, lineHeight: 32, letterSpacing: -0.5, fontWeight: "600", color: INK, numberOfLines: 1 }}>{title()}</Text>
        <Text style={{ fontSize: 14, lineHeight: 21, color: MUTED, numberOfLines: 4 }}>Seven days on the coast road with one lens and nine rolls. We stopped whenever the light did something, which was often, and kept the frames we would hang at home.</Text>
      </View>
    </View>
  );

  // One goes before the other comes, so their texts never show through each other.
  const formIn = createAnimatedValue(1);
  const pageIn = createAnimatedValue(0);
  effect(() => {
    const [leaves, comes] = published() ? [formIn, pageIn] : [pageIn, formIn];
    fade(leaves, 0, 110);
    if (reduceMotion()) comes.set(1);
    else comes.timing(1, { duration: 170, delay: 120, easing: "easeOut" });
  });
  const layer = (showing: boolean) => ({ position: "absolute", left: 0, top: 0, right: 0, pointerEvents: showing ? "auto" : "none" }) as const;

  const width = () => Math.min(windowSize().width - 24, narrow() ? 420 : 680);
  const paneWidth = () => width() - (narrow() ? 0 : 187);
  const formHeight = () => (paneWidth() - 32) / RATIO + 16 + 22 + (desktop ? 36 : 44) + 14 + 22 + 8 + 52 + 14 + TOUCH + 16;

  return (
    <Scroll style={{ flex: 1, backgroundColor: "#eceee9" }}>
      <View style={{ minHeight: windowSize().height, alignItems: "center", justifyContent: "center", paddingVertical: 24 }}>
      <View
        ref={(r) => (stageRef = r)}
        onLayout={({ bounds }) => {
          stage.set({ width: bounds.size.width, height: bounds.size.height });
          settle();
        }}
        style={{ width: width() }}
      >
        <View testID="card" style={{ borderRadius: 16, backgroundColor: PAPER, overflow: "hidden", boxShadow: "0 0 0 1px #1b1d1b0f, 0 18px 40px -12px #1b1d1b26" }}>
          <View style={{ height: 48, paddingHorizontal: 16, flexDirection: "row", alignItems: "center", gap: 8, borderBottomWidth: 1, borderColor: LINE }}>
            <Text style={{ flex: 1, fontSize: 13, color: MUTED, numberOfLines: 1 }}>
              Projects / <Text style={{ color: INK, fontWeight: "600" }}>{title() || "Untitled"}</Text>
            </Text>
            <If when={published()}>
              <Button ref={(r: ViewRef) => (editRef = r)} onPress={edit} hitSlop={8} hoverStyle={{ backgroundColor: "#e3e5de" }} focusVisibleStyle={ring} style={{ height: 26, paddingHorizontal: 11, borderRadius: 13, backgroundColor: FIELD, justifyContent: "center" }}>
                <Text style={{ fontSize: 12, fontWeight: "600", color: INK }}>Edit</Text>
              </Button>
            </If>
            <View style={{ height: 26, paddingHorizontal: 11, borderRadius: 13, justifyContent: "center", backgroundColor: published() ? "#dcefe0" : "#eceade", ...ease("colors") }}>
              <Text style={{ fontSize: 12, fontWeight: "500", color: published() ? "#1f6a3a" : MUTED }}>{published() ? "Published" : "Draft"}</Text>
            </View>
          </View>
          <View style={{ flexDirection: narrow() ? "column" : "row" }}>
            <Folder />
            <View ref={(r) => (paneRef = r)} onLayout={settle} style={{ width: paneWidth(), height: formHeight() }}>
              <View accessibilityElementsHidden={published()} style={{ ...layer(!published()), opacity: formIn }}><Form /></View>
              <If when={published()}>
                <View style={{ ...layer(true), opacity: pageIn }}><Page /></View>
              </If>
            </View>
          </View>
        </View>

        <PrintView print={prints[0]} stage={stage()} zIndex={front() === 0 ? 1 : 3} />
        <View style={{ position: "absolute", left: place().x, top: place().y, width: place().width, height: place().height, zIndex: 2, pointerEvents: "none" }}>
          <If when={!published() && landed() && cover() && (cover()!.status() === "uploading" || justDone())}>
            <View style={{ position: "absolute", left: 10, bottom: 10 }}>
              <Appear>
                <View style={{ height: 26, paddingHorizontal: 10, borderRadius: 13, flexDirection: "row", alignItems: "center", gap: 5, backgroundColor: "#fbfcfaf2" }}>
                  <If when={justDone()}><Icon name="check" size={13} tint={INK} /></If>
                  <Text style={{ fontSize: 12, fontWeight: "500", color: INK }}>{justDone() ? "Uploaded" : "Uploading"}</Text>
                </View>
              </Appear>
            </View>
          </If>
          {/* At the bottom, clear of the photo that is held over the middle. */}
          <View style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, borderRadius: 12, borderWidth: 1.5, borderStyle: "dashed", borderColor: INK, backgroundColor: "#deddd0", flexDirection: "row", alignItems: "flex-end", justifyContent: "center", gap: 7, paddingBottom: 18, opacity: over() }}>
            <Icon name="image" size={18} tint={INK} />
            <Text style={{ fontSize: 14, lineHeight: 19, fontWeight: "600", color: INK }}>{cover() ? "Release to replace" : "Release to upload"}</Text>
          </View>
          <If when={published() && landed()}>
            <View style={{ position: "absolute", right: 10, top: 10 }}>
              <Appear>
                <View style={{ height: 26, paddingHorizontal: 11, borderRadius: 13, justifyContent: "center", backgroundColor: "#fbfcfaf2" }}>
                  <Text style={{ fontSize: 12, color: MUTED }}>halden.example/north</Text>
                </View>
              </Appear>
            </View>
          </If>
        </View>
        <PrintView print={prints[1]} stage={stage()} zIndex={front() === 1 ? 1 : 3} />
      </View>
      </View>
    </Scroll>
  );
}

mount(App);
