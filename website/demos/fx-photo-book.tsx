import {
  type AnimatedNode,
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  computed,
  createAnimatedValue,
  Easing,
  effect,
  keymap,
  mount,
  reduceMotion,
  safeArea,
  setColorScheme,
  Shader,
  ShaderEffect,
  signal,
  Text,
  untracked,
  View,
} from "nsh";
import { Button } from "nsh/base";

// A printed photo book. A page can be taken anywhere: the point under the
// finger stays under it, and the paper bends over to follow. The picture on its
// back comes with it, and while the lamp is behind the paper, what is printed on
// the other side shows through a little.
//
// The pages lying flat are plain views with real text. Only a page in the air is
// drawn by a shader, from a picture of its two sides; the leaves next in turn are
// kept ready, so that a page moves with the first touch. `createBook` is all of
// the turning and knows nothing about photos.

// ---- The leaf ---------------------------------------------------------------------

// A leaf in the air is an arc of a circle seen from the side. It leaves the spine
// at angle a and ends at angle b; both go from 0, lying on the right, to π, lying
// on the left, the free edge first. `solve` finds how far the leaf is turned when
// the point held is seen under the finger. The shader has the same three functions.
const LEAF = /* wgsl */ `
struct Uniforms { page: vec2f, spine: vec2f, eye: vec2f, turn: f32, hold: f32, pull: f32, grab: f32, at: f32, slant: f32, way: f32, single: f32, paper: vec3f }
const PI = 3.14159265;
const LAMP = vec2f(-0.48, 0.64);

fn pose(t: f32) -> vec2f { return PI * vec2f(pow(t, 2.2), 1.0 - pow(1.0 - t, 2.2)); }
/// Where the point s along the leaf is: sideways and up.
fn place(s: f32, t: f32) -> vec2f {
  let p = pose(t);
  let k = max(p.y - p.x, 0.02) / uniforms.page.x;
  return vec2f(sin(p.x + k * s) - sin(p.x), cos(p.x) - cos(p.x + k * s)) / k;
}
fn seen(p: vec2f) -> f32 { return uniforms.eye.x + (p.x - uniforms.eye.x) * uniforms.eye.y / (uniforms.eye.y - p.y); }
fn solve(s: f32, x: f32) -> f32 {
  var lo = 0.0;
  var hi = 1.0;
  for (var i = 0; i < 12; i++) {
    let mid = (lo + hi) * 0.5;
    if (seen(place(s, mid)) > x) { lo = mid; } else { hi = mid; }
  }
  return (lo + hi) * 0.5;
}
/// How far this height of the page is turned: the height of the finger is given, and what is not held lags behind.
fn row(t: f32, v: f32) -> f32 {
  let d = v - uniforms.at;
  return clamp(t + uniforms.way * 4.0 * t * (1.0 - t) * (-uniforms.slant * d - 0.13 * d * d), 0.0, 1.0);
}

struct Hit { s: f32, angle: f32, up: f32, edge: f32 }
/// The two places where the line from o along d meets the leaf, the nearer to the eye first.
fn meet(o: vec2f, d: vec2f, t: f32) -> array<Hit, 2> {
  let p = pose(t);
  let k = max(p.y - p.x, 0.02) / uniforms.page.x;
  let c = vec2f(-sin(p.x), cos(p.x)) / k;
  let n = normalize(d);
  let m = c - o;
  let along = dot(m, n);
  let off = abs(m.x * n.y - m.y * n.x);
  let r = 1.0 / k;
  var out: array<Hit, 2>;
  let half = sqrt(max(r * r - off * off, 0.0));
  for (var i = 0; i < 2; i++) {
    let at = o + n * (along + select(half, -half, i == 1));
    let v = (at - c) * k;
    var angle = atan2(v.x, -v.y);
    if (angle < -1.5708) { angle += 2.0 * PI; }
    out[i] = Hit((angle - p.x) / k, angle, at.y, r - off);
  }
  return out;
}

fn printed(s: f32, y: f32, back: bool) -> vec3f {
  let x = select(clamp(s, 0.5, uniforms.page.x - 0.5), -clamp(s, 0.5, uniforms.page.x - 0.5), back);
  let c = sample_content((uniforms.spine + vec2f(x, clamp(y, 0.5, uniforms.page.y - 0.5))) / nsh.size);
  return mix(uniforms.paper, c.rgb, c.a);
}
fn gutter(s: f32) -> f32 {
  let x = max(s, 0.0) / uniforms.page.x;
  return 1.0 - 0.30 * exp(-x / 0.035) - 0.13 * exp(-x / 0.16);
}
fn side(h: Hit, at_x: f32, y: f32) -> vec4f {
  let front = vec2f(-sin(h.angle), cos(h.angle));
  let to = normalize(uniforms.eye - vec2f(at_x, h.up));
  let shows = dot(front, to) > 0.0;
  let n = select(-front, front, shows);
  let light = min(0.60 + 0.40 * max(dot(n, LAMP), 0.0) / 0.64, 1.05);
  // The lamp on the far side comes through the paper and brings its print along.
  let through = max(dot(-n, LAMP), 0.0);
  var c: vec3f;
  if (shows) {
    c = printed(h.s, y, false);
  } else if (uniforms.single > 0.5) {
    c = uniforms.paper * 0.97;
  } else {
    c = printed(h.s, y, true);
  }
  let edge_on = 1.0 - abs(cos(h.angle));
  let far = printed(h.s, y, shows && uniforms.single < 0.5);
  let ghost = select(far, uniforms.paper, shows && uniforms.single > 0.5);
  c = c * light * (1.0 - 0.12 * edge_on * (1.0 - dot(ghost, vec3f(0.33)) / 0.87)) + c * ghost * through * 0.36;
  let half_way = normalize(vec3f(-0.48, -0.60, 1.64));
  c += vec3f(1.0, 0.97, 0.92) * 0.08 * (pow(max(n.x * half_way.x + n.y * half_way.z, 0.0), 26.0) - pow(half_way.z, 26.0));
  return vec4f(c * gutter(h.s), 1.0);
}
/// Less than a step of colour of noise, so that slow ramps show no bands.
fn grained(uv: vec2f) -> f32 {
  return (fract(52.9829189 * fract(dot(floor(uv * nsh.size * nsh.scale), vec2f(0.06711056, 0.00583715)))) - 0.5) / 255.0;
}
fn over(under: vec4f, c: vec3f, a: f32) -> vec4f {
  let k = a + under.a * (1.0 - a);
  return vec4f((c * a + under.rgb * under.a * (1.0 - a)) / max(k, 0.0001), k);
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size - uniforms.spine;
  let size = uniforms.page;
  let px = 0.5 / nsh.scale;
  let t = select(uniforms.turn, solve(uniforms.grab, uniforms.pull), uniforms.hold > 0.5);
  if (t < 0.0005 || t > 0.9995) {
    // Lying flat, it is the page itself.
    let left = t > 0.5;
    if (left && uniforms.single > 0.5) { return vec4f(0.0); }
    let s = select(p.x, -p.x, left);
    if (s < 0.0 || s > size.x || p.y < 0.0 || p.y > size.y) { return vec4f(0.0); }
    return vec4f(printed(s, p.y, left) * gutter(s) + grained(uv), 1.0);
  }

  // What it takes from the pages below: rays towards a wide lamp up on the left.
  var dark = 0.0;
  let below = row(t, clamp((p.y - 14.0) / size.y, 0.0, 1.0));
  // A little noise hides the steps between the rays.
  let grain = fract(52.9829189 * fract(dot(floor(uv * nsh.size * nsh.scale), vec2f(0.06711056, 0.00583715))));
  for (var i = 0; i < 14; i++) {
    let lean = -2.0 + (f32(i) + grain) * 0.2;
    let hits = meet(vec2f(p.x, 0.0), vec2f(lean, 1.0), below);
    var on = 0.0;
    for (var j = 0; j < 2; j++) {
      let h = hits[j];
      let soft = 2.0 + h.up * 0.30;
      let y = p.y - h.up * 0.34;
      on = max(
        on,
        step(0.0, h.up) * smoothstep(0.0, 4.0 + size.x * 0.05, h.edge) * smoothstep(-2.0, 2.0, h.s)
          * (1.0 - smoothstep(size.x - soft, size.x + soft, h.s)) * smoothstep(-soft, soft, y)
          * (1.0 - smoothstep(size.y - soft, size.y + soft, y)),
      );
    }
    dark += on * exp(-pow((lean + 0.78) / 0.80, 2.0)) * 0.143;
  }
  dark *= 0.62 * smoothstep(0.0, 0.05, t) * smoothstep(0.0, 0.05, 1.0 - t);
  let rim = min(min(uv.x, 1.0 - uv.x) * nsh.size.x, min(uv.y, 1.0 - uv.y) * nsh.size.y);
  var out = vec4f(0.02, 0.016, 0.012, dark * smoothstep(0.0, 24.0, rim));

  // The leaf: up from below, so that its nearer side covers the other.
  let eye = uniforms.eye;
  let mid = size.y * 0.5;
  for (var j = 1; j >= 0; j--) {
    var y = p.y;
    var h: Hit;
    for (var i = 0; i < 3; i++) {
      h = meet(vec2f(p.x, 0.0), vec2f(eye.x - p.x, eye.y), row(t, clamp(y / size.y, 0.0, 1.0)))[j];
      y = mid + (p.y - mid) * (eye.y - h.up) / eye.y;
    }
    if (h.edge <= 0.0 || h.up < -1.0 || h.s < -px || h.s > size.x + px || y < -px || y > size.y + px) { continue; }
    let slope = max(abs(cos(h.angle)), 0.05);
    var a = clamp(0.5 + min(size.x - h.s, h.s + 1.0) * slope / (2.0 * px), 0.0, 1.0);
    a *= clamp(0.5 + min(y, size.y - y) / (2.0 * px), 0.0, 1.0) * clamp(h.edge / px, 0.0, 1.0);
    out = over(out, side(h, p.x, y).rgb + grained(uv), a);
  }
  return out;
}
`;

