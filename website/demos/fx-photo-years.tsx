// A photo library as one map: photos lie in their month, months in their year,
// and nothing ever changes places. Zooming only brings the eye closer, so the
// picture under the fingers stays under them, from four years on one screen
// down to a single photo. Pinch, wheel, buttons, keys, or a tap to dive in.
//
// What to take: `createCamera` keeps a point of the map under a point of the
// screen, through gestures and springs. `MAP` says where everything lies, for
// the shader and for the labels alike. The photos are drawn; put real ones in
// by drawing thumbnails at `placeOf(photo)`.
import {
  announce,
  Animated,
  type AnimatedNode,
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  createAnimatedValue,
  effect,
  mount,
  reduceMotion,
  Scroll,
  setColorScheme,
  Shader,
  signal,
  Text,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button, Toggle } from "nsh/base";

// ---- The library -----------------------------------------------------------

const YEARS = [2023, 2024, 2025, 2026];
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/** What the photos of an outing show, and where that could have been. */
const MOTIFS = [
  { name: "sea", places: ["Marrow Bay", "Sandhook", "Low Point"] },
  { name: "peaks", places: ["Tarn Pass", "Grey Horn", "Upper Vell"] },
  { name: "hills", places: ["Orchard Hill", "Fenwick Downs", "Millbrook"] },
  { name: "pines", places: ["Nordwood", "Elk Hollow", "Pine Ridge"] },
  { name: "harbour", places: ["Old Harbour", "Quayside", "Lantern Row"] },
  { name: "flowers", places: ["The garden", "Glasshouse", "Balcony"] },
  { name: "table", places: ["Home", "Corner cafe", "Sunday table"] },
];

interface Month {
  /** Counted from the first month of the library. */
  id: number;
  count: number;
  /** Two outings a month: the first `split` photos, and the rest. */
  split: number;
  motifs: [number, number];
  places: [string, string];
  days: [number, number];
}

/** An invented library; the same one every time. */
const LIBRARY: Month[] = (() => {
  let seed = 20;
  const next = () => {
    seed = (seed * 16807) % 2147483647;
    return seed / 2147483647;
  };
  const byMonth = [
    [1, 3, 6],
    [3, 1, 6],
    [5, 2, 4],
    [5, 2, 4],
    [2, 5, 4],
    [0, 2, 5],
    [0, 4, 1],
    [0, 1, 4],
    [2, 4, 0],
    [2, 3, 6],
    [3, 6, 4],
    [3, 6, 1],
  ];
  return YEARS.flatMap((_, y) =>
    MONTHS.map((_, m) => {
      const id = y * 12 + m;
      const warm = m >= 4 && m <= 8;
      const none = id === 13 || id === 47;
      const count = none ? 0 : Math.min(12, Math.floor((warm ? 8 : 4) + next() * 6.5));
      const pick = byMonth[m]!;
      const a = Math.floor(next() * 3);
      const b = (a + 1 + Math.floor(next() * 2)) % 3;
      const motifs: [number, number] = [pick[a]!, pick[b]!];
      const place = (k: number) => MOTIFS[k]!.places[Math.floor(next() * 3)]!;
      return {
        id,
        count,
        split: Math.ceil(count * (0.35 + 0.35 * next())),
        motifs,
        places: [place(motifs[0]), place(motifs[1])],
        days: [2 + Math.floor(next() * 10), 16 + Math.floor(next() * 9)],
      };
    }),
  );
})();

/** A photo: its month, and which of it. */
interface Photo { month: number; index: number }

const yearOf = (month: number) => Math.floor(month / 12);
const outingOf = (p: Photo) => (p.index < LIBRARY[p.month]!.split ? 0 : 1);
const dayOf = (p: Photo) => {
  const m = LIBRARY[p.month]!;
  const which = outingOf(p);
  return m.days[which] + Math.floor((which ? p.index - m.split : p.index) / 3);
};
const weekday = (p: Photo) => DAYS[new Date(YEARS[yearOf(p.month)]!, p.month % 12, dayOf(p)).getDay()]!;
const placeName = (p: Photo) => LIBRARY[p.month]!.places[outingOf(p)];
const pictures = (n: number) => `${n} ${n === 1 ? "picture" : "pictures"}`;
const countOf = (year: number) => LIBRARY.slice(year * 12, year * 12 + 12).reduce((sum, m) => sum + m.count, 0);
const ALL = LIBRARY.reduce((sum, m) => sum + m.count, 0);

// ---- The map ---------------------------------------------------------------

/** One photo is 1 wide. A month is 3 photos wide and at most 4 high. */
const MAP = (() => {
  const [row, between, title, head, monthGap, yearGap] = [1.17, 0.6, 0.86, 1.8, 0.5, 1.9];
  const month = { width: 3, height: title + 4 * row };
  const year = { width: 4 * 3 + 3 * between, height: head + 3 * month.height + 2 * monthGap };
  return { row, between, title, head, monthGap, yearGap, month, year };
})();

interface Rect { x: number; y: number; width: number; height: number }

const yearAt = (year: number, across: number): Rect => ({
  x: (year % across) * (MAP.year.width + MAP.yearGap),
  y: Math.floor(year / across) * (MAP.year.height + MAP.yearGap),
  ...MAP.year,
});
const monthAt = (id: number, across: number): Rect => {
  const y = yearAt(yearOf(id), across);
  const m = id % 12;
  return {
    x: y.x + (m % 4) * (MAP.month.width + MAP.between),
    y: y.y + MAP.head + Math.floor(m / 4) * (MAP.month.height + MAP.monthGap),
    ...MAP.month,
  };
};
const placeOf = (p: Photo, across: number): Rect => {
  const m = monthAt(p.month, across);
  return { x: m.x + (p.index % 3), y: m.y + MAP.title + Math.floor(p.index / 3) * MAP.row, width: 1, height: 1 };
};
const allAt = (across: number): Rect => {
  const down = Math.ceil(YEARS.length / across);
  return {
    x: 0,
    y: 0,
    width: across * (MAP.year.width + MAP.yearGap) - MAP.yearGap,
    height: down * (MAP.year.height + MAP.yearGap) - MAP.yearGap,
  };
};

