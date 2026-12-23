// Choosing paint for a wall by the light it will hang in. The room is one shader:
// daylight through the window, the sun's patch, a lamp, each falling on the paint
// as light does. The hour, the lamp, the line between two paints and the roller
// are animated values it reads. The swatches are plain colours and never change.
//
// What to take: the shader `ROOM` with `wallOf`, which says where its wall is; and
// from `Shop` the line between the paints (`edge`, `push`), the day (`sun`, `toHour`)
// and `roll`, which puts on a coat. The panel with the paints is ordinary views.

import {
  type AnimatedValue,
  colorScheme,
  createAnimatedValue,
  mount,
  reduceMotion,
  Scroll,
  Shader,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

type Paint = { name: string; code: string; color: string };
const PAINTS: Paint[] = [
  { name: "Plain Milk", code: "104", color: "#f1ece0" },
  { name: "Oat Field", code: "118", color: "#d9c9a8" },
  { name: "Rose Dust", code: "231", color: "#d3a79d" },
  { name: "Quiet Clay", code: "247", color: "#c98f6b" },
  { name: "Old Brick", code: "262", color: "#a4553f" },
  { name: "Wild Plum", code: "318", color: "#6a3f50" },
  { name: "Grey Morning", code: "402", color: "#b4b5b1" },
  { name: "Sea Glass", code: "516", color: "#8fa39a" },
  { name: "Cold Harbour", code: "533", color: "#6d8ba0" },
  { name: "Deep Tide", code: "548", color: "#2f4858" },
  { name: "Moss Path", code: "609", color: "#6b7553" },
  { name: "Pine Shade", code: "634", color: "#2f4a3f" },
];

// Two coats, a litre covering twelve square metres once; tins come in three sizes.
const litresFor = (wide: number, high: number) => (wide * high * 2) / 12;
const tinsFor = (litres: number) => {
  const tin = [1, 2.5, 5].find((size) => litres <= size);
  return tin ? `${tin} l` : `${Math.ceil(litres / 5)} × 5 l`;
};

const FIRST = 7;
const LAST = 22;
const clock = (hour: number) => {
  const quarters = Math.round(hour * 4);
  return `${Math.floor(quarters / 4)}:${String((quarters % 4) * 15).padStart(2, "0")}`;
};
const lightAt = (hour: number, lamp: boolean) => {
  if (hour < 10) return "Cool morning light";
  if (hour < 14) return lamp ? "Daylight, and the lamp" : "Closest to the swatch";
  if (hour < 17) return "Afternoon sun";
  if (hour < 20) return "Low, warm sun";
  return lamp ? "Lamplight" : "Dusk, no lamp";
};

// The part of the picture the room's shader decides, for what lies over it:
// where its wall begins, and which point of the wall is under a finger.
const wallOf = (width: number, height: number) => {
  const tall = Math.max((1.46 * height) / width, 0.94);
  const unit = tall / height;
  const top = 0.405 + Math.max(tall - 1.25, 0) * 0.3;
  const eye = { x: 0.35, y: 1.35, away: 3.4 };
  return {
    left: (0.86 - 1.9 / eye.away) / unit,
    top: (top - 1.25 / eye.away) / unit,
    bottom: (top + 1.235 / eye.away) / unit,
    at: (x: number, y: number): [number, number] => [eye.x + (x * unit - 0.86) * eye.away, eye.y + (top - y * unit) * eye.away],
  };
};

const ROOM = /* wgsl */ `
struct Uniforms {
  // The paints of the left and the right side, the oldest first: each covers the
  // one before it as far as it is rolled on.
  paint: array<vec4f, 8>,
  // Where on the wall each was begun, in metres, and how many strokes there are to go.
  begun: array<vec4f, 8>,
  rolled_a: vec2f,
  rolled_b: vec2f,
  rolled_c: vec2f,
  rolled_d: vec2f,
  // The hour, and how far the lamp is up.
  light: vec2f,
  // Where the two paints meet, in points from the left.
  edge: f32,
}

// Metres: the painted wall is at z = 0, the room comes towards the eye.
const EYE = vec3f(0.35, 1.35, -3.4);
const SIDE = -1.55;
const HIGH = 2.6;
const ROLLER = 0.26;
const LAMP = vec3f(0.42, 1.54, -0.35);
const CHAIR = vec3f(1.17, 0.0, -0.85);
const PANE_Y = vec2f(0.82, 2.18);
const PANE_Z = vec2f(-1.28, -0.30);

fn hash(p: vec2f) -> f32 { return fract(sin(dot(p, vec2f(127.1, 311.7))) * 43758.5453); }
fn noise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let u = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), u.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), u.x), u.y);
}
fn linear(c: vec3f) -> vec3f { return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045)); }
fn screen(c: vec3f) -> vec3f { return select(1.055 * pow(max(c, vec3f(0.0)), vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3f(0.0031308)); }
fn inside(d: f32, px: f32) -> f32 { return smoothstep(px, -px, d); }
fn box(p: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p) - half + r;
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
fn bar(p: vec2f, a: vec2f, b: vec2f, r: f32) -> f32 {
  let k = clamp(dot(p - a, b - a) / dot(b - a, b - a), 0.0, 1.0);
  return length(p - a - (b - a) * k) - r;
}

// The sky's light through the day: the hour it holds at, its colour and strength.
fn sky(hour: f32) -> vec4f {
  var at = array<f32, 9>(7.0, 9.5, 12.0, 14.0, 17.5, 19.3, 20.2, 21.0, 22.0);
  var is = array<vec4f, 9>(
    vec4f(0.84, 0.95, 1.18, 0.42), vec4f(0.95, 0.99, 1.07, 0.80), vec4f(1.0, 1.0, 1.0, 1.0), vec4f(1.0, 1.0, 1.0, 1.0),
    vec4f(1.06, 0.98, 0.90, 0.78), vec4f(1.14, 0.93, 0.84, 0.46), vec4f(0.94, 0.90, 1.10, 0.22), vec4f(0.68, 0.84, 1.28, 0.085), vec4f(0.58, 0.79, 1.40, 0.045));
  var c = is[0];
  for (var i = 1; i < 9; i++) { c = mix(c, is[i], smoothstep(at[i - 1], at[i], hour)); }
  return c;
}

fn chair(q: vec2f) -> f32 {
  let x = abs(q.x);
  let seat = min(box(q - vec2f(0.0, 0.70), vec2f(0.36, 0.33), 0.13), box(vec2f(x - 0.42, q.y - 0.42), vec2f(0.085, 0.20), 0.08));
  return min(
    min(seat, box(q - vec2f(0.0, 0.32), vec2f(0.44, 0.11), 0.05)),
    bar(vec2f(x, q.y), vec2f(0.35, 0.24), vec2f(0.41, 0.01), 0.016),
  );
}
fn shade_of_lamp(q: vec2f) -> f32 { return max(abs(q.y - 1.54) - 0.16, (abs(q.x) - 0.172 + (q.y - 1.54) * 0.26) * 0.96) - 0.004; }
fn lamp(q: vec2f) -> f32 {
  return min(
    min(shade_of_lamp(q), box(q - vec2f(0.0, 0.72), vec2f(0.009, 0.72), 0.006)),
    box(q - vec2f(0.0, 0.018), vec2f(0.15, 0.018), 0.016),
  );
}

// The sun on a point: through the window's panes, past the lamp and the chair.
fn sun(p: vec3f, hour: f32) -> f32 {
  let u = clamp((hour - 14.0) / 6.0, 0.0, 1.0);
  let to = vec3f(-1.0, mix(1.7, 0.02, u), mix(-1.35, -0.30, u));
  let t = p.x - SIDE;
  let hit = p + to * t;
  let blur = 0.010 + 0.012 * t;
  let half = vec2f(PANE_Y.y - PANE_Y.x, PANE_Z.y - PANE_Z.x) * 0.5;
  let q = vec2f(hit.y - (PANE_Y.x + PANE_Y.y) * 0.5, hit.z - (PANE_Z.x + PANE_Z.y) * 0.5);
  var on = inside(box(q, half, 0.01), blur);
  on *= 1.0 - inside(min(abs(q.y), abs(q.x)) - 0.022, blur);
  for (var i = 0; i < 2; i++) {
    let z = select(LAMP.z, CHAIR.z, i == 1);
    let k = (z - p.z) / to.z;
    if (k > 0.0 && k < t) {
      let s = p + to * k;
      let d = select(lamp(s.xy - vec2f(LAMP.x, 0.0)), chair(s.xy - vec2f(CHAIR.x, 0.0)), i == 1);
      on *= 1.0 - inside(d, 0.006 + 0.014 * k);
    }
  }
  return on * smoothstep(14.0, 15.6, hour) * smoothstep(20.0, 19.0, hour);
}

// The lamp on a point: out of the shade above and below, and softly through it.
fn glow(p: vec3f, n: vec3f) -> f32 {
  let to = LAMP - p;
  let r2 = dot(to, to);
  let out = length(to.xz) / max(abs(to.y), 0.001);
  let open = select(1.25, 0.88, to.y < 0.0);
  let direct = smoothstep(open * 1.10, open * 0.86, out);
  return max(dot(n, to) / sqrt(r2), 0.0) / (r2 + 0.16) * (0.20 + 0.80 * direct);
}

struct Light { hour: f32, sky: vec4f, sun: vec3f, lamp: vec3f }

fn lit(p: vec3f, n: vec3f, light: Light) -> vec3f {
  let from_pane = vec3f(SIDE, 1.5, -0.79) - p;
  let r2 = dot(from_pane, from_pane);
  let open = max(dot(n, from_pane), 0.0) * max(-from_pane.x, 0.0) / (r2 * (r2 + 0.9));
  return light.sky.rgb * light.sky.a * (0.865 + 1.10 * open) + light.sun * sun(p, light.hour) + light.lamp * (glow(p, n) + 0.20);
}

fn rolled(k: i32) -> f32 {
  let pair = array<vec2f, 4>(uniforms.rolled_a, uniforms.rolled_b, uniforms.rolled_c, uniforms.rolled_d);
  return pair[k / 2][k % 2];
}

// The paint of a whole side, for the light it throws on the rest of the room.
fn paint_of(side: i32) -> vec3f {
  var c = linear(uniforms.paint[side * 4].rgb);
  for (var k = side * 4 + 1; k < side * 4 + 4; k++) { c = mix(c, linear(uniforms.paint[k].rgb), clamp(rolled(k), 0.0, 1.0)); }
  return c;
}

// The paint at a point of the wall.
fn paint(p: vec2f, side: i32) -> vec4f {
  var c = uniforms.paint[side * 4].rgb;
  var wet = 0.0;
  for (var i = 1; i < 4; i++) {
    let k = side * 4 + i;
    let done = rolled(k);
    if (done <= 0.0) { continue; }
    if (done >= 1.0) { c = uniforms.paint[k].rgb; wet = 0.0; continue; }
    // The roller goes up and down the whole wall, and on to the next stroke beside
    // it: up on one, down on the other. The first starts where the wall was touched.
    let at = uniforms.begun[k].xy;
    let stroke = abs(floor((p.x - at.x) / ROLLER + 0.5));
    let gone = (done * (uniforms.begun[k].z + 2.0) - stroke) / 2.0 * (HIGH + 0.10);
    let up = p.y - gone;
    let down = HIGH - p.y - gone;
    var d = select(up, down, stroke % 2.0 < 0.5);
    if (stroke < 0.5) { d = abs(p.y - at.y) - gone; }
    d += (noise(vec2f(p.x * 60.0, stroke * 7.0)) - 0.5) * 0.016;
    let on = select(0.0, inside(d, 0.012), gone > 0.0);
    c = mix(c, uniforms.paint[k].rgb, on);
    wet = max(wet * (1.0 - on), on * smoothstep(-1.3, 0.0, d) * smoothstep(1.0, 0.8, done));
  }
  return vec4f(linear(c), wet);
}

fn shade(uv: vec2f) -> vec4f {
  let aspect = nsh.size.x / nsh.size.y;
  // The window, the lamp and the chair are always in the picture.
  let tall = max(1.46 / aspect, 0.94);
  let unit = tall / nsh.size.y;
  let s = vec2f(-0.86 + uv.x * tall * aspect, 0.405 + max(tall - 1.25, 0.0) * 0.3 - uv.y * tall);
  let pixel = 0.75 * unit / nsh.scale;

  var light: Light;
  light.hour = uniforms.light.x;
  light.sky = sky(light.hour);
  let low = smoothstep(14.0, 19.4, light.hour);
  light.sun = mix(vec3f(1.25, 1.17, 1.03), vec3f(1.55, 0.82, 0.36), low * low);
  light.lamp = vec3f(1.0, 0.70, 0.41) * 0.44 * uniforms.light.y;
  // The eye grows used to the dark, though not all the way.
  let seen = pow(light.sky.a * 0.94 + 0.36 * uniforms.light.y * (1.0 - light.sky.a) + 0.015, -0.62) * 0.964;

  // Which paints are on the wall, for what they throw on all the rest.
  let edge = -0.86 + uniforms.edge * unit;
  let edge_x = EYE.x - edge * EYE.z;
  let left = paint_of(0);
  let right = paint_of(1);
  let thrown = mix(right, left, smoothstep(-1.6, 2.4, edge_x));

  let ray = vec3f(s, 1.0);
  var c = vec3f(0.0);
  let t_side = select(1e6, (SIDE - EYE.x) / s.x, s.x < 0.0);
  let t_up = select(select(1e6, (HIGH - EYE.y) / s.y, s.y > 0.0), -EYE.y / s.y, s.y < 0.0);
  let t = min(min(t_side, t_up), -EYE.z);
  let p = EYE + ray * t;
  let px = pixel * t;

  if (t >= -EYE.z) {
    // The painted wall.
    let side = select(1, 0, s.x < edge);
    let a = paint(p.xy, side);
    var e = lit(p, vec3f(0.0, 0.0, -1.0), light);
    // The nap of the roller shows where light rakes over it.
    let nap = noise(p.xy * 210.0) + noise(p.xy * 95.0) - 1.0;
    e *= 1.0 + nap * 0.018 * smoothstep(0.03, 0.006, px);
    e *= mix(0.74, 1.0, smoothstep(0.0, 0.34, p.x - SIDE)) * mix(0.86, 1.0, smoothstep(0.0, 0.30, p.y))
      * mix(0.90, 1.0, smoothstep(0.0, 0.30, HIGH - p.y));
    // What stands before it takes a little of the light away.
    e *= 1.0 - 0.16 * exp(-pow(length((p.xy - vec2f(CHAIR.x + 0.10, 0.42)) / vec2f(0.62, 0.62)), 4.0));
    c = a.rgb * e * (1.0 - 0.10 * a.w) + vec3f(0.035) * a.w * light.sky.a;
    let board = p.y - 0.115;
    let white = vec3f(0.80, 0.79, 0.77) * e * mix(1.0, 0.72, smoothstep(-0.016, 0.0, board));
    c = mix(c, white * (0.90 + 0.22 * thrown), inside(board, px));
  } else if (t_side <= t_up) {
    // The wall with the window, left white.
    var e = light.sky.rgb * light.sky.a * 0.60 + light.lamp * (glow(p, vec3f(1.0, 0.0, 0.0)) + 0.20);
    e *= mix(0.78, 1.0, smoothstep(0.0, 0.4, -p.z)) * mix(0.88, 1.0, smoothstep(0.0, 0.3, p.y));
    c = vec3f(0.80, 0.79, 0.765) * e * (0.80 + 0.42 * thrown);
    let q = vec2f(p.z - (PANE_Z.x + PANE_Z.y) * 0.5, p.y - (PANE_Y.x + PANE_Y.y) * 0.5);
    let half = vec2f(PANE_Z.y - PANE_Z.x, PANE_Y.y - PANE_Y.x) * 0.5;
    let wx = px * 1.6;
    let frame = vec3f(0.86, 0.85, 0.83) * e;
    c = mix(c, frame * 0.80, inside(box(q, half + 0.075, 0.01), wx));
    c = mix(c, frame * 1.12, inside(box(q, half + 0.062, 0.008), wx));
    // Outside: sky, and a hill far off.
    let day = light.sky.a;
    let dusk = smoothstep(17.0, 19.6, light.hour) * smoothstep(21.2, 20.0, light.hour);
    let high = smoothstep(-0.6, 0.7, q.y);
    var out = mix(vec3f(0.93, 0.95, 0.97), vec3f(0.52, 0.71, 0.93), high) * light.sky.rgb;
    out = mix(out, mix(vec3f(1.05, 0.62, 0.34), vec3f(0.60, 0.56, 0.74), high), dusk * 0.85);
    out *= mix(0.10, 1.0, smoothstep(0.03, 0.55, day)) / seen;
    let hill = q.y + 0.36 - 0.05 * sin(q.x * 5.0 + 0.6) - 0.10 * q.x;
    out = mix(
      out,
      mix(vec3f(0.20, 0.30, 0.20), vec3f(0.42, 0.50, 0.46), 0.45) * light.sky.rgb * mix(0.05, 0.85, day) / seen,
      inside(hill, wx),
    );
    let pane = box(vec2f(abs(q.x) - half.x * 0.5, abs(q.y) - half.y * 0.5), half * 0.5 - 0.021, 0.004);
    c = mix(c, out, inside(pane, wx));
    c = mix(c, frame * 1.18, inside(box(q + vec2f(0.0, half.y + 0.085), vec2f(half.x + 0.11, 0.022), 0.008), wx));
    c = mix(c, vec3f(0.80, 0.79, 0.77) * e * mix(1.0, 0.72, smoothstep(-0.016, 0.0, p.y - 0.115)), inside(p.y - 0.115, px));
  } else if (s.y > 0.0) {
    let e = light.sky.rgb * light.sky.a * 0.70 + light.lamp * (glow(p, vec3f(0.0, -1.0, 0.0)) + 0.20);
    c = vec3f(0.84, 0.835, 0.82) * e * (0.80 + 0.42 * thrown) * mix(0.84, 1.0, smoothstep(0.0, 0.5, -p.z))
      * mix(0.88, 1.0, smoothstep(0.0, 0.5, p.x - SIDE));
  } else {
    // Boards of oak, and a rug.
    var e = lit(p, vec3f(0.0, 1.0, 0.0), light);
    e *= mix(0.80, 1.0, smoothstep(0.0, 0.35, -p.z)) * mix(0.85, 1.0, smoothstep(0.0, 0.3, p.x - SIDE));
    let row = floor(p.z / 0.16);
    let along = p.x + hash(vec2f(row, 3.0)) * 1.7;
    let fine = smoothstep(0.02, 0.004, px);
    let grain = noise(vec2f(along * 3.0, p.z * 60.0)) - 0.5;
    var oak = vec3f(0.40, 0.255, 0.150) * (0.93 + 0.14 * hash(vec2f(row, floor(along / 1.7)))) * (1.0 + 0.10 * grain * fine);
    let gap = min(abs(fract(p.z / 0.16 + 0.5) - 0.5) * 0.16, abs(fract(along / 1.7 + 0.5) - 0.5) * 1.7);
    oak *= 1.0 - 0.30 * smoothstep(0.004 + px * 1.5, 0.0, gap) * smoothstep(0.03, 0.005, px);
    let r = length((p.xz - vec2f(0.86, -1.05)) / vec2f(1.35, 0.66)) - 1.0;
    let weave = 1.0 + 0.05 * (noise(p.xz * vec2f(60.0, 130.0)) - 0.5) * fine;
    oak = mix(oak * (1.0 - 0.25 * smoothstep(0.05, 0.0, r)), vec3f(0.60, 0.565, 0.50) * weave, inside(r * 0.66, px));
    oak = mix(oak, vec3f(0.44, 0.41, 0.36) * weave, inside(abs(r + 0.10) * 0.66 - 0.012, px));
    // Under the chair and the lamp's foot.
    e *= 1.0 - 0.62 * exp(-pow(length((p.xz - CHAIR.xz - vec2f(0.03, 0.10)) / vec2f(0.56, 0.34)), 3.0));
    e *= 1.0 - 0.45 * exp(-pow(length((p.xz - LAMP.xz) / vec2f(0.21, 0.11)), 4.0));
    c = oak * e * (0.84 + 0.30 * thrown);
    // The wall and the window on the polish.
    if (r > 0.0) { c += thrown * light.sky.rgb * light.sky.a * 0.05 * smoothstep(1.4, 0.0, -p.z); }
  }

  // The lamp.
  {
    let k = LAMP.z - EYE.z;
    let q = (EYE + ray * k).xy - vec2f(LAMP.x, 0.0);
    let w = pixel * k;
    let at = vec3f(LAMP.x, 1.0, LAMP.z);
    let e = light.sky.rgb * light.sky.a * 0.85 + light.sun * sun(vec3f(LAMP.x, q.y, LAMP.z), light.hour) * 0.8;
    let stem = min(box(q - vec2f(0.0, 0.72), vec2f(0.009, 0.72), 0.006), box(q - vec2f(0.0, 0.018), vec2f(0.15, 0.018), 0.016));
    let brass = vec3f(0.42, 0.29, 0.14) * (0.7 + 0.6 * smoothstep(0.01, -0.01, q.x + 0.002));
    c = mix(c, brass * (e + light.lamp * 0.9), inside(stem, w));
    let cloth = vec3f(0.74, 0.69, 0.60) * e * (0.84 + 0.22 * smoothstep(0.2, -0.2, q.x));
    let warm = vec3f(1.0, 0.72, 0.40) * mix(0.62, 1.30, exp(-pow((q.y - 1.52) / 0.13, 2.0)))
      * mix(0.72, 1.0, smoothstep(0.21, 0.04, abs(q.x)));
    c = mix(c, cloth + warm * uniforms.light.y / seen * 0.86, inside(shade_of_lamp(q), w));
  }

  // The chair.
  {
    let k = CHAIR.z - EYE.z;
    let q = (EYE + ray * k).xy - vec2f(CHAIR.x, 0.0);
    let w = pixel * k;
    if (abs(q.x) < 0.62 && q.y < 1.12) {
      let x = abs(q.x);
      let legs = bar(vec2f(x, q.y), vec2f(0.35, 0.24), vec2f(0.41, 0.01), 0.016);
      let e = light.sky.rgb * light.sky.a;
      let from_side = smoothstep(0.55, -0.55, q.x);
      let lamp_side = light.lamp * 1.5 * smoothstep(0.75, -0.6, q.x) * smoothstep(-0.2, 1.1, q.y);
      let ray_on = light.sun * sun(vec3f(CHAIR.x + q.x, q.y, CHAIR.z - 0.02), light.hour) * 0.75;
      let linen = vec3f(0.50, 0.465, 0.41) * (1.0 + 0.05 * (noise(q * vec2f(260.0, 260.0)) - 0.5) * smoothstep(0.008, 0.002, w));
      c = mix(c, vec3f(0.27, 0.165, 0.09) * (e * 0.8 + light.lamp + ray_on), inside(legs, w));
      // Its parts, the farthest first, each rounded away from the light.
      let back = box(q - vec2f(0.0, 0.70), vec2f(0.36, 0.33), 0.13);
      var f = mix(0.60, 0.92, from_side) * mix(0.70, 1.06, smoothstep(0.45, 1.0, q.y)) * mix(0.72, 1.0, smoothstep(0.0, -0.09, back));
      c = mix(c, linen * (e * f + lamp_side + ray_on), inside(back, w));
      let base = box(q - vec2f(0.0, 0.28), vec2f(0.44, 0.075), 0.04);
      c = mix(c, linen * (e * mix(0.42, 0.62, from_side) + lamp_side * 0.5 + ray_on * 0.8), inside(base, w));
      let seat = box(q - vec2f(0.0, 0.425), vec2f(0.345, 0.085), 0.06);
      f = mix(0.66, 0.98, from_side) * mix(0.62, 1.12, smoothstep(0.36, 0.50, q.y));
      c = mix(c, c * 0.62, inside(seat - 0.018, 0.018));
      c = mix(c, linen * (e * f + lamp_side + ray_on), inside(seat, w));
      let arm = box(vec2f(x - 0.42, q.y - 0.42), vec2f(0.085, 0.20), 0.08);
      f = mix(0.62, 1.0, from_side) * mix(0.66, 1.14, smoothstep(0.34, 0.62, q.y)) * mix(0.80, 1.0, smoothstep(0.0, -0.05, arm));
      c = mix(c, c * 0.70, inside(arm - 0.014, 0.014));
      c = mix(c, linen * (e * f + lamp_side + ray_on), inside(arm, w));
    }
  }

  c *= seen;
  // Unchanged up to the brightest paint, then easing into white.
  let over = max(c - 0.80, vec3f(0.0));
  c = select(c, 0.80 + 0.20 * (1.0 - exp(-over / 0.20)), c > vec3f(0.80));
  return vec4f(screen(c) + (hash(uv * 913.7) - 0.5) / 255.0, 1.0);
}
`;

const THEMES = {
  light: { panel: "#f8f8f7", card: "#ffffff", ink: "#222222", quiet: "#636363", soft: "#e9e9e8", press: "#dededd", line: "#cfcfce", on: "#ffffff" },
  dark: { panel: "#1b1b1b", card: "#262626", ink: "#f0f0ef", quiet: "#ababaa", soft: "#303030", press: "#3c3c3c", line: "#4a4a4a", on: "#1b1b1b" },
};
type Theme = (typeof THEMES)["light"];
const FOCUS = (theme: Theme) => ({ outlineStyle: "solid", outlineWidth: 2, outlineColor: theme.ink, outlineOffset: 3 }) as const;

type Four = [number, number, number, number];
const four = (color: string): Four => [
  parseInt(color.slice(1, 3), 16) / 255,
  parseInt(color.slice(3, 5), 16) / 255,
  parseInt(color.slice(5, 7), 16) / 255,
  1,
];

/** A coat of paint: where on the wall it was begun, and how far it is rolled on. */
type Coat = { color: Four; begun: [number, number, number]; rolled: AnimatedValue | number };
const coat = (paint: number): Coat => ({ color: four(PAINTS[paint].color), begun: [0, 1.3, 0], rolled: 1 });
// The shader shows a side's last four coats; a new one goes over those still wet.
const COATS = 4;

/** What is chosen: the two paints with their coats, the light and the wall. */
function createWall() {
  return {
    chosen: signal<[number, number]>([7, 3]),
    coats: signal<[Coat[], Coat[]]>([[coat(7)], [coat(3)]]),
    side: signal<0 | 1>(0),
    hour: signal(18),
    lamp: signal(false),
    share: signal(0.36),
    size: signal({ wide: 4.2, high: 2.6 }),
    basket: signal<string | null>(null),
  };
}

function Measure(props: { label: string; value: number; least: number; most: number; theme: Theme; onChange: (value: number) => void }) {
  const { theme } = props;
  const step = (by: number) => props.onChange(Math.round(Math.min(props.most, Math.max(props.least, props.value + by)) * 10) / 10);
  const knob = (text: string, name: string, by: number, off: boolean) => (
    <Button
      accessibilityLabel={`${props.label} ${name}`}
      disabled={off}
      onPress={() => step(by)}
      hitSlop={6}
      style={{
        width: 32,
        height: 32,
        borderRadius: 16,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: theme.soft,
        opacity: off ? 0.4 : 1,
        transitionProperty: "transform, colors",
        transitionDuration: 120,
      }}
      hoverStyle={{ backgroundColor: theme.press }}
      activeStyle={{ scale: 0.97 }}
      focusVisibleStyle={FOCUS(theme)}
    >
      <Text style={{ fontSize: 18, lineHeight: 22, fontWeight: "500", color: theme.ink }}>{text}</Text>
    </Button>
  );
  return (
    <View role="group" accessibilityLabel={props.label} style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
      {knob("−", "less", -0.2, props.value <= props.least)}
      <Text
        style={{
          width: 48,
          textAlign: "center",
          fontSize: 15,
          lineHeight: 20,
          fontWeight: "600",
          color: theme.ink,
          fontVariant: ["tabular-nums"],
        }}
      >{`${props.value.toFixed(1)} m`}</Text>
      {knob("+", "more", 0.2, props.value >= props.most)}
    </View>
  );
}

function Shop(props: { width: number; height: number; theme: Theme; state: ReturnType<typeof createWall> }) {
  const { width: W, height: H, theme } = props;
  const { chosen, coats, side, hour, lamp, share, size, basket } = props.state;
  const wide = W >= 720;
  const need = 404;
  const panelWidth = wide ? Math.min(440, W * 0.48) : W;
  const sceneWidth = wide ? W - panelWidth : W;
  const sceneHeight = wide ? H : Math.max(200, Math.min(W * 0.98, H - need));
  const panelHeight = wide ? H : H - sceneHeight;
  const pad = wide ? 28 : 16;
  const inner = panelWidth - pad * 2;
  const tight = inner < 320;
  const wall = wallOf(sceneWidth, sceneHeight);

  // The line between the paints. At either end one of them has the whole wall.
  const from = wall.left;
  const to = sceneWidth - 24;
  const edge = createAnimatedValue(from + share() * (to - from));
  const ends = { extrapolate: "clamp" } as const;
  const handle = edge.interpolate({ inputRange: [from, to], outputRange: [from, to], ...ends });
  const meet = edge.interpolate({ inputRange: [from, to - 30, to], outputRange: [from, to - 30, sceneWidth + 4], ...ends });
  let held = 0;
  const cut = (x: number) => share.set(Math.min(1, Math.max(0, (x - from) / (to - from))));
  const push = (next: number) => {
    const value = Math.min(1, Math.max(0, next));
    share.set(value);
    const x = from + value * (to - from);
    if (reduceMotion()) edge.set(x);
    else edge.spring(x, { stiffness: 320, damping: 36 });
  };

  // The day.
  const track = inner - 28;
  const sun = createAnimatedValue(((hour() - FIRST) / (LAST - FIRST)) * track);
  const time = sun.interpolate({ inputRange: [0, track], outputRange: [FIRST, LAST], ...ends });
  const thumb = sun.interpolate({ inputRange: [0, track], outputRange: [0, track], ...ends });
  const read = (x: number) => {
    const next = Math.round((FIRST + (Math.min(track, Math.max(0, x)) / track) * (LAST - FIRST)) * 4) / 4;
    if (next !== hour()) hour.set(next);
  };
  const toHour = (next: number) => {
    hour.set(Math.min(LAST, Math.max(FIRST, next)));
    const x = ((hour() - FIRST) / (LAST - FIRST)) * track;
    if (reduceMotion()) sun.set(x);
    else sun.spring(x, { stiffness: 320, damping: 36 });
  };
  const lit = createAnimatedValue(lamp() ? 1 : 0);
  const turn = () => {
    lamp.set(!lamp());
    if (reduceMotion()) lit.set(lamp() ? 1 : 0);
    else lit.timing(lamp() ? 1 : 0, { duration: 220, easing: "easeOut" });
  };

  // Paint goes on from the last place touched on its side of the wall.
  const touched: [[number, number], [number, number]] = [
    wall.at(from + 60, (wall.top + wall.bottom) / 2),
    wall.at(to - 60, (wall.top + wall.bottom) / 2),
  ];
  // How many strokes of the roller it is to the far end of its side.
  const strokes = (at: 0 | 1) => {
    const meets = from + share() * (to - from);
    const [x] = touched[at];
    const [first] = wall.at(at ? meets : from, 0);
    const [last] = wall.at(at ? sceneWidth : meets, 0);
    return Math.ceil(Math.max(x - first, last - x, 0) / 0.26) + 1;
  };
  const roll = (paint: number) => {
    const at = side();
    if (chosen()[at] === paint) return;
    const next: [number, number] = [...chosen()];
    next[at] = paint;
    chosen.set(next);
    basket.set(null);
    const rolled = createAnimatedValue(reduceMotion() ? 1 : 0);
    const all: [Coat[], Coat[]] = [...coats()];
    const fresh: Coat = { color: four(PAINTS[paint].color), begun: [...touched[at], strokes(at)], rolled };
    all[at] = [...all[at], fresh].slice(-COATS);
    coats.set(all);
    if (!reduceMotion()) rolled.timing(1, { duration: 260 + 45 * fresh.begun[2], easing: "linear" });
  };

  const paintOf = (at: 0 | 1) => PAINTS[chosen()[at]];
  const stack = (at: 0 | 1) => Array.from({ length: COATS }, (_, i) => coats()[at][i] ?? { ...coats()[at][0], rolled: 0 });
  const uniforms = () => {
    const all = [...stack(0), ...stack(1)];
    const pair = (i: number) => [all[i].rolled, all[i + 1].rolled] as [number, number];
    return {
      paint: all.map(({ color }) => color),
      begun: all.map(({ begun }): Four => [...begun, 0]),
      rolled_a: pair(0),
      rolled_b: pair(2),
      rolled_c: pair(4),
      rolled_d: pair(6),
      light: [time, lit] as [typeof time, typeof lit],
      edge: meet,
    };
  };

  const litres = () => litresFor(size().wide, size().high);
  const resize = (next: Partial<{ wide: number; high: number }>) => {
    size.set({ ...size(), ...next });
    basket.set(null);
  };
  let panning = false;

  const Card = (card: { at: 0 | 1 }) => (
    <Button
      role="radio"
      accessibilityLabel={`${card.at ? "Right" : "Left"} side: ${paintOf(card.at).name}`}
      accessibilityState={{ checked: side() === card.at }}
      onPress={() => side.set(card.at)}
      style={{
        flex: 1,
        height: 60,
        borderRadius: 14,
        flexDirection: "row",
        alignItems: "center",
        gap: tight ? 7 : 10,
        paddingLeft: tight ? 6 : 9,
        paddingRight: 4,
        backgroundColor: theme.card,
        borderWidth: 2,
        borderColor: side() === card.at ? theme.ink : theme.soft,
        transitionProperty: "transform, colors",
        transitionDuration: 120,
      }}
      activeStyle={{ scale: 0.97 }}
      focusVisibleStyle={FOCUS(theme)}
    >
      <View style={{ width: tight ? 26 : 40, height: 40, borderRadius: 8, backgroundColor: paintOf(card.at).color }} />
      <View style={{ flex: 1 }}>
        <Text style={{ numberOfLines: 1, fontSize: tight ? 13 : 15, lineHeight: 20, fontWeight: "600", color: theme.ink }}>
          {paintOf(card.at).name}
        </Text>
        <Text
          style={{ numberOfLines: 1, fontSize: 13, lineHeight: 17, color: theme.quiet }}
        >{`No. ${paintOf(card.at).code}, ${card.at ? "right" : "left"}`}</Text>
      </View>
    </Button>
  );

  const Panel = () => (
    <View
      style={{
        width: panelWidth,
        minHeight: panelHeight,
        paddingLeft: pad,
        paddingRight: pad,
        paddingTop: wide ? 28 : 14,
        paddingBottom: wide ? 28 : 16,
        justifyContent: wide && H > 620 ? "center" : "space-between",
        gap: wide && H > 620 ? 26 : 10,
      }}
    >
      <View role="radiogroup" accessibilityLabel="Side of the wall" style={{ flexDirection: "row", gap: 10 }}>
        <Card at={0} />
        <Card at={1} />
      </View>

      <View role="radiogroup" accessibilityLabel="Paints" style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        {PAINTS.map((paint, i) => {
          const on = () => chosen()[side()] === i;
          return (
            <Button
              role="radio"
              accessibilityLabel={paint.name}
              accessibilityState={{ checked: on() }}
              onPress={() => roll(i)}
              style={{
                width: Math.floor((inner - 40) / 6),
                height: 44,
                borderRadius: 9,
                backgroundColor: paint.color,
                borderWidth: 1,
                borderColor: "rgba(128,128,128,0.28)",
                outlineStyle: "solid",
                outlineWidth: on() ? 2 : 0,
                outlineColor: theme.ink,
                outlineOffset: 2,
                transitionProperty: "transform",
                transitionDuration: 120,
              }}
              activeStyle={{ scale: 0.95 }}
              focusVisibleStyle={{ ...FOCUS(theme), outlineWidth: 3 }}
            />
          );
        })}
      </View>

      <View style={{ gap: 2 }}>
        <View style={{ height: 40, flexDirection: "row", alignItems: "center", gap: 10 }}>
          <Text style={{ width: 54, fontSize: 18, lineHeight: 24, fontWeight: "600", color: theme.ink, fontVariant: ["tabular-nums"] }}>
            {clock(hour())}
          </Text>
          <Text style={{ flex: 1, numberOfLines: 1, fontSize: 14, lineHeight: 20, color: theme.quiet }}>{lightAt(hour(), lamp())}</Text>
          <Button
            role="switch"
            accessibilityLabel="Lamp"
            accessibilityState={{ checked: lamp() }}
            onPress={turn}
            style={{
              height: 36,
              borderRadius: 18,
              flexDirection: "row",
              alignItems: "center",
              gap: 7,
              paddingLeft: 12,
              paddingRight: 14,
              backgroundColor: lamp() ? theme.ink : theme.soft,
              transitionProperty: "transform, colors",
              transitionDuration: 160,
            }}
            activeStyle={{ scale: 0.97 }}
            focusVisibleStyle={FOCUS(theme)}
          >
            <View
              style={{
                width: 10,
                height: 10,
                borderRadius: 5,
                backgroundColor: lamp() ? "#f2b45c" : "transparent",
                borderWidth: lamp() ? 0 : 2,
                borderColor: theme.quiet,
              }}
            />
            <Text style={{ fontSize: 14, lineHeight: 18, fontWeight: "600", color: lamp() ? theme.on : theme.ink }}>
              {lamp() ? "Lamp on" : "Lamp off"}
            </Text>
          </Button>
        </View>
        <View
          role="adjustable"
          accessibilityLabel="Time of day"
          accessibilityValue={{ min: FIRST, max: LAST, now: hour(), text: `${clock(hour())}, ${lightAt(hour(), lamp())}` }}
          accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
          onAccessibilityAction={({ actionName }) => toHour(hour() + (actionName === "increment" ? 0.5 : -0.5))}
          focusable
          onKeyDown={({ key }) => {
            const next = {
              ArrowRight: hour() + 0.5,
              ArrowUp: hour() + 0.5,
              ArrowLeft: hour() - 0.5,
              ArrowDown: hour() - 0.5,
              Home: FIRST,
              End: LAST,
            }[key];
            if (next !== undefined) toHour(next);
          }}
          pan={{ x: sun }}
          panActivation={{ activeOffsetX: 1, failOffsetY: 14 }}
          onTouchStart={(e) => {
            sun.set(Math.min(track, Math.max(0, e.locationX - 14)));
            read(e.locationX - 14);
          }}
          onTouchMove={(e) => panning && read(e.locationX - 14)}
          onPanStart={() => {
            panning = true;
          }}
          onPanEnd={() => {
            panning = false;
          }}
          style={{ width: inner, height: 40, borderRadius: 12, cursor: "pointer" }}
          focusVisibleStyle={{ ...FOCUS(theme), outlineOffset: 0 }}
        >
          <View
            style={{
              position: "absolute",
              left: 14,
              top: 18,
              width: track,
              height: 4,
              borderRadius: 2,
              backgroundColor: theme.line,
              pointerEvents: "none",
            }}
          />
          <View
            style={{
              position: "absolute",
              left: 0,
              top: 6,
              width: 28,
              height: 28,
              borderRadius: 14,
              borderWidth: 3,
              borderColor: theme.panel,
              backgroundColor: theme.ink,
              translate: [thumb, 0],
              pointerEvents: "none",
            }}
          />
        </View>
      </View>

      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
        <Measure label="Wall width" value={size().wide} least={1.2} most={9} theme={theme} onChange={(wide) => resize({ wide })} />
        <Text accessibilityElementsHidden style={{ fontSize: 14, lineHeight: 20, color: theme.quiet }}>by</Text>
        <Measure label="Wall height" value={size().high} least={2} most={4} theme={theme} onChange={(high) => resize({ high })} />
        <Text
          accessibilityLiveRegion="polite"
          style={{ flexGrow: 1, textAlign: "right", fontSize: 14, lineHeight: 20, color: theme.quiet, fontVariant: ["tabular-nums"] }}
        >{`Needs ${litres().toFixed(1)} l`}</Text>
      </View>

      <Button
        onPress={() => basket.set(basket() ? null : paintOf(side()).name)}
        style={{
          height: 48,
          borderRadius: 14,
          alignItems: "center",
          justifyContent: "center",
          backgroundColor: basket() ? theme.soft : theme.ink,
          transitionProperty: "transform, colors",
          transitionDuration: 140,
        }}
        hoverStyle={{ opacity: 0.9 }}
        activeStyle={{ scale: 0.97 }}
        focusVisibleStyle={FOCUS(theme)}
      >
        <Text
          style={{ fontSize: 16, lineHeight: 22, fontWeight: "600", color: basket() ? theme.ink : theme.on, fontVariant: ["tabular-nums"] }}
        >
          {basket() ? `${basket()} is in the basket. Undo` : `Add ${tinsFor(litres())} of ${paintOf(side()).name}`}
        </Text>
      </Button>
    </View>
  );

  return (
    <View style={{ width: W, height: H, backgroundColor: theme.panel }}>
      <View
        onTouchStart={(e) => {
          if (e.locationX < from) return;
          const at = e.locationX < from + share() * (to - from) ? 0 : 1;
          touched[at] = wall.at(e.locationX, Math.min(wall.bottom, Math.max(wall.top, e.locationY)));
          if (side() !== at) side.set(at);
        }}
        style={{
          position: "absolute",
          left: 0,
          top: 0,
          width: sceneWidth,
          height: sceneHeight,
          overflow: "hidden",
          backgroundColor: "#a9a49c",
        }}
      >
        <Shader
          source={ROOM}
          paused
          uniforms={uniforms()}
          role="image"
          accessibilityLabel={`A room at ${clock(hour())}, painted ${paintOf(0).name} on the left and ${paintOf(1).name} on the right`}
          style={{ position: "absolute", left: 0, top: 0, width: sceneWidth, height: sceneHeight, pointerEvents: "none" }}
        />
        <View
          role="adjustable"
          accessibilityLabel="Where the two paints meet"
          accessibilityValue={{
            min: 0,
            max: 100,
            now: Math.round(share() * 100),
            text: `${paintOf(0).name} on ${Math.round(share() * 100)} percent of the wall`,
          }}
          accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
          onAccessibilityAction={({ actionName }) => push(share() + (actionName === "increment" ? 0.1 : -0.1))}
          focusable
          onKeyDown={({ key }) => {
            const next = { ArrowRight: share() + 0.05, ArrowLeft: share() - 0.05, Home: 0, End: 1 }[key];
            if (next !== undefined) push(next);
          }}
          pan={{ x: edge }}
          panActivation={{ activeOffsetX: 1, failOffsetY: 14 }}
          onTouchStart={(e) => {
            e.stopPropagation();
            held = e.pageX - (from + share() * (to - from));
          }}
          onTouchMove={(e) => cut(e.pageX - held)}
          onPanEnd={() => push(share())}
          style={{
            position: "absolute",
            left: -24,
            top: wall.top,
            width: 48,
            height: wall.bottom - wall.top,
            borderRadius: 24,
            alignItems: "center",
            cursor: "ew-resize",
            translate: [handle, 0],
          }}
          focusVisibleStyle={{ outlineStyle: "solid", outlineWidth: 2, outlineColor: "#ffffff", outlineOffset: 0 }}
        >
          <View
            style={{
              position: "absolute",
              left: 8,
              bottom: 14,
              width: 32,
              height: 32,
              borderRadius: 16,
              backgroundColor: "#ffffff",
              boxShadow: "0 1px 5px rgba(0,0,0,0.3)",
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "center",
              gap: 4,
              pointerEvents: "none",
            }}
          >
            <View style={{ width: 2, height: 12, borderRadius: 1, backgroundColor: "#555555" }} />
            <View style={{ width: 2, height: 12, borderRadius: 1, backgroundColor: "#555555" }} />
          </View>
        </View>
      </View>

      <View style={{ position: "absolute", right: 0, bottom: 0, width: panelWidth, height: panelHeight }}>
        <If when={panelHeight < need} else={<Panel />}>
          <Scroll style={{ flex: 1 }}>
            <Panel />
          </Scroll>
        </If>
      </View>
    </View>
  );
}

function App() {
  // Made here, not in `Shop`, which is laid out anew with the window.
  const state = createWall();
  return (
    <Each of={[windowSize()]} key={(size) => `${size.width}x${size.height}`}>
      {(size) => (
        <Shop state={state} width={size().width} height={size().height} theme={THEMES[colorScheme() === "dark" ? "dark" : "light"]} />
      )}
    </Each>
  );
}

mount(App);