/** The shade beside the spine on a page that lies flat, the same as the leaf's. */
const SHADE = /* wgsl */ `
struct Uniforms { left: f32 }
fn shade(uv: vec2f) -> vec4f {
  let x = select(uv.x, 1.0 - uv.x, uniforms.left > 0.5);
  let dark = 0.30 * exp(-x / 0.035) + 0.13 * exp(-x / 0.16);
  // Noise of less than one step of colour either way: a ramp this slow would show its steps as bands.
  let dot_at = floor(uv * nsh.size * nsh.scale);
  let grain = fract(52.9829189 * fract(dot(dot_at, vec2f(0.06711056, 0.00583715))));
  return vec4f(0.0, 0.0, 0.0, max(dark + (grain - 0.5) * 1.6 / 255.0, 0.0));
}
`;

interface Paper {
  /** The size of a page. */
  width: number;
  height: number;
  /** Where the eye is: over the middle of what is shown, this high. */
  eye: number;
  high: number;
}
const pose = (t: number) => [Math.PI * Math.pow(t, 2.2), Math.PI * (1 - Math.pow(1 - t, 2.2))];
/** Where a point of the leaf is seen, from the spine. */
function seen(paper: Paper, s: number, t: number) {
  const [a, b] = pose(t);
  const k = Math.max(b - a, 0.02) / paper.width;
  const x = (Math.sin(a + k * s) - Math.sin(a)) / k;
  const up = (Math.cos(a) - Math.cos(a + k * s)) / k;
  return paper.eye + ((x - paper.eye) * paper.high) / (paper.high - up);
}
function solve(paper: Paper, s: number, x: number) {
  let lo = 0;
  let hi = 1;
  for (let i = 0; i < 14; i++) {
    const mid = (lo + hi) / 2;
    if (seen(paper, s, mid) > x) lo = mid;
    else hi = mid;
  }
  return (lo + hi) / 2;
}
const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));

// ---- The turning --------------------------------------------------------------------

const FALL = { stiffness: 180, damping: 27 };

interface Leaf {
  key: string;
  /** The openings on either side of it: it lies on the right in `low` and on the left in `high`. */
  low: number;
  high: number;
  turn: ReturnType<typeof createAnimatedValue>;
  hold: ReturnType<typeof createAnimatedValue>;
  /** Added to the drag: where the finger took hold. */
  reach: ReturnType<typeof createAnimatedValue>;
  grab: ReturnType<typeof createAnimatedValue>;
  at: ReturnType<typeof createAnimatedValue>;
  tip: ReturnType<typeof createAnimatedValue>;
  way: ReturnType<typeof createAnimatedValue>;
  /** Past the upright: of several in the air, the later ones now lie on top. */
  over: ReturnType<typeof signal<boolean>>;
  run: number;
}

/**
 * A book of `count()` openings, open at `first`. `single()` says that an opening is one page, whose leaf is blank on the back and
 * leaves the screen on the left.
 */
