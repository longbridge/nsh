// Scanning the family's recipes with a phone. The paper lies crooked on the
// table, its corners are found, and one that is off is dragged into place under
// a magnifier. Then the photo itself is pulled straight, evened out, and goes
// on the stack. The three papers are drawn; a photo of the visitor's own works
// the same way and never leaves the page.
//
// What to take: SCAN straightens any picture between four corners. `Corner` is
// a handle for the finger and the keyboard, `createScanner` the steps.
import {
  announce,
  type AnimatedValue,
  cleanup,
  createAnimatedValue,
  Easing,
  Image,
  mount,
  Picker,
  reduceMotion,
  Scroll,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

// ---- The photo and what is made of it --------------------------------------

/** All lengths are points of a stage 366 wide, from its middle. */
const WIDE = 366;
const RATIO = 1.414;

const SCAN = /* wgsl */ `
struct Uniforms {
  ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32, dx: f32, dy: f32,
  paper_a: vec2f, paper_b: vec2f, paper_c: vec2f, paper_d: vec2f,
  kind: f32, stage: vec2f, content: vec2f, page: vec2f,
  flat_: f32, slide: f32, found: f32, there: f32, only: f32,
  lens_x: f32, lens_y: f32, look_x: f32, look_y: f32, lens: f32,
}

fn hash(p: vec2f) -> f32 {
  var q = fract(vec3f(p.xyx) * 0.1031);
  q += dot(q, q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}

fn noise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let u = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), u.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), u.x), u.y);
}

struct Quad { a: vec2f, b: vec2f, c: vec2f, d: vec2f }

fn cross2(a: vec2f, b: vec2f) -> f32 { return a.x * b.y - a.y * b.x; }

// The unit square seen as the quad, and back.
fn seen(q: Quad) -> mat3x3f {
  let s = q.a - q.b + q.c - q.d;
  let e = q.b - q.c;
  let f = q.d - q.c;
  let g = cross2(s, f) / cross2(e, f);
  let h = cross2(e, s) / cross2(e, f);
  return mat3x3f(vec3f(q.b - q.a + g * q.b, g), vec3f(q.d - q.a + h * q.d, h), vec3f(q.a, 1.0));
}

fn out_of(m: mat3x3f, uv: vec2f) -> vec2f {
  let p = m * vec3f(uv, 1.0);
  return p.xy / p.z;
}

fn into(m: mat3x3f, p: vec2f) -> vec2f {
  let v = vec3f(p, 1.0);
  let w = dot(cross(m[0], m[1]), v);
  return vec2f(dot(cross(m[1], m[2]), v), dot(cross(m[2], m[0]), v)) / w;
}

fn segment(p: vec2f, a: vec2f, b: vec2f) -> f32 {
  let ab = b - a;
  return length(p - a - ab * clamp(dot(p - a, ab) / max(dot(ab, ab), 0.001), 0.0, 1.0));
}

// The distance to the quad's edge, less than 0 inside.
fn edge(p: vec2f, q: Quad) -> f32 {
  let d = min(min(segment(p, q.a, q.b), segment(p, q.b, q.c)), min(segment(p, q.c, q.d), segment(p, q.d, q.a)));
  let in = min(min(cross2(q.b - q.a, p - q.a), cross2(q.c - q.b, p - q.b)), min(cross2(q.d - q.c, p - q.c), cross2(q.a - q.d, p - q.d)));
  return select(d, -d, in > 0.0);
}

fn over(c: vec3f, paint: vec3f, d: f32, soft: f32) -> vec3f { return mix(c, paint, smoothstep(soft, -soft, d)); }

fn turn(p: vec2f, a: f32) -> vec2f { return vec2f(cos(a) * p.x + sin(a) * p.y, cos(a) * p.y - sin(a) * p.x); }

// A leaf from (0, 0) along x.
fn leaf(p: vec2f, long: f32, wide: f32) -> f32 {
  let r = (long * long * 0.25 + wide * wide) / (2.0 * wide);
  return length(vec2f(p.x - long * 0.5, abs(p.y) + r - wide)) - r;
}

// ---- What is drawn on the papers. p: points of a page 300 wide, from its top.

fn plum_cake(p: vec2f, s: f32) -> vec4f {
  let q = p - vec2f(150.0, 122.0);
  let r = length(q);
  let a = atan2(q.y, q.x);
  if (r > 100.0) { return vec4f(0.0); }
  var c = vec3f(0.80, 0.55, 0.29);
  c = over(c, vec3f(0.89, 0.67, 0.38), r - 82.0 + 1.6 * cos(a * 30.0), s);
  c = over(c, vec3f(0.95, 0.79, 0.53), r - 74.0, s);
  // Halves of plums, in two rings and one in the middle.
  for (var ring = 0; ring < 3; ring++) {
    let many = select(select(1.0, 6.0, ring == 1), 12.0, ring == 0);
    let at = select(select(0.0, 30.0, ring == 1), 57.0, ring == 0);
    let step_ = 6.28318 / many;
    let k = floor(a / step_ + 0.5) * step_;
    let local = turn(q, k) - vec2f(at, 0.0);
    let half_plum = length(local / vec2f(1.0, 0.80)) - 14.0;
    c = over(c, vec3f(0.36, 0.13, 0.27), half_plum, s);
    c = over(c, vec3f(0.74, 0.30, 0.33), half_plum + 2.4, s);
    c = over(c, vec3f(0.85, 0.47, 0.36), length((local + vec2f(1.5, 1.5)) / vec2f(1.0, 0.80)) - 8.0, s);
    c = over(c, vec3f(0.50, 0.18, 0.27), length(local / vec2f(1.0, 0.62)) - 4.6, s);
  }
  return vec4f(c, smoothstep(s, -s, r - 88.0 + 1.8 * cos(a * 30.0)));
}

fn box(p: vec2f, b: vec2f, r: f32) -> f32 {
  let d = abs(p) - b + vec2f(r);
  return length(max(d, vec2f(0.0))) + min(max(d.x, d.y), 0.0) - r;
}

fn quince_jelly(p: vec2f, s: f32) -> vec4f {
  let q = p - vec2f(150.0, 130.0);
  let jar = box(q, vec2f(58.0, 74.0), 20.0);
  let cloth = box(q - vec2f(0.0, -78.0), vec2f(54.0, 16.0), 7.0);
  let skirt = max(abs(q.x) - 62.0 - 0.35 * (q.y + 66.0), max(-62.0 - q.y - 8.0, q.y + 50.0 + 2.6 * cos(q.x * 0.34)));
  var c = vec3f(0.93, 0.62, 0.24);
  c = over(c, vec3f(0.88, 0.50, 0.17), box(q - vec2f(14.0, 6.0), vec2f(44.0, 66.0), 16.0), 9.0);
  c = over(c, vec3f(0.97, 0.76, 0.42), box(q - vec2f(-43.0, 8.0), vec2f(4.0, 42.0), 4.0), s);
  c = over(c, vec3f(0.985, 0.955, 0.89), box(q - vec2f(4.0, 18.0), vec2f(33.0, 23.0), 4.0), s);
  // A quince on the label.
  let f = q - vec2f(4.0, 20.0);
  c = over(c, vec3f(0.93, 0.76, 0.25), min(length(f) - 12.0, length(f - vec2f(0.0, -9.0)) - 6.5), s);
  c = over(c, vec3f(0.36, 0.50, 0.29), leaf(turn(f - vec2f(0.0, -15.0), -0.5), 15.0, 3.6), s);
  c = over(c, vec3f(0.90, 0.71, 0.62), skirt, s);
  c = over(c, vec3f(0.73, 0.36, 0.31), max(skirt, abs(fract(q.x / 11.0) - 0.5) * 11.0 - 1.4), s);
  c = over(c, vec3f(0.73, 0.36, 0.31), max(skirt, abs(fract(q.y / 11.0) - 0.5) * 11.0 - 1.4), s);
  c = over(c, vec3f(0.90, 0.71, 0.62), cloth, s);
  c = over(c, vec3f(0.73, 0.36, 0.31), max(cloth, abs(fract(q.x / 11.0) - 0.5) * 11.0 - 1.4), s);
  c = over(c, vec3f(0.73, 0.36, 0.31), max(cloth, abs(fract(q.y / 11.0) - 0.5) * 11.0 - 1.4), s);
  c = over(c, vec3f(0.42, 0.31, 0.22), box(q - vec2f(0.0, -63.0), vec2f(56.0, 1.7), 1.7), s);
  return vec4f(c, smoothstep(s, -s, min(jar, min(cloth, skirt))));
}

fn bean_soup(p: vec2f, s: f32) -> vec4f {
  let q = p - vec2f(150.0, 122.0);
  let r = length(q);
  var c = vec3f(0.30, 0.43, 0.49);
  c = over(c, vec3f(0.40, 0.54, 0.59), r - 82.0, s);
  c = over(c, vec3f(0.26, 0.37, 0.43), r - 74.0, s);
  c = over(c, vec3f(0.79, 0.42, 0.22), r - 70.0, s);
  c = over(c, vec3f(0.86, 0.51, 0.27), length(q + vec2f(6.0, 6.0)) - 58.0, 7.0);
  // Cream, beans, parsley.
  let o = q - vec2f(-2.0, 3.0);
  let way = atan2(o.y, o.x) + 3.14159;
  for (var i = 0; i < 2; i++) {
    let along = way + 6.28318 * f32(i);
    let width = 2.7 * smoothstep(0.0, 1.5, along) * smoothstep(11.6, 8.5, along);
    c = over(c, vec3f(0.97, 0.90, 0.78), abs(length(o) - 5.0 - 3.6 * along) - width, 1.4 * s);
  }
  for (var i = 0; i < 11; i++) {
    let n = f32(i);
    let at = vec2f(cos(n * 2.4), sin(n * 2.4)) * (17.0 + 13.0 * sqrt(n));
    let b = turn(q - at, n * 1.7);
    let bean = length(vec2f(b.x / 1.55, b.y + 0.022 * b.x * b.x)) - 5.0;
    c = over(c, vec3f(0.62, 0.30, 0.17), bean - 0.8, s);
    c = over(c, vec3f(0.96, 0.89, 0.74), bean, s);
    let h = turn(q - at * 0.72 - vec2f(9.0, -7.0), n * 2.9);
    c = over(c, vec3f(0.33, 0.49, 0.25), min(leaf(h, 9.0, 2.4), leaf(turn(h, 0.9), 7.0, 2.0)), s);
  }
  return vec4f(c, smoothstep(s, -s, r - 90.0));
}

// ---- The table

struct Seen { color: vec3f, light: f32 }

fn table(p: vec2f) -> Seen {
  // Linen with a woven stripe, a window's light across it.
  let weave = 0.5 * sin(p.x * 3.1) * sin(p.y * 3.1) + noise(p * vec2f(0.9, 0.16)) + noise(p * vec2f(0.16, 0.9)) - 1.0;
  var c = vec3f(0.435, 0.560, 0.560) * (1.0 + 0.045 * weave);
  let t = turn(p, 0.10);
  let stripes = min(abs(t.x + 128.0) - 5.0, min(abs(t.x + 114.0) - 1.4, abs(t.x + 142.0) - 1.4));
  c = over(c, vec3f(0.80, 0.83, 0.78) * (1.0 + 0.045 * weave), stripes, 0.8);
  // A cup of tea, on its saucer.
  let u = p - vec2f(-134.0, -uniforms.stage.y * 0.5 + 34.0);
  let shade = 0.30 * smoothstep(20.0, -14.0, length(u - vec2f(10.0, 13.0)) - 78.0);
  c = mix(c, vec3f(0.12, 0.19, 0.22), shade);
  c = over(c, vec3f(0.93, 0.90, 0.84), length(u) - 78.0, 0.6);
  c = over(c, vec3f(0.86, 0.83, 0.77), abs(length(u) - 70.0) - 0.8, 0.8);
  c = mix(c, vec3f(0.52, 0.49, 0.46), 0.35 * smoothstep(12.0, -8.0, length(u - vec2f(7.0, 9.0)) - 50.0));
  let ear = turn(u, 0.75) - vec2f(58.0, 0.0);
  c = over(c, vec3f(0.97, 0.95, 0.91), abs(box(ear, vec2f(13.0, 11.0), 10.0)) - 3.4, 0.6);
  c = over(c, vec3f(0.97, 0.95, 0.91), length(u) - 50.0, 0.6);
  c = over(c, vec3f(0.62, 0.32, 0.13), length(u) - 44.0, 0.6);
  c = over(c, vec3f(0.74, 0.43, 0.19), max(length(u) - 44.0, 42.0 - length(u - vec2f(5.0, 6.0))), 1.4);
  // Two plums and their leaves.
  let v = p - vec2f(150.0, min(uniforms.stage.y * 0.5 - 28.0, 262.0));
  let leaves = array<vec4f, 3>(vec4f(-26.0, -10.0, -2.5, 46.0), vec4f(-8.0, -22.0, -1.55, 40.0), vec4f(-40.0, 14.0, 2.75, 36.0));
  for (var i = 0; i < 3; i++) {
    let l = leaves[i];
    let w = turn(v - l.xy, l.z);
    c = mix(c, vec3f(0.12, 0.19, 0.22), 0.28 * smoothstep(5.0, -4.0, leaf(turn(v - l.xy - vec2f(3.0, 4.0), l.z), l.w, 10.0)));
    c = over(c, vec3f(0.30, 0.45, 0.31), leaf(w, l.w, 10.0), 0.6);
    c = over(c, vec3f(0.40, 0.55, 0.37), max(leaf(w, l.w, 10.0), w.y), 0.6);
  }
  for (var i = 0; i < 2; i++) {
    let o = v - select(vec2f(-22.0, 8.0), vec2f(20.0, -4.0), i == 1);
    c = mix(c, vec3f(0.12, 0.17, 0.22), 0.34 * smoothstep(12.0, -10.0, length(o - vec2f(7.0, 9.0)) - 26.0));
    c = over(c, vec3f(0.31, 0.17, 0.33), length(o) - 27.0, 0.6);
    c = over(c, vec3f(0.42, 0.26, 0.43), max(length(o) - 27.0, length(o + vec2f(7.0, 8.0)) - 24.0), 2.0);
    c = over(c, vec3f(0.55, 0.41, 0.56), length((o + vec2f(11.0, 12.0)) / vec2f(1.3, 0.9)) - 7.0, 4.0);
    c = over(c, vec3f(0.25, 0.13, 0.27), segment(o, vec2f(4.0, -2.0), vec2f(16.0, 20.0)) - 0.7, 1.0);
  }
  let w = turn(p, -0.42);
  let bars = smoothstep(-150.0, -120.0, w.x) * smoothstep(130.0, 96.0, w.x) * (1.0 - smoothstep(9.0, 3.0, abs(w.x + 10.0)));
  return Seen(c, 0.885 + 0.10 * bars - 0.06 * smoothstep(-100.0, 300.0, p.x + p.y));
}

fn photo(p: vec2f, soft: f32) -> Seen {
  if (uniforms.kind < 0.0) {
    let uv = clamp(p / uniforms.stage + vec2f(0.5), vec2f(0.002), vec2f(0.998));
    return Seen(sample_content(uv * uniforms.content / nsh.size).rgb, 1.0);
  }
  var t = table(p);
  let by = vec2f(0.0, uniforms.slide);
  let sheet = Quad(uniforms.paper_a + by, uniforms.paper_b + by, uniforms.paper_c + by, uniforms.paper_d + by);
  t.color = mix(t.color, vec3f(0.12, 0.19, 0.22), 0.36 * smoothstep(13.0, -7.0, edge(p - vec2f(4.0, 6.0), sheet)));
  let d = edge(p, sheet);
  if (d > soft) { return t; }
  let uv = clamp(into(seen(sheet), p), vec2f(0.0), vec2f(1.0));
  let on = uv * vec2f(300.0, 424.0);
  var c = vec3f(0.988, 0.970, 0.930) * (0.992 + 0.016 * noise(on * 1.1));
  var art = vec4f(0.0);
  let s = max(soft, 0.45);
  if (uniforms.kind < 0.5) { art = plum_cake(on, s); } else if (uniforms.kind < 1.5) { art = quince_jelly(on, s); } else { art = bean_soup(on, s); }
  c = mix(c, art.rgb, art.a);
  let ink = sample_content(clamp(uv, vec2f(0.002), vec2f(0.998)) * uniforms.content / nsh.size);
  c = mix(c, ink.rgb, ink.a);
  // It was folded once.
  let fold = uv.y - 0.535;
  let bent = 1.0 - 0.055 * smoothstep(0.0, 0.03, fold) * smoothstep(0.5, 0.0, fold)
    + 0.02 * smoothstep(-0.05, 0.0, fold) * step(fold, 0.0) - 0.05 * smoothstep(0.003, 0.0, abs(fold));
  let cover = smoothstep(soft, -soft, d);
  return Seen(mix(t.color, c, cover), mix(t.light, t.light * bent + 0.02, cover));
}

fn developed(s: Seen, even: f32) -> vec3f { return s.color * mix(s.light, 1.0, even); }

fn shade(uv: vec2f) -> vec4f {
  let chosen = Quad(
    vec2f(uniforms.ax, uniforms.ay),
    vec2f(uniforms.bx, uniforms.by),
    vec2f(uniforms.cx, uniforms.cy),
    vec2f(uniforms.dx, uniforms.dy),
  );
  if (uniforms.only > 0.5) {
    // A finished page alone.
    let step_ = 300.0 / (nsh.size.x * nsh.scale);
    return vec4f(developed(photo(out_of(seen(chosen), uv), 0.6 * step_), 1.0), 1.0);
  }
  let p = (uv - vec2f(0.5)) * uniforms.stage;
  let pixel = 0.7 * uniforms.stage.x / (nsh.size.x * nsh.scale);
  let f = uniforms.flat_;
  let h = uniforms.page * 0.5;
  let now = Quad(mix(chosen.a, -h, f), mix(chosen.b, vec2f(h.x, -h.y), f), mix(chosen.c, h, f), mix(chosen.d, vec2f(-h.x, h.y), f));
  let d = edge(p, now);

  // Around it the photo steps back, to leave the page alone in the end.
  var c = vec3f(0.0);
  if (f < 1.0) { c = developed(photo(p, pixel), 0.0) * (1.0 - 0.34 * uniforms.found * smoothstep(-pixel, pixel, d)); }
  c = mix(c, vec3f(0.868, 0.858, 0.826), clamp(f * 1.25, 0.0, 1.0));
  c = mix(c, vec3f(0.30, 0.27, 0.24), 0.26 * f * uniforms.there * smoothstep(24.0, -10.0, edge(p - vec2f(0.0, 7.0), now)));
  if (d < pixel && uniforms.there > 0.0) {
    let q = clamp(into(seen(now), p), vec2f(0.0), vec2f(1.0));
    c = mix(c, developed(photo(out_of(seen(chosen), q), pixel), f), smoothstep(pixel, -pixel, d) * uniforms.there);
  }
  c = mix(c, vec3f(1.0), uniforms.found * (1.0 - f) * smoothstep(1.0 + pixel, 1.0 - pixel, abs(d)));

  // The magnifier.
  if (uniforms.lens > 0.0) {
    let m = p - vec2f(uniforms.lens_x, uniforms.lens_y);
    let size = 54.0 * (0.9 + 0.1 * uniforms.lens);
    let r = length(m) - size;
    if (r < 26.0) {
      let at = vec2f(uniforms.look_x, uniforms.look_y) + m / 2.6;
      let e = edge(at, chosen);
      var glass = developed(photo(at, pixel / 2.6), 0.0) * (1.0 - 0.26 * smoothstep(-0.3, 0.3, e));
      glass = mix(glass, vec3f(0.42, 0.18, 0.31), smoothstep(0.75, 0.45, abs(e)));
      var l = mix(c, vec3f(0.10, 0.13, 0.15), 0.34 * smoothstep(24.0, -12.0, length(m - vec2f(0.0, 7.0)) - size));
      l = over(l, vec3f(1.0), r - 3.5, pixel);
      l = over(l, glass, r, pixel);
      c = mix(c, l, uniforms.lens);
    }
  }
  return vec4f(clamp(c, vec3f(0.0), vec3f(1.0)), 1.0);
}`;

// ---- The papers ------------------------------------------------------------

interface Point { x: number; y: number }
type Corners = [Point, Point, Point, Point];
const at = (x: number, y: number): Point => ({ x, y });

interface Paper {
  title: string;
  about: string;
  needs: string[];
  /** Where it really lies, from the top left clockwise, and what is found. */
  lies: Corners;
  found: Corners;
  /** The corner that is only a guess. */
  guess?: number;
}

const PAPERS: Paper[] = [
  {
    title: "Plum cake",
    about: "Serves 8, 50 minutes",
    needs: ["800 g plums", "250 g flour", "120 g butter", "2 eggs", "100 g sugar", "cinnamon"],
    lies: [at(-92, -186), at(128, -170), at(140, 190), at(-134, 168)],
    found: [at(-92, -186), at(128, -170), at(106, 146), at(-134, 168)],
    guess: 2,
  },
  {
    title: "Quince jelly",
    about: "Six jars, two evenings",
    needs: ["2 kg quinces", "1.5 l water", "1 kg sugar", "1 lemon", "muslin", "patience"],
    lies: [at(-122, -150), at(98, -190), at(140, 158), at(-112, 200)],
    found: [at(-122, -150), at(98, -190), at(140, 158), at(-112, 200)],
  },
  {
    title: "Bean soup",
    about: "Serves 6, better the next day",
    needs: ["400 g beans", "2 carrots", "1 onion", "tomatoes", "cream", "parsley"],
    lies: [at(-104, -180), at(116, -188), at(128, 186), at(-126, 196)],
    found: [at(-104, -180), at(116, -188), at(128, 186), at(-126, 196)],
  },
];

/** What a page needs to be drawn again: the photo, and its four corners. */
interface Shot {
  /** Which paper, or -1 for a photo at `src`. */
  kind: number;
  src?: string;
  corners: Corners;
}

interface Page extends Shot {
  /** 0: where it was straightened, 1: on the stack. */
  stacked: AnimatedValue;
}

const convex = (c: Corners) => c.every((p, i) => {
  const [q, r] = [c[(i + 1) % 4]!, c[(i + 2) % 4]!];
  const [ux, uy, vx, vy] = [q.x - p.x, q.y - p.y, r.x - q.x, r.y - q.y];
  return ux * vy - uy * vx > 0.12 * Math.hypot(ux, uy) * Math.hypot(vx, vy) && Math.hypot(ux, uy) > 50;
});

// ---- The steps -------------------------------------------------------------

type Step = "corners" | "straight" | "empty" | "saved";
const MOVE = { stiffness: 190, damping: 28 };

function createScanner() {
  const values = (v = 0) => createAnimatedValue(v);
  const corners = [0, 1, 2, 3].map(() => ({ x: values(), y: values() }));
  const [flat, slide, found, there, lens, lensX, lensY] = [values(), values(), values(), values(1), values(), values(), values()];
  const step = signal<Step>("corners");
  const pages = signal<Page[]>([]);
  const shot = signal<Shot>({ kind: 0, corners: PAPERS[0]!.found });
  /** The corner that still has to be checked. */
  const guess = signal(-1);
  /** The corner under the magnifier. */
  const looking = signal(0);
  let now: Corners = PAPERS[0]!.found;
  let next = 0;
  let later: { timer: ReturnType<typeof setTimeout>; run: () => void } | undefined;
  cleanup(() => clearTimeout(later?.timer));

  const go = (value: AnimatedValue, to: number) => (reduceMotion() ? value.set(to) : value.spring(to, MOVE));
  const fade = (value: AnimatedValue, to: number, duration: number) =>
    value.timing(to, { duration: reduceMotion() ? 0 : duration, easing: Easing.out(Easing.cubic) });
  /** Runs what was still to come at once: a press never waits for a motion. */
  const settle = () => {
    if (!later) return;
    const { timer, run } = later;
    clearTimeout(timer);
    later = undefined;
    run();
  };
  const after = (duration: number, run: () => void) => {
    settle();
    const it = { run, timer: setTimeout(() => { if (later === it) later = undefined; run(); }, reduceMotion() ? 0 : duration) };
    later = it;
  };
  const place = (to: Corners, move: boolean) => {
    now = to;
    to.forEach((p, i) => {
      if (move) {
        fade(corners[i]!.x, p.x, 380);
        fade(corners[i]!.y, p.y, 380);
      } else {
        corners[i]!.x.set(p.x);
        corners[i]!.y.set(p.y);
      }
    });
  };
  /** The frame closes in on the paper. */
  const find = (to: Corners, uncertain = -1) => {
    place(to.map((p) => at(p.x * 1.22, p.y * 1.16)) as Corners, false);
    place(to, true);
    flat.set(0);
    there.set(1);
    fade(found, 1, 260);
    guess.set(uncertain);
  };
  /** The next paper comes on the table. */
  const lay = () => {
    lens.set(0);
    found.set(0);
    // The page that just left is not there twice.
    there.set(0);
    if (next >= PAPERS.length) {
      slide.set(2000);
      step.set("empty");
      return;
    }
    const kind = next++;
    const paper = PAPERS[kind]!;
    shot.set({ kind, corners: paper.found });
    step.set("corners");
    slide.set(reduceMotion() ? 0 : 620);
    fade(slide, 0, 420);
    place(paper.found, false);
    guess.set(-1);
    after(360, () => {
      slide.set(0);
      find(paper.found, paper.guess);
    });
  };
  lay();

  return {
    corners, flat, slide, found, there, lens, lensX, lensY, step, pages, shot, guess, looking, settle,
    current: () => now,
    /** A corner under the finger; false where the four would make no page. */
    move(i: number, to: Point) {
      const moved = now.map((p, j) => (j === i ? to : p)) as Corners;
      if (!convex(moved)) return false;
      now = moved;
      corners[i]!.x.set(to.x);
      corners[i]!.y.set(to.y);
      return true;
    },
    /** Let go near the paper's corner, it goes there. */
    release(i: number) {
      if (guess() === i) guess.set(-1);
      const real = shot().kind >= 0 ? PAPERS[shot().kind]!.lies[i]! : undefined;
      if (!real || Math.hypot(real.x - now[i]!.x, real.y - now[i]!.y) > 16) return;
      now = now.map((p, j) => (j === i ? real : p)) as Corners;
      fade(corners[i]!.x, real.x, 140);
      fade(corners[i]!.y, real.y, 140);
    },
    straighten() {
      settle();
      lens.set(0);
      guess.set(-1);
      step.set("straight");
      go(flat, 1);
      announce("The page is straight");
    },
    adjust() {
      step.set("corners");
      go(flat, 0);
    },
    add() {
      settle();
      const page: Page = { ...shot(), corners: now, stacked: values() };
      pages.set([...pages(), page]);
      go(page.stacked, 1);
      there.set(0);
      slide.set(2000);
      found.set(0);
      fade(flat, 0, 260);
      step.set("corners");
      announce(`Page ${pages().length} added`);
      after(140, lay);
    },
    /** The last page comes back from the stack, straight as it was. */
    undo() {
      settle();
      const page = pages()[pages().length - 1]!;
      if (step() === "saved" || step() === "empty") next = PAPERS.length;
      else if (shot().kind >= 0) next = shot().kind;
      if (page.kind >= 0) next = page.kind + 1;
      found.set(0);
      there.set(0);
      guess.set(-1);
      shot.set({ kind: page.kind, src: page.src, corners: page.corners });
      place(page.corners, false);
      slide.set(0);
      step.set("straight");
      fade(flat, 1, 200);
      go(page.stacked, 0);
      after(340, () => {
        there.set(1);
        found.set(1);
        flat.set(1);
        pages.set(pages().filter((p) => p !== page));
      });
    },
    photograph(src: string) {
      settle();
      if (shot().kind >= 0 && step() !== "empty" && step() !== "saved") next = shot().kind;
      const frame: Corners = [at(-130, -180), at(130, -180), at(130, 180), at(-130, 180)];
      shot.set({ kind: -1, src, corners: frame });
      flat.set(0);
      there.set(1);
      slide.set(0);
      step.set("corners");
      find(frame);
    },
    /** The photo could not be read: back to the paper on the table. */
    leave: () => lay(),
    save() {
      step.set("saved");
      announce(`${pages().length} pages saved`);
    },
    again() {
      settle();
      pages.set([]);
      next = 0;
      flat.set(0);
      lay();
    },
  };
}

type Scanner = ReturnType<typeof createScanner>;

// ---- Parts -----------------------------------------------------------------

const PAGE = "#f5f1e8";
const INK = "#2b2430";
const MUTED = "#6a6069";
const PLUM = "#6b2f50";
const SOFT = "#e7e0d3";
const FOCUS = { outlineWidth: 2, outlineColor: "#2b6fd6", outlineOffset: 2 } as const;
const HANDWRITING = "Georgia, 'Times New Roman', serif";

/** What is written on a paper; the shader lays it on the sheet. */
function Writing(props: { paper: Paper; width: number }) {
  const k = () => props.width / 300;
  return (
    <View style={{ width: props.width, height: props.width * RATIO }}>
      <View style={{ position: "absolute", left: 30 * k(), right: 30 * k(), top: 232 * k(), gap: 2 * k() }}>
        <Text style={{ fontFamily: HANDWRITING, fontSize: 31 * k(), lineHeight: 38 * k(), color: "#352a35", textAlign: "center" }}>
          {props.paper.title}
        </Text>
        <Text
          style={{
            fontFamily: HANDWRITING,
            fontStyle: "italic",
            fontSize: 13.5 * k(),
            lineHeight: 19 * k(),
            color: "#75606c",
            textAlign: "center",
          }}
        >
          {props.paper.about}
        </Text>
      </View>
      <Each of={[0, 1]}>
        {(half) => (
          <View style={{ position: "absolute", left: (half() ? 164 : 42) * k(), top: 312 * k(), width: 110 * k() }}>
            <Each of={props.paper.needs.slice(half() * 3, half() * 3 + 3)}>
              {(need) => (
                <Text style={{ fontFamily: HANDWRITING, fontSize: 14.5 * k(), lineHeight: 25 * k(), color: "#352a35" }}>{need()}</Text>
              )}
            </Each>
          </View>
        )}
      </Each>
    </View>
  );
}

const uniformsOf = (shot: Shot, stage: [number, number], content: [number, number]) => {
  const lies = shot.kind >= 0 ? PAPERS[shot.kind]!.lies : shot.corners;
  const [a, b, c, d] = lies.map((p) => [p.x, p.y] as [number, number]) as [
    [number, number],
    [number, number],
    [number, number],
    [number, number],
  ];
  return { paper_a: a, paper_b: b, paper_c: c, paper_d: d, kind: shot.kind, stage, content };
};

function Content(props: { shot: Shot; width: number; height: number; onError?: () => void }) {
  return (
    <If
      when={props.shot.kind >= 0}
      else={
        <Image src={props.shot.src!} onError={props.onError} style={{ width: props.width, height: props.height, objectFit: "cover" }} />
      }
    >
      <Writing paper={PAPERS[Math.max(0, props.shot.kind)]!} width={props.width} />
    </If>
  );
}

/** How large the content is drawn for the shader to take from. */
const contentOf = (kind: number, width: number, height: number, stage: [number, number]): [number, number] => {
  const ratio = kind >= 0 ? RATIO : stage[1] / stage[0];
  const w = Math.min(width, height / ratio);
  return [w, w * ratio];
};

/** A finished page: only what is between its corners. */
function Finished(props: { page: Page; width: number; stage: [number, number] }) {
  const height = () => props.width * RATIO;
  const content = () => contentOf(props.page.kind, props.width, height(), props.stage);
  const [a, b, c, d] = props.page.corners;
  return (
    <ShaderEffect
      source={SCAN}
      uniforms={{
        ...uniformsOf(props.page, props.stage, content()), page: [300, 300 * RATIO],
        ax: a.x, ay: a.y, bx: b.x, by: b.y, cx: c.x, cy: c.y, dx: d.x, dy: d.y,
        flat_: 1, slide: 0, found: 0, there: 1, only: 1, lens_x: 0, lens_y: 0, look_x: 0, look_y: 0, lens: 0,
      }}
      style={{ width: props.width, height: height() }}
    >
      <Content shot={props.page} width={content()[0]} height={content()[1]} />
    </ShaderEffect>
  );
}

const NAMES = ["Top left", "Top right", "Bottom right", "Bottom left"];

/** A corner's handle, for the finger, the mouse and the arrow keys. */
function Corner(props: { scanner: Scanner; index: number; scale: number; stage: [number, number] }) {
  const { scanner, index } = props;
  const own = scanner.corners[index]!;
  const dragX = createAnimatedValue(0);
  const dragY = createAnimatedValue(0);
  const held = signal(false);
  let touch = at(0, 0);
  let from = at(0, 0);
  let hide: ReturnType<typeof setTimeout> | undefined;
  let say: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => {
    clearTimeout(hide);
    clearTimeout(say);
  });

  /** Above the finger; near the top, beside it. */
  const lensAt = (p: Point) => {
    const up = Math.min(104, Math.max(0, p.y + props.stage[1] / 2 - 62));
    const side = Math.sqrt(104 * 104 - up * up) * (p.x < 0 ? 1 : -1);
    const room = props.stage[0] / 2 - 62;
    scanner.lensX.set(Math.max(-room, Math.min(room, p.x + side)));
    scanner.lensY.set(p.y - up);
  };
  const show = (to: number) => {
    clearTimeout(hide);
    scanner.lens.timing(to, { duration: reduceMotion() ? 0 : 130, easing: Easing.out(Easing.cubic) });
  };
  const put = (to: Point) => {
    const [x, y] = [props.stage[0] / 2 - 4, props.stage[1] / 2 - 4];
    scanner.move(index, at(Math.max(-x, Math.min(x, to.x)), Math.max(-y, Math.min(y, to.y))));
    lensAt(scanner.current()[index]!);
  };
  const place = (value: AnimatedValue, middle: number) =>
    value.interpolate({
      inputRange: [0, 1000],
      outputRange: [middle * props.scale - 26, (middle + 1000) * props.scale - 26],
      extrapolate: "extend",
    });
  const end = () => {
    if (!held()) return;
    held.set(false);
    scanner.release(index);
    show(0);
  };
  return (
    <View
      focusable
      role="button"
      accessibilityLabel={`${NAMES[index]} corner`}
      accessibilityHint="Arrow keys move it, with Shift further"
      // Light and dark, as it lies half on the paper and half on the cloth.
      focusVisibleStyle={{ outlineWidth: 2, outlineColor: "#ffffff", outlineOffset: 0, boxShadow: "inset 0 0 0 2px #16202e" }}
      pan={{ x: dragX, y: dragY }}
      onTouchStart={(e) => {
        scanner.settle();
        touch = at(e.pageX, e.pageY);
        from = scanner.current()[index]!;
        held.set(true);
        scanner.looking.set(index);
        lensAt(from);
        show(1);
      }}
      onTouchMove={(e) => {
        if (held()) put(at(from.x + (e.pageX - touch.x) / props.scale, from.y + (e.pageY - touch.y) / props.scale));
      }}
      onTouchEnd={end}
      onTouchCancel={end}
      onPanEnd={end}
      onKeyDown={(e) => {
        const by = e.modifiers.shift ? 10 : 1;
        const move = { ArrowLeft: at(-by, 0), ArrowRight: at(by, 0), ArrowUp: at(0, -by), ArrowDown: at(0, by) }[e.key];
        if (!move) return;
        scanner.settle();
        scanner.looking.set(index);
        const p = scanner.current()[index]!;
        put(at(p.x + move.x, p.y + move.y));
        if (scanner.guess() === index) scanner.guess.set(-1);
        show(1);
        hide = setTimeout(() => show(0), 900);
        // Once the keys rest, where it is now.
        clearTimeout(say);
        say = setTimeout(() => {
          const { x, y } = scanner.current()[index]!;
          announce(
            `${NAMES[index]} corner, ${Math.round((x / props.stage[0] + 0.5) * 100)}% across, ${Math.round((y / props.stage[1] + 0.5) * 100)}% down`,
          );
        }, 350);
      }}
      captureKeys={["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"]}
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        width: 52,
        height: 52,
        borderRadius: 26,
        alignItems: "center",
        justifyContent: "center",
        opacity: scanner.found,
        cursor: held() ? "grabbing" : "grab",
        transform: [{ translateX: place(own.x, props.stage[0] / 2) }, { translateY: place(own.y, props.stage[1] / 2) }],
      }}
    >
      <View
        style={{
          width: 22,
          height: 22,
          borderRadius: 11,
          scale: held() ? 1.35 : 1,
          borderWidth: 3,
          borderColor: scanner.guess() === index ? "#ffc94d" : "#ffffff",
          backgroundColor: held() ? "#ffffff00" : scanner.guess() === index ? "#7a4a08" : PLUM,
          boxShadow: "0 1px 5px #16202659",
          transitionProperty: "colors, transform",
          transitionDuration: 120,
        }}
      />
    </View>
  );
}

