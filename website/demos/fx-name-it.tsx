// Naming something new, seen where the name will really be: over the shop, on the bag, on the tag. Typing changes all
// three at once and only the letters that are new settle in: metal ones drop onto their pins, ink soaks into the paper,
// the stamp comes down. A name breaks into the lines that let it stand largest and is then measured, so short and long
// ones both fill their place. Names worth keeping stay as chips, one press from each other.
//
// The letters are real text, set by the platform with its kerning and joining. `ShaderEffect` hands their picture to a
// few lines of WGSL that turn it into its material. The color a letter is set in is a message to the shader: red marks
// the letters that are new, blue tells one change from the next. One native value, `settle`, then brings them in, so
// nothing runs per letter and nothing runs once they have settled.
//
// What to take: `Fitted` sets a name as large as its place allows. METAL and PRINTED turn any text into a material, and
// `createNaming` keeps the names.
import {
  announce,
  cleanup,
  createAnimatedValue,
  mount,
  reduceMotion,
  Scroll,
  Shader,
  ShaderEffect,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import type { AnimatedValue, InputRef, JSX } from "nsh";
import { Button, Input, Tab, Tabs } from "nsh/base";

const ui = { page: "#0e1016", surface: "#171a21", text: "#f1f2f4", mid: "#a4a9b5", note: "#e3b877" };
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#f1f2f4]";

// ---------------------------------------------------------------- fitting a name

// No letter spacing: the picture a `ShaderEffect` takes of its text leaves it out, while the layout counts it.
const FACES = [
  { id: "serif", label: "Serif", family: "Georgia, serif", weight: "700" },
  { id: "sans", label: "Sans", family: "system-ui", weight: "700" },
  { id: "mono", label: "Mono", family: "monospace", weight: "600" },
] as const;
type Face = (typeof FACES)[number];

/** Breaks `words` into `count` lines: the longest as short as can be, and the others as even as that allows. */
function breakInto(words: string[], count: number): string[] {
  if (count === 1 || words.length === 1) return [words.join(" ")];
  let best: string[] = [];
  let cost = Infinity;
  for (let i = 1; i <= words.length - (count - 1); i++) {
    const lines = [words.slice(0, i).join(" "), ...breakInto(words.slice(i), count - 1)];
    const uneven = Math.max(...lines.map((line) => line.length)) * 1e4 + lines.reduce((sum, line) => sum + line.length ** 2, 0);
    if (uneven < cost) [best, cost] = [lines, uneven];
  }
  return best;
}

const LEADING = 1.12;

/** The break that lets the letters stand largest in a box, guessed from how wide letters usually are. */
function layout(text: string, width: number, height: number, most: number): string[] {
  const words = text.trim().split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  let best: string[] = [];
  let size = 0;
  for (let count = 1; count <= Math.min(most, words.length); count++) {
    const lines = breakInto(words, count);
    const fits = Math.min(width / (Math.max(...lines.map((line) => line.length)) * 0.58), height / (count * LEADING));
    if (fits > size * 1.08) [best, size] = [lines, fits];
  }
  return best;
}

/** The name as it is shown, and which part of it the last change brought in. */
type Change = { text: string; from: number; to: number; turn: number };

/** What `next` has that `last` had not: all between their common beginning and their common end. */
function compare(last: Change, next: string, all = false): Change {
  const least = Math.min(last.text.length, next.length);
  let from = 0;
  while (!all && from < least && last.text[from] === next[from]) from++;
  let end = 0;
  while (!all && end < least - from && last.text[last.text.length - 1 - end] === next[next.length - 1 - end]) end++;
  return { text: next, from, to: next.length - end, turn: 1 - last.turn };
}

/** The pieces of one line, starting at `start` in the whole name: before the change, new, and after it. */
function runs(line: string, start: number, change: Change) {
  const a = Math.max(0, Math.min(line.length, change.from - start));
  const b = Math.max(a, Math.min(line.length, change.to - start));
  return [
    { text: line.slice(0, a), fresh: false },
    { text: line.slice(a, b), fresh: true },
    { text: line.slice(b), fresh: false },
  ].filter((run) => run.text);
}

const PROBE = 50;

/** The name as large as `width` by `height` lets it be. */
function Fitted(props: { change: Change; upper?: boolean; face: Face; width: number; height: number; lines: number; largest: number }) {
  const lines = () => {
    let start = 0;
    return layout(props.change.text, props.width, props.height, props.lines).map((text) => {
      const line = { text, start };
      start += text.length + 1;
      return line;
    });
  };
  const shown = (text: string) => (props.upper ? text.toUpperCase() : text);
  const probe = signal(0);
  const size = () => {
    const wide = probe() ? (props.width / probe()) * PROBE : 0;
    return Math.floor(Math.min(wide, props.height / (Math.max(1, lines().length) * LEADING), props.largest) * 2) / 2;
  };
  const type = (px: number) => ({ fontFamily: props.face.family, fontWeight: props.face.weight, fontSize: px, lineHeight: px * LEADING });
  const mark = (fresh: boolean) => `rgb(${fresh ? 255 : 0}, 0, ${props.change.turn * 255})`;
  return (
    <View style={{ width: props.width, height: props.height, alignItems: "center", justifyContent: "center" }}>
      {/* Set once at a known size, out of sight: its width tells how large the visible letters may be. */}
      <View
        accessibilityElementsHidden
        style={{ position: "absolute", left: 0, top: 0, width: 4000, alignItems: "flex-start", opacity: 0, pointerEvents: "none" }}
      >
        <View onLayout={(e) => probe.set(e.bounds.size.width)}>
          <Each of={lines()} key={(_, i) => i}>{(line) => <Text style={type(PROBE)}>{shown(line().text)}</Text>}</Each>
        </View>
      </View>
      <Each of={lines()} key={(_, i) => i}>
        {(line) => (
          <Text style={{ ...type(size() || 1), opacity: size() ? 1 : 0, numberOfLines: 1, marginHorizontal: -12 }}>
            <Each of={runs(line().text, line().start, props.change)} key={(_, i) => i}>
              {(run) => <Text style={{ color: mark(run().fresh) }}>{shown(run().text)}</Text>}
            </Each>
          </Text>
        )}
      </Each>
    </View>
  );
}

// ---------------------------------------------------------------- the materials

const NOISE = /* wgsl */ `
fn hash(p: vec2f) -> f32 { return fract(sin(dot(p, vec2f(127.1, 311.7))) * 43758.5453); }
fn noise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = p - i;
  let u = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), u.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), u.x), u.y);
}`;

/**
 * `letter(p, lift)`: how much of a letter covers `p`, in x those that were there, in y the new ones, which stand
 * `lift` points higher. `arrived(p)`: how far the new ones have come, from left to right when there are several.
 */
const SETTLING = /* wgsl */ `
fn letter(p: vec2f, lift: f32) -> vec2f {
  let was = sample_content(p / nsh.size);
  let c = sample_content((p + vec2f(0.0, lift)) / nsh.size);
  let turn = uniforms.turn > 0.5;
  let old = select(1.0, 0.0, was.r > 0.5 && (was.b > 0.5) == turn);
  let fresh = select(0.0, 1.0, c.r > 0.5 && (c.b > 0.5) == turn);
  return vec2f(was.a * old, c.a * fresh);
}
fn arrived(p: vec2f) -> f32 {
  let k = clamp(uniforms.settle * (1.0 + uniforms.several) - uniforms.several * p.x / nsh.size.x, 0.0, 1.0);
  return 1.0 - pow(1.0 - k, 3.0);
}`;

/** Letters cut from brushed brass, held a little off the board by pins: a side, a lit edge and a soft shadow. */
const METAL = /* wgsl */ `struct Uniforms { settle: f32, several: f32, turn: f32 }
${NOISE}${SETTLING}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let deep = clamp(nsh.size.y * 0.030, 1.2, 3.6);
  let come = arrived(p);
  let lift = (1.0 - come) * deep * 6.0;
  let there = smoothstep(0.0, 0.5, come);
  let ink = letter(p, lift);
  let face = max(ink.x, ink.y * there);
  var side = 0.0;
  for (var i = 1; i <= 4; i++) { let s = letter(p - vec2f(0.35, 1.0) * deep * f32(i) / 4.0, lift); side = max(side, max(s.x, s.y * there)); }
  var shadow = 0.0;
  for (var i = 0; i < 12; i++) {
    let a = f32(i) * 2.399963;
    
    // The shadow waits on the board: wide and faint while the letter is still above it.
    let s = letter(p - vec2f(0.9, 2.6) * deep - vec2f(cos(a), sin(a)) * sqrt(f32(i) / 12.0) * deep * (1.5 + 3.0 * (1.0 - come)), 0.0);
    shadow += max(s.x, s.y * come) / 12.0;
  }
  let below = letter(p + vec2f(0.4, 0.9), lift);
  let above = letter(p - vec2f(0.4, 0.9), lift);
  let edge = clamp(max(below.x, below.y) - max(above.x, above.y), -1.0, 1.0);
  let brushed = 0.05 * (noise(vec2f(p.x * 0.10, p.y * 2.4)) - 0.5);
  let brass = mix(vec3f(0.93, 0.79, 0.53), vec3f(0.80, 0.63, 0.36), uv.y) + brushed + 0.16 * edge;
  var color = mix(vec3f(0.0, 0.03, 0.02), vec3f(0.42, 0.31, 0.15), side);
  color = mix(color, brass, face);
  return vec4f(color, max(face, max(side, shadow * 0.42)));
}`;

/**
 * Ink on paper: the fibres let a little of it through and the edge is not quite straight. Printed ink (`dry` 0) soaks
 * in along the fibres; a stamp (`dry` 1) comes down at once and dries lighter.
 */
const PRINTED = /* wgsl */ `struct Uniforms { ink: vec3f, dry: f32, settle: f32, several: f32, turn: f32 }
${NOISE}${SETTLING}

fn shade(uv: vec2f) -> vec4f {
  // A stamp is never put down quite straight.
  let turned = -0.12 * uniforms.dry;
  let q = (uv - 0.5) * nsh.size;
  let p = vec2f(q.x * cos(turned) + q.y * sin(turned), q.y * cos(turned) - q.x * sin(turned)) + 0.5 * nsh.size;
  let off = (vec2f(noise(p * 0.9), noise(p * 0.9 + 40.0)) - 0.5) * (0.28 + 0.34 * uniforms.dry);
  let ink = letter(p + off, 0.0);
  let fibre = noise(vec2f(p.x * 0.7, p.y * 2.6));
  let come = arrived(p);
  let soaked = smoothstep(0.75 * fibre, 0.75 * fibre + 0.25, come);
  let pressed = smoothstep(0.10, 0.45, uniforms.settle);
  let a = max(ink.x, ink.y * mix(soaked, pressed, uniforms.dry));
  let wet = ink.y * uniforms.dry * (1.0 - come);
  let blot = noise(p * 0.05 + 7.0);
  let bare = smoothstep(0.80, 1.0, noise(p * 1.3 + 13.0)) * uniforms.dry;
  return vec4f(uniforms.ink * (1.0 - 0.45 * wet), a * (1.0 - 0.10 * fibre - 0.12 * uniforms.dry * blot - 0.40 * bare));
}`;

// ---------------------------------------------------------------- the three places

const SHAPES = /* wgsl */ `
fn box(p: vec2f, center: vec2f, half_size: vec2f, r: f32) -> f32 {
  let q = abs(p - center) - half_size + r;
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
fn fill(d: f32) -> f32 { return 1.0 - smoothstep(-0.5 / nsh.scale, 0.5 / nsh.scale, d); }`;

/** A shop front in one color of paint: the board over the window, the door, and the light that is on inside. */
const SHOP = /* wgsl */ `${SHAPES}
// The goods: y grows upwards from the shelf, one unit is a hundredth of the picture's height, e is one point.
fn on(c: vec3f, d: f32, e: f32, color: vec3f) -> vec3f { return mix(c, color, clamp(0.5 - d / e, 0.0, 1.0)); }
fn oval(p: vec2f, at: vec2f, r: vec2f, turn: f32) -> f32 {
  let q = p - at;
  let k = vec2f(q.x * cos(turn) + q.y * sin(turn), q.y * cos(turn) - q.x * sin(turn));
  return (length(k / r) - 1.0) * min(r.x, r.y);
}
fn goods_left(p: vec2f, under: vec3f, e: f32) -> vec3f {
  var c = under;
  // A vase with one twig.
  let v = p - vec2f(-9.0, 0.0);
  let bow = 1.2 * sin(v.y * 0.13);
  c = on(c, max(abs(v.x - bow) - 0.22, abs(v.y - 18.0) - 8.0), e, vec3f(0.30, 0.25, 0.17));
  for (var i = 0; i < 5; i++) {
    let y = 17.5 + f32(i) * 2.0;
    let side = select(-1.0, 1.0, i % 2 == 0);
    c = on(c, oval(v, vec2f(1.2 * sin(y * 0.13) + side * 1.7, y + 0.8), vec2f(1.9, 0.85), side * 0.6), e, vec3f(0.36, 0.37, 0.24));
  }
  let up = clamp(v.y / 11.5, 0.0, 1.0);
  let wide = 2.1 + 2.7 * pow(sin(3.14159 * pow(up, 0.72) * 0.93 + 0.12), 1.4);
  let body = max(abs(v.x) - wide, abs(v.y - 5.75) - 5.75);
  c = on(c, body, e, vec3f(0.80, 0.71, 0.57) * (0.93 - 0.05 * v.x));
  // Three books, lying.
  let b = p - vec2f(9.0, 0.0);
  c = on(c, box(b, vec2f(0.0, 1.3), vec2f(7.0, 1.25), 0.3), e, vec3f(0.33, 0.37, 0.36));
  c = on(c, box(b, vec2f(0.6, 3.7), vec2f(6.2, 1.05), 0.3), e, vec3f(0.60, 0.33, 0.23));
  c = on(c, box(b, vec2f(-0.4, 5.8), vec2f(5.6, 0.95), 0.3), e, vec3f(0.74, 0.62, 0.42));
  c = on(c, max(abs(b.x + 4.6) - 0.35, abs(b.y - 1.3) - 1.25), e, vec3f(0.60, 0.55, 0.42));
  return on(c, max(abs(b.x - 4.4) - 0.35, abs(b.y - 3.7) - 1.05), e, vec3f(0.76, 0.58, 0.42));
}
fn goods_right(p: vec2f, under: vec3f, e: f32) -> vec3f {
  var c = under;
  // Folded cloth: each piece shows its round fold on one side.
  let f = p - vec2f(-9.0, 0.0);
  let cloth = array<vec3f, 4>(vec3f(0.69, 0.60, 0.46), vec3f(0.45, 0.47, 0.37), vec3f(0.80, 0.72, 0.59), vec3f(0.62, 0.41, 0.30));
  for (var i = 0; i < 4; i++) {
    let y = 1.3 + f32(i) * 2.5;
    let x = 0.5 * sin(f32(i) * 2.4);
    let d = box(f, vec2f(x, y), vec2f(6.8 - 0.35 * f32(i), 1.22), 1.15);
    c = on(c, d, e, cloth[i]);
    c = on(c, max(abs(f.y - y) - 0.09, max(-(f.x - x + 5.4), d + 0.3)), e, cloth[i] * 0.72);
  }
  // A plant in a small pot.
  let q = p - vec2f(9.5, 0.0);
  for (var i = 0; i < 7; i++) {
    let a = (f32(i) - 3.0) * 0.40;
    let reach = 7.4 - 0.45 * abs(f32(i) - 3.0);
    let tone = select(vec3f(0.29, 0.36, 0.24), vec3f(0.36, 0.43, 0.28), i % 2 == 0);
    c = on(c, oval(q, vec2f(sin(a), cos(a)) * reach + vec2f(0.0, 5.5), vec2f(1.65, 5.2), -a), e, tone);
  }
  let pot = max(abs(q.x) - 2.9 - 0.16 * q.y, abs(q.y - 3.3) - 3.3);
  c = on(c, pot, e, vec3f(0.64, 0.42, 0.29));
  return on(c, box(q, vec2f(0.0, 6.4), vec2f(4.4, 0.8), 0.2), e, vec3f(0.70, 0.47, 0.33));
}
fn shade(uv: vec2f) -> vec4f {
  let s = nsh.size;
  let p = uv * s;
  let u = s.y / 100.0;
  let paint = vec3f(0.125, 0.245, 0.215);
  var c = paint * (1.05 - 0.12 * uv.y);
  // The board, with a cornice above and a shadow under its lower edge.
  c = mix(c, paint * 1.18, fill(box(p, vec2f(s.x * 0.5, 22.0 * u), vec2f(s.x * 0.5 - 4.0 * u, 16.0 * u), 0.6 * u)));
  c = mix(c, paint * 1.42, fill(box(p, vec2f(s.x * 0.5, 4.4 * u), vec2f(s.x * 0.5 - 2.0 * u, 1.1 * u), 0.3 * u)));
  c *= 1.0 - 0.40 * smoothstep(3.6, 0.0, abs(p.y / u - 41.6) + select(0.0, 9.0, p.y / u < 40.2));
  // The window and the door.
  let door = vec2f(s.x - 21.0 * u, 69.0 * u);
  let split = s.x - 41.0 * u;
  let window = vec2f((6.0 * u + split) * 0.5, 63.0 * u);
  let pane = vec2f((split - 6.0 * u) * 0.5, 18.0 * u);
  let glow = mix(vec3f(0.80, 0.62, 0.38), vec3f(0.33, 0.25, 0.19), smoothstep(44.0, 84.0, p.y / u));
  let frame = max(fill(box(p, window, pane + 1.3 * u, 0.6 * u)), fill(box(p, door, vec2f(14.0, 25.5) * u, 0.6 * u)));
  c = mix(c, paint * 0.62, frame);
  var glass = fill(box(p, window, pane, 0.3 * u));
  glass *= 1.0 - fill(abs(p.x - window.x) - 0.6 * u);
  let light = fill(box(p, door + vec2f(0.0, -5.0 * u), vec2f(10.0, 17.0) * u, 0.3 * u));
  c = mix(c, glow * 0.82, max(glass, light));
  // What stands in the window, in quiet colors, each half around its own middle.
  let half_pane = pane.x * 0.5;
  let left = vec2f(p.x - window.x + half_pane, 76.0 * u - p.y) / u;
  let right = vec2f(p.x - window.x - half_pane, 76.0 * u - p.y) / u;
  let shelf = fill(box(p, vec2f(window.x, 77.0 * u), vec2f(pane.x, 1.0 * u), 0.0));
  var goods = goods_left(left, c, 1.0 / u);
  goods = goods_right(right, goods, 1.0 / u);
  c = mix(c, mix(goods, vec3f(0.24, 0.18, 0.13), shelf), glass);
  c = mix(c, vec3f(0.80, 0.65, 0.40), fill(box(p, door + vec2f(-11.8 * u, 2.0 * u), vec2f(0.5, 3.0) * u, 0.5 * u)));
  // The step and the pavement.
  c = mix(c, vec3f(0.30, 0.30, 0.31), smoothstep(94.4, 94.8, p.y / u));
  return vec4f(c, 1.0);
}`;

/** A kraft bag with its side fold and two cord handles, standing on its shadow. */
const BAG = /* wgsl */ `${SHAPES}${NOISE}
fn cord(p: vec2f, a: vec2f, r: vec2f) -> f32 {
  let q = (p - a) / r;
  return select(abs(length(q) - 1.0) * min(r.x, r.y), 1000.0, p.y > a.y);
}
fn shade(uv: vec2f) -> vec4f {
  let s = nsh.size;
  let p = uv * s;
  let w = min(s.x * 0.74, s.y * 0.56);
  let half_size = vec2f(w, w * 1.22) * 0.5;
  let center = vec2f(s.x * 0.5, s.y - half_size.y - s.y * 0.09);
  let top = center.y - half_size.y;
  var c = vec3f(0.215, 0.235, 0.235) * (1.12 - 0.22 * uv.y);
  let floor_shadow = exp(-pow((p.x - center.x) / (half_size.x * 1.15), 4.0)) * exp(-pow((p.y - center.y - half_size.y) / (w * 0.035), 2.0));
  c *= 1.0 - 0.55 * floor_shadow;
  let back = fill(cord(p, vec2f(center.x + w * 0.02, top + 2.0), vec2f(w * 0.17, w * 0.25)) - w * 0.011);
  c = mix(c, vec3f(0.43, 0.32, 0.20), back);
  let body = fill(box(p, center, half_size, 1.5));
  let grain = 0.035 * (noise(p * vec2f(0.5, 1.8)) - 0.5) + 0.03 * (noise(p * 0.06) - 0.5);
  var kraft = vec3f(0.775, 0.610, 0.425) * (1.03 - 0.07 * (p.y - top) / (2.0 * half_size.y)) + grain;
  // The side fold: a band in its own shade, creased to a point at the foot.
  let fold = center.x + half_size.x - w * 0.13;
  kraft *= 1.0 - 0.14 * smoothstep(-0.5, 0.5, p.x - fold);
  kraft *= 1.0 - 0.10 * smoothstep(1.2, 0.0, abs(p.y - top - w * 0.085));
  c = mix(c, kraft, body);
  let front = fill(cord(p, vec2f(center.x - w * 0.02, top + w * 0.05), vec2f(w * 0.17, w * 0.27)) - w * 0.012);
  c = mix(c, vec3f(0.60, 0.45, 0.29), front);
  return vec4f(c, 1.0);
}`;

/** A swing tag on a cord. */
const TAG = /* wgsl */ `${SHAPES}${NOISE}
fn shade(uv: vec2f) -> vec4f {
  let s = nsh.size;
  let p = uv * s;
  let w = min(s.x * 0.70, s.y * 0.44);
  let half_size = vec2f(w, w * 1.62) * 0.5;
  let center = vec2f(s.x * 0.5, s.y * 0.555);
  let top = center.y - half_size.y;
  let tag = max(box(p, center, half_size, w * 0.03), (abs(p.x - center.x) - (p.y - top) - w * 0.27) * 0.7071);
  var c = vec3f(0.185, 0.205, 0.265) * (1.12 - 0.22 * uv.y);
  let under = p - vec2f(1.5, 5.0);
  let drop = max(box(under, center, half_size, w * 0.03), (abs(under.x - center.x) - (under.y - top) - w * 0.27) * 0.7071);
  c *= 1.0 - 0.38 * smoothstep(9.0, -5.0, drop);
  let hole = vec2f(center.x, top + w * 0.15);
  c = mix(c, vec3f(0.915, 0.890, 0.835) + 0.02 * (noise(p * 0.8) - 0.5), fill(tag));
  c = mix(c, vec3f(0.72, 0.68, 0.60), fill(length(p - hole) - w * 0.062));
  c = mix(c, vec3f(0.12, 0.13, 0.17), fill(length(p - hole) - w * 0.036));
  let bend = hole.x + sin((hole.y - p.y) / hole.y * 2.6) * w * 0.10;
  let line = select(1000.0, abs(p.x - bend) - w * 0.010, p.y < hole.y);
  c = mix(c, vec3f(0.76, 0.70, 0.60), fill(line));
  return vec4f(c, 1.0);
}`;

type Showing = { change: () => Change; face: () => Face; settle: AnimatedValue };

/** What every material needs to bring the new letters in. */
const settling = (s: Showing) => ({ settle: s.settle, several: s.change().to - s.change().from > 1 ? 1 : 0, turn: s.change().turn });

/** One place: its picture, and the name on it. Read as one image. */
function Place(props: { what: string; showing: Showing; source: string; width: number; height: number; children: JSX.Element }) {
  return (
    <View
      role="image"
      accessibilityLabel={`${props.what}: ${props.showing.change().text || "no name yet"}`}
      style={{ width: props.width, height: props.height, borderRadius: 14, overflow: "hidden" }}
    >
      <Shader source={props.source} paused style={{ width: "100%", height: "100%" }}>
        {props.children}
      </Shader>
    </View>
  );
}

function Shop(props: { showing: Showing; width: number; height: number }) {
  const u = () => props.height / 100;
  return (
    <Place what="Shop sign" showing={props.showing} source={SHOP} width={props.width} height={props.height}>
      <ShaderEffect
        source={METAL}
        uniforms={settling(props.showing)}
        style={{
          position: "absolute",
          left: 4 * u(),
          top: 6 * u(),
          width: props.width - 8 * u(),
          height: 32 * u(),
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Fitted
          change={props.showing.change()}
          face={props.showing.face()}
          width={props.width - 24 * u()}
          height={24 * u()}
          lines={2}
          largest={19 * u()}
        />
      </ShaderEffect>
    </Place>
  );
}

function Bag(props: { showing: Showing; width: number; height: number }) {
  const w = () => Math.min(props.width * 0.74, props.height * 0.56);
  const top = () => props.height * 0.91 - w() * 1.22;
  return (
    <Place what="Paper bag" showing={props.showing} source={BAG} width={props.width} height={props.height}>
      <ShaderEffect
        source={PRINTED}
        uniforms={{ ink: "#231b17", dry: 0, ...settling(props.showing) }}
        style={{
          position: "absolute",
          left: props.width / 2 - w() / 2,
          top: top() + w() * 0.36,
          width: w() * 0.87,
          height: w() * 0.7,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Fitted
          change={props.showing.change()}
          face={props.showing.face()}
          width={w() * 0.7}
          height={w() * 0.6}
          lines={4}
          largest={w() * 0.2}
        />
      </ShaderEffect>
    </Place>
  );
}

function Tag(props: { showing: Showing; width: number; height: number }) {
  const w = () => Math.min(props.width * 0.7, props.height * 0.44);
  return (
    <Place what="Stamped tag" showing={props.showing} source={TAG} width={props.width} height={props.height}>
      <ShaderEffect
        source={PRINTED}
        uniforms={{ ink: "#9c2f24", dry: 1, ...settling(props.showing) }}
        style={{
          position: "absolute",
          left: props.width / 2 - w() * 0.46,
          top: props.height * 0.555 - w() * 0.33,
          width: w() * 0.92,
          height: w() * 0.92,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <View
          style={{
            width: w() * 0.82,
            height: w() * 0.66,
            alignItems: "center",
            justifyContent: "center",
            borderRadius: w() * 0.06,
            borderWidth: Math.max(1.5, w() * 0.014),
            borderColor: "#000000",
          }}
        >
          <Fitted
            upper
            change={props.showing.change()}
            face={props.showing.face()}
            width={w() * 0.72}
            height={w() * 0.56}
            lines={4}
            largest={w() * 0.17}
          />
        </View>
      </ShaderEffect>
    </Place>
  );
}

// ---------------------------------------------------------------- the name

/** Names that exist already, in the invented register of this demo. */
const TAKEN = ["juniper", "north light", "moss", "atlas", "the corner shop"];
const LONGEST = 40;
const KEPT = 5;

type Check = "none" | "checking" | "free" | "taken";

function createNaming() {
  const name = signal("Fig & Gantry");
  const change = signal<Change>({ text: name(), from: 0, to: 0, turn: 0 });
  const settle = createAnimatedValue(1);
  const face = signal<Face>(FACES[0]);
  const kept = signal<string[]>(["Oddmentry", "Paper Newt"]);
  const check = signal<Check>("free");
  let asking: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(asking));
  const clean = () => name().trim().replace(/\s+/g, " ");
  const show = (all: boolean) => {
    if (!all && clean() === change().text) return;
    change.set(compare(change(), clean(), all));
    // Once settled the line is one piece of text again, spaced as its typeface wants it.
    const settled = () => change.set({ ...change(), from: 0, to: 0 });
    if (reduceMotion()) return settled();
    settle.set(0);
    void settle
      .timing(1, { duration: change().to - change().from > 1 ? 480 : 300, easing: "linear" })
      .then(({ finished }) => finished && settled());
  };
  return {
    name, change, settle, face, kept, check, clean,
    dress(next: Face) {
      if (next.id === face().id) return;
      face.set(next);
      show(true);
    },
    write(value: string) {
      name.set(value);
      show(false);
      clearTimeout(asking);
      check.set(clean() ? "checking" : "none");
      if (!clean()) return;
      // An app asks its register here; the answer to an older name never lands on a newer one.
      asking = setTimeout(() => {
        const taken = TAKEN.includes(clean().toLowerCase());
        check.set(taken ? "taken" : "free");
        if (taken) announce(`${clean()} is already taken`);
      }, 450);
    },
    keep() {
      if (!clean() || kept().includes(clean())) return;
      kept.set([clean(), ...kept()].slice(0, KEPT));
      announce(`${clean()} kept`);
    },
    drop: (which: string) => kept.set(kept().filter((k) => k !== which)),
  };
}
type Naming = ReturnType<typeof createNaming>;

function Field(props: { naming: Naming }) {
  const n = props.naming;
  let input: InputRef | undefined;
  const isKept = () => n.kept().includes(n.clean());
  return (
    <View style={{ gap: 6 }}>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Input
          ref={(ref) => (input = ref)}
          value={n.name()}
          onChange={({ value }) => n.write(value)}
          onSubmit={n.keep}
          submitBehavior="submit"
          returnKeyType="done"
          maxLength={LONGEST}
          autoCorrect={false}
          placeholder="Name it"
          accessibilityLabel="Name"
          class="focus:border-[#f1f2f4]"
          style={{
            flex: 1,
            height: 52,
            borderRadius: 14,
            paddingHorizontal: 16,
            fontSize: 20,
            fontWeight: "600",
            color: ui.text,
            backgroundColor: ui.surface,
            borderWidth: 1.5,
            borderColor: "transparent",
            placeholderColor: ui.mid,
            caretColor: ui.text,
            outlineStyle: "none",
          }}
        />
        <Button
          disabled={!n.clean() || isKept()}
          onPress={() => {
            n.keep();
            input?.focus();
          }}
          class={`h-13 w-22 items-center justify-center rounded-[14px] bg-[#f1f2f4] transition duration-150 hover:bg-white active:scale-[0.97] disabled:bg-[#262a35] ${FOCUS}`}
        >
          <Text style={{ fontSize: 16, fontWeight: "600", color: !n.clean() || isKept() ? ui.mid : "#14161c" }}>
            {isKept() ? "Kept" : "Keep"}
          </Text>
        </Button>
      </View>
      <View accessibilityLiveRegion="polite" style={{ height: 24, flexDirection: "row", alignItems: "center", gap: 8, paddingLeft: 17 }}>
        <Text style={{ fontSize: 14, lineHeight: 20, color: n.check() === "taken" ? ui.note : ui.mid }}>
          {n.check() === "taken"
            ? "Someone has this name already."
            : n.check() === "free"
              ? "Not taken."
              : n.check() === "checking"
                ? "Looking it up"
                : "Type a name to see it in place."}
        </Text>
        <If when={n.check() === "taken" && n.clean().length < LONGEST - 6}>
          <Button onPress={() => n.write(`${n.clean()} House`)} hitSlop={10} class={`rounded-md ${FOCUS}`}>
            <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "600", color: ui.text }}>{`Try ${n.clean()} House`}</Text>
          </Button>
        </If>
      </View>
    </View>
  );
}

/** The names kept so far, each in the chosen typeface. A press shows it everywhere. */
function Kept(props: { naming: Naming }) {
  const n = props.naming;
  return (
    <View accessibilityLabel="Kept names" style={{ flexDirection: "row", flexWrap: "wrap", gap: 8, minHeight: 44 }}>
      <Each of={n.kept()} key={(name) => name}>
        {(name) => {
          const on = () => n.clean() === name();
          return (
            <View
              style={{
                maxWidth: "100%",
                height: 44,
                flexDirection: "row",
                alignItems: "center",
                borderRadius: 22,
                borderWidth: 1.5,
                borderColor: on() ? ui.text : "transparent",
                backgroundColor: ui.surface,
              }}
            >
              <Button
                accessibilityState={{ pressed: on() }}
                onPress={() => n.write(name())}
                class={`h-10 shrink justify-center rounded-full pl-4 pr-1 transition duration-150 active:scale-[0.97] ${FOCUS}`}
              >
                <Text style={{ fontFamily: n.face().family, fontSize: 15, fontWeight: "600", numberOfLines: 1, color: ui.text }}>
                  {name()}
                </Text>
              </Button>
              <Button
                accessibilityLabel={`Remove ${name()}`}
                onPress={() => n.drop(name())}
                class={`size-10 items-center justify-center rounded-full transition duration-150 hover:bg-white/8 active:scale-[0.97] ${FOCUS}`}
              >
                <Text style={{ fontSize: 18, lineHeight: 20, color: ui.mid }}>×</Text>
              </Button>
            </View>
          );
        }}
      </Each>
    </View>
  );
}

// ---------------------------------------------------------------- the screen

function App() {
  const naming = createNaming();
  const showing: Showing = { change: naming.change, face: naming.face, settle: naming.settle };
  const wide = () => windowSize().width >= 900;
  const width = () => Math.min(windowSize().width - (wide() ? 64 : 32), wide() ? 1120 : 560);
  const tall = () => (wide() ? 400 : 232);
  const half = () => (wide() ? 250 : (width() - 12) / 2);
  return (
    <Scroll
      style={{ flex: 1, backgroundColor: ui.page }}
      contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: wide() ? "center" : "flex-start", paddingVertical: 16 }}
    >
      <View style={{ width: width(), gap: wide() ? 16 : 10 }}>
        <View style={{ flexDirection: wide() ? "row" : "column", gap: wide() ? 24 : 8 }}>
          <View style={wide() ? { flex: 1 } : {}}>
            <Field naming={naming} />
          </View>
          <Tabs
            accessibilityLabel="Typeface"
            class="h-13 flex-row self-start rounded-[14px] bg-[#171a21] p-1"
            indicatorClass="inset-y-1 rounded-[10px] bg-[#262a35]"
          >
            <Each of={FACES}>
              {(face) => (
                <Tab
                  selected={naming.face().id === face().id}
                  onPress={() => naming.dress(face())}
                  class={`h-11 justify-center rounded-[10px] px-4 ${FOCUS}`}
                >
                  <Text
                    style={{
                      fontFamily: face().family,
                      fontSize: 15,
                      fontWeight: "600",
                      color: naming.face().id === face().id ? ui.text : ui.mid,
                    }}
                  >
                    {face().label}
                  </Text>
                </Tab>
              )}
            </Each>
          </Tabs>
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 12 }}>
          <Shop
            showing={showing}
            width={wide() ? width() - 2 * half() - 24 : width()}
            height={wide() ? tall() : Math.round(width() * 0.58)}
          />
          <Bag showing={showing} width={half()} height={tall()} />
          <Tag showing={showing} width={half()} height={tall()} />
        </View>
        <Kept naming={naming} />
      </View>
    </Scroll>
  );
}

mount(App);