function createBook(count: () => number, single: () => boolean, paper: () => Paper, first = 0) {
  const at = signal(first);
  const air = signal<Leaf[]>([]);
  const pan = { x: createAnimatedValue(0), y: createAnimatedValue(0) };
  const still = reduceMotion();
  const kept = new Map<string, Leaf>();
  const timers = new Set<ReturnType<typeof setTimeout>>();
  cleanup(() => timers.forEach(clearTimeout));
  const later = (ms: number, run: () => void) => {
    const timer = setTimeout(() => {
      timers.delete(timer);
      run();
    }, ms);
    timers.add(timer);
  };

  const leaf = (one: number, other: number) => {
    const low = Math.min(one, other);
    const high = Math.max(one, other);
    const key = `${single()}-${low}-${high}`;
    let it = kept.get(key);
    if (!it) {
      const v = createAnimatedValue;
      it = {
        key,
        low,
        high,
        turn: v(0),
        hold: v(0),
        reach: v(0),
        grab: v(0),
        at: v(0.85),
        tip: v(0),
        way: v(1),
        over: signal(false),
        run: 0,
      };
      kept.set(key, it);
    }
    return it;
  };
  /** The leaves in the air and those that may be next. */
  const mounted = computed(() => {
    const here = at();
    const next = [
      [here, here + 1],
      [here - 1, here],
      [here + 1, here + 2],
      [here - 2, here - 1],
    ]
      .filter(([low, high]) => low >= 0 && high < count())
      .map(([low, high]) => leaf(low, high));
    return [...air(), ...next.filter((it) => !air().includes(it))];
  });

  const land = (it: Leaf) => {
    it.run++;
    it.hold.set(0);
    air.set(air().filter((other) => other !== it));
  };
  const settle = () => air().forEach(land);

  /** Lets a leaf fall to one side; `speed` in turns a second. */
  const fall = async (it: Leaf, side: 0 | 1, speed = 0) => {
    const mine = ++it.run;
    later(130, () => it.run === mine && it.over.set(true));
    // The last hair of the way takes a spring as long again; the page is flat to the eye by now.
    later(640, () => it.run === mine && land(it));
    const { finished } = still
      ? await it.turn.timing(side, { duration: 180, easing: Easing.out(Easing.quad) })
      : await it.turn.spring(side, { ...FALL, velocity: speed });
    if (finished && it.run === mine) land(it);
  };

  const go = (to: number, height = 0.85) => {
    const from = at();
    if (to === from || to < 0 || to >= count()) return;
    if (held) return;
    const flying = air().find((it) => it.low === Math.min(from, to) && it.high === Math.max(from, to));
    if (flying) {
      at.set(to);
      flying.way.set(to > from ? 1 : -1);
      void fall(flying, to > from ? 1 : 0);
      return;
    }
    if (Math.abs(to - from) > 1) settle();
    if (still) {
      settle();
      at.set(to);
      return;
    }
    const it = leaf(from, to);
    const ready = mounted().includes(it);
    it.turn.set(to > from ? 0 : 1);
    it.over.set(false);
    it.hold.set(0);
    it.tip.set(0);
    it.at.set(height);
    it.way.set(to > from ? 1 : -1);
    air.set([...air(), it]);
    at.set(to);
    // A leaf made for a jump needs a moment before its two sides are drawn.
    if (ready) void fall(it, to > from ? 1 : 0);
    else later(50, () => air().includes(it) && fall(it, to > from ? 1 : 0));
  };

  // The finger.
  let held: { it: Leaf; way: 1 | -1; at: number; grab: number; reach: number; moved: boolean } | undefined;
  /** Takes the page at x from the spine and at this share of its height. `way` is 1 to turn on, -1 to turn back. */
  const take = async (x: number, height: number, way: 1 | -1, fresh = false): Promise<void> => {
    if (held) return;
    const sheet = paper();
    /** The point of the leaf seen nearest to x, never too close to the spine. */
    const nearest = (t: number) => {
      let best = sheet.width;
      for (let s = sheet.width * 0.35; s <= sheet.width; s += 2)
        if (Math.abs(seen(sheet, s, t) - x) < Math.abs(seen(sheet, best, t) - x)) best = s;
      return best;
    };
    // A leaf still falling can be caught, where it is.
    const last = air()[air().length - 1];
    const caught = last && Math.abs(last.high - last.low) === 1 && !fresh ? last : undefined;
    const to = at() + way;
    if (!caught && (to < 0 || to >= count())) return;
    const it = caught ?? leaf(at(), to);
    const mine = { it, way, at: height, grab: 0, reach: 0, moved: false };
    held = mine;
    let t = way > 0 ? 0 : 1;
    if (caught) {
      caught.run++;
      t = clamp((await caught.turn.stop()).value, 0, 1);
      if (held !== mine) return;
      if (t < 0.06 || t > 0.94 || Math.abs(seen(sheet, nearest(t), t) - x) > 40) {
        // The finger is on another page.
        held = undefined;
        void fall(caught, at() === caught.high ? 1 : 0);
        return take(x, height, way, true);
      }
    }
    const entering = single() && way < 0 && !caught;
    const grab = entering ? sheet.width : nearest(t);
    mine.grab = grab;
    mine.reach = seen(sheet, grab, t);
    pan.x.set(0);
    pan.y.set(0);
    it.turn.set(t);
    it.grab.set(grab);
    it.reach.set(mine.reach);
    if (entering) {
      // It comes in from outside, to the finger.
      it.reach.timing(x, { duration: 200, easing: Easing.out(Easing.quad) });
      mine.reach = x;
    }
    it.at.set(height);
    it.way.set(way);
    it.tip.set(0);
    it.hold.set(1);
    it.over.set(false);
    if (!caught) air.set([...air(), it]);
  };
  /** The first points of a drag, before the platform calls it one. */
  const nudge = (dx: number) => {
    if (held && !held.moved && !(single() && held.way < 0)) held.it.reach.set(held.reach + dx);
  };
  const start = () => {
    if (!held) return;
    held.moved = true;
    if (!(single() && held.way < 0)) held.it.reach.set(held.reach);
  };
  const release = (drag: { x: number; y: number }, speed: { x: number }) => {
    const mine = held;
    if (!mine) return;
    held = undefined;
    const { it } = mine;
    const sheet = paper();
    const t = solve(sheet, mine.grab, mine.reach + drag.x);
    it.turn.set(t);
    it.tip.set(slant(drag.y, sheet));
    it.at.set(mine.at + drag.y / sheet.height);
    it.tip.timing(0, { duration: 260, easing: Easing.out(Easing.quad) });
    it.hold.set(0);
    const on = speed.x < -320 ? true : speed.x > 320 ? false : t > (single() ? 0.3 : 0.5);
    at.set(on ? it.high : it.low);
    void fall(it, on ? 1 : 0, clamp(-speed.x / (sheet.width * 1.9), -5, 5));
  };
  const slant = (y: number, sheet: Paper) => clamp((y / sheet.height) * 0.6, -0.3, 0.3);

  return { at, air, mounted, pan, go, take, nudge, start, release, settle, holding: () => held !== undefined };
}
type Book = ReturnType<typeof createBook>;

// ---- The pictures -------------------------------------------------------------------

/** Draws a picture into a box of this size. */
type Scene = (cx: CanvasRenderingContext2D, w: number, h: number) => void;

/** The same random numbers every time, so a picture is the same wherever it is drawn. */
function dice(seed: number) {
  let s = seed;
  return () => {
    s = (s * 16807) % 2147483647;
    return s / 2147483647;
  };
}
function wash(cx: CanvasRenderingContext2D, w: number, h: number, stops: [number, string][], from = 0, to = 1) {
  const g = cx.createLinearGradient(0, from * h, 0, to * h);
  for (const [at, color] of stops) g.addColorStop(at, color);
  cx.fillStyle = g;
  cx.fillRect(-1, from * h, w + 2, (to - from) * h + 1);
}
function glow(cx: CanvasRenderingContext2D, x: number, y: number, r: number, color: string, share = 1) {
  const g = cx.createRadialGradient(x, y, 0, x, y, r);
  g.addColorStop(0, color);
  g.addColorStop(
    0.4,
    `${color.slice(0, 7)}${Math.round(parseInt(color.slice(7) || "ff", 16) * 0.38 * share)
      .toString(16)
      .padStart(2, "0")}`,
  );
  g.addColorStop(1, `${color.slice(0, 7)}00`);
  cx.fillStyle = g;
  cx.fillRect(x - r, y - r, r * 2, r * 2);
}
/** A line of hills: midpoints pushed up and down by less and less. */
function ridge(
  cx: CanvasRenderingContext2D,
  w: number,
  h: number,
  seed: number,
  base: number,
  tall: number,
  rough: number,
  top: string,
  foot = top,
) {
  const roll = dice(seed);
  let line = [roll() - 0.5, roll() - 0.3, roll() - 0.5];
  let push = 0.6;
  for (let step = 0; step < 6; step++) {
    line = line.flatMap((y, i) => (i === line.length - 1 ? [y] : [y, (y + line[i + 1]) / 2 + (roll() - 0.5) * push]));
    push *= rough;
  }
  const g = cx.createLinearGradient(0, (base - tall) * h, 0, (base + tall * 0.9) * h);
  g.addColorStop(0, top);
  g.addColorStop(1, foot);
  cx.fillStyle = g;
  cx.beginPath();
  cx.moveTo(-2, h + 2);
  line.forEach((y, i) => cx.lineTo((i / (line.length - 1)) * (w + 4) - 2, (base - y * tall) * h));
  cx.lineTo(w + 2, h + 2);
  cx.closePath();
  cx.fill();
}
function fir(cx: CanvasRenderingContext2D, x: number, foot: number, tall: number, color: string, seed: number) {
  const roll = dice(seed);
  cx.fillStyle = color;
  cx.beginPath();
  cx.moveTo(x, foot - tall);
  const rows = 13;
  const half = (i: number) => tall * 0.19 * Math.pow(i / rows, 0.85);
  for (let i = 1; i <= rows; i++) {
    const y = foot - tall * (1 - i / rows) * 0.97;
    cx.lineTo(x + half(i) * (0.75 + roll() * 0.5), y);
    cx.lineTo(x + half(i) * 0.42, y - tall * 0.018);
  }
  for (let i = rows; i >= 1; i--) {
    const y = foot - tall * (1 - i / rows) * 0.97;
    cx.lineTo(x - half(i) * 0.42, y - tall * 0.018);
    cx.lineTo(x - half(i) * (0.75 + roll() * 0.5), y);
  }
  cx.closePath();
  cx.fill();
}

