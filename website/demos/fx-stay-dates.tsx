// Choosing the nights of a stay. The stay is a ribbon laid over the days, from
// the middle of the day you arrive to the middle of the day you leave, so that
// one stay can end and the next begin on the same day. The stays of others lie
// there already. Beside it, a lantern on the jetty is lit for every night.
//
// What to take: `StayCalendar` with its shader `CALENDAR` and the helpers above
// it. It is given the stay, the nights others have and the prices, and says what
// is chosen; the page around it adds up the price. `LAKE` is only the picture.

import {
  announce,
  type AnimatedValue,
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  computed,
  createAnimatedValue,
  mount,
  reduceMotion,
  Shader,
  ShaderEffect,
  Scroll,
  setColorScheme,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

const INK = "#2b2620";
const MUTED = "#6c6357";
const PAGE = "#f3ede2";
const CARD = "#fffdf8";
const RIBBON = "#b93f2a";
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#b93f2a]";

// The days, counted from Monday 31 May 2027.

const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS = [{ name: "June", from: 1 }, { name: "July", from: 31 }, { name: "August", from: 62 }];
const ROWS = 6;
const dateOf = (day: number) => new Date(Date.UTC(2027, 4, 31 + day));
const monthOf = (day: number) =>
  MONTHS.find((m) => m.from === 1 + [0, 30, 61][dateOf(day).getUTCMonth() - 5])?.name ?? (day < 1 ? "May" : "September");
const named = (day: number) => `${WEEKDAYS[day % 7]} ${dateOf(day).getUTCDate()} ${monthOf(day)}`;
const nights = (stay: Stay) => Array.from({ length: stay.to - stay.from }, (_, i) => stay.from + i);

interface Stay {
  from: number;
  to: number;
}

/** What can be booked. */
interface Rules {
  /** The first day to arrive on, and the last to leave on. */
  today: number;
  last: number;
  /** The most nights in one stay. */
  most: number;
  /** The nights others have, each from the day they arrive to the day they leave. */
  taken: [from: number, to: number][];
}

const isFree = (night: number, { today, last, taken }: Rules) =>
  night >= today && night < last && !taken.some(([from, to]) => night >= from && night < to);

/** The free days around a free night: nothing can reach beyond them. */
function room(night: number, { today, last, taken }: Rules): Stay {
  return {
    from: Math.max(today, ...taken.filter(([, to]) => to <= night).map(([, to]) => to)),
    to: Math.min(last, ...taken.filter(([from]) => from > night).map(([from]) => from)),
  };
}

type Grip = "none" | "from" | "to" | "all";
const GRIPS: Grip[] = ["none", "from", "to", "all"];

/** How far what is held may go, as the day its leading end can stand on. */
function limits(grip: Grip, stay: Stay, rules: Rules): [least: number, most: number] {
  const around = room(stay.from, rules);
  if (grip === "from") return [Math.max(around.from, stay.to - rules.most), stay.to - 1];
  if (grip === "to") return [stay.from + 1, Math.min(around.to, stay.from + rules.most)];
  return [around.from, around.to - (stay.to - stay.from)];
}

/** Why it goes no further. */
function reason(grip: Grip, stay: Stay, beyond: boolean, rules: Rules): string {
  const { today, last, most } = rules;
  const around = room(stay.from, rules);
  if (beyond && grip !== "from")
    return grip === "to" && stay.from + most < around.to
      ? `At most ${most} nights`
      : around.to === last
        ? "Closed from September"
        : `Taken from ${named(around.to)}`;
  if (!beyond && grip !== "to")
    return grip === "from" && stay.to - most > around.from
      ? `At most ${most} nights`
      : around.from === today
        ? "Today is the first day"
        : `Taken until ${named(around.from)}`;
  return "One night at least";
}

// The calendar as it is drawn: the ribbons, and the figures in whichever color
// stands out from what is under them.

/** The room left and right of the days, a day's height, and where its number stands. */
const EDGE = 10;
const TALL = 54;
const MIDDLE = 21;

const CALENDAR = /* wgsl */ `
struct Uniforms {
  ribbon: vec4f, other: vec4f,
  // The stays of others, from and to: they leave the numbers of the two days they share clear.
  taken: array<vec4f, 8>,
  // A day's width, and the day the page begins with.
  cell: f32, first: f32,
  // Where the ribbon rests, and what is held of it: 1 its start, 2 its end, 3 all.
  start: f32, end: f32, grip: f32,
  // Where the finger went down, how far it went, and the week it is in.
  down: vec2f, x: f32, week: f32,
  // From the finger to what it holds, in days, and how far that may go.
  offset: f32, least: f32, most: f32,
}
const EDGE: f32 = 10.0;
const TALL: f32 = 54.0;
const MIDDLE: f32 = 21.0;

fn cover(d: f32) -> f32 { return clamp(0.5 - d * nsh.scale, 0.0, 1.0); }

fn over(under: vec4f, color: vec3f, alpha: f32) -> vec4f {
  let a = alpha + under.a * (1.0 - alpha);
  if (a <= 0.0) { return vec4f(0.0); }
  return vec4f((color * alpha + under.rgb * under.a * (1.0 - alpha)) / a, a);
}

// The part of a stay that lies in the week of p. It runs on round the edge of the card.
fn strip(p: vec2f, stay: vec2f, half: f32) -> f32 {
  let week = floor(p.y / TALL);
  let head = stay.x - uniforms.first - week * 7.0;
  let tail = stay.y - uniforms.first - week * 7.0;
  if (tail <= 0.0 || head >= 7.0) { return 100.0; }
  let a = select(EDGE + head * uniforms.cell, -40.0, head < 0.0);
  let b = select(EDGE + tail * uniforms.cell, nsh.size.x + 40.0, tail > 7.0);
  let q = vec2f(p.x - clamp(p.x, min(a + half, b), max(b - half, a)), p.y - week * TALL - MIDDLE);
  return length(q) - half;
}

fn knob(p: vec2f, day: f32) -> f32 {
  let at = day - uniforms.first;
  let week = floor(at / 7.0);
  return length(p - vec2f(EDGE + (at - week * 7.0) * uniforms.cell, week * TALL + MIDDLE));
}

fn held() -> f32 {
  let x = clamp((uniforms.down.x + uniforms.x - EDGE) / uniforms.cell, 0.0, 6.99);
  let at = uniforms.first + uniforms.week * 7.0 + x + uniforms.offset;
  // It gives a little at the limit, and holds.
  if (at > uniforms.most) { return uniforms.most + 0.16 * (1.0 - exp(uniforms.most - at)); }
  if (at < uniforms.least) { return uniforms.least - 0.16 * (1.0 - exp(at - uniforms.least)); }
  return at;
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  var stay = vec2f(uniforms.start, uniforms.end);
  if (uniforms.grip > 0.5) {
    let at = held();
    if (uniforms.grip < 1.5) { stay.x = at; }
    else if (uniforms.grip < 2.5) { stay.y = at; }
    else { stay = vec2f(at, at + stay.y - stay.x); }
  }
  var color = vec4f(0.0);
  for (var i = 0; i < 8; i++) {
    let other = uniforms.taken[i].xy;
    if (other.y > other.x) { color = over(color, uniforms.other.rgb, cover(strip(p, other + vec2f(0.77, 0.23), 13.0))); }
  }

  let body = strip(p, stay, 15.0);
  let ends = min(knob(p, stay.x), knob(p, stay.y));
  // What it lies on is a little darker under it.
  let shadow = min(
    strip(p - vec2f(0.0, 2.5), stay, 14.0),
    min(knob(p - vec2f(0.0, 2.5), stay.x), knob(p - vec2f(0.0, 2.5), stay.y)) - 17.0,
  );
  color = over(color, vec3f(0.26, 0.13, 0.06), 0.26 * smoothstep(5.0, -4.0, shadow));
  // Woven: a soft light along its middle, a stitched seam near each side, and dark where it turns round the card.
  let y = (p.y - floor(p.y / TALL) * TALL - MIDDLE) / 15.0;
  let turn = smoothstep(9.0, 0.0, min(p.x, nsh.size.x - p.x));
  var cloth = uniforms.ribbon.rgb * (1.04 - 0.16 * y * y - 0.34 * turn);
  let seam = cover(abs(abs(y) * 15.0 - 11.8) - 0.45) * smoothstep(0.42, 0.58, abs(fract(p.x / 6.0) - 0.5) * 2.0);
  cloth = mix(cloth, vec3f(1.0, 0.84, 0.74), 0.42 * seam);
  color = over(color, cloth, cover(body));
  // The two ends to hold.
  color = over(color, uniforms.ribbon.rgb * 0.93, cover(ends - 18.0));
  color = over(color, vec3f(1.0, 0.93, 0.87), 0.9 * cover(abs(ends - 15.6) - 0.6));

  let ink = sample_content(uv);
  let red = max(cover(body), cover(ends - 18.0));
  return over(color, mix(ink.rgb / max(ink.a, 0.001), vec3f(1.0), red), ink.a);
}`;

// The house at the lake.

const LAKE = /* wgsl */ `
struct Uniforms { lit: f32 }

fn cover(d: f32) -> f32 { return clamp(0.5 - d * nsh.scale, 0.0, 1.0); }
fn box(p: vec2f, c: vec2f, h: vec2f) -> f32 { let q = abs(p - c) - h; return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0); }

fn sky(y: f32) -> vec3f {
  let high = mix(vec3f(0.085, 0.13, 0.27), vec3f(0.29, 0.33, 0.52), smoothstep(0.0, 0.55, y));
  return mix(high, vec3f(0.93, 0.64, 0.49), smoothstep(0.42, 1.0, y));
}

// The hills, far to near: their height over the water at x.
fn hill(x: f32, i: i32) -> f32 {
  if (i == 0) { return 0.205 + 0.05 * sin(x * 2.3 + 0.6) + 0.024 * sin(x * 5.1 + 1.0); }
  if (i == 1) { return 0.115 + 0.045 * sin(x * 2.9 + 3.3) + 0.014 * sin(x * 7.7); }
  return 0.036 + 0.024 * sin(x * 3.7 + 5.0) + 0.008 * sin(x * 13.0 + 1.0);
}

fn far(x: f32, up: f32) -> vec3f {
  var color = sky(1.0 - up / 0.6);
  let soft = 0.7 / nsh.size.y;
  color = mix(color, vec3f(0.52, 0.43, 0.55), smoothstep(soft, -soft, up - hill(x, 0)));
  color = mix(color, vec3f(0.31, 0.31, 0.46), smoothstep(soft, -soft, up - hill(x, 1)));
  color = mix(color, vec3f(0.15, 0.19, 0.31), smoothstep(soft, -soft, up - hill(x, 2)));
  return color;
}

fn pine(p: vec2f, foot: vec2f, tall: f32) -> f32 {
  let up = (foot.y - p.y) / tall;
  if (up < 0.0 || up > 1.0) { return 1.0; }
  let tier = fract(up * 3.6);
  let wide = tall * (0.25 * (1.0 - up) + 0.055 * (1.0 - tier) * (1.0 - up * 0.6));
  return abs(p.x - foot.x) - wide;
}

fn shade(uv: vec2f) -> vec4f {
  let size = nsh.size;
  let p = uv * size;
  // Everything is measured by the height, or by the width where that is short of room.
  let u = min(size.y, size.x * 0.9);
  let shore = size.y * 0.62;
  let x = (p.x - size.x * 0.5) / u;
  var color: vec3f;
  if (p.y < shore) {
    let up = (shore - p.y) / u;
    color = far(x, up);
    let cell = floor(p / 23.0);
    let spot = fract(sin(vec2f(dot(cell, vec2f(127.1, 311.7)), dot(cell, vec2f(269.5, 183.3)))) * 43758.5);
    let star = length(p - (cell + 0.2 + 0.6 * spot) * 23.0);
    color += 0.55 * step(0.62, spot.x) * smoothstep(1.1, 0.3, star) * smoothstep(0.36, 0.56, up);
  } else {
    let down = (p.y - shore) / u;
    // Still water: the far shore upside down, broken a little by flat ripples.
    let wave = sin(p.y * 0.9 + 2.0 * sin(p.x * 0.018)) * (0.004 + 0.02 * down);
    color = far(x + wave, down * 1.25 + 0.002) * mix(0.86, 0.5, smoothstep(0.0, 0.4, down));
    color = mix(color, vec3f(0.09, 0.15, 0.25), smoothstep(0.02, 0.42, down) * 0.75);
  }

  // The near bank at the right with its trees, and the house on it.
  let bank = vec2f(size.x - 0.08 * u, shore + 0.052 * u);
  let ground = length((p - bank) / vec2f(0.48 * u, 0.060 * u)) - 1.0;
  let night = vec3f(0.055, 0.085, 0.13);
  let foot = shore + 0.012 * u;
  var trees = pine(p, vec2f(size.x - 0.035 * u, foot), 0.36 * u);
  trees = min(trees, pine(p, vec2f(size.x - 0.115 * u, foot), 0.27 * u));
  trees = min(trees, pine(p, vec2f(size.x - 0.405 * u, foot + 0.012 * u), 0.17 * u));
  color = mix(color, vec3f(0.075, 0.12, 0.17), cover(trees));
  color = mix(color, night, cover(ground * 0.055 * u));
  let house = vec2f(size.x - 0.235 * u, foot);
  let q = (p - house) / u;
  let k = u;
  color = mix(color, vec3f(0.20, 0.13, 0.12), cover(box(q, vec2f(0.055, -0.155), vec2f(0.011, 0.035)) * k));
  color = mix(
    color,
    vec3f(0.36, 0.21, 0.17) * (0.92 + 0.08 * step(0.5, fract(-q.y * 62.0))),
    cover(box(q, vec2f(0.0, -0.046), vec2f(0.088, 0.048)) * k),
  );
  let roof = max(dot(vec2f(abs(q.x), q.y + 0.176), normalize(vec2f(0.72, -1.0)) * vec2f(1.0, 1.0)), q.y + 0.09);
  color = mix(color, vec3f(0.12, 0.115, 0.17), cover(roof * k));
  let pane = box(q, vec2f(-0.036, -0.052), vec2f(0.023, 0.021));
  let bar = min(abs(q.x + 0.036), abs(q.y + 0.052)) - 0.0016;
  color = mix(color, mix(vec3f(1.0, 0.80, 0.44), vec3f(0.42, 0.24, 0.15), cover(bar * k)), cover(pane * k));
  color = mix(color, vec3f(0.17, 0.11, 0.11), cover(box(q, vec2f(0.040, -0.037), vec2f(0.018, 0.037)) * k));
  color += vec3f(1.0, 0.62, 0.25) * 0.20 * exp(-max(pane, 0.0) * 26.0) * step(0.0, pane);

  // The jetty, with room for fourteen lanterns.
  let deck = shore + 0.115 * u;
  let left = size.x * 0.06;
  let right = size.x - 0.30 * u;
  let gap = (right - left) / 13.0;
  let nearest = clamp(round((p.x - left) / gap), 0.0, 13.0);
  let post = left + nearest * gap;
  let pile = box(p, vec2f(post, deck + 0.03 * u), vec2f(0.0045 * u, 0.032 * u));
  // Each light lies on the water in flat strokes, longer and further apart towards us.
  for (var i = 0; i < 14; i++) {
    let on = smoothstep(0.0, 1.0, uniforms.lit - f32(i));
    let below = (p.y - deck - 0.02 * u) / u;
    if (on > 0.0 && below > 0.0 && below < 0.4) {
      let stroke = 0.5 + 0.5 * sin(sqrt(below + 0.012) * 118.0 + f32(i) * 1.7);
      let wide = (0.009 + 0.05 * below) * (0.5 + 0.5 * stroke);
      let side = (p.x - right + f32(i) * gap) / u;
      let clear = mix(1.0, 0.3 + 0.7 * smoothstep(0.2, 0.9, stroke), smoothstep(0.0, 0.07, below));
      color += vec3f(1.0, 0.55, 0.22) * on * 0.5 * clear * exp(-pow(side / wide, 2.0)) * exp(-below / 0.105);
    }
  }
  color = mix(color, night, cover(pile));
  color = mix(
    color,
    vec3f(0.05, 0.075, 0.12),
    0.55 * cover(box(p, vec2f(0.5 * (left + size.x), deck + 0.074 * u), vec2f(0.5 * (size.x - left) + 6.0, 0.007 * u))),
  );
  color = mix(
    color,
    vec3f(0.235, 0.19, 0.20),
    cover(box(p, vec2f(0.5 * (left + size.x), deck), vec2f(0.5 * (size.x - left) + 6.0, 0.0075 * u))),
  );
  color = mix(
    color,
    vec3f(0.62, 0.45, 0.38),
    0.5 * cover(box(p, vec2f(0.5 * (left + size.x), deck - 0.0065 * u), vec2f(0.5 * (size.x - left) + 6.0, 0.0012 * u))),
  );
  // The first night is the lantern nearest to the house.
  for (var i = 0; i < 14; i++) {
    let on = smoothstep(0.0, 1.0, uniforms.lit - f32(i));
    let at = vec2f(right - f32(i) * gap, deck - 0.062 * u);
    let d = p - at;
    if (on > 0.0) {
      color += vec3f(1.0, 0.56, 0.20) * on * (0.36 * exp(-dot(d, d) / pow(0.034 * u, 2.0)) + 0.07 * exp(-length(d) / (0.075 * u)));
    }
    color = mix(color, night, cover(box(d, vec2f(0.0, 0.034 * u), vec2f(0.0022 * u, 0.026 * u))));
    let glass = box(d, vec2f(0.0), vec2f(0.0075 * u, 0.0105 * u)) - 0.002 * u;
    color = mix(color, mix(vec3f(0.17, 0.19, 0.27), vec3f(1.0, 0.86, 0.55), on), cover(glass));
    color = mix(color, night, cover(box(d, vec2f(0.0, -0.0145 * u), vec2f(0.0105 * u, 0.0024 * u))));
  }
  return vec4f(color, 1.0);
}`;

const glide = (value: AnimatedValue, to: number, duration: number) =>
  reduceMotion() ? value.set(to) : value.timing(to, { duration, easing: "easeOut" });

/** One month, with the stay as a ribbon that is pulled by its ends, moved, or laid anew from a free day. */
export function StayCalendar(props: {
  stay: Stay;
  /** Which of `MONTHS` is shown. */
  month: number;
  rules: Rules;
  priceOf: (night: number) => number;
  width: number;
  onChange: (stay: Stay) => void;
  /** An end was moved into another month. */
  onMonth: (month: number) => void;
  /** Why the ribbon goes no further, or "" once it does. */
  onStopped: (why: string) => void;
}) {
  const grip = signal<Grip>("none");
  /** Why the ribbon goes no further, while it is pulled against it. */
  const stopped = signal("");
  // What the drawing follows. The finger moves `x` itself, with no code between.
  const start = createAnimatedValue(props.stay.from + 0.5);
  const end = createAnimatedValue(props.stay.to + 0.5);
  const holds = createAnimatedValue(0);
  const x = createAnimatedValue(0);
  const downX = createAnimatedValue(0);
  const week = createAnimatedValue(0);
  const offset = createAnimatedValue(0);
  const least = createAnimatedValue(0);
  const most = createAnimatedValue(0);
  const cell = () => (props.width - 2 * EDGE) / 7;
  const first = computed(() => MONTHS[props.month].from - (MONTHS[props.month].from % 7));
  const stop = (why: string) => {
    stopped.set(why);
    props.onStopped(why);
  };
  const choose = (next: Stay) => {
    if (next.from !== props.stay.from || next.to !== props.stay.to) props.onChange(next);
  };
  const rest = () => {
    glide(start, props.stay.from + 0.5, 200);
    glide(end, props.stay.to + 0.5, 200);
  };

  // The finger, in days.
  const touch = { x: 0, y: 0, week: 0, offset: 0, dragging: false };
  const weekAt = (y: number) => Math.min(ROWS - 1, Math.max(0, Math.floor(y / TALL)));
  const dayAt = (px: number, w: number) => first() + w * 7 + Math.min(6.99, Math.max(0, (px - EDGE) / cell()));

  const take = (next: Grip, at: number) => {
    const now = props.stay;
    const [low, high] = limits(next, now, props.rules);
    touch.offset = (next === "to" ? now.to : now.from) + 0.5 - at;
    offset.set(touch.offset);
    least.set(low + 0.5);
    most.set(high + 0.5);
    grip.set(next);
    holds.set(GRIPS.indexOf(next));
  };
  const down = (px: number, py: number) => {
    Object.assign(touch, { x: px, y: py, week: weekAt(py), dragging: false });
    x.set(0);
    downX.set(px);
    week.set(touch.week);
    const at = dayAt(px, touch.week);
    const near = (day: number) => Math.abs(at - day - 0.5) * cell() < 25;
    const { from, to } = props.stay;
    stop("");
    if (near(to)) take("to", at);
    else if (near(from)) take("from", at);
    else if (at > from && at < to + 1) take("all", at);
  };
  /** Lays a new ribbon from a free day on. */
  const lay = (day: number, length: number) => {
    const around = room(day, props.rules);
    choose({ from: day, to: Math.min(day + length, around.to, day + props.rules.most) });
  };
  const follow = (px: number, py: number) => {
    if (!touch.dragging) return;
    if (weekAt(py) !== touch.week) {
      touch.week = weekAt(py);
      // From one week to the next it is laid along the rest of the row.
      glide(week, touch.week, 110);
    }
    if (grip() === "none") return;
    const at = dayAt(px, touch.week) + touch.offset;
    const now = props.stay;
    const [low, high] = limits(grip(), now, props.rules);
    const day = Math.min(high, Math.max(low, Math.floor(at)));
    const beyond =
      at > high + 0.95 ? reason(grip(), now, true, props.rules) : at < low + 0.05 ? reason(grip(), now, false, props.rules) : "";
    if (beyond && beyond !== stopped()) announce(beyond);
    stop(beyond);
    if (grip() === "from") choose({ from: day, to: now.to });
    else if (grip() === "to") choose({ from: now.from, to: day });
    else choose({ from: day, to: day + now.to - now.from });
  };
  const begin = () => {
    touch.dragging = true;
    if (grip() !== "none") return;
    const at = dayAt(touch.x, touch.week);
    const day = Math.floor(at);
    if (!isFree(day, props.rules)) return void stop(day < props.rules.today ? "Today is the first day" : `${named(day)} is taken`);
    lay(day, 1);
    start.set(day + 0.5);
    end.set(day + 1.5);
    take("to", at);
    // The end is where the finger is.
    touch.offset = 0;
    offset.set(0);
  };
  const letGo = (moved: number) => {
    const held = grip();
    touch.dragging = false;
    grip.set("none");
    stop("");
    if (held === "none") return;
    // From where the hand left it to the middle of the day.
    const now = props.stay;
    const [low, high] = limits(held, now, props.rules);
    const at = Math.min(high + 0.6, Math.max(low + 0.4, dayAt(touch.x + moved, touch.week) + touch.offset));
    if (held !== "to") start.set(at);
    if (held !== "from") end.set(held === "all" ? at + now.to - now.from : at);
    holds.set(0);
    rest();
    announce(`${named(now.from)} to ${named(now.to)}, ${now.to - now.from} nights`);
  };
  const lift = () => {
    if (touch.dragging) return;
    const held = grip();
    grip.set("none");
    holds.set(0);
    const day = Math.floor(dayAt(touch.x, touch.week));
    if (held !== "none") return;
    if (!isFree(day, props.rules)) {
      stop(
        day < props.rules.today
          ? "Today is the first day"
          : props.rules.taken.some(([from]) => from === day)
            ? `The night of ${named(day)} is taken`
            : `${named(day)} is taken`,
      );
      announce(stopped());
      return;
    }
    // A press moves the stay there, as long as it was if there is room.
    const length = props.stay.to - props.stay.from;
    lay(day, length);
    rest();
  };
  /** The keyboard moves an end by whole days, and is there at once. */
  const nudge = (which: "from" | "to", by: number) => {
    const now = props.stay;
    const [low, high] = limits(which, now, props.rules);
    const wanted = now[which] + by;
    const day = Math.min(high, Math.max(low, wanted));
    stop(wanted === day ? "" : reason(which, now, wanted > day, props.rules));
    choose({ ...now, [which]: day });
    start.set(props.stay.from + 0.5);
    end.set(props.stay.to + 0.5);
    announce(stopped() || named(day));
    if (day < first() || day >= first() + ROWS * 7)
      props.onMonth(
        Math.max(
          0,
          MONTHS.findIndex((m, i) => day >= m.from && day < (MONTHS[i + 1]?.from ?? props.rules.last + 1)),
        ),
      );
  };

  /** The day the note above the finger speaks of. */
  const spoken = () => (grip() === "to" ? props.stay.to : props.stay.from);
  const note = () => {
    const at = spoken() - first();
    const width = 172;
    const left = EDGE + ((at % 7) + 0.5) * cell() - width / 2;
    return { width, x: Math.min(props.width - width - 4, Math.max(4, left)), y: Math.floor(at / 7) * TALL - 44 };
  };
  const handle = (which: "from" | "to") => {
    const at = () => props.stay[which] - first();
    const shown = () => at() >= 0 && at() < ROWS * 7;
    return (
      <View
        role="adjustable"
        focusable
        accessibilityLabel={which === "from" ? "Arrive" : "Leave"}
        accessibilityValue={{ min: props.rules.today, max: props.rules.last, now: props.stay[which], text: named(props.stay[which]) }}
        accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
        onAccessibilityAction={(e) => nudge(which, e.actionName === "increment" ? 1 : -1)}
        onKeyDown={(e) => {
          const by: Record<string, number> = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: 7, ArrowUp: -7 };
          if (by[e.key]) nudge(which, by[e.key]);
        }}
        captureKeys={["ArrowRight", "ArrowLeft", "ArrowDown", "ArrowUp"]}
        class="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2b2620]"
        style={{
          position: "absolute",
          left: EDGE + (((at() % 7) + 7) % 7 + 0.5) * cell() - 18,
          top: Math.floor(at() / 7) * TALL + MIDDLE - 18,
          width: 36,
          height: 36,
          borderRadius: 18,
          opacity: shown() ? 1 : 0,
          pointerEvents: "none",
        }}
      />
    );
  };

  const days = computed(() => Array.from({ length: ROWS * 7 }, (_, i) => first() + i));

  return (
    <View
      style={{
        width: props.width,
        borderRadius: 14,
        backgroundColor: CARD,
        boxShadow: "0 1px 2px rgba(70,50,20,0.10), 0 8px 24px rgba(70,50,20,0.08)",
      }}
    >
      <View style={{ height: 34, flexDirection: "row", alignItems: "flex-end", paddingHorizontal: EDGE, paddingBottom: 6 }}>
        <Each of={WEEKDAYS}>
          {(name: () => string) => (
            <Text style={{ width: cell(), textAlign: "center", fontSize: 12, lineHeight: 16, color: MUTED }}>{name()}</Text>
          )}
        </Each>
      </View>
      <View
        pan={{ x }}
        onTouchStart={(e) => down(e.locationX, e.locationY)}
        onTouchMove={(e) => follow(e.locationX, e.locationY)}
        onTouchEnd={lift}
        onTouchCancel={() => !touch.dragging && lift()}
        onPanStart={begin}
        onPanEnd={(e) => letGo(e.value?.x ?? 0)}
        style={{ width: props.width, height: ROWS * TALL, cursor: grip() === "none" ? "pointer" : "grabbing", userSelect: "none" }}
      >
        <ShaderEffect
          source={CALENDAR}
          uniforms={{
            ribbon: RIBBON,
            other: "#e9e1d3",
            taken: props.rules.taken.map(([from, to]) => [from, to, 0, 0]).concat([[0, 0, 0, 0]]) as [number, number, number, number][],
            cell: cell(),
            first: first(),
            start,
            end,
            grip: holds,
            down: [downX, 0],
            x,
            week,
            offset,
            least,
            most,
          }}
          style={{ position: "absolute", left: 0, top: 0, width: props.width, height: ROWS * TALL }}
        >
          <Each of={days()}>
            {(day: () => number) => {
              const free = () => isFree(day(), props.rules);
              const mine = () => day() >= props.stay.from && day() < props.stay.to;
              const inMonth = () => day() >= MONTHS[props.month].from && day() < (MONTHS[props.month + 1]?.from ?? props.rules.last);
              const begins = () => props.rules.taken.some(([from]) => from === day());
              const i = () => day() - first();
              return (
                <View
                  style={{
                    position: "absolute",
                    left: EDGE + (i() % 7) * cell(),
                    top: Math.floor(i() / 7) * TALL,
                    width: cell(),
                    height: TALL,
                    alignItems: "center",
                    paddingTop: MIDDLE - 11,
                  }}
                >
                  <Text
                    style={{
                      fontSize: 16,
                      lineHeight: 22,
                      fontWeight: inMonth() && (free() || begins()) && day() >= props.rules.today ? "600" : "400",
                      color: free() && inMonth() ? INK : MUTED,
                    }}
                  >
                    {String(dateOf(day()).getUTCDate())}
                  </Text>
                  <Text
                    style={{
                      marginTop: 7,
                      fontSize: 11,
                      lineHeight: 13,
                      fontWeight: mine() ? "700" : "400",
                      color: mine() ? RIBBON : MUTED,
                    }}
                  >
                    {free() ? `€${props.priceOf(day())}` : ""}
                  </Text>
                </View>
              );
            }}
          </Each>
        </ShaderEffect>
      </View>
      <View style={{ position: "absolute", left: 0, top: 34, pointerEvents: "none" }}>
        {handle("from")}
        {handle("to")}
        <View
          accessibilityElementsHidden
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            width: note().width,
            height: 34,
            borderRadius: 10,
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: INK,
            translate: [note().x, note().y],
            opacity: grip() !== "none" ? 1 : 0,
            transitionProperty: "opacity, transform",
            transitionDuration: reduceMotion() ? 0 : 110,
          }}
        >
          <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "600", color: "#fffdf8" }}>
            {stopped() || (grip() === "all" ? `${named(props.stay.from)}` : `${grip() === "to" ? "Leave" : "Arrive"} ${named(spoken())}`)}
          </Text>
        </View>
      </View>
    </View>
  );
}