/** The whole map in one shader: only what is on the screen is ever drawn. */
const LAND = /* wgsl */ `
struct Uniforms {
  s: f32, qx: f32, qy: f32, fx: f32, fy: f32,
  across: f32, day: f32, one: f32,
  mark_x: f32, mark_y: f32, marked: f32,
}

// count, split, the two motifs.
const MONTHS: array<vec4f, ${LIBRARY.length}> = array<vec4f, ${LIBRARY.length}>(${LIBRARY.map((m) => `vec4f(${m.count}.0, ${m.split}.0, ${m.motifs[0]}.0, ${m.motifs[1]}.0)`).join(", ")});

fn hash(p: vec2f) -> f32 {
  var q = fract(vec3f(p.xyx) * 0.1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}

fn over(c: vec3f, paint: vec3f, d: f32, soft: f32) -> vec3f { return mix(c, paint, smoothstep(soft, -soft, d)); }

fn turn(p: vec2f, a: f32) -> vec2f { return vec2f(cos(a) * p.x + sin(a) * p.y, cos(a) * p.y - sin(a) * p.x); }

fn box(p: vec2f, b: vec2f, r: f32) -> f32 {
  let d = abs(p) - b + vec2f(r);
  return length(max(d, vec2f(0.0))) + min(max(d.x, d.y), 0.0) - r;
}

// The light of a photo: 0 by day, 1 golden, 2 at dusk.
struct Air { top: vec3f, low: vec3f, sun: vec3f, far: vec3f, hour: f32 }

fn air(month: f32, hour: f32) -> Air {
  let cold = smoothstep(2.5, 0.5, min(month, 11.0 - month + 0.4));
  var a: Air;
  a.hour = hour;
  if (hour < 0.5) {
    a = Air(
      mix(vec3f(0.42, 0.68, 0.80), vec3f(0.70, 0.79, 0.85), cold),
      mix(vec3f(0.88, 0.92, 0.87), vec3f(0.94, 0.94, 0.93), cold),
      vec3f(1.0, 0.97, 0.86),
      mix(vec3f(0.60, 0.76, 0.79), vec3f(0.74, 0.81, 0.86), cold),
      hour,
    );
  } else if (hour < 1.5) {
    a = Air(
      mix(vec3f(0.95, 0.72, 0.50), vec3f(0.92, 0.75, 0.66), cold),
      vec3f(0.99, 0.90, 0.74),
      vec3f(1.0, 0.96, 0.84),
      vec3f(0.86, 0.66, 0.55),
      hour,
    );
  } else {
    a = Air(
      vec3f(0.17, 0.22, 0.40),
      mix(vec3f(0.86, 0.52, 0.48), vec3f(0.55, 0.52, 0.66), cold),
      vec3f(0.98, 0.93, 0.82),
      vec3f(0.38, 0.34, 0.50),
      hour,
    );
  }
  return a;
}

fn night(c: vec3f, a: Air) -> vec3f {
  if (a.hour < 0.5) { return c; }
  if (a.hour < 1.5) { return c * vec3f(1.02, 0.92, 0.80); }
  return mix(c * vec3f(0.42, 0.44, 0.62), vec3f(0.15, 0.16, 0.30), 0.18);
}

fn sky(p: vec2f, a: Air, sun: vec2f, size: f32, s: f32) -> vec3f {
  let c = mix(a.top, a.low, smoothstep(0.0, 0.62, p.y));
  return over(c, a.sun, distance(p, sun) - size, s);
}

fn sea(p: vec2f, a: Air, h: vec4f, s: f32) -> vec3f {
  let line = 0.46 + 0.10 * h.x;
  var c = sky(p, a, vec2f(0.22 + 0.56 * h.y, 0.20 + 0.14 * h.z), 0.075 + 0.03 * h.w, s);
  let water = night(mix(vec3f(0.16, 0.50, 0.58), vec3f(0.30, 0.66, 0.68), smoothstep(line, 1.0, p.y)), a);
  // A far cape, the sea, the light on it.
  let side = select(p.x, 1.0 - p.x, h.z > 0.5);
  c = over(c, a.far, max(line - 0.13 * smoothstep(0.50, 0.06, side) - 0.012 * sin(side * 40.0) * step(side, 0.4) - p.y, side - 0.55), s);
  c = over(c, water, line - p.y, s);
  let glint = abs(fract(p.y * 17.0 + 0.3 * h.x) - 0.5) - 0.13;
  c = over(
    c,
    a.sun,
    max(glint * 0.05, abs(p.x - 0.22 - 0.56 * h.y) - (0.05 + 0.16 * (p.y - line)) * (0.45 + 0.75 * hash(vec2f(floor(p.y * 17.0 + 0.3 * h.x), h.y))))
      + step(p.y, line + 0.03),
    s * 1.5,
  );
  if (h.w > 0.45) {
    // A boat.
    let b = (p - vec2f(0.72 - 0.40 * h.y, line + 0.13)) / 0.8;
    c = over(c, night(vec3f(0.98, 0.96, 0.91), a), max(max(0.008 - b.x, b.y + 0.015), dot(b - vec2f(0.01, -0.20), vec2f(0.86, -0.51))), s);
    c = over(
      c,
      night(vec3f(0.91, 0.55, 0.36), a),
      max(max(b.x + 0.008, b.y + 0.015), dot(b - vec2f(-0.01, -0.16), vec2f(-0.89, -0.46))),
      s,
    );
    c = over(c, night(vec3f(0.27, 0.20, 0.23), a), max(abs(b.x) - 0.125 + 1.1 * max(b.y, 0.0), max(-b.y, b.y - 0.045)), s);
  }
  // The near shore.
  let shore = 0.90 - 0.07 * sin(p.x * 3.2 + 6.0 * h.x) - 0.05 * h.y;
  c = over(c, night(vec3f(0.95, 0.96, 0.92), a), shore - 0.022 - p.y, s);
  return over(c, night(vec3f(0.93, 0.80, 0.60), a), shore - p.y, s);
}

fn peak(p: vec2f, at: vec2f, slope: f32) -> f32 { return (at.y + abs(p.x - at.x) * slope - p.y) / sqrt(1.0 + slope * slope); }

fn peaks(p: vec2f, a: Air, h: vec4f, month: f32, s: f32) -> vec3f {
  var c = sky(p, a, vec2f(0.20 + 0.6 * h.w, 0.17 + 0.08 * h.x), 0.06, s);
  let winter = smoothstep(3.6, 1.6, min(month, 11.0 - month + 0.6));
  c = over(c, a.far, min(peak(p, vec2f(0.12 + 0.2 * h.x, 0.40), 0.7), peak(p, vec2f(0.88 - 0.1 * h.y, 0.36), 0.8)), s);
  let top = vec2f(0.38 + 0.26 * h.y, 0.24 + 0.08 * h.z);
  let main = peak(p, top, 1.02);
  let rock = night(vec3f(0.36, 0.44, 0.54), a);
  c = over(c, rock, main, s);
  // The side in the light, the snow.
  let ridge = top.x + 0.05 * sin((p.y - top.y) * 21.0) * smoothstep(0.0, 0.2, p.y - top.y);
  c = over(c, night(vec3f(0.50, 0.57, 0.64), a), max(main, p.x - ridge), s);
  let snow = p.y - top.y - mix(0.15, 0.32, winter) - 0.035 * abs(fract(p.x * 9.0) - 0.5) * 2.0;
  c = over(c, night(vec3f(0.86, 0.90, 0.95), a), max(main, snow), s);
  c = over(c, night(vec3f(0.99, 0.99, 0.98), a), max(max(main, snow), p.x - ridge), s);
  let wood = mix(vec3f(0.24, 0.42, 0.36), vec3f(0.55, 0.66, 0.70), winter);
  c = over(c, night(wood, a), 0.70 - 0.05 * sin(p.x * 5.0 + 5.0 * h.x) - 0.020 * abs(fract(p.x * 22.0) - 0.5) * 2.0 - p.y, s);
  c = over(c, night(mix(vec3f(0.42, 0.66, 0.70), vec3f(0.80, 0.87, 0.90), winter), a), 0.82 + 0.02 * sin(p.x * 6.0) - p.y, s);
  return c;
}

fn hills(p: vec2f, a: Air, h: vec4f, month: f32, s: f32) -> vec3f {
  var c = sky(p, a, vec2f(0.24 + 0.5 * h.x, 0.22 + 0.10 * h.y), 0.07 + 0.02 * h.z, s);
  let fall = smoothstep(7.6, 9.0, month) * smoothstep(11.4, 10.4, month);
  let spring = smoothstep(1.4, 2.6, month) * smoothstep(5.0, 3.6, month);
  let field = mix(mix(vec3f(0.55, 0.68, 0.36), vec3f(0.60, 0.75, 0.42), spring), vec3f(0.84, 0.66, 0.34), fall);
  let tree = mix(mix(vec3f(0.27, 0.47, 0.31), vec3f(0.95, 0.72, 0.76), spring), vec3f(0.85, 0.42, 0.20), fall);
  c = over(c, mix(a.far, night(field, a), 0.25), 0.50 - 0.05 * sin(p.x * 4.0 + 6.0 * h.w) - p.y, s);
  let second = 0.61 + 0.07 * sin(p.x * 3.4 + 5.0 * h.y);
  c = over(c, night(field * 0.90, a), second - p.y, s);
  for (var i = 0; i < 3; i++) {
    let x = 0.16 + 0.31 * f32(i) + 0.12 * hash(vec2f(h.x * 91.0, f32(i)));
    let r = 0.055 + 0.035 * hash(vec2f(h.y * 77.0, f32(i)));
    let g = 0.61 + 0.07 * sin(x * 3.4 + 5.0 * h.y);
    c = over(c, night(vec3f(0.36, 0.26, 0.21), a), box(p - vec2f(x, g - r * 0.4), vec2f(0.006, r), 0.0), s);
    c = over(c, night(tree, a), length((p - vec2f(x, g - r * 1.9)) / vec2f(0.9, 1.1)) - r, s);
    c = over(
      c,
      night(mix(tree, vec3f(1.0, 0.95, 0.75), 0.22), a),
      max(
        length((p - vec2f(x, g - r * 1.9)) / vec2f(0.9, 1.1)) - r,
        length((p - vec2f(x - r * 0.35, g - r * 2.2)) / vec2f(0.9, 1.1)) - r * 0.8,
      ),
      s,
    );
  }
  let near = 0.80 - 0.09 * sin(p.x * 2.8 + 6.0 * h.z);
  c = over(c, night(mix(field, vec3f(0.24, 0.42, 0.26), 0.45), a), near - p.y, s);
  // A path up the hill.
  let way = abs(p.x - 0.5 - 0.22 * sin(p.y * 7.0 + 6.0 * h.x)) - 0.10 * (p.y - near) * 3.0 - 0.006;
  return over(c, night(vec3f(0.95, 0.87, 0.70), a), max(way, near - p.y), s);
}

fn bough(up: f32, tall: f32) -> f32 { return 0.29 * tall * max(1.0 - up, 0.0) * (1.0 - 0.34 * fract(up * 3.4)) + 0.004; }

fn pines(p: vec2f, a: Air, h: vec4f, month: f32, s: f32) -> vec3f {
  var c = sky(p, a, vec2f(0.28 + 0.44 * h.x, 0.24 + 0.06 * h.y), 0.085, s);
  let winter = smoothstep(3.4, 1.8, min(month, 11.0 - month + 0.8));
  for (var row = 0; row < 3; row++) {
    let k = f32(row) / 2.0;
    let every = 0.12 + 0.12 * k;
    let shift = hash(vec2f(h.z * 50.0, f32(row)));
    let cell = floor(p.x / every + shift);
    var d = 10.0;
    var cap = 10.0;
    for (var i = -1; i <= 1; i++) {
      let n = cell + f32(i);
      let r = hash(vec2f(n, h.w * 40.0 + f32(row)));
      let x = (n + 0.3 + 0.4 * r - shift) * every;
      let tall = (0.20 + 0.22 * k) * (0.75 + 0.5 * r);
      let foot = 0.60 + 0.24 * k;
      let up = (foot - p.y) / tall;
      let half_ = bough(up, tall);
      let t = max(abs(p.x - x) - half_, max(-(foot + 0.02 - p.y), -(p.y - foot + tall)));
      d = min(d, t);
      // Snow lies on the upper edge of each tier.
      cap = min(cap, max(t, bough(up + 0.075, tall) - abs(p.x - x)));
    }
    let tone = mix(a.far, night(mix(vec3f(0.12, 0.30, 0.28), vec3f(0.16, 0.33, 0.37), winter), a), 0.35 + 0.65 * k);
    let floor_ = mix(a.far, night(mix(vec3f(0.27, 0.45, 0.33), vec3f(0.92, 0.95, 0.98), winter), a), 0.35 + 0.65 * k);
    c = over(c, floor_, 0.60 + 0.24 * k - 0.012 * sin(p.x * 8.0 + 9.0 * h.x) - p.y, s);
    c = over(c, tone, d, s);
    if (winter > 0.4) { c = over(c, mix(a.far, night(vec3f(0.95, 0.97, 0.99), a), 0.45 + 0.55 * k), cap, s); }
  }
  return c;
}

fn harbour(p: vec2f, a: Air, h: vec4f, s: f32) -> vec3f {
  var c = sky(p, a, vec2f(0.80 - 0.6 * h.x, 0.17), 0.055, s);
  let line = 0.70;
  var q = p;
  let below = p.y > line;
  if (below) { q.y = 2.0 * line - p.y; q.x += 0.005 * sin(p.y * 70.0); }
  let paint = array<vec3f, 6>(vec3f(0.84, 0.38, 0.29), vec3f(0.95, 0.74, 0.40), vec3f(0.96, 0.92, 0.83), vec3f(0.37, 0.56, 0.60), vec3f(0.90, 0.58, 0.47), vec3f(0.60, 0.70, 0.58));
  let every = 0.205;
  let shift = h.y;
  let n = floor(q.x / every + shift);
  let r = hash(vec2f(n, h.z * 60.0));
  let x = (q.x / every + shift - n - 0.5) * every;
  let eave = 0.40 - 0.10 * r;
  let wall = night(paint[i32(floor(hash(vec2f(n * 3.0, h.w * 30.0)) * 5.99))], a);
  let house = max(abs(x) - every * 0.5, eave - q.y);
  let gable = max(abs(x) * 0.95 - (q.y - eave + 0.085), q.y - eave - 0.001);
  var made = c;
  made = over(made, wall, house, s);
  made = over(made, night(vec3f(0.42, 0.27, 0.27), a), gable, s);
  let g = vec2f(abs(x) - 0.045, (fract((q.y - eave) / 0.10) - 0.55) * 0.10);
  let lit = mix(
    night(vec3f(0.30, 0.36, 0.42), a),
    vec3f(1.0, 0.86, 0.52),
    step(1.5, a.hour) * step(0.4, hash(vec2f(n * 7.0 + sign(x), floor((q.y - eave) / 0.10)))),
  );
  made = over(
    made,
    lit,
    max(box(g, vec2f(0.017, 0.026), 0.002), max(eave + 0.01 - q.y, eave + 0.10 * (floor((q.y - eave) / 0.10) + 1.0) - line + 0.005)),
    s,
  );
  c = made;
  if (below) {
    c = mix(c, night(vec3f(0.22, 0.48, 0.55), a), 0.62);
    // Long, quiet waves.
    let wave = abs(fract(p.y * 16.0) - 0.5) / 16.0 - 0.004;
    let run = abs(fract(p.x * 1.6 + hash(vec2f(floor(p.y * 16.0), h.x)) * 5.0) - 0.5) - 0.30;
    c = over(c, mix(c, a.low, 0.35), max(wave, run * 0.6), s);
  }
  return over(c, night(vec3f(0.60, 0.52, 0.46), a), abs(p.y - line) - 0.012, s);
}

fn flowers(p: vec2f, a: Air, h: vec4f, s: f32) -> vec3f {
  let ground = mix(mix(vec3f(0.86, 0.90, 0.82), vec3f(0.27, 0.44, 0.38), step(0.45, h.w)), vec3f(0.96, 0.87, 0.78), step(0.78, h.w));
  var c = ground;
  let paint = array<vec3f, 5>(vec3f(0.93, 0.42, 0.36), vec3f(0.98, 0.76, 0.32), vec3f(0.90, 0.55, 0.68), vec3f(0.98, 0.95, 0.90), vec3f(0.55, 0.50, 0.78));
  for (var i = 0; i < 3; i++) {
    let k = f32(i);
    let at = select(
      select(vec2f(0.44 + 0.12 * h.x, 0.42 + 0.08 * h.y), vec2f(0.86, 0.80 - 0.1 * h.z), i == 1),
      vec2f(0.10, 0.88 - 0.14 * h.x),
      i == 0,
    );
    let r = select(0.17, 0.33, i == 2);
    let q = p - at;
    // Leaves behind each.
    for (var l = 0; l < 2; l++) {
      let w = turn(q, 2.1 + 6.0 * h.y + 2.2 * f32(l) + k) - vec2f(r * 1.05, 0.0);
      let leaf = length(vec2f(w.x, abs(w.y) + r * 0.62)) - r * 0.86;
      c = over(c, night(vec3f(0.36, 0.56, 0.38), a), leaf, s);
      c = over(c, night(vec3f(0.44, 0.64, 0.43), a), max(leaf, w.y), s);
    }
    let many = 6.0 + floor(3.0 * hash(vec2f(h.z * 20.0, k)));
    let angle = atan2(q.y, q.x) + 6.0 * hash(vec2f(h.x * 20.0, k));
    let color = night(paint[i32(floor(hash(vec2f(h.w * 40.0, k)) * 4.99))], Air(a.top, a.low, a.sun, a.far, 0.0));
    let petal = abs(fract(angle / 6.28318 * many) - 0.5) * 2.0;
    let edge = r * (0.74 + 0.26 * sqrt(max(1.0 - petal * petal, 0.0)));
    c = over(c, color * 0.86, length(q) - edge, s);
    let inner = abs(fract(angle / 6.28318 * many + 0.5) - 0.5) * 2.0;
    c = over(c, color, length(q) - r * 0.70 * (0.72 + 0.28 * sqrt(max(1.0 - inner * inner, 0.0))), s);
    c = over(c, vec3f(0.55, 0.33, 0.18), length(q) - r * 0.23, s);
    c = over(c, vec3f(0.96, 0.75, 0.34), length(q) - r * 0.17, s);
  }
  return c;
}

fn table(p: vec2f, a: Air, h: vec4f, s: f32) -> vec3f {
  let cloth = mix(mix(vec3f(0.91, 0.86, 0.77), vec3f(0.44, 0.55, 0.57), step(0.4, h.x)), vec3f(0.80, 0.47, 0.38), step(0.75, h.x));
  let t = turn(p, 0.3 * h.y);
  var c = over(cloth, cloth * 0.92, abs(fract(t.x * 5.0) - 0.5) / 5.0 - 0.035, s);
  let plate = p - vec2f(0.56 + 0.1 * h.z, 0.60);
  c = mix(c, cloth * 0.62, 0.5 * smoothstep(0.03, -0.03, length(plate - vec2f(0.018, 0.026)) - 0.31));
  c = over(c, vec3f(0.97, 0.95, 0.91), length(plate) - 0.31, s);
  c = over(c, vec3f(0.90, 0.88, 0.83), abs(length(plate) - 0.235) - 0.004, s);
  if (h.w < 0.5) {
    // A slice of cake.
    let w = turn(plate + vec2f(0.0, 0.02), 6.0 * h.y);
    let slice = max(abs(w.x) - 0.42 * (w.y + 0.15), length(w + vec2f(0.0, 0.15)) - 0.31);
    c = over(c, vec3f(0.78, 0.50, 0.28), slice, s);
    c = over(c, vec3f(0.97, 0.89, 0.76), max(slice, length(w + vec2f(0.0, 0.15)) - 0.275), s);
    for (var i = 0; i < 4; i++) {
      c = over(c, vec3f(0.77, 0.22, 0.28), length(w - vec2f(0.034 * f32((i * 7) % 3 - 1), -0.05 + 0.048 * f32(i))) - 0.021, s);
    }
  } else {
    // Orange and lime, sliced.
    for (var i = 0; i < 3; i++) {
      let q = plate - 0.115 * vec2f(cos(f32(i) * 2.09 + 5.0 * h.y), sin(f32(i) * 2.09 + 5.0 * h.y));
      let rind = select(vec3f(0.95, 0.56, 0.18), vec3f(0.60, 0.72, 0.28), i == 1);
      c = over(c, rind, length(q) - 0.098, s);
      c = over(c, vec3f(0.99, 0.94, 0.80), length(q) - 0.086, s);
      let wedge = abs(fract(atan2(q.y, q.x) / 6.28318 * 8.0) - 0.5) * 2.0;
      c = over(c, mix(rind, vec3f(1.0, 0.86, 0.50), 0.35), max(length(q) - 0.076, (wedge - 0.86) * 0.06), s);
    }
  }
  let cup = p - vec2f(0.18, 0.20 + 0.06 * h.z);
  c = mix(c, cloth * 0.62, 0.5 * smoothstep(0.03, -0.03, length(cup - vec2f(0.015, 0.022)) - 0.165));
  c = over(c, vec3f(0.97, 0.95, 0.91), min(length(cup) - 0.165, box(turn(cup, 0.8) - vec2f(0.19, 0.0), vec2f(0.05, 0.022), 0.015)), s);
  c = over(c, mix(vec3f(0.45, 0.26, 0.16), vec3f(0.74, 0.50, 0.33), step(0.5, h.y)), length(cup) - 0.138, s);
  return c;
}

fn picture(p: vec2f, month: f32, index: f32, s: f32) -> vec3f {
  let m = MONTHS[i32(month)];
  let second = step(m.y, index);
  let motif = mix(m.z, m.w, second);
  let at = vec2f(month * 1.7 + 3.0, index * 2.3 + 1.0);
  let h = vec4f(hash(at), hash(at + vec2f(11.0, 3.0)), hash(at + vec2f(5.0, 17.0)), hash(at + vec2f(23.0, 29.0)));
  // An outing goes on into the evening.
  let through = select(index / max(m.y, 1.0), (index - m.y) / max(m.x - m.y, 1.0), second > 0.5);
  let hour = floor(clamp(through * 2.3 + 0.7 * hash(vec2f(month, second)) - 0.2, 0.0, 2.0));
  let a = air(month - 12.0 * floor(month / 12.0), hour);
  let season = month - 12.0 * floor(month / 12.0);
  if (motif < 0.5) { return sea(p, a, h, s); }
  if (motif < 1.5) { return peaks(p, a, h, season, s); }
  if (motif < 2.5) { return hills(p, a, h, season, s); }
  if (motif < 3.5) { return pines(p, a, h, season, s); }
  if (motif < 4.5) { return harbour(p, a, h, s); }
  if (motif < 5.5) { return flowers(p, a, h, s); }
  return table(p, a, h, s);
}

fn shade(uv: vec2f) -> vec4f {
  let paper = vec3f(0.984, 0.980, 0.969);
  let pixel = 0.7 / (uniforms.s * nsh.scale);
  let w = vec2f(uniforms.fx, uniforms.fy) + (uv * nsh.size - vec2f(uniforms.qx, uniforms.qy)) / uniforms.s;
  var c = paper;
  // Close to one photo, the others step back.
  let near = smoothstep(uniforms.day * 1.25, uniforms.one * 0.92, uniforms.s);
  let words = smoothstep(uniforms.day * 0.62, uniforms.day * 0.9, uniforms.s);

  let year = vec2f(${MAP.year.width.toFixed(4)}, ${MAP.year.height.toFixed(4)});
  let cell = floor(w / (year + vec2f(${MAP.yearGap})));
  let y = w - cell * (year + vec2f(${MAP.yearGap}));
  let id = cell.x + cell.y * uniforms.across;
  if (cell.x >= 0.0 && cell.x < uniforms.across && cell.y >= 0.0 && id < ${YEARS.length}.0 && y.x < year.x) {
    let step_ = vec2f(${(MAP.month.width + MAP.between).toFixed(4)}, ${(MAP.month.height + MAP.monthGap).toFixed(4)});
    let in = vec2f(y.x, y.y - ${MAP.head.toFixed(4)});
    let m = floor(in / step_);
    let month = id * 12.0 + m.y * 4.0 + m.x;
    let on = in - m * step_ - vec2f(0.0, ${MAP.title.toFixed(4)});
    let t = floor(on / vec2f(1.0, ${MAP.row}));
    let index = t.y * 3.0 + t.x;
    if (in.y >= 0.0 && m.y < 3.0 && on.y >= 0.0 && on.x < 3.0 && t.y < 4.0) {
      if (index < MONTHS[i32(month)].x) {
        // Where the days are written, the photos make room for them.
        let tall = mix(${(MAP.row - 0.035).toFixed(4)}, 0.965, words);
        let q = on - t * vec2f(1.0, ${MAP.row});
        let middle = vec2f(0.5, 0.0175 + tall * 0.5);
        let d = box(q - middle, vec2f(0.4825, tall * 0.5), 0.03);
        let p = vec2f(0.5) + (q - middle) / 0.965 * (0.965 / max(tall, 0.965));
        let photo = picture(p, month, index, max(pixel / 0.965, 0.0012));
        let self_ = step(abs(floor(w.x - uniforms.mark_x + 0.001)) + step(0.5, abs((w.y - q.y) - uniforms.mark_y)), 0.01);
        c = mix(c, photo, smoothstep(pixel, -pixel, d) * mix(1.0 - near, 1.0, self_));
      }
    }
  }
  // The picture you looked at keeps a ring.
  let e = w - vec2f(uniforms.mark_x, uniforms.mark_y);
  let high = mix(${(MAP.row - 0.035).toFixed(4)}, 0.965, words);
  let thick = max(2.2 / uniforms.s, 0.0);
  let ring = box(e - vec2f(0.5, 0.0175 + high * 0.5), vec2f(0.4825, high * 0.5) + vec2f(thick * 0.8), 0.03 + thick * 0.8);
  let seen = uniforms.marked * (1.0 - smoothstep(uniforms.day * 1.05, uniforms.day * 1.6, uniforms.s));
  c = mix(c, vec3f(0.984, 0.980, 0.969), seen * smoothstep(thick * 1.0 + pixel, thick * 1.0 - pixel, abs(ring)));
  c = mix(c, vec3f(0.85, 0.28, 0.16), seen * smoothstep(thick * 0.5 + pixel, thick * 0.5 - pixel, abs(ring - thick * 0.25)));
  return vec4f(c, 1.0);
}`;