const SCENES = {
  ridges: (cx, w, h) => {
    wash(cx, w, h, [[0, "#8fa3b4"], [0.35, "#d6c9bd"], [0.6, "#f0d8bd"], [1, "#e9cfb4"]]);
    glow(cx, w * 0.68, h * 0.38, w * 0.55, "#fff0d2cc");
    const tones = ["#b9b7bb", "#a0a5af", "#838d9b", "#647283", "#475667", "#2c3a49"];
    tones.forEach((tone, i) => {
      ridge(cx, w, h, 71 + i * 37, 0.44 + i * 0.095, 0.10 + i * 0.012, 0.52, tone, i < 5 ? "#d9cbbd" : "#202b37");
    });
    wash(cx, w, h, [[0, "#1a243000"], [1, "#1a2430b0"]], 0.8);
  },
  sea: (cx, w, h) => {
    wash(cx, w, h, [[0, "#5f7486"], [0.5, "#a9b0b3"], [0.85, "#e4cdb0"], [1, "#efd3ac"]], 0, 0.52);
    glow(cx, w * 0.42, h * 0.50, w * 0.5, "#fff2d6e0");
    const roll = dice(9);
    for (let i = 0; i < 12; i++) {
      cx.fillStyle = i % 3 ? "#7b8894" : "#f3dfc4";
      cx.globalAlpha = 0.10 + roll() * 0.12;
      cx.beginPath();
      cx.ellipse(roll() * w, h * (0.10 + roll() * 0.32), w * (0.14 + roll() * 0.3), h * (0.006 + roll() * 0.012), 0, 0, 7);
      cx.fill();
    }
    cx.globalAlpha = 1;
    wash(cx, w, h, [[0, "#8b9698"], [0.12, "#5c717c"], [0.55, "#34495a"], [1, "#1d2d3b"]], 0.52, 1);
    for (let i = 0; i < 260; i++) {
      const near = Math.pow(roll(), 1.6);
      const y = 0.523 + near * 0.47;
      const spread = 0.05 + near * 0.42;
      const x = 0.42 + (roll() + roll() - 1) * spread;
      cx.globalAlpha = 0.18 + roll() * 0.5 * (1 - near * 0.7);
      cx.fillStyle = "#fbe6c6";
      cx.beginPath();
      cx.ellipse(x * w, y * h, w * (0.004 + near * 0.040) * (0.4 + roll()), h * (0.0008 + near * 0.0034), 0, 0, 7);
      cx.fill();
    }
    cx.globalAlpha = 1;
  },
  forest: (cx, w, h) => {
    wash(cx, w, h, [[0, "#c3ccc9"], [0.6, "#dfe1d8"], [1, "#a9b3a8"]]);
    glow(cx, w * 0.36, h * 0.28, w * 0.7, "#fffbeac0");
    const roll = dice(31);
    const rows = ["#b3bfbb", "#96a6a1", "#748882", "#4d635d", "#29403a"];
    rows.forEach((tone, i) => {
      const count = 11 - i * 1.6;
      for (let k = 0; k < count; k++) {
        const x = ((k + roll() * 0.9) / count) * 1.1 - 0.05;
        if (i > 2 && x > 0.28 && x < 0.62) continue;
        fir(cx, x * w, h * (0.70 + i * 0.075), h * (0.28 + i * 0.105) * (0.75 + roll() * 0.4), tone, 100 + i * 20 + k);
      }
      wash(cx, w, h, [[0, "#dfe3dc00"], [1, i < 4 ? "#dfe3dc8c" : "#dfe3dc00"]], 0.42 + i * 0.07, 0.74 + i * 0.075);
    });
    wash(cx, w, h, [[0, "#1f332e00"], [0.5, "#1f332ecc"], [1, "#182824"]], 0.86, 1);
  },
  stars: (cx, w, h) => {
    wash(cx, w, h, [[0, "#0c1326"], [0.5, "#1c2b49"], [0.82, "#4a5470"], [1, "#8d7a78"]]);
    const roll = dice(77);
    cx.save();
    cx.translate(w * 0.5, h * 0.36);
    cx.rotate(-0.95);
    for (let i = 0; i < 34; i++)
      glow(cx, (roll() - 0.5) * h * 1.5, (roll() + roll() - 1) * w * 0.11, w * (0.08 + roll() * 0.17), i % 4 ? "#9fb0d81c" : "#e2b9a426");
    for (let i = 0; i < 420; i++) {
      cx.globalAlpha = 0.2 + roll() * 0.5;
      cx.fillStyle = "#e9edfa";
      cx.beginPath();
      cx.arc((roll() - 0.5) * h * 1.6, (roll() + roll() + roll() - 1.5) * w * 0.17, w * (0.0007 + roll() * 0.0011), 0, 7);
      cx.fill();
    }
    cx.restore();
    for (let i = 0; i < 260; i++) {
      const big = Math.pow(roll(), 9);
      cx.globalAlpha = 0.35 + roll() * 0.6;
      cx.fillStyle = roll() < 0.2 ? "#ffd9b8" : "#f2f5ff";
      cx.beginPath();
      cx.arc(roll() * w, roll() * h * 0.82, w * (0.0010 + big * 0.0034), 0, 7);
      cx.fill();
    }
    cx.globalAlpha = 1;
    ridge(cx, w, h, 420, 0.84, 0.10, 0.55, "#2a3147", "#3b3f52");
    ridge(cx, w, h, 87, 0.93, 0.09, 0.5, "#0d121d");
    glow(cx, w * 0.31, h * 0.945, w * 0.09, "#ffb762c0");
    cx.fillStyle = "#ffdc9a";
    cx.beginPath();
    cx.moveTo(w * 0.275, h * 0.957);
    cx.lineTo(w * 0.31, h * 0.924);
    cx.lineTo(w * 0.345, h * 0.957);
    cx.fill();
  },
  lake: (cx, w, h) => {
    const upper = () => {
      wash(cx, w, h, [[0, "#6f8ba3"], [0.6, "#b9c7cf"], [1, "#e6dccf"]], 0, 0.5);
      ridge(cx, w, h, 1204, 0.36, 0.20, 0.60, "#8898a8", "#b3bcc2");
      ridge(cx, w, h, 553, 0.43, 0.12, 0.55, "#55687a", "#7d8c96");
      const roll = dice(5);
      for (let i = 0; i < 46; i++) fir(cx, w * roll(), h * 0.502, h * (0.03 + roll() * 0.055), i % 2 ? "#2b3f43" : "#22343a", i + 8);
    };
    cx.save();
    cx.beginPath();
    cx.rect(0, 0, w, h * 0.5);
    cx.clip();
    upper();
    cx.restore();
    cx.save();
    cx.beginPath();
    cx.rect(0, h * 0.5, w, h * 0.5);
    cx.clip();
    cx.translate(0, h);
    cx.scale(1, -1);
    upper();
    cx.restore();
    wash(cx, w, h, [[0, "#22384a40"], [0.4, "#1c324480"], [1, "#0f2130e6"]], 0.5, 1);
    const roll = dice(63);
    for (let i = 0; i < 90; i++) {
      const near = Math.pow(roll(), 1.4);
      cx.globalAlpha = 0.05 + roll() * 0.13;
      cx.fillStyle = "#e8eef0";
      cx.fillRect(w * (roll() * 1.2 - 0.2), h * (0.505 + near * 0.49), w * (0.05 + near * 0.35), h * (0.0006 + near * 0.0022));
    }
    cx.globalAlpha = 1;
  },
  harbour: (cx, w, h) => {
    wash(cx, w, h, [[0, "#101725"], [0.55, "#1e2738"], [1, "#0c111c"]]);
    const roll = dice(214);
    const hues = ["#ffb45e", "#ff8a4c", "#ffd9a0", "#7fb4d8", "#e8604f", "#fff0d4"];
    for (let i = 0; i < 64; i++) {
      const far = roll();
      const r = w * (0.018 + far * 0.058);
      const x = roll() * w;
      const y = h * (0.44 + (roll() + roll() - 1) * 0.22);
      const hue = hues[Math.floor(roll() * hues.length)];
      cx.globalAlpha = 0.16 + roll() * 0.42;
      cx.fillStyle = hue;
      cx.beginPath();
      cx.arc(x, y, r, 0, 7);
      cx.fill();
      cx.globalAlpha *= 0.7;
      cx.lineWidth = r * 0.09;
      cx.strokeStyle = "#fff4e0";
      cx.beginPath();
      cx.arc(x, y, r * 0.95, 0, 7);
      cx.stroke();
      cx.globalAlpha *= 0.42;
      cx.fillRect(x - r * 0.6, h * 0.72, r * 1.2, h * (0.10 + roll() * 0.16));
    }
    cx.globalAlpha = 1;
    wash(cx, w, h, [[0, "#0c111c00"], [1, "#0a0e17f0"]], 0.70, 1);
    cx.fillStyle = "#0b101b";
    cx.fillRect(0, h * 0.695, w, h * 0.027);
  },
  moon: (cx, w, h) => {
    wash(cx, w, h, [[0, "#26374f"], [0.5, "#5b6f8b"], [0.78, "#a99fac"], [1, "#d3b8b0"]], 0, 0.72);
    glow(cx, w * 0.63, h * 0.25, w * 0.34, "#f6ead488");
    cx.fillStyle = "#fbf3e2";
    cx.beginPath();
    cx.arc(w * 0.63, h * 0.25, w * 0.047, 0, 7);
    cx.fill();
    ridge(cx, w, h, 3011, 0.60, 0.17, 0.62, "#c9d0dd", "#8f9bb0");
    ridge(cx, w, h, 1893, 0.72, 0.10, 0.5, "#8c9ab2", "#a9b4c6");
    ridge(cx, w, h, 640, 0.84, 0.07, 0.42, "#c3ccda", "#6f7f99");
    const roll = dice(8);
    for (let i = 0; i < 9; i++) fir(cx, w * (0.04 + roll() * 0.3), h * (0.9 + roll() * 0.05), h * (0.08 + roll() * 0.1), "#2b3648", i + 50);
    wash(
      cx,
      w,
      h,
      [
        [0, "#dfe5ee00"],
        [1, "#eef1f5a0"],
      ],
      0.86,
      1,
    );
  },
  grass: (cx, w, h) => {
    wash(cx, w, h, [[0, "#7a7466"], [0.35, "#c69a63"], [0.55, "#f0c583"], [0.75, "#8a6a3e"], [1, "#2c2416"]]);
    glow(cx, w * 0.62, h * 0.40, w * 0.62, "#fff0c4e8");
    const roll = dice(401);
    for (let i = 0; i < 26; i++)
      glow(cx, roll() * w, h * (0.42 + roll() * 0.45), w * (0.03 + roll() * 0.07), i % 3 ? "#ffdf9c50" : "#fff3d070");
    for (let i = 0; i < 150; i++) {
      const near = i / 150;
      const x = (roll() * 1.2 - 0.1) * w;
      const tall = h * (0.22 + roll() * 0.40) * (0.6 + near * 0.5);
      const lean = (roll() - 0.35) * w * 0.22;
      cx.strokeStyle = near < 0.5 ? "#b98a4a" : near < 0.8 ? "#6d4f27" : "#2a1f10";
      cx.globalAlpha = 0.35 + near * 0.6;
      cx.lineWidth = w * (0.002 + near * 0.0035);
      cx.beginPath();
      cx.moveTo(x, h * 1.02);
      cx.quadraticCurveTo(x, h - tall * 0.6, x + lean, h * 1.02 - tall);
      cx.stroke();
      if (roll() < 0.45) {
        cx.lineWidth *= 3.2;
        cx.lineCap = "round";
        cx.beginPath();
        cx.moveTo(x + lean * 0.86, h * 1.02 - tall * 0.95);
        cx.lineTo(x + lean * 1.08, h * 1.02 - tall * 1.05);
        cx.stroke();
      }
    }
    cx.globalAlpha = 1;
  },
  surf: (cx, w, h) => {
    wash(cx, w, h, [[0, "#1d4a55"], [0.35, "#35717a"], [0.52, "#8fb3ae"], [0.62, "#c8b795"], [1, "#b79b74"]]);
    const roll = dice(88);
    const edge = (at: number, seed: number) => {
      const r = dice(seed);
      const a = [r() * 6, r() * 6, r() * 6];
      return (x: number) => at + Math.sin(x * 4 + a[0]) * 0.022 + Math.sin(x * 9 + a[1]) * 0.010 + Math.sin(x * 23 + a[2]) * 0.004;
    };
    const band = (from: (x: number) => number, to: (x: number) => number, color: string, alpha: number) => {
      cx.globalAlpha = alpha;
      cx.fillStyle = color;
      cx.beginPath();
      for (let i = 0; i <= 60; i++) cx.lineTo((i / 60) * w, from(i / 60) * h);
      for (let i = 60; i >= 0; i--) cx.lineTo((i / 60) * w, to(i / 60) * h);
      cx.fill();
    };
    band(edge(0.60, 3), edge(0.72, 4), "#8a7352", 0.55);
    band(edge(0.40, 5), edge(0.63, 3), "#a9c9c2", 0.5);
    for (const [at, thick, seed] of [[0.16, 0.012, 12], [0.30, 0.03, 15], [0.45, 0.022, 21], [0.615, 0.02, 3]]) {
      const line = edge(at, seed);
      band(line, (x) => line(x) + thick * (0.6 + 0.4 * Math.sin(x * 31 + seed)), "#f4f6f1", 0.92);
      for (let i = 0; i < 190; i++) {
        const x = roll();
        const off = Math.pow(roll(), 2) * thick * 4.4;
        cx.globalAlpha = 0.25 + roll() * 0.5;
        cx.fillStyle = "#f4f6f1";
        cx.beginPath();
        cx.ellipse(x * w, (line(x) - off) * h, w * (0.003 + roll() * 0.010), h * (0.001 + roll() * 0.003), 0, 0, 7);
        cx.fill();
      }
    }
    for (let i = 0; i < 240; i++) {
      cx.globalAlpha = 0.10 + roll() * 0.12;
      cx.fillStyle = roll() < 0.5 ? "#7d6547" : "#e4d2b0";
      cx.fillRect(roll() * w, h * (0.72 + roll() * 0.28), w * 0.003, w * 0.002);
    }
    cx.globalAlpha = 1;
  },
  road: (cx, w, h) => {
    wash(cx, w, h, [[0, "#8a98a5"], [0.7, "#d5d3cd"], [1, "#e7ddcf"]], 0, 0.56);
    ridge(cx, w, h, 991, 0.52, 0.12, 0.55, "#98a4ae", "#bcc2c4");
    ridge(cx, w, h, 217, 0.565, 0.04, 0.5, "#76806f", "#8c9079");
    wash(cx, w, h, [[0, "#9a9670"], [0.4, "#7c7a50"], [1, "#4a4a30"]], 0.565, 1);
    const roll = dice(19);
    for (let i = 0; i < 420; i++) {
      const near = Math.pow(roll(), 1.5);
      cx.globalAlpha = 0.14 + roll() * 0.25;
      cx.strokeStyle = roll() < 0.5 ? "#c4b880" : "#3b3d26";
      cx.lineWidth = w * (0.001 + near * 0.002);
      const x = roll() * w;
      const y = h * (0.58 + near * 0.44);
      cx.beginPath();
      cx.moveTo(x, y);
      cx.lineTo(x + (roll() - 0.4) * w * 0.012, y - h * (0.004 + near * 0.034));
      cx.stroke();
    }
    cx.globalAlpha = 1;
    const track = (off: number, wide: number, color: string) => {
      cx.fillStyle = color;
      cx.beginPath();
      const at = (t: number) => 0.52 + Math.sin(t * 3.4) * 0.10 * (1 - t) + off * Math.pow(t, 1.7);
      for (let i = 0; i <= 40; i++) cx.lineTo((at(i / 40) - wide * Math.pow(i / 40, 1.7)) * w, (0.572 + 0.44 * Math.pow(i / 40, 1.6)) * h);
      for (let i = 40; i >= 0; i--) cx.lineTo((at(i / 40) + wide * Math.pow(i / 40, 1.7)) * w, (0.572 + 0.44 * Math.pow(i / 40, 1.6)) * h);
      cx.fill();
    };
    track(0, 0.30, "#a89a7c");
    track(-0.17, 0.065, "#c4b596");
    track(0.17, 0.065, "#c4b596");
    wash(cx, w, h, [[0, "#2b2a1c00"], [1, "#2b2a1c90"]], 0.7, 1);
  },
} satisfies Record<string, Scene>;
type SceneName = keyof typeof SCENES;

