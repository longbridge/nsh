// A journey by train. The land outside is one shader that knows the whole line:
// the finger on the line below writes one animated value, and the window shows the
// place it points at. Left alone it is where the train is, rolling on slowly.
//
// What to take: LAND draws the view of any place on the line from one number,
// `place`. `Journey` is the line with its finger and keys; put your own stops
// in `STOPS`.
import { cleanup, colorScheme, createAnimatedValue, mount, reduceMotion, Shader, signal, Text, View, windowSize } from "nsh";
import { Button } from "nsh/base";

type Stop = { name: string; due: number; note?: string; brief?: string };
const at = (hour: number, minute: number) => hour * 60 + minute;

// The line, stop by stop, and when the train is due there.
const STOPS: Stop[] = [
  { name: "Millbrook", due: at(16, 12) },
  { name: "Linden Cross", due: at(16, 31) },
  { name: "Long Meadow", due: at(16, 50) },
  { name: "Eastbay", due: at(17, 10) },
  { name: "Cliff Halt", due: at(17, 34) },
  { name: "Fernley", due: at(17, 56), note: "Change for Northgate: 18:14, platform 3", brief: "Change 18:14" },
  { name: "Port Alder", due: at(18, 26), note: "Last stop" },
];
const LAST = STOPS.length - 1;
/** Where the train is, in stops from the first. */
const HERE = 1.45;
// A slow stretch, and the minutes it costs from then on.
const SLOW = { from: 4, to: 5, minutes: 6 };
// What to look out for, along the line.
const SIGHTS = [
  { from: 0.35, to: 2.7, text: "Fields and farms" },
  { from: 2.7, to: 3.12, text: "Eastbay, then the sea" },
  { from: 3.12, to: 4.4, text: "Sea on the left" },
  { from: 4.4, to: 5.4, text: "Fernley woods" },
  { from: 5.4, to: 9, text: "Port Alder at dusk" },
];

const clock = (minutes: number) => `${Math.floor(minutes / 60)}:${String(Math.round(minutes) % 60).padStart(2, "0")}`;
/** The minutes the train is late at a place on the line. */
const lateAt = (place: number) => Math.round(SLOW.minutes * Math.min(1, Math.max(0, (place - SLOW.from) / (SLOW.to - SLOW.from))));
const timeAt = (place: number) => {
  const i = Math.min(LAST - 1, Math.floor(place));
  return STOPS[i].due + (STOPS[i + 1].due - STOPS[i].due) * (place - i) + lateAt(place);
};
const sightAt = (place: number) => SIGHTS.find(({ to }) => place < to)?.text ?? "";
const nearest = (place: number) => {
  const stop = Math.round(place);
  if (Math.abs(place - stop) < 0.13) return STOPS[stop].name;
  return `${STOPS[Math.floor(place)].name} to ${STOPS[Math.floor(place) + 1].name}`;
};