// ---- The camera ------------------------------------------------------------

type Level = 0 | 1 | 2 | 3;
interface Point { x: number; y: number }

/** Fingers on the map: where they went down, and what of the map lies there. */
interface Hold { fingers: number; at: Point; f: Point; apart: number; scale: number; far: number; pinched: boolean }

/** A framing: `scale` points for one photo's width, with `at` in the middle. */
interface View2 { scale: number; at: Point }

/**
 * The point `f` of the map lies at `q` on the screen, at the scale `s`. Moved
 * together, `q` and `s` bring everything along a straight line, and `f` is the
 * one that never leaves the finger.
 *
 * It works its spring out itself and writes all values at once between two
 * frames: the pictures (a shader) and the names (views) then always show the
 * same moment, and a finger can take over without asking where things are.
 */
function createCamera(first: { view: View2; middle: Point }) {
  const s = createAnimatedValue(first.view.scale);
  const qx = createAnimatedValue(first.middle.x);
  const qy = createAnimatedValue(first.middle.y);
  const fx = createAnimatedValue(first.view.at.x);
  const fy = createAnimatedValue(first.view.at.y);
  let now = { s: first.view.scale, q: { ...first.middle }, f: { ...first.view.at } };
  /** How fast `s` and `q` change, per second. */
  let speed = { s: 0, x: 0, y: 0 };
  let flight = 0;
  const write = () => {
    s.set(now.s);
    qx.set(now.q.x);
    qy.set(now.q.y);
    fx.set(now.f.x);
    fy.set(now.f.y);
  };
  const stop = () => {
    flight++;
    speed = { s: 0, x: 0, y: 0 };
  };
  cleanup(stop);
  return {
    s, qx, qy, fx, fy, stop,
    now: () => now,
    /** What lies at a point of the screen. */
    under: (q: Point): Point => ({ x: now.f.x + (q.x - now.q.x) / now.s, y: now.f.y + (q.y - now.q.y) / now.s }),
    /** Holds the map at `f`, under `q`. */
    hold(f: Point, q: Point, scale: number) {
      stop();
      now = { s: scale, q: { ...q }, f: { ...f } };
      write();
    },
    /** Goes to a framing, with `f` leading the way; a flight under way bends into the new one. */
    go(to: View2, middle: Point, f: Point, push?: Point) {
      const mine = ++flight;
      const d = { x: f.x - now.f.x, y: f.y - now.f.y };
      const from = { s: now.s, x: now.q.x + d.x * now.s, y: now.q.y + d.y * now.s };
      const v = push ? { s: 0, ...push } : { s: speed.s, x: speed.x + d.x * speed.s, y: speed.y + d.y * speed.s };
      const end = { s: to.scale, x: middle.x + (f.x - to.at.x) * to.scale, y: middle.y + (f.y - to.at.y) * to.scale };
      const at = (t: number) => {
        const fade = Math.exp(-RATE * t);
        const along = (k: "s" | "x" | "y"): [number, number] => {
          const a = from[k] - end[k];
          const b = v[k] + RATE * a;
          return [end[k] + (a + b * t) * fade, (b - RATE * (a + b * t)) * fade];
        };
        const [size, x, y] = [along("s"), along("x"), along("y")];
        now = { s: size[0], q: { x: x[0], y: y[0] }, f: { ...f } };
        speed = { s: size[1], x: x[1], y: y[1] };
        write();
      };
      if (reduceMotion()) {
        at(10);
        return;
      }
      const start = performance.now();
      const step = () => {
        if (mine !== flight) return;
        const t = (performance.now() - start) / 1000;
        at(t > 0.9 ? 10 : t);
        if (t <= 0.9) requestAnimationFrame(() => setTimeout(step, 0));
      };
      step();
    },
  };
}