// ---- The pages -----------------------------------------------------------------------

const PAPER = "#e4ded2";
const PRINT = "#2a2723";
const SOFT = "#5d574e";
const CLOTH = "#2f4447";

type Sheet =
  | { kind: "end" }
  | { kind: "title"; title: string; line: string }
  | { kind: "full"; name: string; scene: SceneName }
  | { kind: "framed"; name: string; scene: SceneName; day?: string; text: string }
  | { kind: "pair"; name: string; scenes: [SceneName, SceneName]; text: string }
  | { kind: "words"; day: string; text: string };

const PAGES: Sheet[] = [
  { kind: "end" },
  { kind: "title", title: "Four days north", line: "Pictures from the first week of October" },
  { kind: "full", name: "The ridges at dawn", scene: "ridges" },
  { kind: "framed", name: "The sea at six", scene: "sea", day: "Thursday", text: "The wind dropped at six, so we stayed until the light had gone." },
  { kind: "framed", name: "The track", scene: "road", day: "Friday", text: "Eleven kilometres, one gate, nobody." },
  { kind: "full", name: "Fog in the firs", scene: "forest" },
  { kind: "full", name: "The tent under the stars", scene: "stars" },
  { kind: "framed", name: "The lake, early", scene: "lake", day: "Saturday", text: "Not a sound. The kettle was the loudest thing on the shore." },
  { kind: "pair", name: "Reeds in the evening, and the moon over the snow", scenes: ["grass", "moon"], text: "Reeds at five, the moon at seven." },
  { kind: "full", name: "Surf from the cliff", scene: "surf" },
  { kind: "full", name: "The harbour through a wet window", scene: "harbour" },
  { kind: "words", day: "Sunday", text: "We missed the early boat, on purpose. There was time for one more breakfast, for sand in both shoes, and for the shop that sells only rope and postcards.\n\nThe rest of the pictures are of dogs we met." },
  { kind: "framed", name: "The road home", scene: "ridges", text: "Home by dark. Next year, five days." },
  { kind: "end" },
];
const nameOf = (page: Sheet) =>
  page.kind === "end" ? "Endpaper" : page.kind === "title" ? page.title : page.kind === "words" ? page.day : page.name;