// The page: a boathouse, its prices and the nights already taken.

const CLEANING = 40;
const priceOf = (night: number) => (night % 7 === 4 || night % 7 === 5 ? 128 : 96) + (night >= 31 ? 22 : 0);
const RULES: Rules = { today: 3, last: 93, most: 14, taken: [[5, 9], [18, 22], [26, 30], [35, 42], [49, 52], [58, 65], [73, 80]] };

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
        cx.lineWidth = 1.9;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        GLYPHS[props.name](cx);
      }}
    />
  );
}

function App() {
  setColorScheme("light");
  const wide = () => windowSize().width >= 820;
  const card = () => (wide() ? 420 : Math.min(windowSize().width - 24, 420));

  const stay = signal<Stay>({ from: 11, to: 15 });
  const month = signal(0);
  const stopped = signal("");
  const step = signal<"choosing" | "sending" | "held">("choosing");
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));

  const lit = createAnimatedValue(stay().to - stay().from);

  const choose = (next: Stay) => {
    stay.set(next);
    step.set("choosing");
    glide(lit, next.to - next.from, 220);
  };
  const chosen = computed(() => nights(stay()));
  const total = () => chosen().reduce((sum, night) => sum + priceOf(night), CLEANING);
  const sums = () => {
    const by = new Map<number, number>();
    for (const night of chosen()) by.set(priceOf(night), (by.get(priceOf(night)) ?? 0) + 1);
    return [...by].map(([price, count]) => `${count} × €${price}`).join(", ") + `, cleaning €${CLEANING}`;
  };
  const count = () => `${chosen().length} ${chosen().length === 1 ? "night" : "nights"}`;
  const reserve = () => {
    if (step() === "sending") return;
    if (step() === "held") return step.set("choosing");
    step.set("sending");
    clearTimeout(timer);
    timer = setTimeout(() => {
      if (step() !== "sending") return;
      step.set("held");
      announce("Held for you until 18:00");
    }, 700);
  };

  const turn = (by: number, icon: "back" | "chevron", label: string) => {
    const off = () => !MONTHS[month() + by];
    return (
      <Button
        disabled={off()}
        onPress={() => month.set(month() + by)}
        accessibilityLabel={label}
        class={`size-10 items-center justify-center rounded-full ${off() ? "" : "hover:bg-[#e8dfd0] active:bg-[#ddd2c0]"} ${FOCUS}`}
        style={{ cursor: off() ? "default" : "pointer" }}
      >
        <Icon name={icon} size={18} tint={off() ? "#b9ae9d" : INK} />
      </Button>
    );
  };

  return (
    // It scrolls where the window is lower than the calendar with the button.
    <Scroll
      style={{ flex: 1, backgroundColor: PAGE }}
      contentStyle={{ flexGrow: 1, minHeight: wide() ? 640 : 0, flexDirection: wide() ? "row" : "column" }}
    >
      <View style={wide() ? { flex: 1 } : { flex: 1, minHeight: 104, maxHeight: 300 }}>
        <Shader
          accessible
          accessibilityLabel={`A house at a lake, with ${chosen().length} lanterns lit on the jetty`}
          source={LAKE}
          uniforms={{ lit }}
          style={{ flex: 1 }}
        />
      </View>
      <View
        style={{
          width: wide() ? 484 : "100%",
          alignItems: "center",
          justifyContent: wide() ? "center" : "flex-start",
          paddingTop: wide() ? 0 : 12,
          paddingBottom: wide() ? 0 : 14,
        }}
      >
        <View style={{ width: card() }}>
          <View style={{ flexDirection: "row", alignItems: "center", paddingLeft: 6 }}>
            <View style={{ flex: 1 }}>
              <Text role="header" style={{ fontSize: 20, lineHeight: 26, fontWeight: "700", letterSpacing: -0.3, color: INK }}>
                Boathouse, Vennmere
              </Text>
              <Text style={{ fontSize: 14, lineHeight: 20, color: MUTED }}>{`${MONTHS[month()].name} 2027`}</Text>
            </View>
            {turn(-1, "back", "The month before")}
            {turn(1, "chevron", "The next month")}
          </View>
          <View style={{ height: 10 }} />
          <StayCalendar
            stay={stay()}
            month={month()}
            rules={RULES}
            priceOf={priceOf}
            width={card()}
            onChange={choose}
            onMonth={(to) => month.set(to)}
            onStopped={(why) => stopped.set(why)}
          />
          <View style={{ flexDirection: "row", alignItems: "center", paddingHorizontal: 6, marginTop: wide() ? 22 : 14 }}>
            <View style={{ flex: 1 }}>
              <Text
                style={{ fontSize: 17, lineHeight: 24, fontWeight: "600", color: INK }}
              >{`${named(stay().from)} to ${named(stay().to)}`}</Text>
              <Text style={{ fontSize: 13, lineHeight: 19, fontVariant: ["tabular-nums"], color: stopped() ? "#a03421" : MUTED }}>
                {stopped() || sums()}
              </Text>
            </View>
            <Text
              style={{ fontSize: 26, lineHeight: 34, fontWeight: "700", letterSpacing: -0.4, fontVariant: ["tabular-nums"], color: INK }}
            >{`€${total().toLocaleString("en-US")}`}</Text>
          </View>
          <Button
            // Never disabled, which would take the focus from it: it only ignores a second press.
            accessibilityState={{ busy: step() === "sending" }}
            onPress={reserve}
            class={`items-center justify-center rounded-[14px] ${step() === "held" ? "bg-[#e8dfd0] hover:bg-[#dfd4c2]" : "bg-[#b93f2a] hover:bg-[#a83724] active:bg-[#962f1d]"} active:scale-[0.985] transition duration-100 ${FOCUS}`}
            style={{ height: 50, marginTop: 12, cursor: "pointer" }}
          >
            <Text style={{ fontSize: 16, lineHeight: 22, fontWeight: "600", color: step() === "held" ? INK : "#ffffff" }}>
              {step() === "held" ? "Held for you until 18:00. Change" : step() === "sending" ? "One moment…" : `Reserve ${count()}`}
            </Text>
          </Button>
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