function Action(props: { ref?: (ref: ViewRef) => void; label: string; onPress: () => void; solid?: boolean; wide?: boolean }) {
  return (
    <Button
      ref={(r) => props.ref?.(r)}
      onPress={props.onPress}
      hoverStyle={{ backgroundColor: props.solid ? "#7d3b5f" : "#ddd5c5" }}
      activeStyle={{ scale: 0.98 }}
      focusVisibleStyle={FOCUS}
      style={{
        flex: props.wide ? 1 : undefined,
        height: 50,
        paddingHorizontal: 20,
        borderRadius: 14,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.solid ? PLUM : SOFT,
        transitionProperty: "colors, transform",
        transitionDuration: 130,
      }}
    >
      <Text style={{ fontSize: 16, lineHeight: 22, fontWeight: "600", color: props.solid ? "#ffffff" : INK }}>{props.label}</Text>
    </Button>
  );
}

// ---- The app ---------------------------------------------------------------

/** Everything's place, from the window: the stack is where pages fly to. */
function measure() {
  const { width: w, height: h } = windowSize();
  const width = Math.min(420, w) - 24;
  const [header, below] = [66, 164];
  const height = Math.max(430, Math.min(660, h - header - below));
  const scale = width / WIDE;
  const stage: [number, number] = [WIDE, height / scale];
  const page = Math.min(306, (stage[1] - 36) / RATIO);
  const thumb = 50;
  return { width, height, header, scale, stage, page, thumb, stackY: header + height + 14 };
}