function Picture(props: { scene: SceneName; width: number; height: number }) {
  return (
    <Canvas draw={(cx, { width, height }) => SCENES[props.scene](cx, width, height)} style={{ width: props.width, height: props.height }} />
  );
}

/** One page as printed. The outer margin is on the right of odd pages. */
function Printed(props: { index: number; width: number; height: number }) {
  const page = PAGES[props.index];
  // Read where they are used, so that a page follows the size of the window.
  const width = () => props.width;
  const height = () => props.height;
  const k = () => clamp(props.width / 440, 0.82, 1.1);
  const margin = () => Math.round(props.width * 0.10);
  const inner = () => props.width - margin() * 2;
  const words = (text: string, size = 16) => (
    <Text style={{ fontSize: size * k(), lineHeight: size * 1.5 * k(), color: PRINT }}>{text}</Text>
  );
  const day = (text: string) => (
    <Text style={{ fontSize: 26 * k(), lineHeight: 32 * k(), fontWeight: "600", letterSpacing: -0.3, color: PRINT }}>{text}</Text>
  );
  const number = () => (
    <Text
      style={{
        position: "absolute",
        bottom: margin() * 0.55,
        [props.index % 2 ? "right" : "left"]: margin(),
        fontSize: 13 * k(),
        lineHeight: 18 * k(),
        fontVariant: ["tabular-nums"],
        color: SOFT,
      }}
    >
      {props.index}
    </Text>
  );
  const box = () =>
    ({ width: width(), height: height(), overflow: "hidden", backgroundColor: page.kind === "end" ? "#8f9c97" : PAPER }) as const;
  if (page.kind === "end") return <View style={box()} />;
  if (page.kind === "full") {
    return (
      <View style={box()}>
        <Picture scene={page.scene} width={width()} height={height()} />
      </View>
    );
  }
  if (page.kind === "title") {
    return (
      <View style={{ ...box(), paddingHorizontal: margin(), justifyContent: "center", gap: 10 }}>
        <Text style={{ fontSize: 40 * k(), lineHeight: 46 * k(), fontWeight: "700", letterSpacing: -0.9, color: PRINT }}>{page.title}</Text>
        <Text style={{ fontSize: 16 * k(), lineHeight: 24 * k(), color: SOFT }}>{page.line}</Text>
      </View>
    );
  }
  if (page.kind === "words") {
    return (
      <View style={{ ...box(), padding: margin(), gap: 14 * k(), justifyContent: "center" }}>
        {day(page.day)}
        {words(page.text, 17)}
        {number()}
      </View>
    );
  }
  if (page.kind === "pair") {
    const half = () => (inner() - 10) / 2;
    return (
      <View style={{ ...box(), padding: margin(), gap: 18 * k(), justifyContent: "center" }}>
        <View style={{ flexDirection: "row", gap: 10 }}>
          {page.scenes.map((scene) => (
            <Picture scene={scene} width={half()} height={Math.round(half() * 1.5)} />
          ))}
        </View>
        {words(page.text)}
        {number()}
      </View>
    );
  }
  return (
    <View style={{ ...box(), padding: margin(), gap: 8 * k() }}>
      <View style={{ marginBottom: 8 * k() }}>
        <Picture scene={page.scene} width={inner()} height={Math.round(height() * (page.day ? 0.58 : 0.62))} />
      </View>
      {page.day && day(page.day)}
      {words(page.text)}
      {number()}
    </View>
  );
}

// ---- The screen ----------------------------------------------------------------------