/** How quickly the camera arrives (a critically damped spring's). */
const RATE = 14;

// ---- Parts -----------------------------------------------------------------

const PAPER = "#fbfaf7";
const INK = "#23211f";
const MUTED = "#6b6660";
const MARK = "#c2401f";
const FIELD = "#eeebe4";
const FOCUS = { outlineWidth: 2, outlineColor: "#2b6fd6", outlineOffset: 2 } as const;
/** Labels are laid out this many points to a photo, and scaled with the map. */
const UNIT = 100;

function measure() {
  const { width, height } = windowSize();
  const stage = { width, height: Math.max(320, height - 76 - 78) };
  const across = stage.width / stage.height > 1.15 ? 4 : 2;
  const pad = Math.min(16, width * 0.035);
  const fit = (r: Rect, margin = pad): View2 => ({
    scale: Math.min((stage.width - margin * 2) / r.width, (stage.height - margin * 2) / r.height),
    at: { x: r.x + r.width / 2, y: r.y + r.height / 2 },
  });
  return { stage, across, middle: { x: stage.width / 2, y: stage.height / 2 }, fit };
}

/** The years' and months' names: views on the map, moved by one transform. */
function Labels(props: { camera: ReturnType<typeof createCamera>; across: number; months: number; days: number; photo: Photo }) {
  const { camera } = props;
  const along = (q: AnimatedNode, f: AnimatedNode) => Animated.subtract(q, Animated.multiply(f, camera.s));
  /** Seen from one scale on, and gone again before a single photo fills the screen. */
  const shows = (from: number, to: number) =>
    camera.s.interpolate({ inputRange: [from, to, props.days * 1.15, props.days * 1.7], outputRange: [0, 1, 1, 0] });
  /** The photos of the four months side by side: on a wide screen all can be seen. */
  const row = () => {
    const first = Math.floor(props.photo.month / 4) * 4;
    return LIBRARY.slice(first, first + 4).flatMap((m) => Array.from({ length: m.count }, (_, index) => ({ month: m.id, index })));
  };
  return (
    <View
      accessibilityElementsHidden
      style={{
        position: "absolute", left: 0, top: 0, width: 1, height: 1, pointerEvents: "none", transformOrigin: "0 0",
        transform: [{ translateX: along(camera.qx, camera.fx) }, { translateY: along(camera.qy, camera.fy) }, { scale: camera.s.interpolate({ inputRange: [0, 1000], outputRange: [0, 1000 / UNIT], extrapolate: "extend" }) }],
      }}
    >
      <Each of={YEARS}>
        {(year, i) => (
          <Text
            style={{
              position: "absolute",
              left: yearAt(i(), props.across).x * UNIT + 4,
              top: yearAt(i(), props.across).y * UNIT,
              width: 600,
              fontSize: 132,
              lineHeight: 150,
              fontWeight: "700",
              letterSpacing: -3,
              color: INK,
            }}
          >{`${year()}`}</Text>
        )}
      </Each>
      <View style={{ position: "absolute", left: 0, top: 0, opacity: shows(props.months * 0.62, props.months * 0.85) }}>
        <Each of={LIBRARY}>
          {(m) => (
            <Text
              style={{
                position: "absolute",
                left: monthAt(m().id, props.across).x * UNIT + 3,
                top: monthAt(m().id, props.across).y * UNIT + 22,
                width: 296,
                fontSize: 45,
                lineHeight: 54,
                fontWeight: "600",
                letterSpacing: -0.6,
                color: m().count ? INK : MUTED,
              }}
            >
              {MONTHS[m().id % 12]!}
            </Text>
          )}
        </Each>
      </View>
      <View style={{ position: "absolute", left: 0, top: 0, opacity: shows(props.days * 0.9, props.days * 0.98) }}>
        <Text
          style={{
            position: "absolute",
            left: monthAt(props.photo.month, props.across).x * UNIT,
            top: monthAt(props.photo.month, props.across).y * UNIT + 22,
            width: 297,
            textAlign: "right",
            fontSize: 45,
            lineHeight: 54,
            fontWeight: "400",
            letterSpacing: -0.6,
            color: MUTED,
          }}
        >{`${YEARS[yearOf(props.photo.month)]}`}</Text>
      </View>
      <View style={{ position: "absolute", left: 0, top: 0, opacity: shows(props.days * 0.9, props.days * 0.98) }}>
        <Each of={row()}>
          {(p) => (
            <Text
              style={{
                position: "absolute",
                left: placeOf(p(), props.across).x * UNIT + 3,
                top: placeOf(p(), props.across).y * UNIT + 99,
                width: 96,
                fontSize: 11.5,
                lineHeight: 15,
                color: MUTED,
                numberOfLines: 1,
              }}
            >{`${weekday(p()).slice(0, 3)} ${dayOf(p())}`}</Text>
          )}
        </Each>
      </View>
    </View>
  );
}