function App() {
  setColorScheme("light");
  const scanner = createScanner();
  const { step, pages, shot, guess } = scanner;
  const m = () => measure();
  const problem = signal("");
  // Buttons that go away hand the keyboard to the main one.
  let mainRef: ViewRef | undefined;
  const [a, b, c, d] = scanner.corners as [
    (typeof scanner.corners)[0],
    (typeof scanner.corners)[0],
    (typeof scanner.corners)[0],
    (typeof scanner.corners)[0],
  ];
  const content = () => contentOf(shot().kind, m().width, m().height, m().stage);
  const look = (axis: "x" | "y") => scanner.corners[scanner.looking()]![axis];

  const browse = async () => {
    const [file] = await Picker.pickFiles({ filters: [{ name: "Images", extensions: ["jpg", "jpeg", "png", "webp"] }] });
    if (!file?.file) return;
    problem.set("");
    scanner.photograph(URL.createObjectURL(file.file));
  };

  const says = (): [string, string] => {
    if (problem()) return [problem(), "Try another one"];
    const n = pages().length;
    switch (step()) {
      case "straight": return ["Straight and evened out", shot().kind >= 0 ? PAPERS[shot().kind]!.title : "Your photo"];
      case "empty": return ["Nothing left on the table", `${n} ${n === 1 ? "page" : "pages"} on the stack`];
      case "saved": return ["Saved to Family recipes", `${n} ${n === 1 ? "page" : "pages"}`];
      default:
        if (shot().kind < 0) return ["Set the four corners", "Drag them to the paper's corners"];
        return guess() >= 0 ? ["One corner is a guess", "Drag the yellow one into place"] : ["Page found", "Drag a corner if it is off"];
    }
  };

  const target = () => ({ x: (m().width - m().page * m().scale) / 2, y: m().header + (m().height - m().page * RATIO * m().scale) / 2 });
  const shrink = () => m().thumb / (m().page * m().scale);

  return (
    <Scroll style={{ flex: 1, backgroundColor: PAGE }} contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center" }}>
      <View style={{ width: m().width, height: m().header + m().height + 164 }}>
        <View style={{ height: m().header, flexDirection: "row", alignItems: "center", paddingHorizontal: 4 }}>
          <View style={{ flex: 1 }}>
            <Text
              role="header"
              accessibilityLevel={1}
              style={{ fontSize: 21, lineHeight: 26, fontWeight: "700", color: INK, letterSpacing: -0.3 }}
            >
              Family recipes
            </Text>
          </View>
          <Button
            onPress={browse}
            hitSlop={8}
            hoverStyle={{ backgroundColor: SOFT }}
            activeStyle={{ scale: 0.97 }}
            focusVisibleStyle={FOCUS}
            style={{ height: 38, paddingHorizontal: 12, marginRight: -4, borderRadius: 10, justifyContent: "center" }}
          >
            <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "500", color: PLUM }}>Use a photo</Text>
          </Button>
        </View>

        <View style={{ width: m().width, height: m().height, borderRadius: 24, overflow: "hidden" }}>
          <ShaderEffect
            source={SCAN}
            uniforms={{
              ...uniformsOf(shot(), m().stage, content()), page: [m().page, m().page * RATIO],
              ax: a.x, ay: a.y, bx: b.x, by: b.y, cx: c.x, cy: c.y, dx: d.x, dy: d.y,
              flat_: scanner.flat, slide: scanner.slide, found: scanner.found, there: scanner.there, only: 0,
              lens_x: scanner.lensX, lens_y: scanner.lensY, look_x: look("x"), look_y: look("y"), lens: scanner.lens,
            }}
            style={{ width: m().width, height: m().height }}
          >
            <Content
              shot={shot()}
              width={content()[0]}
              height={content()[1]}
              onError={() => {
                problem.set("That photo cannot be read");
                scanner.leave();
              }}
            />
          </ShaderEffect>
          <If when={step() === "corners"}>
            <Each of={[0, 1, 2, 3]}>{(i) => <Corner scanner={scanner} index={i()} scale={m().scale} stage={m().stage} />}</Each>
          </If>
        </View>

        <View style={{ height: 78, marginTop: 14, flexDirection: "row", alignItems: "center", paddingHorizontal: 4 }}>
          <View
            style={{
              width: m().thumb,
              height: m().thumb * RATIO,
              borderRadius: 4,
              borderWidth: 1.5,
              borderStyle: "dashed",
              borderColor: pages().length ? "#00000000" : "#b9afa0",
              marginRight: 16,
            }}
          />
          <View accessibilityLiveRegion="polite" style={{ flex: 1, gap: 1 }}>
            <Text style={{ fontSize: 16, lineHeight: 22, fontWeight: "600", color: problem() ? "#a5341f" : INK }}>{says()[0]}</Text>
            <Text style={{ fontSize: 14, lineHeight: 19, color: MUTED }}>{says()[1]}</Text>
          </View>
          <If when={pages().length && step() !== "saved"}>
            <Button
              onPress={() => {
                scanner.undo();
                mainRef?.focus();
              }}
              accessibilityLabel="Take the last page back"
              hitSlop={8}
              focusVisibleStyle={FOCUS}
              activeStyle={{ opacity: 0.6 }}
              style={{ height: 36, paddingHorizontal: 8, borderRadius: 8, justifyContent: "center" }}
            >
              <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "500", color: PLUM }}>Undo</Text>
            </Button>
          </If>
        </View>

        <View style={{ flexDirection: "row", gap: 10, marginTop: 10 }}>
          <If when={step() === "straight"}>
            <Action
              label="Corners"
              onPress={() => {
                scanner.adjust();
                mainRef?.focus();
              }}
            />
          </If>
          <Action
            ref={(r) => (mainRef = r)}
            wide
            solid
            label={
              step() === "corners"
                ? "Straighten"
                : step() === "straight"
                  ? "Add page"
                  : step() === "empty"
                    ? `Save ${pages().length} ${pages().length === 1 ? "page" : "pages"}`
                    : "Scan again"
            }
            onPress={() => {
              problem.set("");
              if (step() === "corners") scanner.straighten();
              else if (step() === "straight") scanner.add();
              else if (step() === "empty") scanner.save();
              else scanner.again();
            }}
          />
        </View>

        <Each of={pages()}>
          {(page, i) => {
            const go = (to0: number, to1: number) => page().stacked.interpolate({ inputRange: [0, 1], outputRange: [to0, to1] });
            const w = m().page * m().scale;
            // Its middle goes to the stack's middle.
            const dx = 4 + m().thumb / 2 - (target().x + w / 2);
            const dy = m().stackY + 39 - (target().y + (w * RATIO) / 2);
            return (
              <View
                accessibilityElementsHidden
                style={{
                  position: "absolute", left: target().x, top: target().y, pointerEvents: "none", boxShadow: "0 3px 26px #3a2f2a4d",
                  transform: [{ translateX: go(0, dx + (i() % 3) * 2.5) }, { translateY: go(0, dy - (i() % 3) * 1.5) }, { rotate: page().stacked.interpolate({ inputRange: [0, 1], outputRange: ["0deg", `${[-3, 2.5, -0.5][i() % 3]}deg`] }) }, { scale: go(1, shrink()) }],
                }}
              >
                <Finished page={page()} width={w} stage={m().stage} />
              </View>
            );
          }}
        </Each>
      </View>
    </Scroll>
  );
}

mount(App);