const INK = "#f4f5f7";
const QUIET = "#a9afba";
/** The keyboard's focus, light enough for the dark table. */
const FOCUS = { outlineWidth: 2, outlineStyle: "solid", outlineColor: "#8fc1ff", outlineOffset: 2 } as const;
interface Stage {
  width: number;
  height: number;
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
        cx.lineWidth = 1.8;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        GLYPHS[props.name](cx);
      }}
    />
  );
}

function LeafView(props: {
  book: Book;
  it: Leaf;
  paper: Paper;
  single: boolean;
  spine: { x: number; y: number };
  box: Stage;
  front: number;
  back?: number;
}) {
  const { it, book } = props;
  const flying = () => book.air().includes(it);
  const slant = (): AnimatedNode =>
    book.pan.y
      .interpolate({ inputRange: [-props.paper.height / 2, props.paper.height / 2], outputRange: [-0.3, 0.3], extrapolate: "clamp" })
      .mul(it.hold)
      .add(it.tip);
  return (
    <View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        pointerEvents: "none",
        opacity: flying() ? 1 : 0,
        zIndex: flying() ? (it.over() ? 20 + book.air().indexOf(it) : 20 - book.air().indexOf(it)) : 1,
      }}
    >
      <ShaderEffect
        source={LEAF}
        uniforms={{
          page: [props.paper.width, props.paper.height],
          spine: [props.spine.x, props.spine.y],
          eye: [props.paper.eye, props.paper.high],
          turn: it.turn,
          hold: it.hold,
          pull: book.pan.x.add(it.reach),
          grab: it.grab,
          at: book.pan.y.mul(it.hold).div(props.paper.height).add(it.at),
          slant: slant(),
          way: it.way,
          single: props.single ? 1 : 0,
          paper: PAPER,
        }}
        style={{ width: props.box.width, height: props.box.height }}
      >
        <View style={{ position: "absolute", left: props.spine.x, top: props.spine.y }}>
          <Printed index={props.front} width={props.paper.width} height={props.paper.height} />
        </View>
        {props.back !== undefined && (
          <View style={{ position: "absolute", left: props.spine.x - props.paper.width, top: props.spine.y }}>
            <Printed index={props.back} width={props.paper.width} height={props.paper.height} />
          </View>
        )}
      </ShaderEffect>
    </View>
  );
}