const LAND = /* wgsl */ `
struct Uniforms {
  // Where on the line one looks, in stops from the first.
  place: f32,
  // How far the train has rolled on since.
  roll: f32,
  // The window in the wall: its middle and half its size, in points.
  pane: vec4f,
}

// The ground is a plane under the window. A point of it at depth 1 is at the
// window's foot, and everything passes as slowly as it is far.
const HORIZON = 0.50;
const FOOT = 0.50;
const PER_STOP = 2.2;

fn hash(p: vec2f) -> f32 { return fract(sin(dot(p, vec2f(127.1, 311.7))) * 43758.5453); }
fn noise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let u = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), u.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), u.x), u.y);
}
fn wave(x: f32, seed: f32) -> f32 { return noise(vec2f(x, seed)) * 0.62 + noise(vec2f(x * 2.3, seed + 7.0)) * 0.27 + noise(vec2f(x * 5.1, seed + 13.0)) * 0.11; }
fn inside(d: f32, px: f32) -> f32 { return smoothstep(px, -px, d); }
fn box(p: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p) - half + r;
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
fn band(u: f32, a: f32, b: f32, soft: f32) -> f32 { return smoothstep(a - soft, a + soft, u) * smoothstep(b + soft, b - soft, u); }

// What the land is like along the line.
fn town(u: f32) -> f32 { return max(band(u, -1.0, 0.35, 0.25), band(u, 2.72, 3.12, 0.16)); }
fn city(u: f32) -> f32 { return smoothstep(5.35, 5.85, u); }
fn woods(u: f32) -> f32 { return max(band(u, 4.55, 5.45, 0.20), 0.30 * band(u, 0.4, 2.7, 0.2)); }
fn sea(u: f32) -> f32 { return smoothstep(2.95, 3.30, u) * smoothstep(4.58, 4.24, u); }

struct Air { top: vec3f, low: vec3f, sun: vec3f, haze: vec3f, lit: vec3f, shade: vec3f, height: f32, dusk: f32 }
fn air(u: f32) -> Air {
  let gold = smoothstep(1.2, 4.2, u);
  let dusk = smoothstep(4.5, 6.0, u);
  var a: Air;
  a.top = mix(mix(vec3f(0.42, 0.63, 0.84), vec3f(0.45, 0.58, 0.76), gold), vec3f(0.20, 0.25, 0.42), dusk);
  a.low = mix(mix(vec3f(0.86, 0.91, 0.93), vec3f(0.98, 0.84, 0.66), gold), vec3f(0.90, 0.58, 0.46), dusk);
  a.sun = mix(mix(vec3f(1.0, 0.98, 0.90), vec3f(1.0, 0.88, 0.62), gold), vec3f(1.0, 0.62, 0.38), dusk);
  a.haze = mix(mix(vec3f(0.76, 0.84, 0.88), vec3f(0.88, 0.78, 0.68), gold), vec3f(0.55, 0.43, 0.47), dusk);
  a.lit = mix(mix(vec3f(1.0, 0.99, 0.94), vec3f(1.06, 0.93, 0.74), gold), vec3f(0.66, 0.50, 0.48), dusk);
  a.shade = mix(mix(vec3f(0.60, 0.68, 0.76), vec3f(0.60, 0.58, 0.62), gold), vec3f(0.28, 0.27, 0.38), dusk);
  a.height = mix(0.44, -0.035, smoothstep(0.0, 5.6, u));
  a.dusk = dusk;
  return a;
}

fn field(p: vec2f, u: f32, px: f32) -> vec3f {
  // Fields of their own colour, a hedge's shadow between them.
  let row = floor(p.y * 0.62);
  let slant = p.x + p.y * 0.35 * (hash(vec2f(row, 5.0)) - 0.5);
  let size = 1.9 + 1.6 * hash(vec2f(row, 1.0));
  let at = slant / size + hash(vec2f(row, 2.0));
  let cell = vec2f(floor(at), row);
  let k = hash(cell);
  var c = mix(vec3f(0.44, 0.55, 0.28), vec3f(0.60, 0.62, 0.31), smoothstep(0.15, 0.5, k));
  c = mix(c, vec3f(0.79, 0.67, 0.37), smoothstep(0.58, 0.70, k));
  c = mix(c, vec3f(0.56, 0.42, 0.29), smoothstep(0.86, 0.90, k));
  c *= 0.95 + 0.10 * noise(p * vec2f(1.4, 3.0));
  let lines = 0.5 + 0.5 * sin((slant + p.y * 1.5) * 42.0);
  c *= 1.0 - 0.09 * lines * smoothstep(0.05, 0.012, px) * step(0.5, hash(cell + 3.0));
  let side = min(fract(at), 1.0 - fract(at)) * size;
  let end = min(fract(p.y * 0.62), 1.0 - fract(p.y * 0.62)) / 0.62;
  c = mix(c, vec3f(0.25, 0.34, 0.20), 0.75 * smoothstep(0.07 + px, 0.02, min(side, end * 0.8)));
  return mix(c, vec3f(0.33, 0.42, 0.25), 0.7 * woods(u));
}

// A tree standing at the origin, one unit high: how far outside it a point is, and
// how much of the sun its leaves there have.
fn tree(p: vec2f, k: f32, fir: f32, from_sun: f32) -> vec2f {
  if (hash(vec2f(k, 4.0)) < fir) {
    let tier = fract(p.y * 4.0);
    let wide = 0.24 * (1.0 - p.y) + 0.035 * (1.0 - tier);
    return vec2f(
      max(abs(p.x) - wide * step(0.08, p.y) - 0.018, max(p.y - 1.0, -p.y)) * 0.8,
      0.40 + 0.5 * smoothstep(-0.12, 0.12, p.x * from_sun) + 0.12 * tier,
    );
  }
  var d = max(abs(p.x) - 0.022, max(p.y - 0.5, -p.y));
  var light = 0.3;
  for (var i = 0; i < 5; i++) {
    let f = f32(i);
    let at = vec2f((hash(vec2f(k, f + 10.0)) - 0.5) * 0.42, 0.42 + 0.36 * hash(vec2f(k, f + 20.0)));
    let r = 0.15 + 0.075 * hash(vec2f(k, f + 30.0));
    let e = length(p - at) - r;
    if (e < 0.0 || e < d) { light = max(light * step(e, 0.0), 0.5 + 0.5 * dot((p - at) / r, normalize(vec2f(from_sun, 0.9)))); }
    d = min(d, e);
  }
  return vec2f(d, light);
}

struct Mark { color: vec3f, on: f32 }

fn house(p: vec2f, k: f32, tall: f32, a: Air, px: f32) -> Mark {
  let big = smoothstep(0.3, 0.7, tall);
  let half = mix(0.24 + 0.10 * hash(vec2f(k, 1.0)), 0.25 + 0.12 * hash(vec2f(k, 1.0)), big);
  let high = mix(0.26 + 0.10 * hash(vec2f(k, 2.0)), 0.55 + 1.25 * hash(vec2f(k, 2.0)), big);
  let roof = mix(0.20, 0.0, step(0.5, big));
  let wall = max(abs(p.x) - half, max(p.y - high, -p.y));
  let top = max(max(p.y - high - roof * (1.0 - abs(p.x) / (half + 0.03)), high - p.y), abs(p.x) - half - 0.03);
  var m: Mark;
  let plaster = mix(
    mix(vec3f(0.90, 0.84, 0.74), vec3f(0.76, 0.56, 0.44), step(0.55, hash(vec2f(k, 6.0)))),
    mix(vec3f(0.60, 0.60, 0.64), vec3f(0.70, 0.61, 0.56), hash(vec2f(k, 6.0))),
    big,
  );
  m.color = plaster * mix(a.shade, a.lit, 0.72 - 0.35 * step(half * 0.35, p.x));
  let grid = vec2f(p.x / 0.115, (p.y - 0.03) / 0.135);
  let pane = max(abs(fract(grid.x) - 0.5) - 0.24, abs(fract(grid.y) - 0.5) - 0.28);
  let lamp = step(mix(1.1, 0.42, a.dusk), hash(floor(grid) + k * 17.0));
  let window = inside(pane, px * 9.0) * step(abs(p.x), half - 0.05) * step(p.y, high - 0.05) * step(0.06, p.y) * smoothstep(0.05, 0.02, px);
  m.color = mix(m.color, mix(vec3f(0.30, 0.34, 0.40) * mix(a.shade, a.lit, 0.5), vec3f(1.0, 0.80, 0.48), lamp), window * 0.9);
  if (roof > 0.0) { m.color = mix(m.color, mix(vec3f(0.60, 0.31, 0.24), vec3f(0.36, 0.35, 0.40), step(0.6, hash(vec2f(k, 8.0)))) * mix(a.shade, a.lit, 0.65), inside(top, px)); }
  m.on = inside(select(wall, min(wall, top), roof > 0.0), px);
  return m;
}

// How near the water comes.
fn shore_near(u: f32) -> f32 { return mix(60.0, 2.5, pow(sea(u), 0.42)); }

fn land(s: vec2f, pixel: f32) -> vec3f {
  let u = uniforms.place;
  let a = air(u);
  let gone = u * PER_STOP + uniforms.roll;
  let up = HORIZON - s.y;
  let sun = vec2f(0.24 - 0.05 * u, a.height);

  // The sky.
  var c = mix(a.low, a.top, smoothstep(-0.02, 0.52, up));
  let off = length((vec2f(s.x, up) - sun) * vec2f(1.0, 1.15));
  c += a.sun * (0.17 * exp(-off / 0.13) + 0.07 * exp(-off / 0.45)) * (1.0 - 0.30 * a.dusk);
  c = min(c, vec3f(1.0));
  c = mix(c, mix(a.sun, vec3f(1.0, 0.98, 0.92), 0.55), inside(off - 0.036, 0.004));
  let drift = vec2f((s.x + gone * 0.035) * 1.5, up * 7.5);
  let cloud = smoothstep(0.50, 0.80, noise(drift + 3.0) * 0.6 + noise(drift * vec2f(2.2, 2.0) + 9.0) * 0.4) * band(up, 0.14, 0.46, 0.07);
  c = mix(c, mix(a.low, vec3f(1.0, 0.98, 0.95), 0.55 * (1.0 - a.dusk)), cloud * 0.55);

  // Hills far off, two ranges.
  for (var i = 0; i < 2; i++) {
    let f = f32(i);
    let deep = mix(34.0, 17.0, f);
    let here = u + s.x * 0.45;
    let rise = mix(mix(0.085, 0.045, f), mix(0.25, 0.17, f), smoothstep(4.3, 5.1, here)) * (1.0 - sea(here)) * (1.0 - 0.45 * city(here));
    let line = rise * (0.25 + 0.95 * wave((s.x * deep + gone) * 0.105 * mix(1.0, 1.25, f), 3.0 + f * 11.0));
    let tone = mix(vec3f(0.33, 0.43, 0.42), a.haze, mix(0.80, 0.56, f)) * mix(vec3f(1.0), a.lit, 0.4);
    c = mix(c, mix(tone, a.haze, smoothstep(line, 0.0, up) * 0.45), inside(up - line, pixel) * smoothstep(0.001, 0.006, line));
  }

  // The ground, and the sea from the shore on.
  let here = u + s.x * 0.30;
  let shore_at = shore_near(here);
  if (up < 0.0) {
    let depth = FOOT / max(-up, 0.0005);
    let p = vec2f(s.x * depth + gone, depth);
    let px = pixel * depth;
    let near = exp(-depth / 13.0);
    var ground = field(p, here, px * max(depth * 0.35, 1.0));
    ground = mix(ground, vec3f(0.50, 0.48, 0.44), 0.55 * max(city(here), 0.6 * town(here)));
    // A cloud's shadow, wide and soft.
    ground *= mix(a.shade, a.lit, 0.60 + 0.40 * smoothstep(0.30, 0.65, noise(p * vec2f(0.12, 0.20) + 4.0)));
    // The bank beside the rails.
    let bank = 1.42 + 0.16 * noise(vec2f(p.x * 1.6, 2.0));
    let grass = mix(vec3f(0.36, 0.46, 0.24), vec3f(0.52, 0.55, 0.30), noise(p * vec2f(5.0, 9.0)) * 0.7 + 0.3 * noise(p * vec2f(6.0, 90.0)))
      * mix(a.shade, a.lit, 0.55);
    ground = mix(ground, grass, smoothstep(bank + 0.10, bank - 0.10, depth));
    let wash = 0.14 * (noise(vec2f(p.x * 0.7, 1.0)) - 0.5) + 0.05 * (noise(vec2f(p.x * 2.6, 5.0)) - 0.5);
    let shore = shore_at * (1.0 + wash);
    let wet = smoothstep(shore - 0.02 * shore, shore + 0.02 * shore, depth);
    let sand = vec3f(0.86, 0.76, 0.58) * mix(a.shade, a.lit, 0.8);
    ground = mix(ground, sand, smoothstep(shore * 0.74, shore * 0.80, depth) * smoothstep(0.02, 0.35, sea(here)));
    ground = mix(a.haze, ground, clamp(near + 0.12, 0.0, 1.0));
    // Water: the sky in it, the sun's road, and foam where it meets the sand.
    let far = smoothstep(2.0, 26.0, depth);
    var water = mix(vec3f(0.16, 0.38, 0.46), vec3f(0.27, 0.47, 0.58), far) * mix(a.shade, a.lit, 0.75);
    water = mix(water, a.low, 0.20 + 0.36 * far);
    let ripple = noise(vec2f(p.x * 1.1, depth * 3.1)) * 0.6 + noise(vec2f(p.x * 2.7 + 3.0, depth * 6.7)) * 0.4;
    let fine = smoothstep(16.0, 4.0, depth);
    water *= 1.0 + (ripple - 0.5) * 0.16 * fine;
    let road = exp(-pow((s.x - sun.x) / (0.035 + 0.20 * -up), 2.0));
    water = mix(water, a.sun, road * mix(0.62, smoothstep(0.46, 0.62, ripple), 0.75 * fine) * 0.85);
    let foam = exp(-pow((depth / shore - 1.04 - 0.02 * noise(vec2f(p.x * 3.0, 8.0))) / 0.016, 2.0))
      + 0.5 * exp(-pow((depth / shore - 1.13) / 0.012, 2.0)) * smoothstep(0.4, 0.6, noise(vec2f(p.x * 1.6, 6.0)));
    water = mix(water, vec3f(0.99, 0.97, 0.93) * mix(a.shade, a.lit, 0.9), clamp(foam, 0.0, 1.0) * 0.85);
    c = mix(ground, water, wet * smoothstep(0.0, 0.03, sea(here)));
  }

  // A headland and two sails.
  {
    let on = smoothstep(0.35, 0.8, sea(u));
    let x = s.x + (gone - 3.75 * PER_STOP) / 24.0;
    let head = 0.052 * smoothstep(-0.30, -0.62, x) * (0.7 + 0.5 * noise(vec2f(x * 18.0, 2.0)));
    c = mix(c, mix(vec3f(0.36, 0.42, 0.40), a.haze, 0.55), inside(max(up - head, -up - 0.002), pixel) * on * step(0.0005, head));
    for (var i = 0; i < 2; i++) {
      let f = f32(i);
      let deep = mix(9.0, 15.0, f);
      let q = (vec2f(s.x + (gone - mix(3.50, 4.15, f) * PER_STOP) / deep - mix(0.02, 0.22, f), up + FOOT / deep)) * deep;
      let sail = max(max(-q.x - 0.02, q.x * 1.9 + q.y - 0.98), 0.14 - q.y);
      let jib = max(max(q.x + 0.05, -q.x * 2.6 + q.y - 0.86), 0.18 - q.y);
      let hull = max(max(abs(q.x) - 0.30 - 0.5 * q.y, q.y - 0.09), -q.y);
      c = mix(c, vec3f(0.98, 0.95, 0.89) * mix(a.shade, a.lit, 0.95), inside(min(sail, jib), pixel * deep) * on);
      c = mix(c, vec3f(0.30, 0.25, 0.28), inside(hull, pixel * deep) * on);
    }
  }

  // Trees and houses, the farthest rows first.
  var rows = array<f32, 6>(15.0, 10.5, 7.4, 5.2, 3.7, 2.45);
  for (var i = 0; i < 6; i++) {
    let deep = rows[i];
    let f = f32(i);
    let px = pixel * deep;
    let q = vec2f(s.x * deep + gone, up * deep + FOOT);
    if (q.y < -0.02 || q.y > 2.0) { continue; }
    let wide = mix(0.92, 1.25, hash(vec2f(f, 77.0)));
    let first = floor(q.x / wide);
    for (var j = -1; j <= 1; j++) {
      let cell = first + f32(j);
      let k = cell * 1.37 + f * 41.0;
      let mid = (cell + 0.5 + 0.5 * (hash(vec2f(k, 0.5)) - 0.5)) * wide;
      // What grows or stands there is that of the place it is seen at best.
      let near = deep < 5.5;
      let reach = select(0.45, 1.4, near);
      let at = u + clamp((mid - gone) / PER_STOP, -reach, reach);
      let by = u + (mid - gone) / deep * 0.30;
      let dry = 1.0 - smoothstep(deep * 1.25, deep * 0.85, shore_near(by)) * smoothstep(0.02, 0.2, sea(by));
      if (dry < 0.02) { continue; }
      let pick = hash(vec2f(k, 0.2));
      // Tall houses are seen only when one is almost among them.
      let among = u + clamp((mid - gone) / PER_STOP, -0.5, 0.5);
      let built = max(town(at) * 0.75 * step(3.0, deep), city(among));
      var m: Mark;
      m.on = 0.0;
      if (pick < built) {
        let grown = smoothstep(0.0, 0.18, built - pick) * dry;
        m = house((q - vec2f(mid, 0.0)) / max(grown, 0.02), k, city(among) * step(3.0, deep), a, px / max(grown, 0.02));
        m.on *= smoothstep(0.05, 0.35, grown);
      } else {
        let more = max(0.44 * (1.0 - city(among)), woods(at) * 1.05) - (pick - built) / max(1.0 - built, 0.05) - 1.5 * step(deep, 5.5)
          * band(at, 2.65, 4.58, 0.03);
        let grown = smoothstep(0.0, 0.16, more) * dry;
        if (grown > 0.02) {
          let size = (0.62 + 0.42 * hash(vec2f(k, 0.9))) * grown * mix(1.0, 1.22, woods(at));
          let r = tree((q - vec2f(mid, 0.0)) / size, k, woods(at) * 0.85, clamp((sun.x - (mid - gone) / deep) * 5.0, -1.0, 1.0));
          let leaf = mix(
            mix(vec3f(0.30, 0.43, 0.22), vec3f(0.55, 0.50, 0.22), hash(vec2f(k, 0.7))),
            vec3f(0.20, 0.34, 0.27),
            woods(at) * 0.75,
          );
          m.color = leaf * mix(a.shade, a.lit * 1.12, r.y) * mix(0.75, 1.0, smoothstep(0.0, 0.5, q.y / size));
          m.on = inside(r.x * size, px);
        }
      }
      c = mix(c, mix(a.haze, m.color, exp(-deep / 15.0) + 0.05), m.on);
    }
  }
  return c;
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size - uniforms.pane.xy;
  let half = uniforms.pane.zw;
  let px = 0.75 / nsh.scale;
  let a = air(uniforms.place);
  let d = box(p, half, 30.0);

  // The wall of the carriage, lit from the window.
  let glow = exp(-max(d, 0.0) / 34.0);
  let room = mix(vec3f(0.80, 0.785, 0.76), vec3f(0.42, 0.40, 0.43), a.dusk);
  var c = room * mix(0.90, 1.05, glow * mix(0.6, 1.0, smoothstep(-half.y, half.y, p.y)));
  c *= mix(vec3f(1.0), a.lit, 0.35);
  // A seam, then the rubber around the pane.
  c *= 1.0 - 0.16 * exp(-pow((d - 9.0) / 0.8, 2.0)) + 0.06 * exp(-pow((d - 10.4) / 0.8, 2.0));
  let rubber = vec3f(0.17, 0.165, 0.18) * (0.85 + 0.5 * smoothstep(6.0, 0.0, d) * smoothstep(-0.4, 0.8, p.y / half.y));
  c = mix(c, rubber, inside(d - 6.0, px));
  if (d < 1.0) {
    let s = vec2f(p.x / (half.y * 2.0), p.y / (half.y * 2.0) + 0.5);
    var out = land(s, px / (half.y * 2.0));
    // The depth of the wall at its rim, and the pane's faint sheen.
    out *= 1.0 - 0.30 * smoothstep(-9.0, 0.0, d + 5.0 * smoothstep(0.0, -half.y, p.y));
    out += vec3f(0.035) * smoothstep(0.0, 1.0, sin((p.x + p.y * 0.7) / 95.0 + 1.0)) * (1.0 - 0.6 * a.dusk);
    c = mix(c, out, inside(d, px));
  }
  return vec4f(c + (hash(uv * 717.3) - 0.5) / 255.0, 1.0);
}
`;