/** A line through points, in a box of 20. */
const line = (cx: CanvasRenderingContext2D, points: number[]) => {
  cx.beginPath();
  cx.moveTo(points[0], points[1]);
  for (let i = 2; i < points.length; i += 2) cx.lineTo(points[i], points[i + 1]);
  cx.stroke();
};
const GLYPHS = {
  back: (cx: CanvasRenderingContext2D) => line(cx, [12.5, 5, 7.5, 10, 12.5, 15]),
  chevron: (cx: CanvasRenderingContext2D) => line(cx, [7.5, 5, 12.5, 10, 7.5, 15]),
};
function Icon(props: { name: keyof typeof GLYPHS; size: number; tint: string }) {
  return (
    <Canvas
      class="rtl:-scale-x-100"
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.strokeStyle = props.tint;
        cx.lineWidth = 1.6;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        GLYPHS[props.name](cx);
      }}
    />
  );
}

function Round(props: { icon: keyof typeof GLYPHS; label: string; onPress: () => void }) {
  return (
    <Button
      onPress={props.onPress}
      accessibilityLabel={props.label}
      hoverStyle={{ backgroundColor: "#e3dfd6" }}
      activeStyle={{ scale: 0.95 }}
      focusVisibleStyle={FOCUS}
      style={{
        width: 46,
        height: 46,
        borderRadius: 23,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: FIELD,
        transitionProperty: "colors, transform",
        transitionDuration: 130,
      }}
    >
      <Icon name={props.icon} size={20} tint={INK} />
    </Button>
  );
}