function Screen(props: { stage: Stage }) {
  const single = computed(() => props.stage.width < 700);
  /** Openings: pairs of pages, or, one at a time, the pages without the endpapers. */
  const count = () => (single() ? PAGES.length - 2 : PAGES.length / 2);
  const foot = () => 116 + safeArea().bottom;
  const size = computed(() => {
    const { width, height } = props.stage;
    const room = height - foot() - 76 - safeArea().top;
    const shape = single() ? 0.71 : 0.76;
    const wide = single() ? width - 44 : Math.min(500, (width - 150) / 2);
    const tall = Math.max(160, Math.min(room, wide / shape));
    return { width: Math.round(Math.min(wide, tall * shape)), height: Math.round(tall) };
  });
  const paper = computed<Paper>(() => ({ ...size(), eye: single() ? size().width / 2 : 0, high: size().width * 8 }));
  const EDGE = 58;
  /** The view the book lies in, and the top of its spine in there. */
  const box = () => ({ width: single() ? props.stage.width : size().width * 2 + EDGE * 2, height: size().height + EDGE * 2 });
  const spine = () => ({ x: single() ? Math.round((props.stage.width - size().width) / 2) : size().width + EDGE, y: EDGE });
  const top = () => Math.round(safeArea().top + (props.stage.height - foot() - safeArea().top - size().height) / 2 + 8 - EDGE);

  // It lies open at the first pictures; the title page is one turn back.
  const book = createBook(count, single, paper, 1);
  // The other way of showing pages starts at the same page.
  let was = single();
  effect(() => {
    const now = single();
    untracked(() => {
      if (now === was) return;
      was = now;
      book.settle();
      const here = book.at();
      book.at.set(now ? clamp(here * 2 - 1, 0, count() - 1) : Math.floor((here + 1) / 2));
    });
  });

  const rightOf = (opening: number) => (single() ? opening + 1 : opening * 2 + 1);
  const leftOf = (opening: number) => (single() ? -1 : opening * 2);
  /** What lies flat: on the left what the lowest leaf in the air uncovers there, on the right what the highest does. */
  const flat = computed(() => ({
    left: leftOf(Math.min(book.at(), ...book.air().map((it) => it.low))),
    right: rightOf(Math.max(book.at(), ...book.air().map((it) => it.high))),
  }));

  const next = () => book.go(book.at() + 1);
  const previous = () => book.go(book.at() - 1);
  keymap.bind("right", next);
  keymap.bind("left", previous);
  keymap.bind("home", () => book.go(0));
  keymap.bind("end", () => book.go(count() - 1));

  let touch: { x: number; y: number; px: number } | undefined;
  let down = { x: 0, y: 0 };
  const held = signal(false);
  const pageIn = (x: number, y: number, way: 1 | -1) => {
    held.set(true);
    void book.take(x, clamp(y / size().height, 0, 1), way);
  };

  const label = () => {
    const pages = single() ? [rightOf(book.at())] : [leftOf(book.at()), rightOf(book.at())];
    return pages.filter((i) => PAGES[i].kind !== "end").map((i) => nameOf(PAGES[i])).join(", ");
  };
  const turned = () => (count() > 1 ? book.at() / (count() - 1) : 0);
  const thick = () => ({ left: 2 + turned() * 7, right: 2 + (1 - turned()) * 7 });

  const Arrow = (arrow: { id: string; label: string; icon: "back" | "chevron"; off: boolean; onPress: () => void }) => (
    <Button
      testID={arrow.id}
      accessibilityLabel={arrow.label}
      disabled={arrow.off}
      onPress={arrow.onPress}
      activeStyle={{ scale: 0.97 }}
      hoverStyle={{ backgroundColor: "#2a2f3a" }}
      focusVisibleStyle={FOCUS}
      style={{
        width: 44,
        height: 44,
        borderRadius: 22,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: "#20242d",
        opacity: arrow.off ? 0.4 : 1,
        transitionProperty: "background-color, scale, opacity",
        transitionDuration: 120,
      }}
    >
      <Icon name={arrow.icon} size={18} tint={INK} />
    </Button>
  );

  return (
    <View style={{ flex: 1, backgroundColor: "#0e1016" }}>
      <View
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          top: 0,
          bottom: 0,
          pointerEvents: "none",
          backgroundImage: "radial-gradient(circle at 38% 34%, #23262e 0%, #171a21 48%, #0e1016 100%)",
        }}
      />

      <View
        style={{ position: "absolute", left: (props.stage.width - box().width) / 2, top: top(), width: box().width, height: box().height }}
      >
        {/* The cover's boards, and the pages under those that are open. */}
        <View
          style={{
            position: "absolute",
            left: single() ? -40 : EDGE - 16,
            width: single() ? spine().x + size().width + 40 + 13 : size().width * 2 + 32,
            top: EDGE - 7,
            height: size().height + 14,
            borderRadius: 5,
            backgroundColor: CLOTH,
            boxShadow: "0 18px 44px rgba(0,0,0,0.55), 0 3px 8px rgba(0,0,0,0.5)",
          }}
        />
        <View
          style={{
            position: "absolute",
            left: spine().x,
            width: size().width + thick().right,
            top: EDGE,
            height: size().height,
            borderRadius: 1,
            backgroundColor: "#a49d90",
            backgroundImage: "repeating-linear-gradient(to right, rgba(0,0,0,0.22) 0px, rgba(0,0,0,0) 1px, rgba(0,0,0,0) 2px)",
          }}
        />
        <View
          style={{
            position: "absolute",
            right: box().width - spine().x,
            width: size().width + thick().left,
            top: EDGE,
            height: size().height,
            borderRadius: 1,
            backgroundColor: single() ? PAPER : "#a49d90",
            backgroundImage: single()
              ? undefined
              : "repeating-linear-gradient(to right, rgba(0,0,0,0.22) 0px, rgba(0,0,0,0) 1px, rgba(0,0,0,0) 2px)",
          }}
        />

        {PAGES.map((page, i) => {
          const onRight = () => single() || i % 2 === 1;
          const shown = () => flat().left === i || flat().right === i;
          return (
            <View
              accessible={shown()}
              role="image"
              accessibilityLabel={
                page.kind === "words" || page.kind === "framed" || page.kind === "pair"
                  ? `Page ${i}. ${nameOf(page)}. ${page.text}`
                  : page.kind === "end"
                    ? "Endpaper"
                    : `Page ${i}. ${nameOf(page)}`
              }
              accessibilityElementsHidden={!shown()}
              importantForAccessibility={shown() ? "auto" : "no-hide-descendants"}
              style={{
                position: "absolute",
                left: spine().x - (onRight() ? 0 : size().width),
                top: EDGE,
                width: size().width,
                height: size().height,
                opacity: shown() ? 1 : 0,
                transitionProperty: "opacity",
                transitionDuration: reduceMotion() ? 140 : 0,
              }}
            >
              <Printed index={i} width={size().width} height={size().height} />
            </View>
          );
        })}

        {[1, 0].map((left) => (
          <Shader
            source={SHADE}
            uniforms={{ left }}
            style={{
              position: "absolute",
              left: spine().x - left * size().width,
              top: EDGE,
              width: size().width,
              height: size().height,
              pointerEvents: "none",
            }}
          />
        ))}

        <Each of={book.mounted()} key={(it: Leaf) => it.key}>
          {(item) => (
            <LeafView
              book={book}
              it={item()}
              paper={paper()}
              single={single()}
              spine={spine()}
              box={box()}
              front={rightOf(item().low)}
              back={single() ? undefined : leftOf(item().high)}
            />
          )}
        </Each>

        <View
          testID="hand"
          accessibilityElementsHidden
          importantForAccessibility="no-hide-descendants"
          pan={book.pan}
          onTouchStart={(e) => {
            // The view starts 10 points above the pages.
            touch = { x: e.locationX - spine().x, y: e.locationY - 10, px: e.pageX };
            down = touch;
          }}
          onTouchMove={(e) => {
            if (!touch) return;
            const dx = e.pageX - touch.px;
            if (Math.abs(dx) < 1) return;
            if (!book.holding()) pageIn(touch.x, touch.y, single() ? (dx < 0 ? 1 : -1) : touch.x > 0 ? 1 : -1);
            book.nudge(dx);
          }}
          onTouchEnd={() => {
            // Let go before it became a drag.
            if (touch && book.holding()) book.release({ x: 0, y: 0 }, { x: 0 });
            touch = undefined;
            held.set(false);
          }}
          onPanStart={() => {
            touch = undefined;
            book.start();
          }}
          onPanEnd={(e) => {
            held.set(false);
            book.release({ x: e.value?.x ?? 0, y: e.value?.y ?? 0 }, e.cancelled ? { x: 0 } : e.velocity);
          }}
          onPress={() => {
            const height = clamp(down.y / size().height, 0, 1);
            book.go(book.at() + (down.x > (single() ? size().width * 0.3 : 0) ? 1 : -1), height);
          }}
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            top: EDGE - 10,
            bottom: EDGE - 10,
            zIndex: 40,
            cursor: held() ? "grabbing" : "grab",
          }}
        />
      </View>

      <View style={{ position: "absolute", left: 0, right: 0, bottom: 18 + safeArea().bottom, alignItems: "center", gap: 6 }}>
        <Text accessibilityLiveRegion="polite" style={{ fontSize: 14, lineHeight: 20, color: QUIET }}>
          {label()}
        </Text>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 14 }}>
          {!single() && <Arrow id="previous" label="Previous pages" icon="back" off={book.at() === 0} onPress={previous} />}
          <View role="toolbar" accessibilityLabel="Pages" style={{ flexDirection: "row", alignItems: "center" }}>
            {Array.from({ length: count() }, (_, opening) => {
              const here = () => book.at() === opening;
              const pages = single() ? [rightOf(opening)] : [leftOf(opening), rightOf(opening)];
              return (
                <Button
                  accessibilityLabel={`Go to ${pages.filter((i) => PAGES[i].kind !== "end").map((i) => nameOf(PAGES[i])).join(", ")}`}
                  accessibilityState={{ selected: here() }}
                  onPress={() => book.go(opening)}
                  activeStyle={{ scale: 0.97 }}
                  hoverStyle={{ opacity: 1 }}
                  focusVisibleStyle={{ ...FOCUS, outlineOffset: -2, borderRadius: 8, opacity: 1 }}
                  style={{
                    height: 48,
                    paddingHorizontal: single() ? 2 : 6,
                    justifyContent: "center",
                    opacity: here() ? 1 : 0.55,
                    transitionProperty: "opacity, scale",
                    transitionDuration: 160,
                  }}
                >
                  <View
                    style={{
                      flexDirection: "row",
                      gap: 1,
                      padding: 2,
                      borderRadius: 4,
                      borderWidth: 1.5,
                      borderColor: here() ? INK : "#ffffff00",
                    }}
                  >
                    {pages.map((i) => (
                      <Thumb page={PAGES[i]} width={single() ? Math.min(17, Math.floor((props.stage.width - 12) / count()) - 11) : 20} />
                    ))}
                  </View>
                </Button>
              );
            })}
          </View>
          {!single() && <Arrow id="next" label="Next pages" icon="chevron" off={book.at() === count() - 1} onPress={next} />}
        </View>
      </View>
    </View>
  );
}

/** A page as small as a stamp: its picture, or lines for its words. */
function Thumb(props: { page: Sheet; width: number }) {
  const { page } = props;
  const scene = page.kind === "full" || page.kind === "framed" ? page.scene : page.kind === "pair" ? page.scenes[0] : undefined;
  return (
    <Canvas
      style={{ width: props.width, height: props.width * 1.3, pointerEvents: "none" }}
      draw={(cx) => {
        const width = 20;
        const height = 26;
        cx.scale(props.width / width, props.width / width);
        cx.fillStyle = page.kind === "end" ? "#8f9c97" : PAPER;
        cx.fillRect(0, 0, width, height);
        cx.save();
        if (scene) {
          const framed = page.kind !== "full";
          if (framed) cx.translate(2.5, 3);
          cx.beginPath();
          cx.rect(0, 0, framed ? width - 5 : width, framed ? 15 : height);
          cx.clip();
          SCENES[scene](cx, framed ? width - 5 : width, framed ? 15 : height);
        }
        cx.restore();
        if (page.kind === "end" || page.kind === "full") return;
        cx.fillStyle = "#6b645a";
        const from = scene ? 20.5 : 10;
        cx.fillRect(3, from, page.kind === "title" ? 12 : 9, 1.6);
        cx.fillRect(3, from + 3, 13, 0.8);
        if (page.kind === "words") cx.fillRect(3, from + 5, 11, 0.8);
      }}
    />
  );
}

function App() {
  setColorScheme("dark");
  const stage = signal<Stage>({ width: 0, height: 0 });
  // Changes once, so the book stays open at its page when the window changes size.
  const ready = computed(() => stage().width > 0 && stage().height > 0);
  return (
    <View
      style={{ flex: 1, overflow: "hidden", backgroundColor: "#0e1016" }}
      onLayout={({ bounds }) => stage.set({ width: bounds.size.width, height: bounds.size.height })}
    >
      {ready() && <Screen stage={stage()} />}
    </View>
  );
}

mount(() => <App />);