const THEMES = {
  light: { panel: "#faf9f7", ink: "#23222a", quiet: "#66636d", soft: "#eceae7", press: "#dfdcd8", line: "#c9c5c0", went: "#8b8791", accent: "#2f5d8c", late: "#a84a12", on: "#ffffff" },
  dark: { panel: "#19181d", ink: "#f0eef2", quiet: "#aeaab5", soft: "#2a2830", press: "#38353f", line: "#4a4752", went: "#7d7987", accent: "#8fbbe6", late: "#f0a06a", on: "#0f1e2d" },
};
type Theme = (typeof THEMES)["light"];
const FOCUS = (theme: Theme) => ({ outlineStyle: "solid", outlineWidth: 2, outlineColor: theme.accent, outlineOffset: 3 }) as const;

/** The place on the line one looks at, and whether that is ahead of the train. */
function createLook() {
  return { place: signal(HERE), ahead: signal(false) };
}

function Journey(props: { width: number; height: number; theme: Theme; look: ReturnType<typeof createLook> }) {
  const { width: W, height: H, theme } = props;
  const { place, ahead } = props.look;
  const beside = W >= 720;
  const panelWidth = beside ? Math.min(420, W * 0.5) : W;
  const pad = beside ? 28 : 18;
  const head = 74;
  const foot = beside ? 20 : 14;
  // Every stop has a row; the line takes what the window in the carriage leaves.
  const room = beside ? H - head - foot - 24 : H - head - foot - Math.max(150, Math.min(340, H * 0.4));
  const row = Math.min(62, Math.max(38, room / STOPS.length));
  const listHeight = row * STOPS.length;
  const view = beside ? { width: W - panelWidth, height: H } : { width: W, height: H - head - foot - listHeight };
  const rim = beside ? Math.min(56, H * 0.08) : 16;
  const pane = [view.width / 2, view.height / 2, view.width / 2 - rim, Math.min(view.height / 2 - rim, (view.width / 2 - rim) * 1.05)] as [
    number,
    number,
    number,
    number,
  ];
  const lineX = 74;

  // The finger on the line writes `y`; the land outside and the marker read it.
  const track = row * LAST;
  const y = createAnimatedValue(place() * row);
  const ends = { extrapolate: "clamp" } as const;
  const looked = y.interpolate({ inputRange: [0, track], outputRange: [0, LAST], ...ends });
  const mark = y.interpolate({ inputRange: [0, track], outputRange: [0, track], ...ends });

  // The train rolls on, slowly, while one looks out from where it is. Left alone
  // for half a minute it slows to a stop, and nothing is drawn; a touch sets it going.
  const rolled = createAnimatedValue(0);
  const ride = () => {
    if (reduceMotion()) return;
    rolled.getValue().then((from) => {
      if (ahead()) return;
      rolled.timing(from + 1.5, { duration: 30_000, easing: "linear" }).then(({ finished }) => {
        if (finished) rolled.timing(from + 1.7, { duration: 7000, easing: "easeOut" });
      });
    });
  };
  const halt = () => rolled.getValue().then((now) => rolled.set(now));
  ride();
  cleanup(() => rolled.stop());

  const read = (value: number) => {
    const next = Math.round((Math.min(track, Math.max(0, value)) / row) * 50) / 50;
    if (next !== place()) place.set(next);
  };
  const look = () => {
    if (ahead()) return;
    ahead.set(true);
    halt();
  };
  const move = (to: number) => {
    if (reduceMotion()) y.set(to * row);
    else y.spring(to * row, { stiffness: 170, damping: 28 });
  };
  const go = (to: number) => {
    look();
    place.set(Math.min(LAST, Math.max(0, to)));
    move(place());
  };
  const back = () => {
    ahead.set(false);
    place.set(HERE);
    move(HERE);
    ride();
  };

  const late = () => lateAt(place());
  const title = () => (ahead() ? nearest(place()) : `Next: ${STOPS[Math.ceil(HERE)].name}`);
  const note = () => {
    if (ahead()) return `${clock(timeAt(place()))}${late() ? `, +${late()} min` : ""}. ${sightAt(place())}`;
    return `${clock(STOPS[Math.ceil(HERE)].due)}, in ${Math.round(STOPS[Math.ceil(HERE)].due - timeAt(HERE))} min. ${sightAt(HERE)}`;
  };

  let panning = false;
  let grip = 0;
  let pressed = 0;
  const middle = (i: number) => row * (i + 0.5);

  return (
    <View onTouchStart={() => !ahead() && ride()} style={{ width: W, height: H, backgroundColor: theme.panel }}>
      <Shader
        source={LAND}
        paused
        uniforms={{ place: looked, roll: rolled, pane }}
        role="image"
        accessibilityLabel={`Out of the window: ${sightAt(place())}`}
        style={{ position: "absolute", left: 0, top: 0, width: view.width, height: view.height, backgroundColor: "#cfc9c0" }}
      />

      <View
        style={{
          position: "absolute",
          right: 0,
          top: beside ? Math.max(12, (H - head - listHeight - foot) / 2) : view.height,
          width: panelWidth,
        }}
      >
        <View style={{ height: head, paddingLeft: pad, paddingRight: pad, flexDirection: "row", alignItems: "center", gap: 12 }}>
          <View accessibilityLiveRegion="polite" style={{ flex: 1, gap: 1 }}>
            <Text role="header" style={{ numberOfLines: 1, fontSize: 18, lineHeight: 24, fontWeight: "600", color: theme.ink }}>
              {title()}
            </Text>
            <Text style={{ numberOfLines: 1, fontSize: 14, lineHeight: 20, color: theme.quiet, fontVariant: ["tabular-nums"] }}>
              {note()}
            </Text>
          </View>
          <If when={ahead()}>
            <Button
              onPress={back}
              style={{
                height: 36,
                borderRadius: 18,
                paddingLeft: 14,
                paddingRight: 14,
                alignItems: "center",
                justifyContent: "center",
                backgroundColor: theme.soft,
                transitionProperty: "transform, colors",
                transitionDuration: 140,
              }}
              hoverStyle={{ backgroundColor: theme.press }}
              activeStyle={{ scale: 0.97 }}
              focusVisibleStyle={FOCUS(theme)}
            >
              <Text style={{ fontSize: 14, lineHeight: 18, fontWeight: "600", color: theme.ink }}>Back to now</Text>
            </Button>
          </If>
        </View>

        <View
          testID="line"
          role="adjustable"
          accessibilityLabel="Along the line"
          accessibilityValue={{ min: 0, max: LAST, now: place(), text: `${ahead() ? "" : "Now. "}${title()}. ${note()}` }}
          accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
          onAccessibilityAction={({ actionName }) => go(actionName === "increment" ? Math.floor(place() + 1) : Math.ceil(place() - 1))}
          focusable
          onKeyDown={({ key }) => {
            const next = {
              ArrowDown: Math.floor(place() + 1),
              ArrowRight: Math.floor(place() + 1),
              ArrowUp: Math.ceil(place() - 1),
              ArrowLeft: Math.ceil(place() - 1),
              Home: 0,
              End: LAST,
            }[key];
            if (next !== undefined) go(next);
            else if (key === "Escape" && ahead()) back();
          }}
          pan={{ y }}
          panActivation={{ activeOffsetY: 1, failOffsetX: 24 }}
          onTouchStart={(e) => {
            // Near the marker the finger takes hold of it, elsewhere a tap goes there.
            pressed = e.locationY - row / 2;
            grip = pressed - place() * row;
          }}
          onTouchMove={(e) => panning && read(e.locationY - row / 2 - grip)}
          onTouchEnd={() => {
            if (!panning) go(Math.round(Math.min(track, Math.max(0, pressed)) / row));
          }}
          onPanStart={() => {
            panning = true;
            look();
          }}
          onPanEnd={() => {
            panning = false;
            // Close to a stop it settles there, between stops it stays.
            const stop = Math.round(place());
            move(Math.abs(place() - stop) < 0.13 ? stop : place());
          }}
          style={{ marginLeft: pad - 10, width: panelWidth - (pad - 10) * 2, height: listHeight, borderRadius: 14, cursor: "pointer" }}
          focusVisibleStyle={{ ...FOCUS(theme), outlineOffset: 0 }}
        >
          <View
            style={{
              position: "absolute",
              left: lineX - 2,
              top: middle(0),
              width: 4,
              height: HERE * row,
              borderRadius: 2,
              backgroundColor: theme.went,
              pointerEvents: "none",
            }}
          />
          <View
            style={{
              position: "absolute",
              left: lineX - 2,
              top: middle(HERE),
              width: 4,
              height: (LAST - HERE) * row,
              borderRadius: 2,
              backgroundColor: theme.line,
              pointerEvents: "none",
            }}
          />
          {/* The slow stretch, broken into short pieces. */}
          <View
            style={{
              position: "absolute",
              left: lineX - 3,
              top: middle(SLOW.from),
              width: 6,
              height: row,
              backgroundColor: theme.panel,
              justifyContent: "space-evenly",
              pointerEvents: "none",
            }}
          >
            {[0, 1, 2, 3].map(() => (
              <View style={{ width: 6, height: row * 0.13, borderRadius: 3, backgroundColor: theme.late }} />
            ))}
          </View>
          <Text
            accessibilityElementsHidden
            style={{
              position: "absolute",
              left: lineX + 24,
              top: middle(SLOW.from + 0.5) - 9,
              fontSize: 13,
              lineHeight: 18,
              color: theme.late,
              pointerEvents: "none",
            }}
          >
            {row > 44 ? `Slow stretch, +${SLOW.minutes} min` : ""}
          </Text>

          <Text
            accessibilityElementsHidden
            style={{
              position: "absolute",
              left: lineX + 24,
              top: middle(3.5) - 9,
              fontSize: 13,
              lineHeight: 18,
              color: theme.quiet,
              pointerEvents: "none",
            }}
          >
            {row > 44 ? "Sea on the left" : ""}
          </Text>

          {STOPS.map((stop, i) => {
            const minutes = lateAt(i);
            const gone = i < HERE;
            const s = stop.note ? 16 : 12;
            return (
              <View
                accessibilityElementsHidden
                style={{
                  position: "absolute",
                  left: 0,
                  top: row * i,
                  width: panelWidth - (pad - 10) * 2,
                  height: row,
                  flexDirection: "row",
                  alignItems: "center",
                  pointerEvents: "none",
                }}
              >
                <Text
                  style={{
                    position: "absolute",
                    left: 10,
                    top: row / 2 - 10,
                    width: 44,
                    fontSize: 14,
                    lineHeight: 20,
                    fontWeight: minutes ? "600" : "400",
                    color: minutes ? theme.late : theme.quiet,
                    fontVariant: ["tabular-nums"],
                  }}
                >
                  {clock(stop.due + minutes)}
                </Text>
                <View
                  style={{
                    position: "absolute",
                    left: lineX - s / 2,
                    top: row / 2 - s / 2,
                    width: s,
                    height: s,
                    borderRadius: s / 2,
                    borderWidth: 3,
                    borderColor: gone ? theme.went : theme.ink,
                    backgroundColor: theme.panel,
                  }}
                />
                <Text
                  style={{
                    position: "absolute",
                    left: lineX + 24,
                    top: row / 2 - 11,
                    fontSize: 16,
                    lineHeight: 22,
                    fontWeight: "600",
                    color: gone ? theme.quiet : theme.ink,
                  }}
                >
                  {stop.name}
                </Text>
                <Text
                  style={{
                    position: "absolute",
                    left: lineX + 24,
                    top: row / 2 + 10,
                    fontSize: 13,
                    lineHeight: 17,
                    color: theme.quiet,
                    fontVariant: ["tabular-nums"],
                  }}
                >
                  {row > 44 ? (stop.note ?? "") : ""}
                </Text>
                <Text
                  style={{
                    position: "absolute",
                    right: 10,
                    top: row / 2 - 9,
                    fontSize: 13,
                    lineHeight: 18,
                    color: theme.quiet,
                    fontVariant: ["tabular-nums"],
                  }}
                >
                  {row > 44 ? "" : (stop.brief ?? "")}
                </Text>
              </View>
            );
          })}

          {/* Where the train is, and where one looks. */}
          <View
            style={{
              position: "absolute",
              left: lineX - 5,
              top: middle(HERE) - 5,
              width: 10,
              height: 10,
              borderRadius: 5,
              backgroundColor: theme.accent,
              pointerEvents: "none",
            }}
          />
          <View
            style={{
              position: "absolute",
              left: lineX - 14,
              top: row / 2 - 14,
              width: 28,
              height: 28,
              borderRadius: 14,
              borderWidth: 4,
              borderColor: theme.accent,
              backgroundColor: theme.panel,
              boxShadow: "0 1px 5px rgba(0,0,0,0.25)",
              alignItems: "center",
              justifyContent: "center",
              translate: [0, mark],
              pointerEvents: "none",
            }}
          >
            <View style={{ width: 8, height: 8, borderRadius: 4, backgroundColor: theme.accent }} />
          </View>
        </View>
      </View>
    </View>
  );
}

function App() {
  // Made here, not in `Journey`, which is laid out anew with the window.
  const look = createLook();
  return (
    <Each of={[windowSize()]} key={(size) => `${size.width}x${size.height}`}>
      {(size) => (
        <Journey look={look} width={size().width} height={size().height} theme={THEMES[colorScheme() === "dark" ? "dark" : "light"]} />
      )}
    </Each>
  );
}

mount(App);