// ---- The app ---------------------------------------------------------------

function App() {
  setColorScheme("light");
  const m = () => measure();
  const level = signal<Level>(0);
  /** The picture looked at last; every level is framed around it. */
  const photo = signal<Photo>({ month: 30, index: 4 });
  const marked = signal(false);

  const framing = (l: Level, p: Photo): View2 => {
    const { across, fit } = m();
    if (l === 0) return fit(allAt(across));
    if (l === 1) return fit(yearAt(yearOf(p.month), across));
    if (l === 2) return fit(monthAt(p.month, across));
    // One photo, with room for its words below.
    const one = fit(placeOf(p, across), 12);
    const scale = Math.min(one.scale, (m().stage.height - 120) / 1.05);
    return { scale, at: { x: one.at.x, y: one.at.y + 34 / scale } };
  };
  const camera = createCamera({ view: framing(0, photo()), middle: m().middle });

  /** The photo nearest to a point of the map, or none on an empty spot. */
  const nearest = (w: Point, reach: number): Photo | undefined => {
    let best: Photo | undefined;
    let least = reach;
    for (const month of LIBRARY) {
      const r = monthAt(month.id, m().across);
      if (w.x < r.x - reach || w.x > r.x + r.width + reach || w.y < r.y - reach || w.y > r.y + r.height + reach) continue;
      for (let index = 0; index < month.count; index++) {
        const t = placeOf({ month: month.id, index }, m().across);
        const d = Math.hypot(Math.max(t.x - w.x, 0, w.x - t.x - 1), Math.max(t.y - w.y, 0, w.y - t.y - 1.1));
        if (d < least) [best, least] = [{ month: month.id, index }, d];
      }
    }
    return best;
  };

  const places = () => [...new Set(LIBRARY[photo().month]!.places)].join(" and ");
  /** The heading: what the map itself does not say. */
  const title = (): [string, string] => {
    const p = photo();
    const year = yearOf(p.month);
    switch (level()) {
      case 0:
        return [pictures(ALL), `${YEARS[0]} to ${YEARS[YEARS.length - 1]}`];
      case 1:
        return [
          pictures(countOf(year)),
          `${MONTHS[LIBRARY.slice(year * 12, year * 12 + 12).reduce((a, b) => (b.count > a.count ? b : a)).id % 12]} has the most`,
        ];
      case 2:
        return [pictures(LIBRARY[p.month]!.count), places()];
      default:
        return [`${dayOf(p)} ${MONTHS[p.month % 12]} ${YEARS[year]}`, `${p.index + 1} of ${LIBRARY[p.month]!.count}`];
    }
  };
  const spoken = () => {
    const p = photo();
    const year = YEARS[yearOf(p.month)];
    const [a, b] = title();
    if (level() === 0) return `All years, ${a}, ${b}`;
    if (level() === 1) return `${year}, ${a}`;
    if (level() === 2) return `${MONTHS[p.month % 12]} ${year}, ${a}, ${b}`;
    return `${a}, ${weekday(p)}, ${placeName(p)}, ${b}`;
  };

  const middleOf = (p: Photo): Point => {
    const r = placeOf(p, m().across);
    return { x: r.x + 0.5, y: r.y + 0.5 };
  };
  /** Where the map rests now. */
  let home = framing(0, photo());
  /** A framing moved so that `f` ends as near to `q` as it can without anything leaving the screen. */
  const toward = (l: Level, p: Photo, f: Point, q: Point): View2 => {
    const v = framing(l, p);
    if (l === 0 || l === 3) return v;
    const { stage, middle, across } = m();
    const r = l === 1 ? yearAt(yearOf(p.month), across) : monthAt(p.month, across);
    const give = (room: number, size: number, off: number) => {
      const most = Math.max(0, Math.min((room - size * v.scale) / 2 - 12, room * 0.14));
      return Math.max(-most, Math.min(most, off)) / v.scale;
    };
    return { scale: v.scale, at: {
      x: v.at.x - give(stage.width, r.width, q.x - middle.x - (f.x - v.at.x) * v.scale),
      y: v.at.y - give(stage.height, r.height, q.y - middle.y - (f.y - v.at.y) * v.scale),
    } };
  };
  const show = (l: Level, p: Photo, lead?: Point, velocity?: Point, under?: Point) => {
    const moved = l !== level() || p.month !== photo().month || p.index !== photo().index;
    photo.set(p);
    if (l === 3) marked.set(true);
    level.set(l);
    home = lead && under ? toward(l, p, lead, under) : framing(l, p);
    camera.go(home, m().middle, lead ?? middleOf(p), velocity);
    if (moved) announce(spoken());
  };
  /** From a press or a key. */
  const to = (l: Level, p: Photo) => show(l, p);

  /** The next or the last photo, month or year, in time. */
  const beside = (by: number): Photo => {
    const p = photo();
    if (level() === 3) {
      const index = p.index + by;
      if (index >= 0 && index < LIBRARY[p.month]!.count) return { month: p.month, index };
    }
    const step = level() === 1 ? 12 * by : by;
    for (let month = p.month + step; month >= 0 && month < LIBRARY.length; month += Math.sign(by)) {
      if (!LIBRARY[month]!.count) continue;
      return { month, index: level() === 3 && by < 0 ? LIBRARY[month]!.count - 1 : 0 };
    }
    return p;
  };
  const go = (by: number) => level() > 0 && to(level(), beside(by));
  const zoom = (by: number) => to(Math.max(0, Math.min(3, level() + by)) as Level, photo());

  // Another window, the same picture.
  let known = "";
  effect(() => {
    const { stage } = m();
    const size = `${stage.width} ${stage.height}`;
    if (known && known !== size) {
      const v = framing(level(), photo());
      home = v;
      camera.hold(v.at, m().middle, v.scale);
    }
    known = size;
  });

  // ---- Fingers, wheel and keys

  let stageRef: ViewRef | undefined;
  /** A press on the map takes the keyboard's frame off it, until the next key. */
  const pressed = signal(false);
  let corner: Point = { x: 0, y: 0 };
  /** Where the map is on the page: a small window scrolls it. */
  const find = async () => {
    const frame = await stageRef?.measure();
    if (frame) corner = frame.pagePosition;
  };
  let hold: Hold | undefined;
  let last: { t: number; at: Point }[] = [];
  const drag = { x: createAnimatedValue(0), y: createAnimatedValue(0) };

  const limits = () => [framing(0, photo()).scale * 0.8, framing(3, photo()).scale * 1.15] as const;
  /** Past the ends the map gives way less and less. */
  const soft = (scale: number) => {
    const [low, high] = limits();
    if (scale < low) return low * Math.pow(scale / low, 0.3);
    if (scale > high) return high * Math.pow(scale / high, 0.3);
    return scale;
  };
  /** The level a scale is closest to, a push in or out counting for more. */
  const closest = (scale: number, p: Photo, push = 0): Level => {
    let best: Level = 0;
    let least = Infinity;
    for (const l of [0, 1, 2, 3] as Level[]) {
      const d = Math.abs(Math.log(framing(l, p).scale) - Math.log(scale) - push);
      if (d < least) [best, least] = [l, d];
    }
    return best;
  };
  const settle = (at: Point, from: number, velocity?: Point) => {
    const w = camera.under(at);
    const found = nearest(w, 12) ?? photo();
    // Between two levels, the way it went decides.
    const push = Math.max(-0.45, Math.min(0.45, Math.log(camera.now().s / from) * 0.9));
    show(closest(camera.now().s, found, push), found, w, velocity, at);
  };

  const begin = (touches: { pageX: number; pageY: number }[]) => {
    camera.stop();
    const fingers = Math.min(2, touches.length);
    const [a, b] = [touches[0]!, touches[1] ?? touches[0]!];
    const at = { x: (a.pageX + b.pageX) / 2, y: (a.pageY + b.pageY) / 2 };
    hold = {
      fingers,
      at,
      f: camera.under({ x: at.x - corner.x, y: at.y - corner.y }),
      apart: Math.hypot(a.pageX - b.pageX, a.pageY - b.pageY),
      scale: camera.now().s,
      far: hold?.far ?? 0,
      pinched: (hold?.pinched ?? false) || fingers > 1,
    };
    last = [];
  };
  const move = (touches: { pageX: number; pageY: number }[]) => {
    if (!hold || touches.length < hold.fingers) return;
    const [a, b] = [touches[0]!, hold.fingers > 1 ? touches[1]! : touches[0]!];
    const page = { x: (a.pageX + b.pageX) / 2, y: (a.pageY + b.pageY) / 2 };
    const apart = Math.hypot(a.pageX - b.pageX, a.pageY - b.pageY);
    hold.far = Math.max(hold.far, Math.hypot(page.x - hold.at.x, page.y - hold.at.y), Math.abs(apart - hold.apart));
    last = [...last.slice(-4), { t: Date.now(), at: page }];
    if (hold.far < 5) return;
    camera.hold(
      hold.f,
      { x: page.x - corner.x, y: page.y - corner.y },
      soft(hold.fingers > 1 && hold.apart > 0 ? (hold.scale * apart) / hold.apart : hold.scale),
    );
  };
  let started = 0;
  const end = (remaining: { pageX: number; pageY: number }[]) => {
    const was = hold;
    if (!was) return;
    if (remaining.length) {
      begin(remaining);
      return;
    }
    hold = undefined;
    if (was.far < 5) return;
    const first = last[0];
    const now = last[last.length - 1];
    const time = first && now ? Math.max(16, now.t - first.t) / 1000 : 1;
    const speed = first && now ? { x: (now.at.x - first.at.x) / time, y: (now.at.y - first.at.y) / time } : { x: 0, y: 0 };
    const at = now ? { x: now.at.x - corner.x, y: now.at.y - corner.y } : m().middle;
    if (was.pinched) return settle(at, started || camera.now().s, speed);
    // One finger: a push goes to what lies next in time.
    const l = level();
    const v = camera.now();
    const away = { x: v.q.x + (home.at.x - v.f.x) * v.s - m().middle.x, y: v.q.y + (home.at.y - v.f.y) * v.s - m().middle.y };
    const pushed = Math.abs(away.x) + Math.abs(speed.x) * 0.12;
    const by = l > 0 && Math.abs(away.x) > Math.abs(away.y) && pushed > 70 ? -Math.sign(away.x) : 0;
    show(l, by ? beside(by) : photo(), camera.under(at), speed);
  };

  /** A press dives in where it lands; on a single photo it goes back out. */
  const press = (page: Point) => {
    const q = { x: page.x - corner.x, y: page.y - corner.y };
    const w = camera.under(q);
    const l = level();
    if (l === 3) return show(2, photo());
    const found = nearest(w, l === 2 ? 0.2 : l === 1 ? 1.2 : 4);
    if (found) show((l + 1) as Level, found, w, undefined, q);
    else show(l, photo());
  };

  let wheel: ReturnType<typeof setTimeout> | undefined;
  let turning = false;
  let wheelFrom = 1;
  cleanup(() => clearTimeout(wheel));
  /** Wheel and touchpad: `by` is how much larger, around the pointer. */
  const scaleBy = (by: number, at: Point) => {
    if (!turning) {
      turning = true;
      wheelFrom = camera.now().s;
    }
    camera.hold(camera.under(at), at, soft(camera.now().s * by));
    clearTimeout(wheel);
    wheel = setTimeout(() => {
      turning = false;
      settle(at, wheelFrom);
    }, 170);
  };

  const words = () =>
    camera.s.interpolate({ inputRange: [framing(3, photo()).scale * 0.9, framing(3, photo()).scale * 0.99], outputRange: [0, 1] });
  const mark = () => placeOf(photo(), m().across);

  return (
    <Scroll style={{ flex: 1, backgroundColor: PAPER }} onScroll={find}>
      <View style={{ height: 76, flexDirection: "row", alignItems: "center", paddingHorizontal: 20 }}>
        <View style={{ flex: 1 }}>
          <Text
            role="header"
            accessibilityLevel={1}
            style={{ fontSize: 24, lineHeight: 29, fontWeight: "700", letterSpacing: -0.4, color: INK, fontVariant: ["tabular-nums"] }}
          >
            {title()[0]}
          </Text>
          <Text style={{ fontSize: 14, lineHeight: 19, color: MUTED, numberOfLines: 1 }}>{title()[1]}</Text>
        </View>
        <If when={level() > 0}>
          <View style={{ flexDirection: "row", gap: 8 }}>
            <Round icon="back" label="Earlier" onPress={() => go(-1)} />
            <Round icon="chevron" label="Later" onPress={() => go(1)} />
          </View>
        </If>
      </View>

      <View
        ref={(r) => (stageRef = r)}
        testID="stage"
        onLayout={find}
        focusable
        role="image"
        accessibilityLabel={`${spoken()}. Arrow keys go through time, plus and minus zoom.`}
        class="group"
        onBlur={() => pressed.set(false)}
        captureKeys={["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Enter", "Escape", "plus", "-", "="]}
        onKeyDown={(e) => {
          pressed.set(false);
          if (e.key === "ArrowLeft") go(-1);
          else if (e.key === "ArrowRight") go(1);
          else if (e.key === "ArrowDown" || e.key === "Enter" || e.key === "+" || e.key === "=") zoom(1);
          else if (e.key === "ArrowUp" || e.key === "Escape" || e.key === "-") zoom(-1);
        }}
        pan={drag}
        onTouchStart={(e) => {
          pressed.set(true);
          if (e.touches.length < 2) started = camera.now().s;
          begin(e.touches);
        }}
        onTouchMove={(e) => move(e.touches)}
        onTouchEnd={(e) => {
          const tap = hold && hold.far < 5 && !hold.pinched && !e.touches.length;
          end(e.touches);
          if (tap) press({ x: e.pageX, y: e.pageY });
        }}
        onTouchCancel={(e) => end(e.touches)}
        onWheel={(e) =>
          scaleBy(Math.exp(-(e.deltaMode === "lines" ? e.delta.y * 24 : e.delta.y) * (e.modifiers.control ? 0.01 : 0.0035)), e.position)
        }
        onPinch={(e) => {
          if (e.delta) scaleBy(1 + e.delta, e.position);
        }}
        style={{
          width: m().stage.width,
          height: m().stage.height,
          overflow: "hidden",
          outlineWidth: 0,
          cursor: level() === 3 ? "zoom-out" : "zoom-in",
        }}
      >
        <Shader
          source={LAND}
          uniforms={{
            s: camera.s, qx: camera.qx, qy: camera.qy, fx: camera.fx, fy: camera.fy,
            across: m().across, day: framing(2, photo()).scale, one: framing(3, photo()).scale,
            mark_x: mark().x, mark_y: mark().y, marked: marked() ? 1 : 0,
          }}
          style={{ position: "absolute", left: 0, top: 0, width: m().stage.width, height: m().stage.height }}
        />
        <Labels camera={camera} across={m().across} months={framing(1, photo()).scale} days={framing(2, photo()).scale} photo={photo()} />
        <View
          accessibilityElementsHidden
          style={{
            position: "absolute",
            left: m().middle.x - (framing(3, photo()).scale * 0.965) / 2 + 2,
            right: 12,
            top: m().middle.y + framing(3, photo()).scale / 2 - 34 + 14,
            opacity: words(),
            pointerEvents: "none",
          }}
        >
          <Text style={{ fontSize: 20, lineHeight: 26, fontWeight: "600", color: INK }}>{placeName(photo())}</Text>
          <Text style={{ fontSize: 15, lineHeight: 21, color: MUTED }}>{weekday(photo())}</Text>
        </View>
        {/* Over the map, which would cover an outline. */}
        <View
          class={pressed() ? "opacity-0" : "opacity-0 group-focus-visible:opacity-100"}
          style={{
            position: "absolute",
            left: 1,
            right: 1,
            top: 1,
            bottom: 1,
            borderRadius: 6,
            borderWidth: 2,
            borderColor: FOCUS.outlineColor,
            pointerEvents: "none",
          }}
        />
      </View>

      <View style={{ height: 78, alignItems: "center", justifyContent: "center" }}>
        <View
          role="toolbar"
          accessibilityLabel="Zoom"
          style={{ flexDirection: "row", padding: 4, borderRadius: 15, backgroundColor: FIELD }}
        >
          <Each of={["Years", "Months", "Days", "Photo"]}>
            {(name, i) => (
              <Toggle
                pressed={level() === i()}
                onChange={() => to(i() as Level, photo())}
                focusVisibleStyle={FOCUS}
                style={{
                  height: 42,
                  minWidth: 78,
                  borderRadius: 11,
                  alignItems: "center",
                  justifyContent: "center",
                  backgroundColor: level() === i() ? "#ffffff" : "#ffffff00",
                  boxShadow: level() === i() ? "0 1px 3px #23211f26" : "0 1px 3px #23211f00",
                  transitionProperty: "colors",
                  transitionDuration: 150,
                }}
              >
                <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "600", color: level() === i() ? MARK : MUTED }}>{name()}</Text>
              </Toggle>
            )}
          </Each>
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
