// Inspired by Holo card pack you can tear open by YASH: https://kitesmotion.com/a/holo-card-pack-you-can-tear-open-557870
// Inspired by Card Pack by ReactHive: https://21st.dev/@reacthive/components/card-pack
//
// Opening a pack of printed football cards on a desk mat. Everything on the
// mat shares one camera and one lamp: each object is a shader that traces its
// own sheets, edges and shadow, over a picture of what is printed on it. The
// photos are modeled and lit once by shaders, then printed in three inks with a
// screen of dots. Players, clubs, sets and seasons are made up.
//
// Fingers move animated values and those feed the shaders, so a tear, a card
// or a lifted corner stays under the finger; only releases animate. The cards
// really lie inside the pack: its back is drawn under them, its front over
// them, and the strip on top.
//
// What to take:
// - a card to turn in the hand: `Card` with `createCard`, and `InHand`, which
//   turns it. Its look is the shader `CARD`; what is printed comes from
//   `drawFront` and `drawBack`, so draw your own there.
// - a pack to tear open: `createPack`, `Pack` and `TearHandle`, with the shaders
//   `WALL`, `PACK` and `STRIP`. `drawPack` is its print.
// - the whole of it: `PackOpening`, which is given the players and the packs.

import {
  Animated,
  type AnimatedNode,
  type AnimatedValue,
  Canvas,
  computed,
  type CanvasRenderingContext2D,
  cleanup,
  createAnimatedValue,
  Easing,
  effect,
  mount,
  type PanEvent,
  platform,
  reduceMotion,
  setColorScheme,
  Shader,
  ShaderEffect,
  signal,
  Text,
  untracked,
  View,
  type ViewRef,
  type ViewStyle,
} from "nsh";
import { Button } from "nsh/base";

// ---- Shaders ---------------------------------------------------------------

/** Hashes, noise and a rounded box. */
const GRAIN = /* wgsl */ `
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
fn rounded(p: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}`;

/** The camera, the lamp and what they do to a surface: shared by everything on the mat. */
const WORLD = /* wgsl */ `
// Lengths are in points of the stage, z is up from the mat, y runs toward the
// viewer. The camera looks down at the middle of the stage at a slight angle.
const LEAN: f32 = 0.34;
const FAR: f32 = 3000.0;

${GRAIN}
fn eye() -> vec3f { return vec3f(0.0, FAR * sin(LEAN), FAR * cos(LEAN)); }
fn sight(s: vec2f) -> vec3f {
  let c = cos(LEAN);
  let n = sin(LEAN);
  return normalize(vec3f(s.x, s.y * c - FAR * n, -s.y * n - FAR * c));
}
// Where the eye's ray through a point of the stage meets the level z.
fn on_level(s: vec2f, z: f32) -> vec3f {
  let e = eye();
  let d = sight(s);
  return e + d * ((z - e.z) / d.z);
}
// The lamp: a wide paper shade over the desk, up and to the left.
fn lamp() -> vec3f { return vec3f(uniforms.lamp * uniforms.stage.y, 1.5 * uniforms.stage.y); }
// Its light also comes off the ceiling, so it falls more from above than its
// reflection says.
fn lit(p: vec3f, n: vec3f) -> f32 {
  let l = lamp() * vec3f(0.55, 0.40, 1.0) - p;
  let q = length(l) / lamp().z;
  return max(dot(n, l / length(l)), 0.0) / pow(q, 1.25) * 1.22;
}
// What a ray that leaves a surface sees: the shade, the dim ceiling round it,
// and a window far away on the right.
fn room(p: vec3f, r: vec3f, rough: f32) -> f32 {
  if (r.z < 0.02) { return 0.03; }
  let l = lamp();
  let at = (p + r * ((l.z - p.z) / r.z)).xy / l.z;
  let c = l.xy / l.z;
  let w = 0.02 + rough;
  let shade = 1.0 - smoothstep(-w, w, rounded(at - c, vec2f(0.34, 0.24), 0.10));
  let halo = exp(-dot(at - c, at - c) * 1.1);
  let window = (1.0 - smoothstep(-w, w, rounded(at - vec2f(1.35, -0.55), vec2f(0.16, 0.62), 0.03))) * smoothstep(0.012, 0.03 + rough * 0.2, abs(at.y + 0.55));
  return 0.055 + 0.20 * halo + shade * 1.25 / (1.0 + rough * 3.2) + window * 0.34 / (1.0 + rough * 3.0);
}
// How much of the lamp a rounded sheet hides from a point below it: sharp
// where the sheet nearly touches, wide and faint where it is high.
fn hidden(m: vec3f, center: vec3f, x: vec3f, y: vec3f, half: vec2f, r: f32) -> f32 {
  let z = cross(x, y);
  let l = lamp() - m;
  let t = dot(center - m, z) / dot(l, z);
  if (t < -0.02) { return 0.0; }
  let h = m + l * t - center;
  let q = vec2f(dot(h, x), dot(h, y));
  let w = 1.6 + max(t, 0.0) * lamp().z * 0.30;
  let d = rounded(q, half, r);
  let full = 1.0 - smoothstep(-w, w * 1.15, d);
  return full * min(1.0, min(half.x, half.y) * 1.6 / w);
}
fn over(under: vec4f, c: vec3f, a: f32) -> vec4f {
  let o = a + under.a * (1.0 - a);
  return vec4f((c * a + under.rgb * under.a * (1.0 - a)) / max(o, 0.0001), o);
}
// Film: keeps the highlights from clipping flat.
fn film(c: vec3f) -> vec3f { return clamp(c * (1.0 + c * 0.10) / (1.0 + c * 0.32) * 1.12, vec3f(0.0), vec3f(1.0)); }
const WARM = vec3f(1.0, 0.955, 0.885);`;

/** Noise and far lights for the photos, which give inks, not colors: the dark one, the club's and the warm one,
 * and in alpha what stands in front. */
const LENS = /* wgsl */ `
fn hash1(p: vec3f) -> f32 {
  var n = bitcast<vec3u>(vec3i(floor(p))) * vec3u(1597334673u, 3812015801u, 2798796415u);
  let h = (n.x ^ n.y ^ n.z) * 1597334673u;
  return f32((h ^ (h >> 15u)) & 65535u) / 65535.0;
}
fn noise3(p: vec3f) -> f32 {
  let i = floor(p);
  let f = p - i;
  let u = f * f * (3.0 - 2.0 * f);
  let x = vec2f(0.0, 1.0);
  return mix(
    mix(mix(hash1(i), hash1(i + x.yxx), u.x), mix(hash1(i + x.xyx), hash1(i + x.yyx), u.x), u.y),
    mix(mix(hash1(i + x.xxy), hash1(i + x.yxy), u.x), mix(hash1(i + x.xyy), hash1(i + x.yyy), u.x), u.y), u.z);
}
fn cloud(p: vec3f) -> f32 { return noise3(p) * 0.55 + noise3(p * 2.1 + vec3f(3.0)) * 0.28 + noise3(p * 4.3 + vec3f(7.0)) * 0.17; }
// A lamp far out of focus: a flat disc, a little brighter at its rim.
fn disc(p: vec2f, c: vec2f, r: f32, soft: f32) -> f32 {
  let d = length(p - c) / r;
  return (0.74 + 0.26 * smoothstep(0.55, 0.95, d)) * (1.0 - smoothstep(1.0 - soft, 1.0 + soft, d));
}`;

const EXPOSE = /* wgsl */ `
// Four looks a point; the inks in color, and what stands in front in alpha.
fn shade(uv: vec2f) -> vec4f {
  let px = 1.0 / (nsh.size.x * nsh.scale);
  var c = vec4f(0.0);
  for (var i = 0; i < 4; i++) {
    let j = (vec2f(f32(i % 2), f32(i / 2)) - vec2f(0.5)) * 0.5;
    c += picture((uv - vec2f(0.5)) * vec2f(1.0, nsh.size.y / nsh.size.x) + j * px);
  }
  c *= 0.25;
  return vec4f(clamp(c.rgb, vec3f(0.0), vec3f(1.0)), 0.5 + 0.5 * c.a);
}`;

/** Photo: a club shirt in the changing room. */
const SHIRT = /* wgsl */ `
${LENS}
// A club shirt on a hanger, its back to the lens. Its name and number are
// printed by the card, which follows the folds by their shade.
fn side(p: vec2f, a: vec2f, b: vec2f) -> f32 {
  let e = normalize(b - a);
  return dot(p - a, vec2f(e.y, -e.x));
}
fn shirt(p0: vec2f) -> f32 {
  let p = vec2f(abs(p0.x), p0.y);
  // Shoulders, the body down out of the picture, sleeves hanging.
  var body = max(p.x - 0.315 - 0.02 * sin(p.y * 5.0 + 1.0 + sign(p0.x)), side(p, vec2f(0.0, -0.545), vec2f(0.36, -0.435)));
  var arm = max(side(p, vec2f(0.0, -0.560), vec2f(0.34, -0.425)), side(p, vec2f(0.335, -0.445), vec2f(0.500, -0.030)));
  arm = max(arm, max(-side(p, vec2f(0.285, -0.20), vec2f(0.330, 0.050)), side(p, vec2f(0.500, -0.040), vec2f(0.320, 0.030))));
  arm = max(arm, 0.22 - p.x);
  let k = 0.03;
  let h = max(k - abs(body - arm), 0.0) / k;
  return min(body, arm) - h * h * k * 0.25;
}
fn neck(p: vec2f) -> f32 { return (length((p - vec2f(0.0, -0.560)) / vec2f(0.118, 0.052)) - 1.0) * 0.052; }

fn height(p: vec2f) -> f32 {
  let d = shirt(p);
  if (d > 0.0) { return 0.0; }
  var h = 0.050 * (1.0 - exp(d * 26.0));
  // Drapes fall from both ends of the hanger and widen on the way down.
  let q = vec2f(abs(p.x), p.y);
  let fall = smoothstep(-0.46, 0.55, p.y);
  let right = noise3(vec3f(atan2(p.x - 0.27, p.y + 0.70) * 10.0, p.y * 0.9, 3.0));
  let left = noise3(vec3f(atan2(p.x + 0.27, p.y + 0.70) * 10.0, p.y * 0.9, 8.0));
  let s1 = mix(left, right, smoothstep(-0.16, 0.16, p.x));
  let s2 = noise3(vec3f(p.x * 11.0 + p.y * 1.2, p.y * 1.1, 5.0));
  let s3 = noise3(vec3f(p.x * 24.0 - p.y * 2.0, p.y * 2.0, 9.0));
  h += (0.5 - abs(s1 - 0.5)) * 0.088 * fall + (s2 - 0.5) * 0.082 * (0.18 + fall) + (s3 - 0.5) * 0.020 * (0.3 + fall);
  // Pulled across between the shoulders, and bunched where a sleeve starts.
  h += (noise3(vec3f(p.x * 3.0, p.y * 16.0 + q.x * 9.0, 12.0)) - 0.5) * 0.024 * exp(-pow((p.y + 0.36) / 0.10, 2.0));
  h += (noise3(vec3f(q.x * 9.0 + q.y * 17.0, q.y * 5.0 - q.x * 7.0, 20.0 + sign(p.x))) - 0.5) * 0.034 * smoothstep(0.24, 0.36, q.x) * smoothstep(0.10, 0.0, p.y);
  let seam = abs(side(q, vec2f(0.300, -0.460), vec2f(0.292, -0.02)));
  h -= 0.010 * exp(-seam * 160.0) * step(p.y, 0.03);
  return h;
}
fn picture(p: vec2f) -> vec4f {
  let to_light = normalize(vec3f(-0.80, -0.42, 0.52));
  let d = shirt(p);
  let hole = neck(p);
  // The locker behind: boards out of focus, with the shirt's shadow on them.
  let bx = p.x * 5.2 + 0.35;
  let gap = abs(fract(bx) - 0.5) * 2.0;
  let board = floor(bx);
  let wood = cloud(vec3f(p.x * 16.0, p.y * 1.6, board * 3.0));
  var lum = (0.34 + 0.34 * wood + 0.10 * hash1(vec3f(board, 1.0, 1.0))) * (1.0 - 0.72 * smoothstep(0.80, 0.99, gap));
  lum *= 0.38 + 0.95 * exp(-dot(p - vec2f(-0.42, -0.42), p - vec2f(-0.42, -0.42)) * 1.9);
  lum *= 1.0 - 0.70 * smoothstep(0.10, -0.08, shirt(p - vec2f(0.085, 0.060)));
  // The rail, and the hanger's hook over it.
  let rail = abs(p.y + 0.655) - 0.014;
  let steel = 0.25 + 0.75 * pow(max(1.0 - abs((p.y + 0.660) / 0.014), 0.0), 1.5);
  lum = mix(lum, steel, 1.0 - smoothstep(-0.002, 0.004, rail));
  let hp = p - vec2f(0.0, -0.640);
  let bow = select(abs(length(hp) - 0.032), abs(hp.x - 0.0), hp.y > 0.031);
  let hook = select(bow, 1.0, hp.x < -0.005 && hp.y > 0.0 && hp.y < 0.031);
  lum = mix(lum, 0.92 - 7.0 * abs(hp.x - 0.004), (1.0 - smoothstep(0.004, 0.007, hook)) * step(p.y, -0.50));
  var out = vec4f(clamp(1.02 - lum * 1.10, 0.0, 1.0), 0.0, clamp(0.96 - lum * 0.50, 0.0, 1.0), 0.0);
  let cover = 1.0 - smoothstep(-0.0012, 0.0012, d);
  if (cover > 0.0) {
    let e = 0.0022;
    let slope = vec2f(height(p + vec2f(e, 0.0)) - height(p - vec2f(e, 0.0)), height(p + vec2f(0.0, e)) - height(p - vec2f(0.0, e))) / (2.0 * e);
    // Knit: columns of loops.
    let loops = vec2f(p.x, p.y) * vec2f(88.0, 70.0);
    let knit = cos(loops.x * 6.28318) * 0.5 + cos((loops.y + abs(fract(loops.x) - 0.5)) * 6.28318) * 0.5;
    let n = normalize(vec3f(-slope * 1.05, 1.0));
    var shade_ = 0.0;
    let h0 = height(p);
    var open = 1.0;
    for (var i = 1; i <= 18; i++) {
      let t = f32(i) * 0.0075;
      open = min(open, 1.0 - clamp((height(p + to_light.xy * t) - h0 - t * to_light.z * 0.62) * 22.0, 0.0, 1.0));
    }
    shade_ = max(dot(n, to_light), 0.0);
    let fall = 0.55 + 0.75 * exp(-dot(p - vec2f(-0.25, -0.30), p - vec2f(-0.25, -0.30)) * 1.5);
    let sky = 0.5 - 0.5 * n.y;
    var e2 = (0.17 + 0.12 * sky + shade_ * (0.25 + 0.75 * open) * 1.02) * fall * (1.0 + knit * 0.035);
    // The hem of each sleeve and the collar: double stitching.
    let q = vec2f(abs(p.x), p.y);
    let cuff = select(-1.0, side(q, vec2f(0.500, -0.040), vec2f(0.320, 0.030)), q.x > 0.317);
    let collar = smoothstep(0.024, 0.022, hole) * step(0.0, hole);
    var a = 0.97;
    a = mix(a, 0.03, max(collar, step(-0.034, cuff) * step(cuff, -0.012)));
    e2 *= 1.0 - 0.35 * exp(-abs(cuff + 0.034) * 500.0) - 0.30 * exp(-abs(hole - 0.023) * 500.0);
    // A shirt let the light down its neck: the inside, in shade, and its label.
    var k = clamp(1.0 - e2 * 1.05, 0.0, 1.0);
    if (hole < 0.0) {
      let tag = max(abs(p.x) - 0.026, abs(p.y + 0.536) - 0.012);
      k = mix(0.72 + 0.2 * smoothstep(-0.03, 0.0, hole), 0.30, smoothstep(0.002, 0.0, tag));
      a = mix(0.95, 0.05, smoothstep(0.002, 0.0, tag));
    }
    out = mix(out, vec4f(pow(k, 1.12), a, select(0.0, 0.10, a < 0.5), 1.0), cover);
  }
  return out;
}
${EXPOSE}`;

/** Photo: a ball on wet grass. */
const GRASS = /* wgsl */ `
${LENS}
// A ball on wet grass, the lens almost on the ground; floodlights behind.
const BALL = vec3f(-0.10, 0.94, 0.0);
fn turn(p: vec3f, a: vec2f) -> vec3f {
  let c = cos(a);
  let s = sin(a);
  let q = vec3f(p.x * c.y + p.z * s.y, p.y, p.z * c.y - p.x * s.y);
  return vec3f(q.x, q.y * c.x - q.z * s.x, q.y * s.x + q.z * c.x);
}
struct Skin { seam: f32, mark: f32 }
// Twelve pentagons and twenty hexagons, welded.
fn skin(n0: vec3f) -> Skin {
  let n = turn(n0, vec2f(0.45, 0.62));
  let g = 0.850651;
  let h = 0.525731;
  var axes = array<vec3f, 6>(vec3f(h, g, 0.0), vec3f(-h, g, 0.0), vec3f(0.0, h, g), vec3f(0.0, -h, g), vec3f(g, 0.0, h), vec3f(g, 0.0, -h));
  var c1 = vec3f(0.0);
  var c2 = vec3f(0.0);
  var c3 = vec3f(0.0);
  var best = vec3f(-1.0);
  for (var i = 0; i < 6; i++) {
    let c = axes[i] * sign(dot(n, axes[i]) + 0.000001);
    let d = dot(n, c);
    if (d > best.x) { best = vec3f(d, best.xy); c3 = c2; c2 = c1; c1 = c; }
    else if (d > best.y) { best = vec3f(best.x, d, best.y); c3 = c2; c2 = c; }
    else if (d > best.z) { best.z = d; c3 = c; }
  }
  let side = c2 + c3 - c1 * dot(c2 + c3, c1);
  let pent = dot(n, normalize(side)) / best.x - 0.296;
  let edge = abs(dot(n, normalize(cross(c1, c2))));
  var o: Skin;
  o.seam = min(abs(pent), select(9.0, edge, pent > 0.0));
  o.mark = smoothstep(0.012, 0.004, pent);
  return o;
}
// Beads of water: which one covers this point, and how it leans.
fn bead(p: vec3f, scale: f32) -> vec4f {
  let g = p * scale;
  let i = floor(g);
  var o = vec4f(0.0);
  for (var k = 0; k < 27; k++) {
    let c = i + vec3f(f32(k % 3) - 1.0, f32((k / 3) % 3) - 1.0, f32(k / 9) - 1.0);
    if (hash1(c + vec3f(31.0)) < 0.62) { continue; }
    let at = c + vec3f(hash1(c), hash1(c + vec3f(9.0)), hash1(c + vec3f(17.0)));
    let r = 0.16 + 0.26 * hash1(c + vec3f(23.0));
    let v = g - at;
    let d = length(v) / r;
    if (d < 1.0) { o = vec4f(v / r, 1.0 - smoothstep(0.92, 1.0, d)); }
  }
  return o;
}
fn far_away(p: vec2f) -> f32 {
  // The dark stand and its lamps, far out of focus.
  var l = 0.035 + 0.16 * exp(-abs(p.y + 0.30) * 5.0);
  for (var i = 0; i < 8; i++) {
    let f = f32(i);
    let h = vec2f(hash1(vec3f(f, 2.0, 0.0)), hash1(vec3f(f, 7.0, 0.0)));
    l += (0.42 + 0.5 * h.y) * disc(p, vec2f(-0.62 + f * 0.175 + h.x * 0.05, -0.50 + 0.10 * abs(f - 3.5) * 0.35 + h.y * 0.05), 0.090 + 0.02 * h.x, 0.05);
  }
  for (var i = 0; i < 14; i++) {
    let f = f32(i);
    let h = vec2f(hash1(vec3f(f, 12.0, 0.0)), hash1(vec3f(f, 27.0, 0.0)));
    l += 0.16 * h.y * disc(p, vec2f(-0.6 + h.x * 1.2, -0.22 + h.y * 0.20), 0.040, 0.10);
  }
  return l;
}
fn picture(uv: vec2f) -> vec4f {
  let eye = vec3f(0.0, 0.62, 6.2);
  let d = normalize(vec3f(uv.x * 0.455, -(uv.y - 0.17) * 0.455, -1.0));
  // The ball.
  let oc = eye - BALL;
  let b = dot(oc, d);
  let disc_ = b * b - dot(oc, oc) + 1.0;
  var ball = vec4f(0.0);
  var ball_z = -99.0;
  if (disc_ > 0.0) {
    let t = -b - sqrt(disc_);
    let p = eye + d * t;
    var n = p - BALL;
    ball_z = p.z;
    let s = skin(n);
    let grain = noise3(n * 130.0) - 0.5;
    let w = bead(n, 15.0);
    let w2 = bead(n + vec3f(4.0), 34.0);
    let groove = exp(-s.seam * 95.0);
    let round = n;
    n = normalize(n + vec3f(grain) * 0.035);
    var wet = max(w.a, w2.a * 0.8);
    let lens = select(w2.xyz, w.xyz, w.a > 0.0);
    n = normalize(mix(n, normalize(round * 0.55 + lens), wet * 0.62));
    let back = normalize(vec3f(-0.50, 0.62, -0.62));
    let key = normalize(vec3f(0.80, 0.50, 0.42));
    let rim = pow(max(dot(n, back), 0.0), 0.8) * 1.5 + pow(1.0 - max(dot(round, -d), 0.0), 3.5) * smoothstep(-0.35, 0.7, round.y) * 1.3;
    var e = 0.075 + 0.10 * max(n.y, 0.0) + 0.78 * max(dot(n, key), 0.0) + rim;
    e *= 1.0 - 0.72 * groove;
    e *= mix(1.0, smoothstep(-1.02, -0.45, round.y), 0.85);
    let r = reflect(d, n);
    // Each bead and the wet skin hold small images of the lamps.
    let glint = pow(max(dot(r, normalize(vec3f(-0.35, 0.45, -0.8))), 0.0), 90.0) * 1.6 + pow(max(dot(r, normalize(vec3f(0.55, 0.62, 0.55))), 0.0), 160.0) * 2.4;
    e = e * (1.0 - wet * 0.22) + glint;
    let dirt = smoothstep(0.52, 0.72, cloud(round * 3.2 + vec3f(1.0)) + 0.32 * smoothstep(0.0, -0.9, round.y)) * 0.55;
    ball = vec4f(e * (1.0 - dirt * 0.5), s.mark, dirt, 1.0 - smoothstep(0.0, 0.010, 0.010 - disc_));
  }
  var col = vec4f(far_away(uv), 0.75, 0.10, 0.0);
  // Blades, from the far edge to the lens. Focus lies on the ball.
  var lit = col.x;
  var green = 0.55;
  var solid = 0.0;
  var warm = 0.10;
  var mark = 0.0;
  var placed = false;
  for (var i = 0; i < 74; i++) {
    let f = f32(i) / 73.0;
    let z = mix(-9.0, 4.3, pow(f, 0.72));
    if (!placed && z > ball_z && ball.a > 0.0 && ball_z > -50.0) {
      lit = mix(lit, ball.x, ball.a);
      green = mix(green, 0.0, ball.a);
      mark = mix(mark, ball.y, ball.a);
      warm = mix(warm, ball.z, ball.a);
      solid = mix(solid, 1.0, ball.a);
      placed = true;
    }
    let t = (z - eye.z) / d.z;
    let p = eye + d * t;
    if (p.y > 0.62) { continue; }
    let blur = 0.005 + abs(z - 0.75) * 0.0075 + max(z - 1.7, 0.0) * 0.020;
    let pitch = 0.074;
    let g = p.x / pitch + f32(i) * 0.37;
    for (var k = -2; k <= 2; k++) {
      let c = floor(g) + f32(k);
      let h1 = hash1(vec3f(c, f32(i), 1.0));
      let h2 = hash1(vec3f(c, f32(i), 5.0));
      let tall = 0.20 + 0.30 * h2;
      let y = p.y / tall;
      if (y > 1.15) { continue; }
      let bend = (h1 - 0.5) * 3.4 * y * y + (h2 - 0.5) * 1.0 * y;
      let off = (g - c - 0.5 - (h1 - 0.5) * 0.8 - bend) * pitch;
      let wide = 0.021 * (1.0 - 0.85 * y * y) + 0.002;
      let a = clamp((wide - abs(off)) / blur * 0.5 + 0.5, 0.0, 1.0) * smoothstep(1.12, 0.85, y) * min(1.0, wide * 1.6 / blur + 0.15);
      // Lit from behind: tips glow, roots are dark; some hold a drop.
      let rib = 0.62 + 0.95 * smoothstep(0.2 * wide, wide, abs(off));
      var e = (0.030 + 1.25 * pow(clamp(y, 0.0, 1.0), 2.0)) * (0.25 + 0.95 * h1 * h1) * rib;
      e *= mix(1.0, 0.55, smoothstep(1.8, 3.6, z));
      e *= 0.62 + 0.55 * exp(-pow((p.x + 0.7) * 0.55, 2.0));
      let shade_ = exp(-pow((p.x - 0.25) / 0.85, 2.0) - pow((z - 0.45) / 0.55, 2.0));
      e *= 1.0 - 0.72 * shade_;
      let drop = vec2f(off, p.y - tall * (0.55 + 0.4 * h1));
      let bright = step(0.80, h2) * (1.0 - smoothstep(0.012 + blur * 0.55, 0.018 + blur * 1.2, length(drop)));
      lit = mix(lit, e, a);
      lit += bright * 0.80 * exp(-abs(z - 0.7) * 1.5);
      green = mix(green, 1.0, a);
      mark = mix(mark, 0.0, a);
      warm = mix(warm, 0.12 * (1.0 - y), a);
      solid = mix(solid, 1.0, a * 0.65);
    }
  }
  // Fine spray in the light.
  let sp = vec3f(uv * vec2f(46.0, 30.0) + vec2f(uv.y * 9.0, 0.0), 3.0);
  lit += 0.30 * smoothstep(0.955, 1.0, hash1(floor(sp))) * smoothstep(0.25, -0.5, uv.y) * (1.0 - smoothstep(0.1, 0.45, length(fract(sp.xy) - vec2f(0.5))));
  let k = clamp(1.0 - lit * 1.02, 0.0, 1.0);
  return vec4f(k, clamp(max(mark, green * (1.0 - smoothstep(0.75, 1.5, lit) * 0.8)), 0.0, 1.0), warm, solid);
}
${EXPOSE}`;

/** Photo: a corner flag at dusk. */
const FLAG = /* wgsl */ `
${LENS}
// A corner flag in the wind at dusk, the sun low behind it.
fn crest(s: f32) -> f32 { return 0.044 * s * sin(s * 7.4 - 0.7) * 1.7 + 0.018 * sin(s * 15.0 + 1.0) * s; }
fn picture(p: vec2f) -> vec4f {
  // The sky, the far stand, the pitch: all out of focus.
  let sun = vec2f(0.20, -0.02);
  let away = length((p - sun) * vec2f(1.0, 1.15));
  var l = 0.16 + 0.98 * exp(-away * 2.1) + 0.12 * (cloud(vec3f(p.x * 2.2, p.y * 7.0, 2.0)) - 0.4);
  l = max(l, 1.42 * (1.0 - smoothstep(0.128, 0.150, length(p - sun))));
  let roof = p.y - 0.225 - 0.020 * smoothstep(-0.1, 0.1, p.x + 0.22) + 0.05 * smoothstep(0.24, 0.36, p.x);
  let stand = smoothstep(-0.018, 0.018, roof);
  l = mix(l, 0.10 + 0.20 * exp(-away * 3.0), stand);
  for (var i = 0; i < 9; i++) {
    let f = f32(i);
    let h = hash1(vec3f(f, 3.0, 1.0));
    l += (0.30 + 0.4 * h) * disc(p, vec2f(-0.50 + f * 0.125 + h * 0.04, 0.262 + 0.02 * h), 0.021 + 0.008 * h, 0.10);
  }
  let field = smoothstep(0.325, 0.350, p.y);
  let deep = 1.0 / max(p.y - 0.28, 0.02);
  let tuft = cloud(vec3f(p.x * deep * 3.0, deep * 6.0, 5.0));
  l = mix(l, 0.09 + 0.26 * tuft * exp(-abs(p.x - 0.14) * 2.2) + 0.10 * tuft, field);
  // The quadrant's chalk, sharper as it comes near.
  let arc = abs(length((p - vec2f(-0.185, 0.60)) * vec2f(1.0, 2.9)) - 0.50) - 0.022;
  let line_ = abs((p.y - 0.60) + (p.x + 0.185) * 0.10) - 0.013;
  let chalk = max((1.0 - smoothstep(-0.008, 0.012, arc)) * step(-0.185, p.x) * step(p.y, 0.605 - (p.x + 0.185) * 0.10), 0.0);
  l = mix(l, 0.80 + 0.2 * tuft, max(chalk, 1.0 - smoothstep(-0.004, 0.008, line_)) * field * 0.88 * smoothstep(0.35, 0.62, tuft + 0.25));
  var o = vec4f(clamp(0.92 - l * 0.98, 0.0, 1.0), clamp(1.0 - smoothstep(0.10, 0.62, l), 0.0, 1.0), clamp(smoothstep(0.14, 0.50, l) * (1.0 - smoothstep(0.85, 1.35, l) * 0.85), 0.0, 1.0) * (1.0 - field * 0.75), 0.0);
  // The pole leans with the wind.
  let axis = -0.185 + (p.y - 0.60) * -0.045;
  let px = (p.x - axis) / 0.0135;
  let pole = (1.0 - smoothstep(0.90, 1.05, abs(px))) * step(p.y, 0.605) * step(-0.590, p.y);
  let shine = 0.22 + 0.62 * smoothstep(0.1, 0.95, px) + 0.30 * smoothstep(-0.5, -0.95, px);
  o = mix(o, vec4f(clamp(1.0 - shine, 0.0, 1.0), 0.10, 0.25 * smoothstep(0.2, 0.9, px), 1.0), pole);
  // The flag: s runs from the pole, v from hem to hem.
  let s = (p.x - axis) / 0.60;
  if (s > -0.03 && s < 1.03) {
    let top = -0.560 + 0.055 * s + crest(s) * 1.0;
    let tall = 0.415 - 0.050 * s + 0.030 * sin(s * 6.0 + 1.4) * s;
    let v = (p.y - top) / tall;
    // The wave travels a little slanted, so folds are not straight.
    let w = s + (v - 0.5) * 0.13 + 0.03 * noise3(vec3f(s * 4.0, v * 3.0, 1.0));
    let e = 0.004;
    let rise = (crest(w + e) - crest(w - e)) / (2.0 * e) * 2.6 * smoothstep(0.0, 0.22, s + 0.05);
    let fine = (noise3(vec3f(w * 34.0, v * 5.0, 3.0)) - 0.5) * 0.36 + (noise3(vec3f(s * 9.0, v * 26.0, 8.0)) - 0.5) * 0.13;
    let n = normalize(vec3f(-(rise + fine), 0.25 * (noise3(vec3f(s * 6.0, v * 6.0, 4.0)) - 0.5), 1.0));
    let end = s - 1.0 + 0.012 * sin(v * 9.0);
    let ragged = 0.004 * noise3(vec3f(v * 60.0, 1.0, 1.0));
    let cover = (1.0 - smoothstep(-0.003, 0.003, end + ragged)) * smoothstep(-0.005, 0.005, v) * (1.0 - smoothstep(0.995, 1.005, v)) * step(-0.02, s);
    // Thin cloth against the sun: it glows where it is one layer, less in a fold.
    let near_sun = exp(-length(p - sun) * 1.7);
    let through = (0.30 + 1.05 * near_sun) * (0.26 + 0.74 * pow(n.z, 4.0));
    let face_ = max(dot(n, normalize(vec3f(-0.75, -0.35, 0.55))), 0.0) * 0.70;
    let hem = min(min(v, 1.0 - v) * tall, min(s, 1.0 - s) * 0.60);
    let double_ = 1.0 - 0.32 * smoothstep(0.020, 0.018, hem);
    let stitch = 1.0 - 0.35 * step(0.45, fract((s + v) * 74.0)) * exp(-abs(hem - 0.0165) * 1400.0);
    let thread = 1.0 + 0.055 * cos(p.x * 900.0) * cos(p.y * 900.0);
    let l2 = (through + face_ + 0.06) * double_ * stitch * thread;
    // Two colors, quartered.
    let quarter = smoothstep(-0.004, 0.004, (s - 0.5) * 0.6) * 2.0 - 1.0;
    let half_ = smoothstep(-0.004, 0.004, (v - 0.5) * tall) * 2.0 - 1.0;
    let warm = 0.5 + 0.5 * quarter * half_;
    let k = clamp(1.0 - l2 * 1.05, 0.0, 1.0);
    o = mix(o, vec4f(pow(k, 1.1) * 0.95, mix(0.02, 0.98, warm), mix(0.98, 0.10, warm), 1.0), cover);
  }
  return o;
}
${EXPOSE}`;

/** Photo: the ground on a wet night. */
const STADIUM = /* wgsl */ `
${LENS}
// The ground on a wet night, from behind a corner: roofs, lamps, rain.
fn lamp_at(i: i32) -> vec3f {
  if (i < 9) { return vec3f(-1.75, 1.02, -1.0 - f32(i) * 0.95); }
  if (i < 18) { return vec3f(1.75, 1.02, -1.0 - f32(i - 9) * 0.95); }
  return vec3f(-1.35 + f32(i - 18) * 0.54, 0.98, -10.2);
}
fn project(p: vec3f) -> vec2f { return vec2f(p.x, -p.y + 0.34) / -p.z * 1.05 + vec2f(0.03, 0.13); }
fn picture(p: vec2f) -> vec4f {
  let q = (p - vec2f(0.03, 0.13)) / 1.05;
  // The sky, with rain hanging in the light.
  var l = 0.035 + 0.22 * exp(-abs(q.y + 0.08) * 4.5) + 0.05 * cloud(vec3f(p * 4.0, 1.0));
  // Stands on both sides and at the far end: rows of seats rising outward.
  let y0 = 0.34;
  if (q.y > 0.0) {
    // The pitch, standing with water: stripes, lines, and the lamps in it.
    let z = y0 / max(q.y, 0.001);
    let x = q.x * z;
    var wet = 0.0;
    for (var i = 0; i < 23; i++) {
      let s = project(lamp_at(i));
      let m = project(vec3f(lamp_at(i).x, -lamp_at(i).y + 0.0, lamp_at(i).z));
      let ripple = (noise3(vec3f(x * 5.0, z * 11.0, 2.0)) * 0.7 + noise3(vec3f(x * 14.0, z * 30.0, 6.0)) * 0.3 - 0.5) * 0.026 / (0.4 + z * 0.25);
      let dx = (p.x - s.x + ripple) / 0.016;
      wet += exp(-dx * dx) * smoothstep(0.0, 0.10, q.y) * exp(-abs(p.y - m.y) * 2.6) * 0.72;
    }
    let mow = 0.5 + 0.5 * smoothstep(-0.1, 0.1, sin(z * 4.4));
    var g = 0.10 + 0.10 * mow + 0.10 * noise3(vec3f(x * 40.0, z * 40.0, 1.0)) + 0.16 * exp(-z * 0.12);
    // Touchline and penalty box, in chalk.
    let across = min(abs(x + 1.22), abs(x - 1.22));
    let box_ = max(abs(x) - 0.72, abs(z - 7.6) - 1.0);
    let half_ = abs(length(vec2f(x, z - 4.6)) - 0.42);
    let mid = abs(z - 4.6);
    let chalk = max(max(1.0 - smoothstep(0.012, 0.022, across), 1.0 - smoothstep(0.012, 0.026, abs(box_))), max(1.0 - smoothstep(0.012, 0.024, half_), 1.0 - smoothstep(0.014, 0.034, mid))) * step(abs(x), 1.24);
    g = mix(g, 0.62, chalk * 0.75 * smoothstep(9.5, 5.0, z));
    if (abs(x) > 1.36) {
      // Boards, then the lowest seats.
      g = 0.30 * smoothstep(1.36, 1.40, abs(x)) * (0.6 + 0.4 * sin(z * 5.0));
    }
    l = g + wet;
  }
  // A raked stand is the plane through the foot (1.45, 0) with slope 0.62.
  for (var k = -1; k <= 1; k += 2) {
    let f = f32(k);
    // x = f (1.45 + t), y = 0.62 t - 0.34 above the eye's floor, z free.
    let ax = q.x * f;
    let den = ax * 0.62 + q.y;
    let z = (1.45 * 0.62 + y0) / max(den, 0.001);
    let t = ax * z - 1.45;
    if (den > 0.0 && t > 0.0 && t < 1.55 && z < 10.4) {
      let row = fract(t * 17.0);
      let seat = fract(z * 11.0 + floor(t * 17.0) * 0.5);
      let stair = smoothstep(0.03, 0.05, abs(fract(z * 0.42) - 0.5));
      let far = exp(-z * 0.10);
      var e = (0.05 + 0.26 * smoothstep(0.35, 0.75, row) * smoothstep(0.10, 0.30, seat)) * mix(0.9, 1.0, stair) * (0.35 + 0.9 * t / 1.55);
      e = mix(0.13, e, clamp(far * 1.7, 0.0, 1.0)) + (1.0 - stair) * 0.10;
      l = e;
    }
    // The roof: a dark slab from its edge outward, trusses under it.
    let zr = (1.06 - y0) / max(-q.y, 0.001);
    let xr = ax * zr;
    if (q.y < 0.0 && xr > 1.75 && zr < 10.4) {
      let truss = smoothstep(0.40, 0.48, abs(fract(zr * 1.05) - 0.5)) * 0.16 + smoothstep(0.42, 0.48, abs(fract(xr * 2.2) - 0.5)) * 0.08;
      l = 0.030 + truss * exp(-(xr - 1.75) * 1.1) * exp(-zr * 0.07);
      l += 0.30 * exp(-(xr - 1.75) * 34.0);
    }
  }
  // The far end.
  let fz = 10.4;
  let fx = q.x * fz;
  let fy = -q.y * fz + y0;
  if (fy > 0.0 && fy < 1.05 && abs(fx) < 2.6) {
    l = select(0.10 + 0.10 * smoothstep(0.3, 0.7, fract(fy * 13.0)) , 0.03, fy > 0.86);
    if (fy < 0.10) { l = 0.42 * (0.6 + 0.4 * sin(fx * 6.0)); }
  }
  // The lamps themselves: a hard core, a wide halo, a star from the wet lens.
  for (var i = 0; i < 23; i++) {
    let w = lamp_at(i);
    let c = project(w);
    let size = 0.050 / -w.z;
    let v = p - c;
    let d = length(v * vec2f(0.62, 1.0));
    l += 1.5 * (1.0 - smoothstep(size * 0.7, size * 1.3, d));
    l += 0.30 * exp(-d / (0.012 + size * 1.3)) + 0.055 * exp(-d * 9.0);
    // Light standing in the rain below each lamp.
    let down = vec2f(v.x - v.y * -0.22 * sign(w.x + 0.001), v.y);
    if (v.y > 0.0) { l += 0.085 * exp(-abs(down.x) / (0.010 + v.y * 0.24)) * exp(-v.y * 4.2); }
  }
  // Rain: streaks at three distances, seen where there is light behind them.
  var rain = 0.0;
  for (var k = 0; k < 4; k++) {
    let f = f32(k);
    let g = vec2f((p.x + p.y * 0.17) * (26.0 + f * 24.0), p.y * (2.0 + f * 1.5) + hash1(vec3f(floor((p.x + p.y * 0.17) * (26.0 + f * 24.0)), f, 4.0)) * 9.0);
    let h = hash1(vec3f(floor(g), f + 11.0));
    let x = abs(fract(g.x) - 0.2 - 0.6 * h);
    let y = fract(g.y);
    rain += step(0.45, h) * (1.0 - smoothstep(0.02, 0.09 - f * 0.012, x)) * smoothstep(0.0, 0.25, y) * smoothstep(0.75, 0.45, y) * (0.85 - f * 0.14);
  }
  l += rain * (0.07 + 0.42 * clamp(l, 0.0, 0.75));
  let k = clamp(0.98 - l * 1.12, 0.0, 1.0);
  return vec4f(k, clamp(1.05 - l * 0.92, 0.0, 1.0), clamp(l * 0.35 - 0.12, 0.0, 0.3) * step(l, 0.9), 0.0);
}
${EXPOSE}`;

/** The picture on the pack: an old leather ball. */
const LEATHER = /* wgsl */ `
${LENS}
// An old leather ball, close: strips sewn by hand, laces, cracks and scuffs.
struct Hide { tall: f32, thread: f32, tone: f32, lace: f32 }
fn hide(n0: vec3f) -> Hide {
  let c = cos(vec2f(0.34, -0.42));
  let s = sin(vec2f(0.34, -0.42));
  var n = vec3f(n0.x * c.y + n0.z * s.y, n0.y, n0.z * c.y - n0.x * s.y);
  n = vec3f(n.x, n.y * c.x - n.z * s.x, n.y * s.x + n.z * c.x);
  let r = vec2f(cos(0.30), sin(0.30));
  n = vec3f(n.x * r.x - n.y * r.y, n.x * r.y + n.y * r.x, n.z);
  let a = abs(n);
  var f: vec2f;
  var id = 0.0;
  // Six faces, three strips on each; the strips of neighbors run across.
  if (a.z >= a.x && a.z >= a.y) { f = vec2f(n.x, n.y) / a.z; id = 1.0 + step(n.z, 0.0); }
  else if (a.x >= a.y) { f = vec2f(n.y, n.z) / a.x; id = 3.0 + step(n.x, 0.0); }
  else { f = vec2f(n.z, n.x) / a.y; id = 5.0 + step(n.y, 0.0); }
  f = atan(f) * 1.27324;
  let wob = vec2f(noise3(n * 5.0), noise3(n * 5.0 + vec3f(9.0))) - vec2f(0.5);
  f += wob * 0.022;
  // f.x runs along a strip, f.y across the three.
  let strip = clamp(floor((f.y + 1.0) * 1.5), 0.0, 2.0);
  let across = abs(fract((f.y + 1.0) * 1.5) - 0.5) * 0.6667;
  let ds = 0.3333 - across;
  let de = 1.0 - abs(f.x);
  let seam = min(ds, de);
  let run = select(f.y, f.x, ds < de);
  var o: Hide;
  o.tone = hash1(vec3f(id, strip, 3.0));
  let puff = 1.0 - exp(-seam * 15.0);
  let grain = cloud(n * 34.0) - 0.5;
  let pores = noise3(n * 95.0) - 0.5;
  // Cracks run along the strip, most where it was creased.
  let ck = abs(noise3(vec3f(f.x * 7.0 + id * 3.0, f.y * 21.0, strip + id)) - 0.5);
  let crack = (1.0 - smoothstep(0.0, 0.035, ck)) * smoothstep(0.50, 0.66, cloud(n * 7.0 + vec3f(2.0)));
  o.tall = 0.080 * puff + grain * 0.0085 + pores * 0.0040 - crack * 0.0045;
  o.tone += -crack * 0.55 + grain * 0.5;
  // Stitches: short slanted threads that bite into the leather on both sides.
  let st = fract(run * 17.0) - 0.5 + (seam - 0.02) * 6.0 * 0.0;
  let bite = (1.0 - smoothstep(0.16, 0.24, abs(st))) * (1.0 - smoothstep(0.030, 0.040, seam));
  o.thread = bite;
  o.tall += bite * (0.026 - 0.4 * abs(seam - 0.012) * 0.5) ;
  let hole = length(vec2f(st * 0.055, seam - 0.042));
  o.tall -= 0.020 * (1.0 - smoothstep(0.005, 0.013, hole));
  // The laced opening, in the middle strip of the face we look at.
  o.lace = 0.0;
  if (id < 1.5 && strip > 0.5 && strip < 1.5) {
    let slit = max(abs(f.x) - 0.42, 0.0);
    let sd = length(vec2f(slit, f.y));
    o.tall -= 0.050 * exp(-sd * 60.0);
    let li = (f.x + 0.42) / 0.84 * 6.0;
    let lx = (fract(li) - 0.5) / 6.0 * 0.84;
    if (li > 0.0 && li < 6.0) {
      let dl = abs(lx + f.y * 0.10) ;
      let body = 1.0 - smoothstep(0.024, 0.030, dl);
      let len = 1.0 - smoothstep(0.180, 0.200, abs(f.y));
      let l = body * len;
      o.lace = l;
      o.tall = mix(o.tall, 0.105 + 0.040 * sqrt(max(1.0 - pow(dl / 0.030, 2.0), 0.0)) - 0.9 * pow(max(abs(f.y) - 0.10, 0.0), 1.5) + pores * 0.006, l);
    }
    let eye_ = length(vec2f(lx, abs(f.y) - 0.196));
    o.tall -= 0.030 * (1.0 - smoothstep(0.010, 0.022, eye_)) * (1.0 - o.lace);
  }
  return o;
}
fn picture(p: vec2f) -> vec4f {
  let c = vec2f(0.03, 0.10);
  let r = 0.560;
  let e = (p - c) / r;
  let d2 = dot(e, e);
  if (d2 > 1.0) { return vec4f(0.0); }
  let n = vec3f(e.x, -e.y, sqrt(max(1.0 - d2, 0.0)));
  let x = normalize(vec3f(n.z + 0.0001, 0.0, -n.x));
  let y = cross(n, x);
  let h = hide(n);
  let k = 0.0032;
  let gx = (hide(normalize(n + x * k)).tall - hide(normalize(n - x * k)).tall) / (2.0 * k);
  let gy = (hide(normalize(n + y * k)).tall - hide(normalize(n - y * k)).tall) / (2.0 * k);
  let m = normalize(n - x * gx - y * gy);
  let key = normalize(vec3f(-0.72, 0.62, 0.42));
  let rim = normalize(vec3f(0.92, 0.10, -0.12));
  // Height against the light gives the short shadows beside a seam.
  var open = 1.0;
  let lx = dot(key, x);
  let ly = dot(key, y);
  for (var i = 1; i <= 9; i++) {
    let t = f32(i) * 0.012;
    let s = hide(normalize(n + (x * lx + y * ly) * t)).tall;
    open = min(open, 1.0 - clamp((s - h.tall - t * max(dot(key, n), 0.05)) * 34.0, 0.0, 1.0));
  }
  let body = smoothstep(-0.05, 0.9, dot(n, key));
  let light = max(dot(m, key), 0.0) * mix(1.0, open, 0.8) * (0.35 + 0.65 * body);
  let half_ = normalize(key + vec3f(0.0, 0.0, 1.0));
  let polish = pow(max(dot(m, half_), 0.0), 22.0) * 0.52 * (0.35 + 0.65 * noise3(n * 9.0));
  let back = pow(max(dot(m, rim), 0.0), 1.6) * smoothstep(0.80, 0.25, n.z) * 0.85;
  let worn = smoothstep(0.50, 0.70, cloud(n * 5.5 + vec3f(4.0)));
  var tone = 0.62 + 0.26 * h.tone + 0.34 * worn;
  tone = mix(tone, 1.25, max(h.thread, h.lace) * 0.85);
  let l = (0.045 + light * 1.18 + back) * tone + polish;
  let dark = pow(clamp(1.0 - l * 0.98, 0.0, 1.0), 1.05);
  let warm = clamp(mix(0.98 - worn * 0.30, 0.34, max(h.thread, h.lace)) - polish * 0.9, 0.0, 1.0);
  return vec4f(dark, clamp(0.55 - l * 0.9, 0.0, 0.5) * 0.6, warm, 1.0 - smoothstep(0.975, 1.0, d2));
}
${EXPOSE}`;

/** The desk mat: a woven top under the lamp. */
const MAT = /* wgsl */ `
struct Uniforms { stage: vec2f, lamp: vec2f }
${WORLD}
fn weave(p: vec2f) -> vec3f {
  // Threads a few points apart, each over one and under the next.
  let g = p / 4.4;
  let c = floor(g);
  let f = g - c - vec2f(0.5);
  let over_x = abs(fract((c.x + c.y) * 0.5) - 0.25) < 0.1;
  let v = hash2(c * vec2f(0.0, 1.0) + vec2f(7.0, 0.0)).x;
  let h = hash2(c * vec2f(1.0, 0.0) + vec2f(0.0, 9.0)).x;
  let across = select(f.x, f.y, over_x);
  let along = select(f.y, f.x, over_x);
  let n = select(vec2f(across, along * 0.55), vec2f(along * 0.55, across), over_x);
  return vec3f(n * 0.62, (1.0 - 0.42 * across * across * 4.0 * 0.6) * (0.96 + 0.08 * select(h, v, over_x)));
}
fn shade(uv: vec2f) -> vec4f {
  let s = (uv - vec2f(0.5)) * nsh.size;
  var c = vec3f(0.0);
  for (var i = 0; i < 4; i++) {
    let j = (vec2f(f32(i % 2), f32(i / 2)) - vec2f(0.5)) * 0.5 / nsh.scale;
    let p = on_level(s + j, 0.0);
    let w = weave(p.xy);
    let n = normalize(vec3f(w.xy * 0.75, 1.0));
    let l = pow(lit(p, n), 1.7);
    let r = reflect(sight(s), n);
    let wear = 0.90 + 0.20 * noise(p.xy * 0.009) + 0.08 * noise(p.xy * 0.05);
    let lint = smoothstep(0.985, 1.0, hash2(floor(p.xy * 0.9)).x) * 0.020;
    c += (vec3f(0.150, 0.153, 0.163) * w.z * wear + vec3f(lint)) * l * WARM * 0.92 + vec3f(0.020) * room(p, r, 0.5) * w.z;
  }
  let v = s / uniforms.stage;
  let edge = 1.0 - 0.42 * smoothstep(0.22, 0.80, dot(v, v) * 1.6);
  return vec4f(film(c * 0.25 * edge), 1.0);
}`;

/** A card: its print, its finish, its paper edge, its shadow, the cloth in its window, and the hard case it can sit in. */
const CARD = /* wgsl */ `
struct Uniforms {
  stage: vec2f, lamp: vec2f, place: vec2f, tilt: vec2f, spin: f32, lift: f32, rests: f32, wide: f32,
  kind: f32, back: f32, held: f32, bend: f32, corner: f32, sheet: vec2f, off: vec2f, worded: f32, wear: f32, seed: f32, ink: vec3f, warm: vec3f,
}
${WORLD}
// Everything below is in card widths: a card is 1 by 1.4.
const HALF = vec2f(0.5, 0.7);
// A patch card is cut from thicker board.
fn deep() -> f32 { return select(0.0135, 0.036, uniforms.kind > 1.5); }
const ROUND: f32 = 0.032;
// The picture under the shader: the card's print, beside it the separations
// of its photo, and below them what is stamped and signed.
// Which side is seen: the shader can show both.
var<private> rear: bool;

fn sheet(at: vec2f) -> vec4f { return sample_content(at / uniforms.sheet); }

// One ink's screen of dots, at its own angle; a solid stays solid.
fn dots(v: f32, p: vec2f, angle: f32, fine: f32) -> f32 {
  let c = cos(angle);
  let s = sin(angle);
  let g = vec2f(p.x * c - p.y * s, p.x * s + p.y * c) * 186.0;
  let t = 0.5 + 0.25 * (cos(6.28318 * g.x) + cos(6.28318 * g.y));
  let w = 0.07 + fine;
  return mix(smoothstep(-w, w, v * 1.06 - 0.03 - t), v, clamp(fine * 1.4 - 0.10, 0.36, 1.0));
}
fn photo(q: vec2f) -> vec4f {
  let at = clamp(q, vec2f(0.004), vec2f(0.996, 1.396));
  return sheet(at + vec2f(1.05, 0.0));
}
// ---- The piece of match shirt in the patch card's window -------------------

const WINDOW = vec4f(0.5, 0.415, 0.335, 0.245);
fn cut(u: vec2f) -> f32 { return rounded(u - WINDOW.xy, WINDOW.zw, 0.030); }

// A thread between two points, sagging sideways: how near, and where along.
fn strand(p: vec2f, a: vec2f, b: vec2f, sag: f32) -> vec2f {
  let ab = b - a;
  let l = length(ab);
  let e = ab / l;
  let t = clamp(dot(p - a, e) / l, 0.0, 1.0);
  let off = vec2f(-e.y, e.x) * sag * 4.0 * t * (1.0 - t);
  return vec2f(length(p - a - ab * t - off), t);
}
struct Weave { color: vec3f, tall: f32 }
// Three pieces sewn together: green mesh, a white twill band, navy mesh.
fn cloth(u: vec2f) -> Weave {
  let c = cos(0.50);
  let s = sin(0.50);
  let v = u - WINDOW.xy;
  // Slanted: x runs along the seams, y across them.
  var p = vec2f(v.x * c - v.y * s, v.x * s + v.y * c);
  p.y += 0.006 * sin(p.x * 13.0 + 1.0) + 0.0022 * (noise(vec2f(p.x * 70.0, 2.0)) - 0.5);
  let soft = (noise(u * 7.0) - 0.5) * 0.030 + (noise(u * vec2f(16.0, 11.0) + vec2f(4.0)) - 0.5) * 0.010;
  var o: Weave;
  let green = vec3f(0.035, 0.36, 0.245);
  let navy = vec3f(0.030, 0.050, 0.130);
  let white = vec3f(0.88, 0.875, 0.85);
  let upper = -0.058;
  let lower = 0.078;
  if (p.y > upper && p.y < lower) {
    // Twill: fine slanted cords, each a little different.
    let g = (p.x * 0.8 + p.y) * 118.0;
    let cord = abs(sin(g * 3.14159));
    let over_ = sin((p.x - p.y * 0.8) * 118.0 * 3.14159 * 0.5 + floor(g) * 1.571);
    o.tall = 0.0135 + 0.0022 * cord + 0.0007 * over_;
    o.color = white * (0.86 + 0.14 * cord) * (0.95 + 0.10 * hash2(vec2f(floor(g), 3.0)).x);
  } else {
    // Mesh: columns of loops, and a small hole at every other crossing.
    let g = p * vec2f(64.0, 52.0);
    let col = floor(g.x);
    let x = abs(fract(g.x) - 0.5) * 2.0;
    let y = fract(g.y + x * 0.55);
    let loop_ = (1.0 - x * x * 0.7) * (0.45 + 0.55 * sqrt(max(1.0 - pow(y * 2.0 - 1.0, 2.0), 0.0)));
    let m = p * vec2f(32.0, 26.0);
    let row = floor(m.y);
    let h = length((fract(vec2f(m.x + 0.5 * (row - 2.0 * floor(row * 0.5)), m.y)) - vec2f(0.5)) * vec2f(1.0, 1.15));
    let open = 1.0 - smoothstep(0.13, 0.22, h);
    o.tall = 0.0046 * loop_ - 0.0050 * open;
    o.color = select(navy, green, p.y < 0.0) * (0.62 + 0.55 * loop_) * (1.0 - 0.80 * open) * (0.94 + 0.12 * hash2(vec2f(col, floor(g.y))).x);
  }
  // The band lies on the green: its cut edge is thick, and sheds.
  let edge = p.y - upper;
  if (edge < 0.0) { o.color *= 1.0 - 0.55 * exp(edge * 95.0); }
  let down = p.y - lower;
  if (down > 0.0) { o.color *= 1.0 - 0.50 * exp(-down * 110.0); }
  // A satin zigzag holds the upper edge.
  let zx = p.x * 34.0;
  let tri = abs(fract(zx) - 0.5) * 2.0;
  let zy = upper + 0.004 + (tri - 0.5) * 0.030;
  let zz = abs(p.y - zy) * 0.62;
  if (zz < 0.0042) {
    let r = sqrt(1.0 - pow(zz / 0.0042, 2.0));
    o.color = vec3f(0.90, 0.42, 0.075) * (0.70 + 0.30 * r) * (0.88 + 0.12 * sin((p.x * 1.4 + p.y * 2.0) * 1500.0));
    o.tall = 0.0190 + 0.0038 * r;
  }
  // Two rows of straight stitches along the lower seam.
  for (var i = 0; i < 2; i++) {
    let sy = lower - 0.012 - f32(i) * 0.017;
    let q = vec2f(fract(p.x * 30.0 + f32(i) * 0.5) - 0.5, (p.y - sy) * 30.0);
    let d = length(vec2f(max(abs(q.x) - 0.24, 0.0), q.y));
    if (d < 0.105) {
      let r = sqrt(1.0 - pow(d / 0.105, 2.0));
      o.color = vec3f(0.055, 0.085, 0.20) * (0.8 + 0.5 * r) * (0.9 + 0.1 * sin(p.x * 1700.0));
      o.tall = 0.0170 + 0.0030 * r;
    } else if (d < 0.20) { o.tall -= 0.0035 * (0.20 - d) / 0.095; o.color *= 0.82; }
  }
  // Frayed ends: threads that worked loose from the band's lower edge.
  for (var i = 0; i < 15; i++) {
    let h = hash2(vec2f(f32(i), 71.0));
    let k = hash2(vec2f(f32(i), 93.0));
    let a = vec2f(-0.40 + (f32(i) + h.x * 0.8) * 0.054, lower - 0.002);
    let b = a + vec2f((h.y - 0.5) * 0.085, 0.014 + 0.062 * k.x * k.x);
    let t = strand(p, a, b, (k.y - 0.5) * 0.040);
    let w = 0.00165 * (1.0 - 0.45 * t.y);
    let sh = strand(p - vec2f(0.004, 0.005), a, b, (k.y - 0.5) * 0.040);
    if (p.y > lower) { o.color *= 1.0 - 0.42 * exp(-sh.x * 420.0); }
    if (t.x < w) {
      let r = sqrt(1.0 - pow(t.x / w, 2.0));
      o.color = white * (0.66 + 0.34 * r) * (0.9 + 0.1 * sin(t.y * 90.0));
      o.tall = 0.0110 + 0.0040 * r;
    }
  }
  o.tall += soft;
  return o;
}
// What is seen in the window at u, from the card's face: the cut in the board
// and, a little below, the cloth, with the edge's shadow on it.
fn window(u: vec2f, p: vec3f, x: vec3f, y: vec3f, z: vec3f, d: vec3f) -> vec3f {
  let deep = 0.030;
  let down = max(-dot(d, z), 0.05);
  let run = vec2f(dot(d, x), dot(d, y)) / down;
  let l = normalize(lamp() - p);
  let at = u + run * deep;
  if (cut(at) > 0.0) {
    // The ray meets the cut side: layers of pressed board.
    var t = 0.0;
    for (var i = 0; i < 6; i++) { t += max(-cut(u + run * deep * t), 0.0) / (length(run) * deep + 0.0001); }
    let q = u + run * deep * min(t, 1.0) - WINDOW.xy;
    let side = select(vec2f(0.0, -sign(q.y)), vec2f(-sign(q.x), 0.0), abs(q.x) / WINDOW.z > abs(q.y) / WINDOW.w);
    let n = normalize(x * side.x + y * side.y);
    let ply = 0.90 + 0.10 * noise(vec2f(t * 26.0, (q.x + q.y) * 60.0));
    return vec3f(0.90, 0.885, 0.84) * ply * (0.20 + 0.80 * lit(p, n)) * (1.0 - 0.45 * t) * WARM;
  }
  let e = 0.0011;
  let w = cloth(at);
  let g = vec2f(cloth(at + vec2f(e, 0.0)).tall - w.tall, cloth(at + vec2f(0.0, e)).tall - w.tall) / e;
  let n = normalize(z - (x * g.x + y * g.y) * 0.80);
  // Toward the lamp, does the ray clear the window's edge?
  let to = at + vec2f(dot(l, x), dot(l, y)) / max(dot(l, z), 0.1) * deep * 1.9;
  let shadow = 1.0 - smoothstep(-0.020, 0.012, cut(to));
  let close = 1.0 - 0.45 * exp(cut(at) * 38.0);
  let key = normalize(l + normalize(-x - y) * 0.55);
  let relief = max(dot(n, key), 0.0) / max(dot(z, key), 0.1);
  let sheen = pow(max(dot(n, normalize(l - d)), 0.0), 18.0) * 0.10;
  return (w.color * relief * lit(p, z) * 1.12 + vec3f(sheen)) * mix(0.34, 1.0, shadow) * close * WARM;
}

// ---- A corner lifted: the card rolls up along a line, as board does ----------

const ROLL_FROM: f32 = -0.15;
const ROLL_LONG: f32 = 1.05;
struct Roll { q: vec2f, turn: f32, high: f32, miss: f32 }
fn roll_way() -> vec2f { return vec2f(0.550 * uniforms.corner, 0.835); }
// A line that crosses the flat card's level at p and moves by k for each step
// up: where on the rolled sheet it lands. base is how far under the top it lies.
fn unroll(p: vec2f, k: vec2f, base: f32) -> Roll {
  var o: Roll;
  o.q = p;
  o.miss = 0.0;
  if (uniforms.bend < 0.002) { return o; }
  let b = roll_way();
  let r = ROLL_LONG / uniforms.bend + base;
  let u = (dot(p, b) - ROLL_FROM) / r;
  let c = dot(k, b);
  let big = sqrt(1.0 + c * c);
  let v = (u + c) / big;
  o.miss = max(v - 1.0, 0.0) * r;
  let t = asin(clamp(v, -1.0, 1.0)) - atan(c);
  if (t <= 0.0) { return o; }
  o.turn = t;
  o.high = r * (1.0 - cos(t));
  o.q = p + k * o.high + b * r * (t - sin(t));
  return o;
}

struct Print { through: vec3f, solid: f32 }

// The front's inks at q (0..1 by 0..1.4): what light they let through, and
// how much white lies under them.
fn front(q: vec2f, fine: f32) -> Print {
  var o: Print;
  o.through = vec3f(1.0);
  o.solid = 0.0;
  let inset = vec2f(0.046, 0.046);
  let frame = rounded(q - vec2f(0.5, 0.7), HALF - inset, 0.018);
  let inside = 1.0 - smoothstep(-0.0012, 0.0012, frame);
  // Three plates that do not meet quite exactly.
  var k = photo(q);
  var a = photo(q + vec2f(0.0013, -0.0009));
  var w = photo(q + vec2f(-0.0010, 0.0012));
  // The patch card has no photo; its back lies there.
  if (uniforms.kind > 1.5) { k = vec4f(0.0); a = k; w = k; }
  var club = a.g;
  if (uniforms.worded > 0.5 && q.y > 0.31 && q.y < 0.87) {
    // Lettering on the shirt: bare paper where it lies, pulled along by the folds.
    let worn = sheet(q + vec2f((k.r - 0.40) * 0.022, 1.11));
    club *= 1.0 - 0.97 * worn.a;
  }
  let ka = dots(k.r, q, 0.785, fine) * inside;
  let aa = dots(club, q, 0.262, fine) * inside;
  let wa = dots(w.b, q, 1.309, fine) * inside;
  o.through = mix(vec3f(1.0), uniforms.ink, aa) * mix(vec3f(1.0), uniforms.warm, wa) * mix(vec3f(1.0), vec3f(0.050, 0.052, 0.070), ka);
  o.solid = inside * mix(0.05, 0.90, smoothstep(0.55, 0.95, k.a));
  let t = sheet(q);
  o.through = mix(o.through, t.rgb, t.a);
  o.solid = mix(o.solid, 0.93, t.a);
  return o;
}

fn spectrum(t: f32) -> vec3f {
  let x = fract(t);
  let c = clamp(abs(fract(vec3f(x) + vec3f(0.0, 0.667, 0.333)) * 6.0 - vec3f(3.0)) - vec3f(1.0), vec3f(0.0), vec3f(1.0));
  return mix(vec3f(0.42), c * c * (3.0 - 2.0 * c), 0.82);
}

// Lights the card's face at q (centered), whose place is p.
fn face(q: vec2f, p: vec3f, x: vec3f, y: vec3f, z: vec3f, d: vec3f, fine: f32) -> vec3f {
  let at = q + HALF;
  let u = at;
  let grain = noise(u * 420.0) * 0.6 + noise(u * 900.0 + vec2f(uniforms.seed)) * 0.4 - 0.5;
  let fiber = noise(u * vec2f(60.0, 190.0) + vec2f(uniforms.seed * 3.0)) - 0.5;
  // Card stock is never quite flat.
  let bow = vec2f(q.x * 0.030 + 0.010 * (noise(u * 3.0 + vec2f(uniforms.seed)) - 0.5), q.y * 0.022 + 0.010 * (noise(u * 3.0 + vec2f(9.0)) - 0.5));
  let edge = -rounded(q, HALF, ROUND);
  // Handling: the ink at the rim is rubbed off, most at the corners.
  let rub = uniforms.wear * smoothstep(0.55, 0.9, noise(u * 90.0) * 0.6 + 0.62 * exp(-edge * 190.0) + 0.25 * exp(-length(HALF - abs(q)) * 26.0));

  if (rear || uniforms.back > 0.5) {
    let n = normalize(z + (x * (bow.x + grain * 0.05) + y * (bow.y + fiber * 0.04)));
    // The patch card's back lies beside its front.
    let t = sheet(clamp(u, vec2f(0.003), vec2f(0.997, 1.397)) + vec2f(select(0.0, 1.05, uniforms.kind > 1.5), 0.0));
    let stock = vec3f(0.905, 0.885, 0.835) * (1.0 + grain * 0.045 + fiber * 0.035);
    // Uncoated board drinks the ink: it is a little uneven.
    let c = mix(stock, t.rgb * (1.0 + grain * 0.16) + vec3f(0.02), t.a * (0.94 + 0.12 * grain));
    return mix(c, stock * 1.02, rub) * lit(p, n) * WARM * 1.02 + vec3f(0.016) * room(p, reflect(d, n), 0.6);
  }

  let hole = cut(u);
  if (uniforms.kind > 1.5 && hole < 0.0) {
    return window(u, p, x, y, z, d) + WARM * 0.05 * exp(hole * 900.0);
  }
  let print = front(u, fine);
  let l = normalize(lamp() - p);
  let light = lit(p, z);
  if (uniforms.kind < 0.5) {
    let n = normalize(z + (x * (bow.x + grain * 0.020) + y * (bow.y + fiber * 0.020)));
    let stock = vec3f(0.955, 0.945, 0.915) * (1.0 + grain * 0.030);
    var c = stock * print.through * (1.0 + grain * 0.05);
    c = mix(c, stock, rub);
    let r = reflect(d, n);
    let facing = 0.045 + 0.60 * pow(1.0 - max(dot(-d, n), 0.0), 5.0);
    return c * light * WARM * 1.04 + WARM * facing * 1.7 * room(p, r, 0.30);
  }

  // A mirror film under translucent inks. The player is pressed into it a
  // little, and grooves too fine to see split the light along the card.
  let e = 0.004;
  let within = 1.0 - smoothstep(-0.012, -0.006, rounded(q, HALF - vec2f(0.046), 0.018));
  let rise = within * step(u.y, 1.13) * step(uniforms.kind, 1.5) * vec2f(photo(u + vec2f(e, 0.0)).a - photo(u - vec2f(e, 0.0)).a, photo(u + vec2f(0.0, e)).a - photo(u - vec2f(0.0, e)).a);
  let n = normalize(z - x * (rise.x * 0.10 - bow.x * 1.3) - y * (rise.y * 0.10 - bow.y * 1.3) + (x * grain + y * fiber) * 0.012);
  let r = reflect(d, n);
  let h = l - d;
  let along = dot(h, y) + rise.y * 0.12;
  let aside = dot(h, x) + rise.x * 0.12;
  let g = u.y * 210.0;
  let groove = mix(0.80 + 0.32 * (0.5 + 0.5 * cos(6.28318 * g)), 0.96, clamp(fine * 1.2, 0.0, 1.0));
  let turn = along * 3.1 + aside * 0.55 + 0.08 * noise(u * 5.0) + 0.10;
  let split = (0.20 + 0.95 * exp(-aside * aside * select(2.6, 5.0, uniforms.kind > 1.5))) * exp(-along * along * 0.55);
  let mirror = room(p, r, 0.16);
  var tint = vec3f(0.90, 0.92, 0.95);
  if (uniforms.kind > 1.5) { tint = vec3f(1.0, 0.44, 0.075); }
  let rainbow = spectrum(turn) * 0.62 + spectrum(turn * 1.9 + 0.3) * 0.22;
  var metal = tint * (0.16 + 0.80 * mirror);
  if (uniforms.kind > 1.5) { metal += mix(rainbow * tint * 1.5, rainbow, 0.24) * split * 0.62; }
  else { metal += rainbow * split * 0.50; }
  if (uniforms.kind > 1.5) { metal = metal * 1.22 + tint * 0.10; }
  metal *= groove;
  let white = vec3f(0.93, 0.93, 0.93) * print.through * light * WARM;
  let ink = mix(print.through, vec3f(1.0), 0.06);
  var c = mix(metal * ink * 1.12, white * 0.92 + metal * ink * 0.20, print.solid);
  if (uniforms.kind > 1.5) {
    // A line of foil round the window, and the board pressed down at its edge.
    let ring = 1.0 - smoothstep(0.0022, 0.0034, abs(hole - 0.0130));
    let foil = vec3f(0.94, 0.955, 0.98) * (0.42 + 1.05 * room(p, normalize(r + x * 0.24 - y * 0.10), 0.12));
    c = mix(c, foil, ring);
    c *= 1.0 - 0.25 * exp(-hole * 260.0);
    // The stamped number: silver foil pressed into a calm dark strip.
    let m = u - vec2f(0.585, 1.010);
    if (m.x > 0.0 && m.x < 0.37 && m.y > 0.0 && m.y < 0.13) {
      let here = sheet(vec2f(1.10, 1.45) + m).a;
      let up = sheet(vec2f(1.10, 1.45) + m - vec2f(0.0018, 0.0024)).a;
      let sweep = 0.5 + 0.5 * cos((m.x * 1.0 + m.y * 1.6 + along * 1.1) * 15.0);
      c = c * (1.0 - 0.6 * max(up - here, 0.0)) + vec3f(0.30) * max(here - up, 0.0);
      c = mix(c, vec3f(0.93, 0.945, 0.965) * (0.56 + 0.46 * sweep + 0.35 * mirror) + vec3f(0.35) * max(here - up, 0.0), here);
    }
    // The signature: paint pen on the label.
    let g2 = u - vec2f(0.0, 0.640);
    if (g2.y > 0.05 && g2.y < 0.36) {
      let pen = sheet(vec2f(0.0, 1.42) + g2);
      let wet = 0.82 + 0.36 * noise(u * 34.0);
      c = mix(c, vec3f(0.028, 0.095, 0.50) * light * wet + vec3f(0.08, 0.11, 0.24) * mirror, pen.a * 0.96);
    }
  }
  // The clear coat over all of it.
  let coat = 0.05 + 0.75 * pow(1.0 - max(dot(-d, n), 0.0), 5.0);
  c += WARM * coat * 1.35 * room(p, r, 0.045);
  return mix(c, vec3f(0.9) * light, rub * 0.8);
}

fn shade(uv: vec2f) -> vec4f {
  let s = uniforms.place + uniforms.off + (uv - vec2f(0.5)) * nsh.size;
  let w = uniforms.wide;
  let d = sight(s);
  let e = eye();
  // The card's axes: spun on the mat, then tilted.
  let cs = cos(uniforms.spin);
  let ss = sin(uniforms.spin);
  let ca = cos(uniforms.tilt.x);
  let sa = sin(uniforms.tilt.x);
  let cb = cos(uniforms.tilt.y);
  let sb = sin(uniforms.tilt.y);
  let tx = vec3f(cb, 0.0, sb);
  let ty = vec3f(sb * sa, ca, -cb * sa);
  var x = normalize(tx * cs + ty * ss);
  let y = normalize(ty * cs - tx * ss);
  var z = cross(x, y);
  let thick = deep() * w;
  let middle = on_level(uniforms.place, uniforms.lift + thick * 0.5);
  // Turned over, the other side is the top one.
  rear = dot(z, normalize(middle - e)) > 0.0;
  if (rear) { z = -z; x = -x; }
  let center = middle + z * thick * 0.5;
  let px = 0.75 / (w * nsh.scale);
  let fine = clamp(1.0 / (w * nsh.scale) * 186.0 * 2.0 - 0.16, 0.0, 2.0);

  var out = vec4f(0.0);
  // Nothing reaches this far.
  let boxed = uniforms.held > 0.001;
  if (!boxed) {
    let far = s - uniforms.place;
    if (length(far) > w * 1.15 + uniforms.lift) { return out; }
  }
  // The shadow on what is below: its soft part, and the dark line of contact.
  let m = on_level(s, uniforms.rests);
  let case_half = vec2f(0.635, 0.860);
  // The case comes down over the card from above the desk.
  let to_come = 1.0 - uniforms.held;
  let shut = center + y * (-1.75 * to_come * w) + z * (0.55 * to_come * w);
  let gap = max(center.z - thick - m.z, 0.0);
  var dark = 0.0;
  let foot = m - center;
  if (uniforms.bend < 0.002) {
    dark = 0.80 * hidden(m, center - z * thick, x, y, HALF * w, ROUND * w);
    let near = rounded(vec2f(dot(foot, x), dot(foot, y)), HALF * w, ROUND * w);
    dark = max(dark, 0.62 * exp(-max(near, 0.0) / (2.2 + gap * 0.5)) * exp(-gap * 0.10));
  } else {
    let l = normalize(lamp() - m);
    let up = m + l * (dot(center - z * thick - m, z) / dot(l, z)) - center;
    let k = vec2f(dot(l, x), dot(l, y)) / dot(l, z);
    let r = unroll(vec2f(dot(up, x), dot(up, y)) / w, k, 0.0);
    let soft = (1.6 + gap * 0.4) / w + r.high * 0.34;
    dark = 0.80 * (1.0 - smoothstep(-soft, soft * 1.15, rounded(r.q, HALF, ROUND) + r.miss)) * (1.0 - 0.62 * smoothstep(0.02, 0.34, r.high));
    let near = rounded(vec2f(dot(foot, x), dot(foot, y)) / w, HALF, ROUND) * w;
    let lies = smoothstep(0.10, -0.05, dot(vec2f(dot(foot, x), dot(foot, y)) / w, roll_way()) - ROLL_FROM);
    dark = max(dark, lies * 0.62 * exp(-max(near, 0.0) / (2.2 + gap * 0.5)) * exp(-gap * 0.10));
  }
  if (boxed) {
    let cd = 0.50 * hidden(m, shut - z * thick, x, y, case_half * w, 0.045 * w);
    dark = mix(dark, 0.62 * dark, uniforms.held);
    dark = max(dark, cd);
  }
  out = vec4f(vec3f(0.004, 0.005, 0.008), dark);

  // Down through the case, if there is one: its lid bends the ray.
  var o = e;
  var ray = d;
  var glass = vec3f(0.0);
  var glass_a = 0.0;
  if (boxed) {
    let high = 0.105 * w;
    let top = shut + z * (high * 0.52);
    let low = shut - z * (high * 0.48);
    let tt = dot(top - e, z) / dot(d, z);
    let hp = e + d * tt;
    let q = vec2f(dot(hp - top, x), dot(hp - top, y)) / w;
    let lt = dot(low - e, z) / dot(d, z);
    let lp = e + d * lt;
    let ql = vec2f(dot(lp - low, x), dot(lp - low, y)) / w;
    let dt = rounded(q, case_half, 0.045);
    let dl = rounded(ql, case_half, 0.045);
    let body = min(dt, dl);
    let a = 1.0 - smoothstep(-px, px, body);
    if (a > 0.0) {
      let bevel = 0.022;
      // The bevel's slope, from the outline's own direction.
      let q2 = abs(q) - case_half + vec2f(0.045);
      let dir = select(select(vec2f(0.0, sign(q.y)), vec2f(sign(q.x), 0.0), q2.x > q2.y), normalize(max(q2, vec2f(0.0001))) * sign(q), min(q2.x, q2.y) > 0.0);
      let slant = smoothstep(-bevel, -bevel + 0.004, dt) * (1.0 - smoothstep(0.0, 0.002, dt));
      let side = smoothstep(-0.001, 0.001, dt);
      let n = normalize(z + (x * dir.x + y * dir.y) * (slant * 0.95 + side * 6.0));
      ray = normalize(mix(d, refract(d, n, 0.67), pow(uniforms.held, 8.0)));
      o = hp;
      let r = reflect(d, n);
      let f = 0.045 + 0.95 * pow(1.0 - max(dot(-d, n), 0.0), 5.0);
      // Scratches: hairlines that show only near the lamp's reflection.
      var scratch = 0.0;
      for (var i = 0; i < 16; i++) {
        let h = hash2(vec2f(f32(i), 3.0));
        let g = hash2(vec2f(f32(i), 17.0));
        let ang = h.x * 6.28318;
        let v = q - (g - vec2f(0.5)) * vec2f(1.1, 1.6);
        let al = v.x * cos(ang) + v.y * sin(ang);
        let ac = v.y * cos(ang) - v.x * sin(ang) + al * al * (h.y - 0.5) * 1.2;
        scratch += (1.0 - smoothstep(0.0, px * 1.2, abs(ac))) * (1.0 - smoothstep(0.02, 0.05 + 0.16 * h.y, abs(al))) * (0.4 + 0.6 * g.x);
      }
      let sheen = room(hp, r, 0.02);
      glass = WARM * (f * 2.6 * sheen + scratch * (0.05 + 0.55 * room(hp, r, 0.42)) * 0.42);
      // Edges gather light; the inner wall of the recess draws a line.
      let rim = exp(-abs(dt + 0.002) * 420.0) + 0.65 * exp(-abs(dt + bevel) * 520.0);
      glass += vec3f(0.80, 0.90, 1.0) * rim * (0.26 + 0.85 * room(hp, normalize(r + (x * dir.x + y * dir.y) * 0.7), 0.30));
      // Through the side one sees the slab's own depth: bands of light and dark.
      let along_side = select(q.x, q.y, abs(dir.x) > abs(dir.y));
      let band = 0.5 + 0.5 * sin(dt * 230.0) ;
      glass += vec3f(0.80, 0.92, 1.0) * side * (0.06 + 0.34 * band * band * (0.35 + 0.65 * noise(vec2f(along_side * 7.0, 3.0))));
      let well = rounded(q, HALF + vec2f(0.012), 0.036);
      glass += vec3f(0.75, 0.85, 0.95) * exp(-abs(well) * 480.0) * (0.16 + 0.34 * smoothstep(-0.6, 0.6, -q.y - q.x));
      // The body is not quite colorless.
      out = over(out, vec3f(0.34, 0.375, 0.40) * (0.40 + 0.6 * lit(hp, z)), a * mix(0.20, 0.42, clamp(slant + side, 0.0, 1.0)) * step(0.0, well));
      // The magnet, a steel disc in the foot.
      let mg = length(q - vec2f(0.0, 0.778)) - 0.026;
      let steel = vec3f(0.62, 0.64, 0.67) * (0.35 + 0.9 * room(hp, normalize(r + x * 0.1), 0.25)) * (0.92 + 0.08 * cos(length(q - vec2f(0.0, 0.778)) * 900.0));
      out = over(out, steel * (1.0 - 0.5 * exp(-abs(mg) * 160.0)), a * (1.0 - smoothstep(-px, px, mg)));
      glass_a = a;
    }
  }

  // The card: its sheets from the top one down, so its core shows at a tilt.
  var card = vec4f(0.0);
  let flat = dot(ray, z);
  let slip = vec2f(dot(ray, x), dot(ray, y)) / flat;
  for (var i = 0; i < 12; i++) {
    let f = f32(i) / 11.0;
    let c = center - z * (f * thick);
    let p0 = o + ray * (dot(c - o, z) / flat);
    let r = unroll(vec2f(dot(p0 - c, x), dot(p0 - c, y)) / w, slip, f * deep());
    if (r.miss > 0.0) { continue; }
    let q = r.q;
    let p = p0 + ray * (r.high * w / flat);
    let dd = rounded(q, HALF, ROUND);
    let a = 1.0 - smoothstep(-px, px, dd);
    if (a <= 0.0) { continue; }
    var col: vec3f;
    if (i == 0) {
      if (r.turn > 0.0) {
        // The sheet's own axes where it has rolled up.
        let b = roll_way();
        let b3 = x * b.x + y * b.y;
        let t3 = b3 * cos(r.turn) + z * sin(r.turn);
        let n3 = z * cos(r.turn) - b3 * sin(r.turn);
        col = face(q, p, x + (t3 - b3) * b.x, y + (t3 - b3) * b.y, n3, d, fine);
      } else { col = face(q, p, x, y, z, d, fine); }
    } else {
      // Pressed paper between two printed skins.
      let out_dir = normalize(q / HALF);
      let n = normalize(x * out_dir.x + y * out_dir.y + z * 0.35);
      let layer = select(vec3f(0.86, 0.84, 0.79), vec3f(0.52, 0.52, 0.54), i == 1 || i == 11);
      col = layer * (0.22 + 0.75 * lit(p, n)) * (0.88 + 0.24 * noise(vec2f(q.x + q.y, f * 9.0) * 160.0)) * WARM;
    }
    card = vec4f(card.rgb + col * a * (1.0 - card.a), card.a + a * (1.0 - card.a));
    if (card.a > 0.99) { break; }
  }
  if (card.a > 0.0) { out = over(out, card.rgb / card.a, card.a); }
  if (glass_a > 0.0) {
    // Light added by the glass, as cover: what is under it stays visible.
    let g = glass * glass_a;
    let ga = clamp(max(g.r, max(g.g, g.b)), 0.0, 1.0);
    let base = out.rgb * out.a + g;
    let a2 = max(out.a, ga);
    out = vec4f(base / max(a2, 0.0001), a2);
  }
  return vec4f(film(out.rgb), out.a);
}`;

/** The film of the pack as a relief: air, folds and creases. It never changes, so it is drawn once. */
const RELIEF = /* wgsl */ `
${GRAIN}
// In pack widths: 1 by 1.45, with a seal at each end.
const HALF = vec2f(0.5, 0.725);
const SEAL: f32 = 0.082;
// One fold of the film: a soft valley with a crisp bottom, fading at its ends.
fn fold(q: vec2f, a: vec2f, b: vec2f, w: f32) -> f32 {
  let ab = b - a;
  let l = length(ab);
  let t = dot(q - a, ab) / (l * l);
  let c = clamp(t, 0.0, 1.0);
  let bend = (noise(vec2f(t * 3.0, a.x * 31.0 + a.y * 17.0)) - 0.5) * 0.05;
  let d = abs(dot(q - a, vec2f(-ab.y, ab.x)) / l + bend * l);
  let past = length(q - a - ab * c);
  let k = w * (1.0 - 0.75 * c);
  return -exp(-(sqrt(d * d + 0.000016) - 0.004) / k) * k * (1.0 - c) * exp(-max(past - d, 0.0) * 30.0) * 0.95;
}
// Crumpled film: flat triangles that meet in creases.
fn facets(p: vec2f) -> f32 {
  let s = p + (p.x + p.y) * 0.366;
  let i = floor(s);
  let f = s - i;
  let a = hash2(i).x;
  let c = hash2(i + vec2f(1.0)).x;
  if (f.x > f.y) { return mix(a, hash2(i + vec2f(1.0, 0.0)).x, f.x - f.y) + (c - a) * f.y; }
  return mix(a, hash2(i + vec2f(0.0, 1.0)).x, f.y - f.x) + (c - a) * f.x;
}
// The film's height: the cards make a flat raised block, air fills the rest,
// folds run in from the seals and the sides.
fn height(q: vec2f) -> f32 {
  let inner = HALF.y - SEAL;
  let y = q.y / inner;
  if (abs(y) > 1.0) {
    return (0.0011 * sin(q.x * 330.0) + 0.0030 * noise(vec2f(q.x * 9.0, 2.0 + sign(q.y)))) * smoothstep(1.0, 1.02, abs(y));
  }
  let block = rounded(q - vec2f(0.004, 0.028), vec2f(0.405, 0.545), 0.02);
  var h = 0.044 * (1.0 - smoothstep(-0.10, 0.085, block));
  let air = max(0.0, 1.0 - y * y) * max(0.0, 1.0 - pow(abs(q.x) / 0.49, 2.6));
  h += 0.030 * air * (2.0 - air);
  for (var i = 0; i < 26; i++) {
    let f = f32(i);
    let r = hash2(vec2f(f, 5.0));
    let s = hash2(vec2f(f, 23.0));
    var a: vec2f;
    var b: vec2f;
    if (i < 15) {
      // From a seal, mostly straight in.
      let side = select(-1.0, 1.0, i % 2 == 0);
      a = vec2f((r.x - 0.5) * 0.96, side * inner);
      b = a + vec2f((s.x - 0.5) * 0.30 - a.x * 0.25, -side * (0.07 + 0.30 * r.y * r.y));
    } else if (i < 22) {
      let side = select(-1.0, 1.0, i % 2 == 0);
      a = vec2f(side * 0.49, (r.x - 0.5) * 1.15);
      b = a + vec2f(-side * (0.08 + 0.18 * r.y), (s.x - 0.5) * 0.26);
    } else {
      a = vec2f((r.x - 0.5) * 0.7, (r.y - 0.5) * 0.9);
      b = a + vec2f(s.x - 0.5, s.y - 0.5) * 0.55;
    }
    h += fold(q, a, b, 0.030 + 0.020 * s.y) * select(1.0, 0.4, i < 15 && a.y > 0.0);
  }
  h += ((facets(q * vec2f(4.6, 3.4) + vec2f(noise(q * 3.0), noise(q * 3.0 + vec2f(7.0))) * 0.8) - 0.5) * 0.030
    + (facets(q * vec2f(10.0, 8.0) + vec2f(3.3, 1.7)) - 0.5) * 0.0095
    + (noise(q * 26.0) - 0.5) * 0.0010);
  // Soft at zero, so a deep fold flattens instead of cutting through.
  h = 0.5 * (h + 0.012 + sqrt((h + 0.012) * (h + 0.012) + 0.00006));
  return h * smoothstep(0.0, 0.05, 1.0 - abs(y)) * smoothstep(0.500, 0.425, abs(q.x));
}
// Its slope in red and green, how open it lies to the room in blue, and its
// height in alpha.
fn shade(uv: vec2f) -> vec4f {
  let q = (uv - vec2f(0.5)) * HALF * 2.0;
  let e = 0.0030;
  let s = vec2f(height(q + vec2f(e, 0.0)) - height(q - vec2f(e, 0.0)), height(q + vec2f(0.0, e)) - height(q - vec2f(0.0, e))) / (2.0 * e);
  let h = height(q);
  let open = clamp(0.80 + (h - height(q + vec2f(0.012)) * 0.5 - height(q - vec2f(0.012)) * 0.5) * 22.0, 0.55, 1.1);
  let grain = (hash2(uv * nsh.size * nsh.scale) - vec2f(0.5)) / 255.0;
  return vec4f(0.5 + 0.5 * s / (abs(s) + vec2f(0.3)) + grain, (open - 0.5) / 0.7 + grain.x, 0.6 + clamp(h * 3.0, 0.0, 0.4));
}`;

/** The shape of the pack's film, and its silver inside. */
const FILM = /* wgsl */ `
// The film's own shape, in pack widths: 1 by 1.45, with a seal at each end.
const HALF = vec2f(0.5, 0.725);
const SEAL: f32 = 0.082;
const CUT: f32 = -0.560;
const LEAN_OF_FLAP = vec2f(0.98902, -0.14781);
fn cut_at(x: f32) -> f32 { return CUT + (noise(vec2f(x * 14.0, 3.0)) - 0.5) * 0.020 + (noise(vec2f(x * 60.0, 8.0)) - 0.5) * 0.008; }
fn outline(q: vec2f) -> f32 {
  let v = q.y / HALF.y;
  let pull = 0.016 * (1.0 - pow(abs(v), 6.0)) + 0.006 * (noise(vec2f(q.y * 7.0, sign(q.x) * 3.0)) - 0.5);
  let teeth = abs(fract(q.x * 38.0) - 0.5) * 0.020;
  return max(abs(q.x) - HALF.x + pull, abs(q.y) - HALF.y + teeth);
}
fn inside(q: vec2f, p: vec3f, n: vec3f, d: vec3f) -> vec3f {
  let s = vec3f(noise(q * 11.0) - 0.5, noise(q * 11.0 + vec2f(5.0)) - 0.5, 0.0) * 0.55 + vec3f(noise(q * 38.0) - 0.5, noise(q * 38.0 + vec2f(5.0)) - 0.5, 0.0) * 0.16;
  return vec3f(0.80, 0.82, 0.86) * (0.10 + 0.66 * room(p, reflect(d, normalize(n + s)), 0.11) + 0.12 * lit(p, n));
}

// Where the tear has come to.
fn tip_of(t: f32) -> vec2f { return vec2f(-HALF.x - 0.02 + t * 1.10, CUT); }
struct Seat { p: vec3f, q: vec2f, x: vec3f, y: vec3f }
fn seat(s: vec2f, high: f32) -> Seat {
  var o: Seat;
  o.x = vec3f(cos(uniforms.spin), sin(uniforms.spin), 0.0);
  o.y = vec3f(-o.x.y, o.x.x, 0.0);
  o.p = on_level(s, high * uniforms.wide);
  let v = o.p - on_level(uniforms.place, 0.0);
  o.q = vec2f(dot(v, o.x), dot(v, o.y)) / uniforms.wide;
  return o;
}`;

/** What lies behind the cards: the back of the pack and its shadow. */
const WALL = /* wgsl */ `
struct Uniforms { stage: vec2f, lamp: vec2f, place: vec2f, spin: f32, wide: f32, tear: f32 }
${WORLD}
${FILM}
fn shade(uv: vec2f) -> vec4f {
  let s = uniforms.place + (uv - vec2f(0.5)) * nsh.size;
  let at = seat(s, 0.0);
  let t = uniforms.tear;
  let tip = tip_of(t);
  let px = 0.75 / (uniforms.wide * nsh.scale);
  // Shadows on the mat: a wide one from the lamp's side, a tight one below.
  let l = normalize(lamp() - at.p);
  let off = vec2f(dot(l, at.x), dot(l, at.y)) * 0.055;
  var wide_ = outline(at.q + off);
  var tight = outline(at.q);
  // Where the strip has gone, the wall behind still reaches almost as high.
  let short_ = max(CUT - 0.045 - at.q.y, 0.0) * smoothstep(0.0, 0.10, tip.x - at.q.x);
  wide_ = max(wide_, short_ * 1.2);
  tight = max(tight, short_);
  var dark = 0.70 * (1.0 - smoothstep(-0.045, 0.060, wide_));
  dark = max(dark, 0.72 * exp(-max(tight, 0.0) * 46.0));
  var out = vec4f(vec3f(0.004, 0.005, 0.008), dark);
  let q = at.q;
  if (t > 0.0 && q.x < tip.x) {
    let line = cut_at(q.x);
    let gape = smoothstep(0.0, 0.30, tip.x - q.x) * smoothstep(0.50, 0.40, abs(q.x));
    let lip = cut_at(q.x + 3.0) - 0.050 * gape;
    if (q.y > lip && q.y < line + 0.16 && abs(q.x) < HALF.x - 0.012) {
      let a = smoothstep(0.0, px * 2.0, q.y - lip);
      var c = inside(q, at.p, normalize(vec3f(0.0, 0.0, 1.0) + at.y * 0.5), sight(s)) * mix(0.78, 0.30, smoothstep(lip, line + 0.05, q.y));
      c = mix(c, vec3f(0.86), 0.7 * (1.0 - smoothstep(0.0, 0.004, q.y - lip)));
      out = over(out, c, a);
    }
  }
  return vec4f(film(out.rgb), out.a);
}`;

/** The front of the pack, over the cards. */
const PACK = /* wgsl */ `
struct Uniforms { stage: vec2f, lamp: vec2f, place: vec2f, spin: f32, wide: f32, tear: f32, flap: f32, press: f32, touch: vec2f, full: f32, sheet: vec2f, a: vec3f, b: vec3f }
${WORLD}
${FILM}
fn sheet(at: vec2f) -> vec4f { return sample_content(at / uniforms.sheet); }

// The film's relief at q, drawn once: slope, openness, height.
fn relief(q: vec2f) -> vec4f {
  let r = sheet(vec2f(2.10, 0.0) + clamp(q + HALF, vec2f(0.003), vec2f(0.997, 1.447)));
  let k = r.xy * 2.0 - vec2f(1.0);
  return vec4f(0.3 * k / max(vec2f(1.0) - abs(k), vec2f(0.05)), 0.5 + 0.7 * r.z, max(r.w - 0.6, 0.0) / 3.0);
}
// A fingertip on the pack: the film gives, and creases run out from it.
fn dent(q: vec2f) -> vec2f {
  let v = q - uniforms.touch;
  let r = length(v) + 0.0001;
  let a = atan2(v.y, v.x);
  let out_ = v / r;
  let side = vec2f(-out_.y, out_.x);
  let hollow = 1.1 * (r / 0.085) * exp(-r * r / 0.0145);
  let ray = noise(vec2f(a * 3.2 + 9.0, 4.0)) - 0.5 + 0.6 * sin(a * 7.0 + 1.3);
  let fold = 0.26 * ray * smoothstep(0.02, 0.10, r) * exp(-r * 7.5);
  return (out_ * hollow * 0.85 + side * fold * 2.3) * uniforms.press;
}

fn dots(v: f32, p: vec2f, angle: f32) -> f32 {
  let c = cos(angle);
  let s = sin(angle);
  let g = vec2f(p.x * c - p.y * s, p.x * s + p.y * c) * 150.0;
  let t = 0.5 + 0.25 * (cos(6.28318 * g.x) + cos(6.28318 * g.y));
  let fine = clamp(300.0 / (uniforms.wide * nsh.scale) - 0.1, 0.0, 1.0);
  return mix(smoothstep(-0.09 - fine, 0.09 + fine, v * 1.06 - 0.03 - t), v, max(0.15, fine));
}
// The outside of the film at q, with its sheet's axes.
fn outside(q: vec2f, p: vec3f, x: vec3f, y: vec3f, z: vec3f, d: vec3f) -> vec3f {
  let film_at = relief(q);
  let s = film_at.xy * uniforms.full + dent(q) * smoothstep(0.5, 0.42, abs(q.x)) * smoothstep(HALF.y - SEAL, HALF.y - SEAL - 0.06, abs(q.y));
  let n = normalize(z - x * s.x - y * s.y);
  let r = reflect(d, n);
  let light = lit(p, n);
  let u = q + s * 0.0015 + HALF;
  let seal = smoothstep(HALF.y - SEAL - 0.001, HALF.y - SEAL + 0.001, abs(q.y));
  // The print: a flat ink, the player in black and the silver showing through.
  var ink = uniforms.a * mix(1.08, 0.80, smoothstep(0.1, 1.4, u.y));
  let stripe = smoothstep(0.0, 0.002, abs(fract((q.x * 0.55 + q.y) * 7.0) - 0.5) - 0.37);
  ink = mix(ink, uniforms.a * 0.80, stripe * (1.0 - seal));
  var bare = 0.0;
  let at = u - vec2f(0.0, 0.045);
  let ph = sheet(vec2f(1.05, 0.0) + clamp(at, vec2f(0.004), vec2f(0.996, 1.396)));
  let ball = smoothstep(0.55, 0.95, ph.a) * (1.0 - seal) * step(at.y, 1.39);
  let k = dots(ph.r, u, 0.785);
  let tan_ = dots(ph.b, u + vec2f(0.0018, -0.0012), 0.262);
  ink = mix(ink, vec3f(0.95, 0.93, 0.88) * mix(vec3f(1.0), uniforms.b, tan_) * mix(vec3f(1.0), vec3f(0.035, 0.034, 0.045), k), ball);
  let t = sheet(u);
  ink = mix(ink, t.rgb, t.a * (1.0 - seal * 0.0));
  // Matte lacquer: the lamp spreads into a wide sheen, brighter on a fold.
  let away = pow(1.0 - max(dot(-d, n), 0.0), 5.0);
  var c = ink * (0.10 + 0.92 * light) * WARM;
  c += WARM * ((0.105 + 0.5 * away) * room(p, r, 0.26) + 0.13 * pow(room(p, r, 0.085), 1.4) + 0.22 * pow(max(room(p, r, 0.03) - 0.75, 0.0), 1.0) * smoothstep(0.10, 0.45, length(s)));
  // What is stamped in silver, and the seals, are the film itself.
  let m = sheet(vec2f(0.0, 1.47) + (u - vec2f(0.0, 0.93)));
  let in_word = step(0.93, u.y) * step(u.y, 1.44);
  bare = m.a * in_word * (1.0 - seal);
  let wavy = x * (noise(q * vec2f(9.0, 13.0)) - 0.5) + y * (noise(q * vec2f(11.0, 7.0) + vec2f(8.0)) - 0.5);
  let fine_n = normalize(n - (x * s.x + y * s.y) * 0.8 + wavy * 0.42 + (x * (noise(q * 240.0) - 0.5) + y * (noise(q * 240.0 + vec2f(4.0)) - 0.5)) * 0.05);
  let rr = reflect(d, fine_n);
  // A white card propped up by the near edge of the desk fills the lower half.
  let fill_at = (p + rr * (lamp().z / max(rr.z, 0.1))).xy / lamp().z;
  let fill = exp(-pow((fill_at.y + 0.06) / 0.34, 2.0)) * exp(-pow((fill_at.x + 0.12) / 0.80, 2.0));
  let mirror = room(p, rr, 0.07) + 0.80 * fill;
  c += WARM * 0.075 * fill * (1.0 - bare);
  let silver = vec3f(0.92, 0.94, 0.97) * (0.40 + 1.05 * mirror);
  c = mix(c, silver, bare);
  c = mix(c, uniforms.a * (0.16 + 1.25 * mirror) + vec3f(0.30) * mirror * mirror, seal * 0.86);
  // Hollows see less of the room.
  return c * film_at.z;
}
fn shade(uv: vec2f) -> vec4f {
  let s = uniforms.place + (uv - vec2f(0.5)) * nsh.size;
  let w = uniforms.wide;
  let first = seat(s, 0.03);
  // Nothing reaches this far.
  if (max(abs(first.q.x) - HALF.x, abs(first.q.y) - HALF.y) > 0.06) { return vec4f(0.0); }
  // The film's top stands over the mat: find it from the height under the ray.
  var at = first;
  for (var i = 0; i < 3; i++) {
    var h = 0.004;
    if (outline(at.q) < 0.0) { h = relief(at.q).w * uniforms.full; }
    at = seat(s, h);
  }
  let q = at.q;
  let px = 0.75 / (w * nsh.scale);
  let t = uniforms.tear;
  let tip = tip_of(t);
  let lean = LEAN_OF_FLAP;
  let z = vec3f(0.0, 0.0, 1.0);
  let line = cut_at(q.x);
  let od = outline(q);
  let from_fold = dot(tip - q, lean);
  let torn = t > 0.0 && q.x < tip.x;
  if (od > px || (q.y < line && torn && from_fold > 0.0)) { return vec4f(0.0); }
  var c = outside(q, at.p, at.x, at.y, z, sight(s));
  // Torn film: a ragged white hem where the ink let go.
  let hem = q.y - line;
  if (torn) { c = mix(c, vec3f(0.84, 0.85, 0.86) * lit(at.p, z), 1.0 - smoothstep(0.0035, 0.0085, hem + 0.004 * noise(vec2f(q.x * 120.0, 4.0)))); }
  // The film draws tight just ahead of the tear.
  let ahead = q - tip;
  if (t > 0.0) { c *= 1.0 + 0.30 * uniforms.flap * exp(-dot(ahead, ahead) * 160.0) * sin(ahead.x * 90.0 - abs(ahead.y) * 60.0); }
  // The flap's shadow.
  let sd = rounded(vec2f(dot(q - tip, lean) - 0.13, dot(q - tip, vec2f(-lean.y, lean.x)) - 0.005), vec2f(0.16 * min(t * 2.0, 1.0), 0.065), 0.03);
  c *= 1.0 - 0.55 * uniforms.flap * min(t * 12.0, 1.0) * (1.0 - smoothstep(-0.04, 0.06, sd));
  let a = (1.0 - smoothstep(-px, px, od)) * smoothstep(0.0, px * 1.5, hem + select(1.0, 0.0, torn));
  return vec4f(film(c), a);
}`;

/** The strip torn off the top. */
const STRIP = /* wgsl */ `
struct Uniforms { stage: vec2f, lamp: vec2f, place: vec2f, spin: f32, wide: f32, tear: f32, away: vec2f, turn: f32, up: f32, flat_: f32, home: vec2f }
${WORLD}
${FILM}
// The torn strip goes back over itself: round a small bend, then on, curling.
// When it has come off it turns about its middle and falls.
const BEND: f32 = 0.030;
fn loose(q: vec2f) -> vec2f {
  let m = vec2f(1.06, -0.80);
  let v = q - m - uniforms.away;
  let c = cos(uniforms.turn);
  let s = sin(uniforms.turn);
  return m + vec2f(v.x * c + v.y * s, v.y * c - v.x * s);
}
struct Foil { q: vec2f, along: f32, hem: f32, lip: f32, turn: f32 }
fn foil_at(q0: vec2f) -> Foil {
  var o: Foil;
  let q = loose(q0);
  let tip = tip_of(uniforms.tear);
  let lean = LEAN_OF_FLAP;
  o.along = dot(q - tip, lean);
  o.hem = -1.0;
  if (o.along < -BEND || o.along > 1.25) { return o; }
  let foot = q - lean * o.along;
  if (o.along < 0.0) {
    o.turn = asin(clamp(-o.along / BEND, 0.0, 1.0));
    o.q = foot - lean * (3.14159 - o.turn) * BEND;
  } else {
    o.q = foot - lean * (3.14159 * BEND + o.along);
  }
  o.lip = cut_at(o.q.x) - o.q.y;
  o.hem = min(o.lip, -outline(o.q));
  return o;
}
fn shade(uv: vec2f) -> vec4f {
  if (uniforms.tear <= 0.0) { return vec4f(0.0); }
  // Its box may lie beside the pack.
  let s = uniforms.home + (uv - vec2f(0.5)) * nsh.size;
  let px = 0.75 / (uniforms.wide * nsh.scale);
  let ground = seat(s, 0.0);
  let l = normalize(lamp() - ground.p);
  let high = 0.05 * (1.0 - uniforms.flat_) + uniforms.up;
  let toward = vec2f(dot(l, ground.x), dot(l, ground.y)) / l.z;
  // Its shadow: near and dark when it lies, wide and faint above the mat.
  var out = vec4f(0.0);
  let w = 0.012 + high * 0.55;
  var dark = 0.0;
  for (var i = 0; i < 5; i++) {
    let k = (f32(i) - 2.0) * w * 0.45;
    dark += smoothstep(-w, w, foil_at(ground.q + toward * high + vec2f(k, k * 0.4)).hem + w * 0.3) * 0.2;
  }
  out = vec4f(vec3f(0.004, 0.005, 0.008), dark * mix(0.66, 0.34, clamp(high * 4.0, 0.0, 1.0)));
  let at = seat(s, high * 0.8 + 0.004);
  let f = foil_at(at.q);
  if (f.hem > 0.0) {
    let z = vec3f(0.0, 0.0, 1.0);
    let ct = cos(uniforms.turn);
    let st = sin(uniforms.turn);
    let lq = vec2f(LEAN_OF_FLAP.x * ct - LEAN_OF_FLAP.y * st, LEAN_OF_FLAP.x * st + LEAN_OF_FLAP.y * ct);
    let lean = at.x * lq.x + at.y * lq.y;
    // It curls up again toward its free end, less so once it lies.
    var n = normalize(z - lean * (f.along * mix(1.7, 0.6, uniforms.flat_) - 0.10 + 0.10 * sin(f.along * 9.0 + 1.0)));
    if (f.along < 0.0) { n = normalize(z * cos(f.turn) - lean * sin(f.turn)); }
    var c = inside(f.q, at.p, n, sight(s)) * 0.95;
    c *= 1.0 + 0.16 * sin(f.q.x * 330.0) * step(HALF.y - SEAL, abs(f.q.y));
    c = mix(c, vec3f(0.88), 0.7 * (1.0 - smoothstep(0.0, 0.005, f.lip)));
    out = over(out, c, smoothstep(0.0, px * 1.6, f.hem));
  }
  return vec4f(film(out.rgb), out.a);
}`;

// ---- What is printed -------------------------------------------------------

type Subject = "shirt" | "ball" | "flag" | "stadium" | "patch";

interface Player {
  first: string;
  last: string;
  club: string;
  short: string;
  place: string;
  number: string;
  /** What the photo shows. The hit has a piece of shirt in its place. */
  subject: Subject;
  /** The club's ink, and the warm one. */
  ink: string;
  warm: string;
  born: string;
  tall: string;
  foot: string;
  seasons: [string, string, number, number, number][];
  bio: string;
}

const PLAYERS: Player[] = [
  {
    first: "Teo",
    last: "Marlund",
    club: "Castermoor",
    short: "CM",
    place: "Forward",
    number: "14",
    subject: "shirt",
    ink: "#bd1529",
    warm: "#cf8a52",
    born: "3 Mar 2004",
    tall: "1.84 m",
    foot: "Right",
    seasons: [
      ["2022-23", "Castermoor B", 21, 9, 2],
      ["2023-24", "Castermoor", 17, 3, 1],
      ["2024-25", "Castermoor", 31, 12, 5],
      ["2025-26", "Castermoor", 34, 16, 8],
    ],
    bio: "Joined the club at eleven, and still takes the ferry to training. Scored on his first start with his weaker foot, and has not left the side since.",
  },
  {
    first: "Bram",
    last: "Oskarl",
    club: "Norrvik",
    short: "NV",
    place: "Midfield",
    number: "31",
    subject: "ball",
    ink: "#0b6b4f",
    warm: "#c98b4a",
    born: "11 Jan 2000",
    tall: "1.76 m",
    foot: "Right",
    seasons: [
      ["2022-23", "Norrvik", 30, 2, 8],
      ["2023-24", "Norrvik", 34, 5, 7],
      ["2024-25", "Norrvik", 28, 3, 10],
      ["2025-26", "Norrvik", 35, 6, 12],
    ],
    bio: "Reads the game a pass ahead. No one in the league won the ball back more often last season, and few gave it away less.",
  },
  {
    first: "Luca",
    last: "Ferrane",
    club: "Varrick Vale",
    short: "VV",
    place: "Defence",
    number: "45",
    subject: "flag",
    ink: "#0d5a66",
    warm: "#f2b01c",
    born: "8 Jun 1998",
    tall: "1.79 m",
    foot: "Left",
    seasons: [
      ["2022-23", "Varrick Vale", 36, 1, 6],
      ["2023-24", "Varrick Vale", 33, 2, 9],
      ["2024-25", "Varrick Vale", 37, 0, 11],
      ["2025-26", "Varrick Vale", 36, 3, 14],
    ],
    bio: "Takes every corner from the left, and has scored from two of them. Four seasons, four games missed.",
  },
  {
    first: "Ruben",
    last: "Askari",
    club: "Port Ellery",
    short: "PE",
    place: "Midfield",
    number: "52",
    subject: "stadium",
    ink: "#123f9c",
    warm: "#9fc3ff",
    born: "19 Aug 2001",
    tall: "1.78 m",
    foot: "Left",
    seasons: [
      ["2022-23", "Norrvik", 28, 4, 9],
      ["2023-24", "Norrvik", 33, 7, 11],
      ["2024-25", "Port Ellery", 30, 6, 14],
      ["2025-26", "Port Ellery", 36, 11, 13],
    ],
    bio: "Played every minute of the autumn run that took the harbor club from ninth to second, most of it in the rain.",
  },
  {
    first: "Jonas",
    last: "Dufray",
    club: "Norrvik",
    short: "NV",
    place: "Forward",
    number: "87",
    subject: "patch",
    ink: "#0b6b4f",
    warm: "#e8a071",
    born: "27 Nov 2006",
    tall: "1.81 m",
    foot: "Both",
    seasons: [
      ["2022-23", "Norrvik U17", 22, 17, 3],
      ["2023-24", "Norrvik U19", 24, 19, 6],
      ["2024-25", "Norrvik B", 18, 11, 4],
      ["2025-26", "Norrvik", 29, 14, 7],
    ],
    bio: "Learned to volley against the wall of a bakery. Scored on his first start; the volley against Castermoor, struck from the corner flag in the rain, was voted goal of the year. The cloth on the front was worn in that match.",
  },
];
/** Base, silver refractor, orange refractor with a patch. */
const kindOf = (player: Player) => (player.subject === "patch" ? 2 : player.subject === "stadium" ? 1 : 0);

type Pen = CanvasRenderingContext2D;
interface Type {
  size: number;
  weight?: number;
  color?: string;
  /** How narrow: 1 is the font's own width. */
  narrow?: number;
  /** Space between letters, in sizes. */
  space?: number;
  align?: "left" | "center" | "right";
  slant?: number;
}
const FAMILY = '"Helvetica Neue", Helvetica, Arial, sans-serif';

/** Sets a line of type with its baseline's start, middle or end at (x, y). */
function type(
  cx: Pen,
  text: string,
  x: number,
  y: number,
  { size, weight = 700, color = "#ffffff", narrow = 1, space = 0, align = "left", slant = 0 }: Type,
) {
  // Set large and drawn small: widths of tiny type come back rounded.
  const scale = size / 100;
  cx.font = `${weight} 100px ${FAMILY}`;
  cx.fillStyle = color;
  cx.textAlign = "left";
  const letters = space ? [...text] : [text];
  const widths = letters.map((letter) => cx.measureText(letter).width + space * 100);
  const width = (widths.reduce((sum, w) => sum + w, 0) - space * 100) * narrow * scale;
  cx.save();
  cx.translate(x - (align === "center" ? width / 2 : align === "right" ? width : 0), y);
  cx.transform(narrow * scale, 0, -slant * scale, scale, 0, 0);
  let at = 0;
  letters.forEach((letter, i) => {
    cx.fillText(letter, at, 0);
    at += widths[i];
  });
  cx.restore();
  return width;
}

function shape(cx: Pen, color: string, points: number[][]) {
  cx.beginPath();
  points.forEach(([x, y], i) => (i ? cx.lineTo(x, y) : cx.moveTo(x, y)));
  cx.closePath();
  cx.fillStyle = color;
  cx.fill();
}

/** The club's round patch. */
function patch(cx: Pen, player: Player, x: number, y: number, r: number) {
  cx.beginPath();
  cx.arc(x, y, r, 0, Math.PI * 2);
  cx.fillStyle = "#f4f2ec";
  cx.fill();
  cx.beginPath();
  cx.arc(x, y, r * 0.90, 0, Math.PI * 2);
  cx.fillStyle = player.ink;
  cx.fill();
  cx.beginPath();
  cx.arc(x, y, r * 0.68, 0, Math.PI * 2);
  cx.lineWidth = r * 0.05;
  cx.strokeStyle = "#f4f2ec";
  cx.stroke();
  type(cx, player.short, x, y + r * 0.26, { size: r * 0.74, weight: 800, narrow: 0.86, align: "center", color: "#f4f2ec" });
}

/** The set's wordmark: a line of type standing on the touchline. */
function wordmark(cx: Pen, x: number, y: number, size: number, color: string, align: Type["align"] = "left") {
  const width = type(cx, "TOUCHLINE", x, y, { size, weight: 800, narrow: 0.78, space: 0.02, slant: 0.16, align, color });
  const left = align === "center" ? x - width / 2 : align === "right" ? x - width : x;
  cx.fillStyle = color;
  cx.fillRect(left - size * 0.10, y + size * 0.13, width + size * 0.06, size * 0.075);
}

/** The front's flat inks, in card widths times `w`; the photo shows where nothing is drawn. */
function drawFront(cx: Pen, player: Player, w: number) {
  cx.save();
  cx.scale(w, w);
  const deep = kindOf(player) === 2 ? "#141519" : "#101827";
  // The name plate rises a little to the right.
  shape(cx, player.ink, [[0.046, 1.176], [0.954, 1.118], [0.954, 1.136], [0.046, 1.196]]);
  shape(cx, deep, [[0.046, 1.200], [0.954, 1.142], [0.954, 1.354], [0.046, 1.354]]);
  patch(cx, player, 0.158, 1.226, 0.088);
  type(cx, player.first, 0.272, 1.232, { size: 0.046, weight: 500, color: "#e9e6de" });
  type(cx, player.last.toUpperCase(), 0.270, 1.303, { size: 0.082, weight: 800, narrow: 0.84, space: 0.01 });
  type(cx, player.place, 0.922, 1.234, { size: 0.040, weight: 500, align: "right", color: "#e9e6de" });
  type(cx, player.club, 0.922, 1.300, { size: 0.040, weight: 600, align: "right", color: "#e9e6de" });
  if (kindOf(player) === 2) {
    // The pitch's markings in fine lines; the shader cuts the window over them.
    cx.save();
    cx.beginPath();
    cx.rect(0.046, 0.046, 0.908, 0.940);
    cx.clip();
    cx.strokeStyle = "#7a2f0a";
    cx.lineWidth = 0.0035;
    for (const r of [0.44, 0.50, 0.56, 0.62, 0.68, 0.74, 0.80, 0.86]) {
      cx.beginPath();
      cx.arc(0.5, 0.415, r, 0, Math.PI * 2);
      cx.stroke();
    }
    cx.restore();
    // The label for the signature, and the strip for the number.
    cx.beginPath();
    cx.roundRect(0.105, 0.705, 0.790, 0.262, 0.012);
    cx.fillStyle = "#eeebe3";
    cx.fill();
    shape(cx, deep, [[0.560, 0.990], [0.954, 0.990], [0.954, 1.150], [0.516, 1.176]]);
    type(cx, "Match-worn shirt", 0.105, 1.058, { size: 0.042, weight: 700, color: "#2a1206" });
    type(cx, "Norrvik, 2025-26", 0.105, 1.108, { size: 0.040, weight: 500, color: "#2a1206" });
  }
  // The set's name, straight on the photo.
  shape(cx, deep, [[0.046, 0.046], [0.345, 0.046], [0.322, 0.112], [0.046, 0.112]]);
  wordmark(cx, 0.072, 0.092, 0.042, "#ffffff");
  // The rookie mark: a small flag.
  if (kindOf(player) !== 1) {
    shape(cx, player.ink, [[0.846, 0.046], [0.922, 0.046], [0.922, 0.160], [0.884, 0.136], [0.846, 0.160]]);
    type(cx, "RC", 0.884, 0.108, { size: 0.045, weight: 800, narrow: 0.86, align: "center", color: "#ffffff" });
  }
  cx.restore();
}

/** What is stamped or signed: drawn below the print, picked up by the shader. */
function drawExtras(cx: Pen, player: Player, serial: string, w: number) {
  cx.save();
  cx.scale(w, w);
  if (player.subject === "shirt") {
    type(cx, player.last.toUpperCase(), 0.5, 1.525, { size: 0.096, weight: 800, narrow: 0.94, space: 0.03, align: "center" });
    type(cx, player.number, 0.5, 1.900, { size: 0.440, weight: 800, narrow: 0.92, align: "center" });
  }
  if (kindOf(player) !== 2) return cx.restore();
  type(cx, serial, 1.112, 1.546, { size: 0.118, weight: 800, narrow: 0.92, space: 0.03, color: "#ffffff" });
  // The signature: "J. Dufray" in one hurried go.
  cx.translate(0.128, 1.494);
  cx.scale(0.92, 0.92);
  cx.strokeStyle = "#1b3fb0";
  cx.lineCap = "round";
  cx.lineJoin = "round";
  const strokes: [number, (cx: Pen) => void][] = [
    [
      0.0125,
      (p) => {
        p.moveTo(0.03, 0.05);
        p.bezierCurveTo(0.075, 0.02, 0.12, 0.012, 0.15, 0.02);
      },
    ],
    [
      0.014,
      (p) => {
        p.moveTo(0.108, 0.012);
        p.bezierCurveTo(0.085, 0.08, 0.07, 0.14, 0.04, 0.196);
        p.bezierCurveTo(0.03, 0.214, 0.008, 0.206, 0.018, 0.186);
      },
    ],
    [
      0.0135,
      (p) => {
        p.moveTo(0.205, 0.022);
        p.bezierCurveTo(0.192, 0.08, 0.176, 0.14, 0.158, 0.186);
      },
    ],
    [
      0.0125,
      (p) => {
        p.moveTo(0.15, 0.046);
        p.bezierCurveTo(0.25, -0.03, 0.372, 0.02, 0.336, 0.11);
        p.bezierCurveTo(0.312, 0.17, 0.226, 0.206, 0.15, 0.19);
        p.bezierCurveTo(0.24, 0.206, 0.33, 0.18, 0.35, 0.13);
        p.bezierCurveTo(0.346, 0.16, 0.35, 0.176, 0.366, 0.172);
        p.bezierCurveTo(0.386, 0.166, 0.394, 0.144, 0.402, 0.126);
        p.bezierCurveTo(0.396, 0.156, 0.4, 0.172, 0.416, 0.168);
        p.bezierCurveTo(0.446, 0.158, 0.492, 0.06, 0.49, 0.01);
        p.bezierCurveTo(0.488, -0.026, 0.462, -0.006, 0.452, 0.05);
        p.bezierCurveTo(0.44, 0.12, 0.424, 0.2, 0.404, 0.262);
      },
    ],
    [
      0.011,
      (p) => {
        p.moveTo(0.424, 0.112);
        p.bezierCurveTo(0.46, 0.104, 0.49, 0.098, 0.506, 0.104);
        p.bezierCurveTo(0.5, 0.13, 0.494, 0.15, 0.494, 0.162);
        p.bezierCurveTo(0.506, 0.126, 0.53, 0.092, 0.584, 0.112);
        p.bezierCurveTo(0.552, 0.096, 0.522, 0.118, 0.524, 0.144);
        p.bezierCurveTo(0.528, 0.172, 0.572, 0.156, 0.586, 0.112);
        p.bezierCurveTo(0.578, 0.146, 0.586, 0.16, 0.6, 0.15);
        p.bezierCurveTo(0.616, 0.138, 0.624, 0.122, 0.63, 0.108);
        p.bezierCurveTo(0.624, 0.146, 0.64, 0.15, 0.66, 0.112);
        p.bezierCurveTo(0.648, 0.17, 0.622, 0.25, 0.584, 0.262);
        p.bezierCurveTo(0.548, 0.268, 0.58, 0.196, 0.69, 0.15);
        p.bezierCurveTo(0.73, 0.134, 0.77, 0.122, 0.8, 0.118);
      },
    ],
    [
      0.009,
      (p) => {
        p.moveTo(0.25, 0.246);
        p.bezierCurveTo(0.42, 0.214, 0.6, 0.196, 0.76, 0.2);
        p.bezierCurveTo(0.64, 0.206, 0.56, 0.216, 0.5, 0.232);
      },
    ],
  ];
  for (const [width, draw] of strokes) {
    cx.beginPath();
    draw(cx);
    cx.lineWidth = width;
    cx.stroke();
  }
  cx.restore();
}

function lines(cx: Pen, text: string, width: number, narrow: number) {
  const out: string[] = [];
  let line = "";
  for (const word of text.split(" ")) {
    const next = line ? `${line} ${word}` : word;
    if (cx.measureText(next).width * narrow > width && line) {
      out.push(line);
      line = word;
    } else line = next;
  }
  return [...out, line];
}

function drawBack(cx: Pen, player: Player, w: number) {
  cx.save();
  cx.scale(w, w);
  const dark = "#22242a";
  const ink = player.ink;
  // The head: name, club and the card's number in the set.
  shape(cx, ink, [[0.05, 0.05], [0.95, 0.05], [0.95, 0.262], [0.05, 0.290]]);
  type(cx, player.first, 0.088, 0.112, { size: 0.046, weight: 500, color: "#f3efe4" });
  type(cx, player.last.toUpperCase(), 0.086, 0.186, { size: 0.082, weight: 800, narrow: 0.84, space: 0.01, color: "#f3efe4" });
  type(cx, `${player.club}, ${player.place.toLowerCase()}`, 0.088, 0.238, { size: 0.040, weight: 500, color: "#f3efe4" });
  cx.beginPath();
  cx.arc(0.846, 0.160, 0.076, 0, Math.PI * 2);
  cx.fillStyle = "#ece7da";
  cx.fill();
  type(cx, player.number, 0.846, 0.186, { size: 0.076, weight: 800, narrow: 0.86, align: "center", color: ink });
  // Vitals.
  [["Born", player.born], ["Height", player.tall], ["Foot", player.foot]].forEach(([label, value], i) => {
    const x = [0.066, 0.420, 0.690][i];
    type(cx, label, x, 0.344, { size: 0.038, weight: 500, color: "#45433f" });
    type(cx, value, x, 0.392, { size: 0.042, weight: 700, color: dark });
  });
  // The seasons.
  const columns = [0.066, 0.250, 0.672, 0.792, 0.934];
  const top = 0.462;
  cx.fillStyle = ink;
  cx.fillRect(0.05, top - 0.034, 0.9, 0.048);
  ["Season", "Club", "Games", "Goals", "Assists"].forEach((label, i) =>
    type(cx, label, columns[i], top + 0.002, { size: 0.037, weight: 700, narrow: 0.88, align: i > 1 ? "right" : "left", color: "#f3efe4" }),
  );
  const row = 0.056;
  const total = [0, 0, 0];
  player.seasons.forEach((season, r) => {
    const y = top + row * (r + 1);
    if (r % 2) {
      cx.globalAlpha = 0.11;
      cx.fillStyle = ink;
      cx.fillRect(0.05, y - 0.034, 0.90, row);
      cx.globalAlpha = 1;
    }
    season.forEach((cell, i) => {
      if (i > 1) total[i - 2] += cell as number;
      type(cx, `${cell}`, columns[i], y, { size: 0.040, weight: 500, narrow: 0.92, align: i > 1 ? "right" : "left", color: dark });
    });
  });
  const foot = top + row * (player.seasons.length + 1) + 0.006;
  cx.fillStyle = dark;
  cx.fillRect(0.05, foot - 0.037, 0.9, 0.003);
  type(cx, "Career", columns[0], foot, { size: 0.04, weight: 800, narrow: 0.94, color: dark });
  total.forEach((sum, i) =>
    type(cx, `${sum}`, columns[i + 2], foot, { size: 0.04, weight: 800, narrow: 0.94, align: "right", color: dark }),
  );
  // The bio.
  cx.font = `400 40px ${FAMILY}`;
  const bio = lines(cx, player.bio, 860, 1);
  bio.forEach((line, i) => type(cx, line, 0.066, foot + 0.092 + i * 0.056, { size: 0.040, weight: 400, color: dark }));
  // The foot: the set and the card's number in it.
  cx.fillStyle = ink;
  cx.fillRect(0.05, 1.212, 0.90, 0.004);
  wordmark(cx, 0.072, 1.272, 0.052, ink);
  type(cx, "2026-27 First Series", 0.066, 1.33, { size: 0.038, weight: 500, color: "#45433f" });
  if (kindOf(player))
    type(cx, kindOf(player) === 2 ? "Signed patch" : "Refractor", 0.934, 1.27, { size: 0.04, weight: 700, align: "right", color: dark });
  type(cx, `TL26-${player.number}`, 0.934, 1.33, { size: 0.038, weight: 500, align: "right", color: "#45433f" });
  cx.restore();
}

/** The pack's print; its silver parts are drawn below, for the stamp. */
function drawPack(cx: Pen, w: number) {
  cx.save();
  cx.scale(w, w);
  type(cx, "2026-27 First Series", 0.5, 0.205, { size: 0.042, weight: 600, align: "center", color: "#f4f1e8" });
  type(cx, "Haldrek", 0.066, 0.205, { size: 0.038, weight: 700, color: "#f4f1e8" });
  type(cx, "Hobby", 0.934, 0.205, { size: 0.038, weight: 700, align: "right", color: "#f4f1e8" });
  // A dark foot under the wordmark, so the stamp has something to stand on.
  shape(cx, "#13151c", [[0, 1.030], [1, 0.966], [1, 1.45], [0, 1.45]]);
  type(cx, "5 football cards", 0.5, 1.286, { size: 0.052, weight: 600, align: "center", color: "#f4f1e8" });
  type(cx, "One signed card in every pack", 0.5, 1.340, { size: 0.036, weight: 500, align: "center", color: "#dcd9d0" });
  cx.translate(0, 1.47 - 0.93);
  wordmark(cx, 0.505, 1.196, 0.172, "#ffffff", "center");
  cx.restore();
}

// ---- Things on the mat -----------------------------------------------------

const LAYER = { position: "absolute", left: 0, top: 0, right: 0, bottom: 0 } as const;
const LAMP: [number, number] = [-0.40, -0.80];
const COUNT = 5;
/** The last card, at the bottom of the stack. */
const HIT = COUNT - 1;
/**
 * What is drawn of a card: a speck in the sealed pack, so that its shaders are ready and its pictures take no room;
 * the strip along its top edge, all that a torn pack shows of the lower ones; or all of it.
 */
type Part = "speck" | "edge" | "all";
const SPECK = { width: 9, height: 9 };
/** A card's thickness, in card widths, as the shader has it. */
const BOARD = 0.0135;
const rad = (degrees: number) => (degrees * Math.PI) / 180;

/** How the sealed pack lies, in degrees. */
const PACK_SPIN = -2.6;

type Num = number | AnimatedNode;

interface Size {
  width: number;
  height: number;
}
interface Spot {
  x: number;
  y: number;
}

/** The photo beside the print. It never changes, so it is drawn once. */
function Photo(props: { player: Player; wide: number; left: number }) {
  const source = () => ({ shirt: SHIRT, ball: GRASS, flag: FLAG, stadium: STADIUM, patch: STADIUM })[props.player.subject];
  return (
    <Shader
      source={source()}
      style={{ position: "absolute", left: props.left, top: 0, width: props.wide, height: props.wide * 1.4 }}
    />
  );
}

interface CardLook {
  x: Num;
  y: Num;
  spin: Num;
  lift: Num;
  rests: Num;
  pitch: Num;
  yaw: Num;
  bend: Num;
  corner: Num;
  cased: Num;
  /** How wide it is now, in points. */
  size: Num;
}

function Card(props: {
  player: Player;
  serial: string;
  back: boolean;
  box: Size;
  /** How much of it is drawn: its pictures are large. */
  part: Part;
  wide: number;
  /** Its width while the pack is sealed. */
  packed: number;
  stage: Size;
  seed: number;
  look: CardLook;
}) {
  const look = computed(() => props.look);
  const all = () => props.part === "all";
  const edge = () => props.part === "edge";
  const box = (): Size =>
    all() ? props.box : edge() ? { width: Math.round(props.packed * 0.65) * 2, height: Math.round(props.packed * 0.15) * 2 } : SPECK;
  /** Where the middle of what is drawn is, from the middle of the card. */
  const off = () => (edge() ? -Math.round(props.packed * 0.68) : 0);
  const wide = () => (all() ? props.wide : edge() ? props.packed : SPECK.width / 2.1);
  /** How far the print goes, and where what is stamped or signed begins under it. */
  const printed = () => (kindOf(props.player) < 2 || edge() ? Math.min(box().width, Math.ceil(wide() * 1.02)) : box().width);
  const below = () => (edge() ? box().height : Math.ceil(wide() * 1.41));
  return (
    <ShaderEffect
      source={CARD}
      uniforms={{
        stage: [props.stage.width, props.stage.height],
        lamp: LAMP,
        place: [look().x, look().y],
        tilt: [look().pitch, look().yaw],
        spin: look().spin,
        lift: look().lift,
        rests: look().rests,
        wide: look().size,
        kind: kindOf(props.player),
        back: props.back ? 1 : 0,
        held: look().cased,
        bend: look().bend,
        corner: look().corner,
        sheet: [box().width / wide(), box().height / wide()],
        off: [0, off()],
        worded: props.player.subject === "shirt" ? 1 : 0,
        wear: 0.05,
        seed: props.seed,
        ink: props.player.ink,
        warm: props.player.warm,
      }}
      style={{
        pointerEvents: "none",
        position: "absolute",
        left: (props.box.width - box().width) / 2,
        top: (props.box.height - box().height) / 2 + off(),
        width: box().width,
        height: box().height,
      }}
    >
      <Canvas
        draw={(cx) => {
          if (props.back) return drawBack(cx, props.player, wide());
          drawFront(cx, props.player, wide());
          if (kindOf(props.player) < 2) return;
          // Both sides of the last card show as it turns.
          cx.save();
          cx.translate(wide() * 1.05, 0);
          drawBack(cx, props.player, wide());
          cx.restore();
        }}
        style={{ position: "absolute", left: 0, top: 0, width: printed(), height: below() }}
      />
      {/* Only two kinds have something stamped or signed: the others keep no picture for it. */}
      {!props.back && !edge() && (props.player.subject === "shirt" || kindOf(props.player) === 2) && (
        <Canvas
          draw={(cx) => {
            cx.translate(0, -below());
            drawExtras(cx, props.player, props.serial, wide());
          }}
          style={{ position: "absolute", left: 0, top: below(), width: box().width, height: box().height - below() }}
        />
      )}
      {/* Beside the edge alone it waits as a speck. */}
      {kindOf(props.player) < 2 && <Photo player={props.player} wide={all() ? wide() : SPECK.width / 2.1} left={wide() * 1.05} />}
    </ShaderEffect>
  );
}

/** What moves a card. */
function createCard() {
  return {
    x: createAnimatedValue(0),
    y: createAnimatedValue(0),
    /** Degrees. */
    spin: createAnimatedValue(0),
    lift: createAnimatedValue(0),
    rests: createAnimatedValue(0),
    /** The finger's drag, in points of the screen, and how much it turns the card. */
    drag: { x: createAnimatedValue(0), y: createAnimatedValue(0) },
    grip: createAnimatedValue(0),
    /** The finger's pull on a corner, which corner, and the first give under it. */
    pull: { x: createAnimatedValue(0), y: createAnimatedValue(0) },
    corner: createAnimatedValue(1),
    nip: createAnimatedValue(0),
    /** Held in the hand: the finger's drag turns it, the pointer tips it. */
    turn: { x: createAnimatedValue(0), y: createAnimatedValue(0) },
    hover: { x: createAnimatedValue(0), y: createAnimatedValue(0) },
    tip: { x: createAnimatedValue(0), y: createAnimatedValue(0) },
    flip: createAnimatedValue(0),
    cased: createAnimatedValue(0),
  };
}

type CardMotion = ReturnType<typeof createCard>;

// How far a pulled corner has come for each bend, in card widths; the shader's
// ROLL_FROM and ROLL_LONG. Read backwards, it keeps the corner under the finger.
const BENDS = [0, 0.12, 0.28, 0.5, 0.75, 1, 1.25];
const PULLS = BENDS.map((turn) =>
  turn
    ? 1.01 - (1.05 / turn) * Math.sin(turn * (1.01 / 1.05)) + (1.05 / turn) * (1 - Math.cos(turn * (1.01 / 1.05))) * Math.tan(0.34) * 0.835
    : 0,
);

const wait = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const clamp = (v: number, low: number, high: number) => Math.max(low, Math.min(high, v));

/** Slides to a stop: heavy, and never past the mark. */
const GLIDE = { stiffness: 74, damping: 19 };
const HAND = { stiffness: 210, damping: 30 };
const SLOW = Easing.inOut(Easing.sin);
const STOP = Easing.out(Easing.cubic);

/** What to do next. "busy" while the pack opens or a new one comes. */
type Step = "sealed" | "busy" | "cards" | "last";

/** What moves the pack and its tear. `wide` is its width in points. */
function createPack(wide: () => number) {
  const at = { x: createAnimatedValue(0), y: createAnimatedValue(0), spin: createAnimatedValue(PACK_SPIN) };
  const nudge = { x: createAnimatedValue(0), y: createAnimatedValue(0) };
  const touch = { x: createAnimatedValue(0), y: createAnimatedValue(0) };
  const press = createAnimatedValue(0);
  const full = createAnimatedValue(1);
  // The tear: the finger's drag, and what brings it to where the finger is.
  const drag = createAnimatedValue(0);
  const start = createAnimatedValue(0);
  let startNow = 0;
  let grabbed = 0;
  let torn = 0;
  const finger = drag.add(start);
  // Torn film stays torn: the furthest the finger has been. What is left of the
  // way there is held between this and 0.
  const memory = createAnimatedValue(-1_000_000);
  let forgetting: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(forgetting));
  const furthest = finger.sub(finger.diffClamp(memory, 0));
  const guide = createAnimatedValue(0);
  const cue = createAnimatedValue(0);
  const lifted = guide.interpolate({ inputRange: [0, 0.10, 0.24, 0.60, 0.80, 1], outputRange: [0, 0.03, 0.085, 0.115, 0, 0] }).mul(cue);
  const tear = () => furthest.interpolate({ inputRange: [0, wide() * 1.1], outputRange: [0, 1] }).add(lifted);
  const flap = createAnimatedValue(1);
  const strip = {
    x: createAnimatedValue(0),
    y: createAnimatedValue(0),
    turn: createAnimatedValue(0),
    up: createAnimatedValue(0),
    flat: createAnimatedValue(0),
  };

  /** A finger lifts the corner and starts across, once; then the pack waits. */
  const showGuide = async (delay = 0) => {
    if (reduceMotion()) return;
    guide.set(0);
    cue.timing(1, { duration: 200, delay });
    const { finished } = await guide.timing(1, { duration: 2300, delay, easing: SLOW });
    if (finished) cue.timing(0, { duration: 200 });
  };
  const hideGuide = () => cue.timing(0, { duration: 90 });

  return {
    at, nudge, touch, press, full, tear, flap, strip, guide, cue, drag, showGuide, hideGuide,
    /** Sealed again, before the next opening. */
    reset() {
      for (const value of [nudge.x, nudge.y, press, drag, start, strip.x, strip.y, strip.turn, strip.up, strip.flat, cue]) value.set(0);
      full.set(1);
      flap.set(1);
      startNow = 0;
      torn = 0;
      // Forget how far the last one was torn.
      memory.set(0);
      clearTimeout(forgetting);
      forgetting = setTimeout(() => memory.set(-1_000_000), 80);
    },
    /** The finger comes down `x` points from the pack's left edge. */
    grab: (x: number) => (grabbed = x),
    /** The tear runs on to the finger, then stays under it. */
    pull() {
      hideGuide();
      const gap = grabbed - torn;
      if (gap > wide() * 0.4) return;
      startNow += gap;
      start.timing(startNow, { duration: gap > 0 ? 110 : 1, easing: Easing.out(Easing.quad) });
    },
    /** Whether it is torn far enough to open. It has to be a pull: holding the far end alone tears nothing. */
    release(e: PanEvent) {
      torn = Math.max(torn, (e.value?.x ?? 0) + startNow);
      const done = torn / wide();
      return !e.cancelled && (done > 0.86 || (done > 0.30 && e.velocity.x > 900));
    },
    /** Tears what is left. */
    finish() {
      const left = clamp(1 - torn / wide(), 0, 1);
      return drag.timing(wide() * 1.16 - startNow, {
        duration: 90 + 620 * left,
        easing: left > 0.5 ? Easing.inOut(Easing.quad) : Easing.out(Easing.quad),
      });
    },
  };
}
type Foil = ReturnType<typeof createPack>;

type Camera = (x: AnimatedNode, y: AnimatedNode) => ViewStyle["transform"];

/** For what only the pointer uses: the keyboard and screen readers have the button under it all. */
const POINTER = { focusable: false, accessibilityElementsHidden: true, importantForAccessibility: "no-hide-descendants" } as const;
/** The keyboard's focus: a clear line on the dark mat. */
const RING: ViewStyle = { outlineStyle: "solid", outlineWidth: 2, outlineColor: "#f4f1ea", outlineOffset: 8 };

/** A box in the middle of the stage. */
const inMiddle = (stage: Size, box: Size) =>
  ({
    position: "absolute",
    left: stage.width / 2 - box.width / 2,
    top: stage.height / 2 - box.height / 2,
    width: box.width,
    height: box.height,
  }) as const;

/** Where the pack lies: a little after the finger that pushes it. */
const placeOf = (foil: Foil) => ({
  x: foil.at.x.add(foil.nudge.x.interpolate({ inputRange: [-260, 0, 260], outputRange: [-34, 0, 34] })),
  y: foil.at.y.add(foil.nudge.y.interpolate({ inputRange: [-260, 0, 260], outputRange: [-34, 0, 34] })),
  turn: foil.at.spin.add(foil.nudge.x.interpolate({ inputRange: [-260, 0, 260], outputRange: [-1.6, 0, 1.6] })).mul(Math.PI / 180),
});

/** The pack in its three layers: the back under the cards, the front over them until they are out, the strip on top. */
function Pack(props: { foil: Foil; wide: number; stage: Size; home: Spot; camera: Camera; frontOver: boolean; stripOver: boolean }) {
  const { foil } = props;
  const { x, y, turn } = placeOf(foil);
  const origin = createAnimatedValue(0);
  // Its height is the pack's with a rim for its shadow, taken off both ends alike so that it stays on the same pixels.
  const frontBox = (): Size => ({
    width: Math.round(props.wide * 3.15),
    height: Math.round(props.wide * 2.05) - 2 * Math.round(props.wide * 0.125),
  });
  const wallBox = (): Size => ({ width: Math.round(props.wide * 1.30), height: Math.round(props.wide * 1.76) });
  return (
    <>
      <View style={{ pointerEvents: "none", zIndex: 1, ...inMiddle(props.stage, wallBox()), transform: props.camera(x, y) }}>
        <Shader
          source={WALL}
          uniforms={{
            stage: [props.stage.width, props.stage.height],
            lamp: LAMP,
            place: [x, y],
            spin: turn,
            wide: props.wide,
            tear: foil.tear(),
          }}
          style={{ flex: 1 }}
        />
      </View>
      <View
        style={{
          pointerEvents: "none",
          zIndex: props.frontOver ? 20 : 2,
          ...inMiddle(props.stage, frontBox()),
          transform: props.camera(x, y),
        }}
      >
        <ShaderEffect
          source={PACK}
          uniforms={{
            stage: [props.stage.width, props.stage.height],
            lamp: LAMP,
            place: [x, y],
            spin: turn,
            wide: props.wide,
            tear: foil.tear(),
            flap: foil.flap,
            press: foil.press,
            touch: [foil.touch.x, foil.touch.y],
            full: foil.full,
            sheet: [frontBox().width / props.wide, frontBox().height / props.wide],
            a: "#1743c9",
            b: "#b56a34",
          }}
          style={frontBox()}
        >
          <Canvas
            draw={(cx) => drawPack(cx, props.wide)}
            style={{ position: "absolute", left: 0, top: 0, width: Math.ceil(props.wide * 1.04), height: frontBox().height }}
          />
          <Shader
            source={LEATHER}
            style={{ position: "absolute", left: props.wide * 1.05, top: 0, width: props.wide, height: props.wide * 1.4 }}
          />
          <Shader
            source={RELIEF}
            style={{ position: "absolute", left: props.wide * 2.1, top: 0, width: props.wide, height: props.wide * 1.45 }}
          />
        </ShaderEffect>
      </View>
      <View style={{ pointerEvents: "none", zIndex: props.stripOver ? 30 : 3, ...LAYER, transform: props.camera(origin, origin) }}>
        <Shader
          source={STRIP}
          uniforms={{
            stage: [props.stage.width, props.stage.height],
            lamp: LAMP,
            place: [props.home.x, props.home.y],
            home: [0, 0],
            spin: rad(PACK_SPIN),
            wide: props.wide,
            tear: foil.tear(),
            away: [foil.strip.x, foil.strip.y],
            turn: foil.strip.turn,
            up: foil.strip.up,
            flat_: foil.strip.flat,
          }}
          style={{ flex: 1 }}
        />
      </View>
    </>
  );
}

/** Lies over the sealed pack: torn along its top, pushed about elsewhere. */
function TearHandle(props: { foil: Foil; wide: number; stage: Size; onTouch: () => void; onOpen: () => void }) {
  const { foil } = props;
  const { x, y } = placeOf(foil);
  return (
    <View
      style={{
        pointerEvents: "box-none",
        zIndex: 40,
        ...inMiddle(props.stage, { width: props.wide, height: props.wide * 1.45 }),
        transform: [{ translateX: x }, { translateY: y }, { rotate: foil.at.spin }],
      }}
    >
      <View
        {...POINTER}
        pan={foil.nudge}
        onTouchStart={(e) => {
          foil.touch.x.set(e.locationX / props.wide - 0.5);
          foil.touch.y.set(e.locationY / props.wide - 0.725);
          foil.press.spring(1, { stiffness: 320, damping: 30 });
        }}
        onTouchEnd={() => foil.press.spring(0.16, { stiffness: 120, damping: 24 })}
        onPress={(e) => e.clickCount > 0 && foil.showGuide()}
        onPanEnd={(e) => {
          foil.nudge.x.spring((e.value?.x ?? 0) * 0.3, HAND);
          foil.nudge.y.spring((e.value?.y ?? 0) * 0.3, HAND);
        }}
        style={{ ...LAYER, cursor: "grab" }}
      />
      <View
        {...POINTER}
        testID="tear"
        pan={{ x: foil.drag }}
        onTouchStart={(e) => {
          props.onTouch();
          foil.grab(e.locationX - 30);
        }}
        onPress={(e) => e.clickCount > 0 && foil.showGuide()}
        onPanStart={() => foil.pull()}
        onPanEnd={(e) => foil.release(e) && props.onOpen()}
        style={{ position: "absolute", left: -30, right: -30, top: -26, height: props.wide * 0.30 + 26, cursor: "grab" }}
      />
      {/* The guide: a fingertip that lifts the corner. */}
      <View
        style={{
          pointerEvents: "none",
          position: "absolute",
          left: -22,
          top: props.wide * 0.155 - 22,
          width: 44,
          height: 44,
          borderRadius: 22,
          borderWidth: 1.5,
          borderColor: "#ffffffb0",
          backgroundColor: "#ffffff3a",
          opacity: foil.guide.interpolate({ inputRange: [0, 0.08, 0.78, 0.92], outputRange: [0, 1, 1, 0] }).mul(foil.cue),
          transform: [
            {
              translateX: foil.guide
                .interpolate({ inputRange: [0, 0.1, 0.24, 0.6, 0.8, 1], outputRange: [0, 0.03, 0.09, 0.125, 0.46, 0.5] })
                .mul(props.wide * 1.1),
            },
            { scale: foil.guide.interpolate({ inputRange: [0, 0.1], outputRange: [1.35, 1] }) },
          ],
        }}
      />
    </View>
  );
}

/** Over the top card of the stack: thrown off with a drag or a press, or peeled by a corner. */
function StackTop(props: {
  card: CardMotion;
  wide: number;
  /** Its width before the camera came closer: what is far enough goes by this. */
  atRest: number;
  /** A finger came down on it or left it. */
  onHold: (on: boolean) => void;
  /** The same for a corner. */
  onLift: (on: boolean) => void;
  onPress: () => void;
  /** Let go far or fast enough: with the hand's speed, `to` that side. */
  onThrow: (velocity: Spot, to: Spot) => void;
  /** Rolled up by its corner until it came off. */
  onRolledOff: (velocity: Spot, way: Spot) => void;
}) {
  const { card } = props;
  const side = () => props.atRest * 0.32;
  const corner = (at: 1 | -1) => (
    <View
      pan={card.pull}
      onTouchStart={() => {
        card.corner.set(at);
        card.nip.spring(0.10, HAND);
        props.onLift(true);
      }}
      onTouchEnd={() => {
        card.nip.spring(0, HAND);
        props.onLift(false);
      }}
      onPanEnd={(e) => {
        const far = -(e.translation.x * at * 0.55 + e.translation.y * 0.835) / props.wide;
        if (!e.cancelled && far > PULLS[PULLS.length - 1] + 0.42) return props.onRolledOff(e.velocity, { x: e.translation.x, y: 0 });
        card.nip.spring(0, HAND);
        card.pull.x.spring(0, { ...HAND, velocity: e.velocity.x });
        card.pull.y.spring(0, { ...HAND, velocity: e.velocity.y });
      }}
      style={{
        position: "absolute",
        bottom: -12,
        ...(at > 0 ? { right: -12 } : { left: -12 }),
        width: side(),
        height: side(),
        cursor: "grab",
      }}
    />
  );
  return (
    <View style={{ pointerEvents: "box-none", ...LAYER }}>
      <View
        {...POINTER}
        testID="top"
        pan={card.drag}
        onTouchStart={(e) => {
          // Held below its middle it swings one way, above it the other.
          card.grip.set((0.5 - e.locationY / (props.wide * 1.4)) * 0.07);
          props.onHold(true);
        }}
        onTouchEnd={() => props.onHold(false)}
        onPress={(e) => e.clickCount > 0 && props.onPress()}
        onPanEnd={(e) => {
          const far = Math.hypot(e.translation.x, e.translation.y);
          const speed = Math.hypot(e.velocity.x, e.velocity.y);
          if (!e.cancelled && (far > props.atRest * 0.45 || (speed > 480 && far > 24))) {
            const way = { x: e.translation.x + e.velocity.x * 0.2, y: e.translation.y + e.velocity.y * 0.2 };
            const long = Math.max(1, Math.hypot(way.x, way.y));
            return props.onThrow(e.velocity, { x: way.x / long, y: way.y / long });
          }
          props.onHold(false);
          card.drag.x.spring(0, { ...HAND, velocity: e.velocity.x });
          card.drag.y.spring(0, { ...HAND, velocity: e.velocity.y });
        }}
        style={{ ...LAYER, cursor: "grab" }}
      />
      {corner(1)}
      {corner(-1)}
    </View>
  );
}

/** A quiet button on the mat. */
function MatButton(props: { label: string; disabled?: boolean; onPress: () => void }) {
  return (
    <Button
      disabled={props.disabled}
      onPress={props.onPress}
      hitSlop={platform.desktop ? 0 : 2}
      style={{
        height: 36,
        paddingHorizontal: 16,
        borderRadius: 7,
        borderCurve: "continuous",
        borderWidth: 1,
        borderColor: "#454952",
        backgroundColor: "#2c2f36",
        backgroundImage: "linear-gradient(180deg, #32353c 0%, #2c2f36 100%)",
        boxShadow: "0 1px 0 rgba(0,0,0,0.35)",
        alignItems: "center",
        justifyContent: "center",
        transitionProperty: "background-color, border-color, box-shadow, opacity, transform",
        transitionDuration: 150,
        transitionTimingFunction: "ease-out",
      }}
      hoverStyle={
        props.disabled
          ? undefined
          : { borderColor: "#4f535d", backgroundColor: "#32353c", backgroundImage: "linear-gradient(180deg, #383b43 0%, #32353c 100%)" }
      }
      activeStyle={
        props.disabled
          ? undefined
          : {
              borderColor: "#3f434b",
              backgroundColor: "#292c32",
              backgroundImage: "linear-gradient(180deg, #292c32 0%, #292c32 100%)",
              boxShadow: "none",
              scale: reduceMotion() ? 1 : 0.97,
            }
      }
      disabledStyle={{ opacity: 0.5 }}
      focusVisibleStyle={{ ...RING, outlineOffset: 2 }}
    >
      <Text style={{ fontSize: 14, fontWeight: "500", color: "#eeeff1" }}>{props.label}</Text>
    </Button>
  );
}

/** Over a card in the hand: a drag turns it, the pointer tips it a little. */
function InHand(props: {
  card: CardMotion;
  wide: number;
  onTurn: () => void;
  /** Let go: where it turns on to. Without it, it turns back. */
  onTurned?: (e: PanEvent) => void;
  onPress: () => void;
}) {
  const { card } = props;
  const tip = (value: AnimatedValue, at: number, most: number) =>
    value.timing(clamp(at - 0.5, -0.5, 0.5) * most, { duration: 90, easing: Easing.linear });
  return (
    <View
      {...POINTER}
      pan={card.turn}
      onPanStart={() => {
        props.onTurn();
        card.hover.x.timing(0, { duration: 160 });
        card.hover.y.timing(0, { duration: 160 });
      }}
      onPanEnd={(e) => {
        card.turn.y.spring(0, { stiffness: 90, damping: 19, velocity: e.velocity.y });
        if (props.onTurned) props.onTurned(e);
        else card.turn.x.spring(0, { stiffness: 90, damping: 19, velocity: e.velocity.x });
      }}
      onMouseMove={(e) => {
        tip(card.hover.x, e.position.x / props.wide, 0.44);
        tip(card.hover.y, e.position.y / (props.wide * 1.4), 0.36);
      }}
      onMouseLeave={() => {
        card.hover.x.spring(0, { stiffness: 60, damping: 16 });
        card.hover.y.spring(0, { stiffness: 60, damping: 16 });
      }}
      onPress={props.onPress}
      style={{ ...LAYER, cursor: "grab" }}
    />
  );
}

/** Which player each of its cards shows, the last one the signed card, and that card's number. */
interface PackOf {
  order: number[];
  serial: string;
}

const PACKS: PackOf[] = [
  { order: [1, 0, 2, 3, 4], serial: "07/25" },
  { order: [2, 1, 0, 3, 4], serial: "18/25" },
  { order: [0, 2, 1, 3, 4], serial: "11/25" },
];

// ---- The opening ------------------------------------------------------------

/** A pack to tear open, its cards to take off one by one, and the last to turn and to put in its case. */
function PackOpening(props: { players: Player[]; packs: PackOf[] }) {
  const stage = signal<Size>({ width: 1240, height: 820 });
  const step = signal<Step>("sealed");
  const pack = signal(0);
  /** How many cards have been taken off the stack. */
  const taken = signal(0);
  const cased = signal(false);
  /** The card picked up from the mat again, or -1, and whether its back shows. */
  const picked = signal(-1);
  const backs = signal<boolean[]>(Array(COUNT).fill(false));
  const orders = signal<number[]>([14, 13, 12, 11, 10]);
  /** The front of the pack lies over the cards until they are out, and the strip over all until it falls. */
  const frontOver = signal(true);
  const stripOver = signal(true);
  /** The steps done once already, and whether the top card is held. */
  const learned = signal({ sealed: false, cards: false, last: false });
  const held = signal(false);
  /** How many cards are drawn full size, from the top one: only that one in a sealed pack. Each one's pictures are large. */
  const made = signal(0);
  let skipping = false;
  const learn = (what: "sealed" | "cards" | "last") => {
    if (!skipping) learned.update((all) => ({ ...all, [what]: true }));
  };
  /** Changes with each pack, so what still runs for the last one stops. */
  let run = 0;
  cleanup(() => ++run);

  // ---- Sizes and places, from the middle of the stage ----

  const w = () => stage().width;
  const h = () => stage().height;
  const narrow = () => w() < 700;
  const cardWide = () => Math.round(narrow() ? Math.min(w() * 0.66, h() * 0.33) : Math.min(w() * 0.35, h() * 0.468));
  const cardTall = () => cardWide() * 1.4;
  const packWide = () => Math.round(cardWide() / 0.816);
  const packTall = () => packWide() * 1.45;
  const sealedAt = (): Spot => ({ x: 0, y: narrow() ? -h() * 0.01 : h() * 0.012 });
  const stackAt = (): Spot => (narrow() ? { x: 0, y: -h() * 0.195 } : { x: 0, y: -4 });
  const asideAt = (): Spot => (narrow() ? { x: -w() * 0.50, y: h() * 0.52 } : { x: -w() * 0.425, y: h() * 0.58 });
  /** Where each card lies in the stack: squared by hand, not by a machine, and turned as it was in the pack. */
  const jitter = (i: number) => ({ x: [2, -3, 4, -2, 0][i], y: [0, 3, -2, 4, 2][i], spin: PACK_SPIN + [0.1, 1.6, -1.1, 1.9, 0.6][i] });
  const levels = () => {
    const board = cardWide() * BOARD;
    const thick = cardWide() * 0.036;
    return [0, 1, 2, 3, 4].map((i) => (i === HIT ? 0 : thick + (HIT - 1 - i) * board));
  };
  /** Where a card comes to rest when it is thrown that way: clear of the stack, on the others. */
  const landing = (n: number, way: Spot): Spot & { spin: number } => {
    const loose = [{ x: 6, y: -10, spin: 7 }, { x: -14, y: 14, spin: -5 }, { x: 12, y: 2, spin: 3 }, { x: -4, y: -6, spin: -9 }][n];
    const side = way.x < 0 ? -1 : 1;
    if (narrow()) return { x: clamp(way.x, -1, 1) * w() * 0.17 + loose.x, y: h() * 0.285 + loose.y, spin: loose.spin + side * 4 };
    return {
      x: side * cardWide() * 1.1 + loose.x,
      y: clamp(way.y, -0.8, 0.8) * h() * 0.14 + loose.y * 1.5,
      spin: loose.spin * side + side * 2,
    };
  };

  // ---- The camera ----

  /** How close it is, and how far it has come from the middle of the mat to the stack. */
  const zoom = createAnimatedValue(1);
  const aim = createAnimatedValue(0);
  const closest = () => (narrow() ? 1.24 : Math.min(1.24, (h() * 0.86) / cardTall()));
  const caseClose = () => Math.min(closest(), narrow() ? (w() * 0.94) / (cardWide() * 1.27) : (h() * 0.93) / (cardWide() * 1.72));
  const seen = (value: AnimatedNode, axis: "x" | "y") => value.sub(aim.mul(stackAt()[axis])).mul(zoom);
  /** Everything but the mat, when a new pack is laid down. */
  const slide = createAnimatedValue(0);
  /** The rest of the desk steps back while the last card is in the hand. */
  const dim = createAnimatedValue(0);
  const fade = createAnimatedValue(1);

  const cards = Array.from({ length: COUNT }, createCard);
  const foil = createPack(packWide);
  /** Carries the whole stack out of the pack; the cards keep their picture on the way. */
  const haul = { x: createAnimatedValue(0), y: createAnimatedValue(0) };
  const inPack = (): Spot => {
    const down = -0.023 * packWide();
    return {
      x: sealedAt().x - Math.sin(rad(PACK_SPIN)) * down - stackAt().x,
      y: sealedAt().y + Math.cos(rad(PACK_SPIN)) * down - stackAt().y,
    };
  };

  /** Puts everything where it belongs before the pack is opened. */
  const lay = () => {
    const level = levels();
    for (const [i, card] of cards.entries()) {
      const off = jitter(i);
      card.x.set(stackAt().x + off.x);
      card.y.set(stackAt().y + off.y);
      card.spin.set(off.spin);
      card.lift.set(level[i]);
      card.rests.set(i === HIT ? 0 : level[i] - 0.5);
      for (const value of [
        card.drag.x,
        card.drag.y,
        card.grip,
        card.pull.x,
        card.pull.y,
        card.nip,
        card.turn.x,
        card.turn.y,
        card.hover.x,
        card.hover.y,
        card.tip.x,
        card.tip.y,
        card.flip,
        card.cased,
      ])
        value.set(0);
    }
    foil.at.x.set(sealedAt().x);
    foil.at.y.set(sealedAt().y);
    foil.at.spin.set(PACK_SPIN);
    haul.x.set(inPack().x);
    haul.y.set(inPack().y);
    foil.reset();
  };

  /** After a change of size: the same step, laid out again. */
  const settle = () => {
    const now = untracked(step);
    if (now === "sealed" || now === "busy") return lay();
    const gone = untracked(taken);
    for (const [i, card] of cards.entries()) {
      const at = i < gone ? landing(i, { x: 1, y: 0 }) : { x: stackAt().x + jitter(i).x, y: stackAt().y + jitter(i).y };
      card.x.set(at.x);
      card.y.set(at.y);
    }
    foil.at.x.set(asideAt().x);
    foil.at.y.set(asideAt().y);
    if (gone > 2) zoom.set(untracked(cased) ? caseClose() : closest());
  };

  // ---- Opening ----

  /**
   * The top card, and of the others the edges that show in the torn mouth: made while nothing moves yet, or at the
   * latest under the first touch. Nothing large is made while the finger tears.
   */
  const makeFirst = () => {
    if (made() === 0) made.set(1);
  };
  /** Before the guide's fingertip comes in. */
  const makeFirstSoon = async () => {
    const mine = run;
    await wait(350);
    if (mine === run) makeFirst();
  };
  /** The others once the strip is off, one at a time, before they are pushed out of the pack. */
  const makeRest = async () => {
    const mine = run;
    while (mine === run && made() < COUNT) {
      made.set(made() + 1);
      await wait(48);
    }
  };

  /** Tears what is left, drops the strip and brings the cards out. */
  const open = async () => {
    if (step() !== "sealed") return;
    const mine = run;
    learn("sealed");
    step.set("busy");
    makeFirst();
    foil.hideGuide();
    foil.press.timing(0, { duration: 200 });
    foil.nudge.x.spring(0, HAND);
    foil.nudge.y.spring(0, HAND);
    const wide = packWide();
    if (reduceMotion()) {
      await fade.timing(0, { duration: 140 });
      if (mine !== run) return;
      made.set(COUNT);
      foil.drag.set(wide * 1.2);
      foil.flap.set(0);
      const land = stripRest();
      foil.strip.x.set(land.x);
      foil.strip.y.set(land.y);
      foil.strip.turn.set(land.turn);
      foil.strip.flat.set(1);
      foil.at.x.set(asideAt().x);
      foil.at.y.set(asideAt().y);
      foil.at.spin.set(-16);
      foil.full.set(0.6);
      haul.x.set(0);
      haul.y.set(0);
      stripOver.set(false);
      frontOver.set(false);
      step.set("cards");
      await fade.timing(1, { duration: 200 });
      return;
    }
    await foil.finish();
    if (mine !== run) return;
    makeRest();

    // The strip comes away in the hand, and is let fall.
    const land = stripRest();
    const fall = 620;
    foil.strip.up.keyframes(
      [{ offset: 0, value: 0, easing: "easeOut" }, { offset: 0.34, value: 0.15, easing: "easeIn" }, { offset: 0.78, value: 0 }, 0],
      { duration: fall },
    );
    foil.strip.x.timing(land.x, { duration: fall, easing: Easing.out(Easing.quad) });
    foil.strip.y.timing(land.y, { duration: fall, easing: Easing.inOut(Easing.quad) });
    foil.strip.turn.timing(land.turn, { duration: fall + 60, easing: Easing.out(Easing.quad) });
    foil.strip.flat.timing(1, { duration: 200, delay: 420 });
    foil.flap.timing(0, { duration: 180 });
    await wait(420);
    if (mine !== run) return;

    // Thumbs push the stack up, twice; the pack gives a little under them.
    const up = { x: Math.sin(rad(PACK_SPIN)), y: -Math.cos(rad(PACK_SPIN)) };
    const from = inPack();
    const push = (share: number, duration: number) => {
      haul.y.timing(from.y + up.y * cardTall() * share, { duration, easing: SLOW });
      return haul.x.timing(from.x + up.x * cardTall() * share, { duration, easing: SLOW });
    };
    foil.at.y.timing(sealedAt().y + 9, { duration: 260, easing: SLOW });
    foil.full.timing(0.82, { duration: 500 });
    await push(0.17, 300);
    await wait(70);
    if (mine !== run) return;
    stripOver.set(false);
    push(0.46, 420);
    await wait(110);
    if (mine !== run) return;
    // The empty pack is pulled off below and laid aside.
    foil.at.y.timing(asideAt().y, { duration: 560, easing: Easing.inOut(Easing.quad) });
    foil.full.timing(0.6, { duration: 500 });
    await wait(370);
    if (mine !== run) return;
    frontOver.set(false);
    foil.at.x.timing(asideAt().x, { duration: 620, easing: SLOW });
    foil.at.spin.timing(-16, { duration: 700, easing: SLOW });
    haul.x.timing(0, { duration: 520, easing: SLOW });
    await haul.y.timing(0, { duration: 560, easing: Easing.inOut(Easing.cubic) });
    if (mine !== run) return;
    step.set("cards");
  };

  /** Where the strip lies in the end, from where it comes off, in pack widths. */
  const stripRest = () => {
    const wide = packWide();
    const at = narrow() ? { x: w() * 0.41, y: h() * 0.02, turn: 97 } : { x: w() * 0.385, y: -h() * 0.33, turn: 34 };
    const v = { x: (at.x - sealedAt().x) / wide, y: (at.y - sealedAt().y) / wide };
    const c = Math.cos(rad(PACK_SPIN));
    const s = Math.sin(rad(PACK_SPIN));
    return { x: v.x * c + v.y * s - 1.06, y: v.y * c - v.x * s + 0.80, turn: rad(at.turn) };
  };

  // ---- The cards ----

  const raise = (i: number, on: boolean) => {
    const level = levels()[i];
    held.set(on);
    cards[i].lift.spring(level + (on ? cardWide() * 0.05 : 0), HAND);
  };

  /** Takes the top card off, the way it is thrown. */
  const take = async (velocity: Spot = { x: 0, y: 0 }, way: Spot = narrow() ? { x: 0.2, y: 1 } : { x: 1, y: 0.1 }) => {
    const n = taken();
    if (step() !== "cards" || n >= HIT) return;
    const mine = run;
    const card = cards[n];
    const to = landing(n, way);
    learn("cards");
    held.set(false);
    taken.set(n + 1);
    orders.update((all) => all.map((z, i) => (i === n ? 40 + n : z)));
    if (n + 1 === HIT) step.set("last");
    card.pull.x.spring(0, HAND);
    card.pull.y.spring(0, HAND);
    card.nip.spring(0, HAND);
    if (reduceMotion()) {
      await fade.timing(0, { duration: 120 });
      if (mine !== run) return;
      for (const value of [card.drag.x, card.drag.y]) value.set(0);
      card.x.set(to.x);
      card.y.set(to.y);
      card.spin.set(to.spin);
      card.lift.set(n * cardWide() * BOARD);
      card.rests.set(Math.max(0, n * cardWide() * BOARD - 0.5));
      if (n === 2) {
        zoom.set(closest());
        aim.set(1);
      }
      fade.timing(1, { duration: 180 });
    } else {
      // The throw's speed goes into the glide; a hand's push does the rest.
      card.x.spring(to.x, { ...GLIDE, velocity: clamp(velocity.x, -3200, 3200) });
      card.y.spring(to.y, { ...GLIDE, velocity: clamp(velocity.y, -3200, 3200) });
      card.drag.x.spring(0, GLIDE);
      card.drag.y.spring(0, GLIDE);
      card.spin.spring(to.spin, { stiffness: 60, damping: 16, velocity: clamp(velocity.x * 0.05, -120, 120) });
      const board = cardWide() * BOARD;
      card.rests.timing(Math.max(0, n * board - 0.5), { duration: 260 });
      Animated.sequence([
        Animated.timing(card.lift, { toValue: levels()[n] + cardWide() * 0.07, duration: 130, easing: Easing.out(Easing.quad) }),
        Animated.timing(card.lift, { toValue: n * board, duration: 330, easing: Easing.in(Easing.quad) }),
      ]).start();
      if (n === 2) {
        // One left over the last: the camera comes in, slowly.
        zoom.timing(closest(), { duration: 3200, easing: SLOW });
        aim.timing(1, { duration: 3000, easing: SLOW });
      }
    }
    if (n + 1 === HIT) lookAtHit();
    await wait(520);
    if (mine === run) orders.update((all) => all.map((z, i) => (i === n ? 4 + n : z)));
  };

  /** The last card is picked up by its edge, and the light runs over it. */
  const lookAtHit = async () => {
    const card = cards[HIT];
    const mine = run;
    dim.timing(0.5, { duration: reduceMotion() ? 1 : 900, delay: 560, easing: SLOW });
    if (reduceMotion()) {
      card.lift.set(cardWide() * 0.07);
      return;
    }
    await wait(300);
    if (mine !== run) return;
    card.spin.timing(0, { duration: 900, easing: SLOW });
    card.lift.timing(cardWide() * 0.09, { duration: 900, easing: SLOW });
    card.tip.x.keyframes([0, { offset: 0.34, value: 0.2, easing: "easeInOut" }, { offset: 0.7, value: -0.13, easing: "easeInOut" }, 0], {
      duration: 2600,
      easing: "easeInOut",
    });
    card.tip.y.keyframes([0, { offset: 0.3, value: -0.17, easing: "easeInOut" }, { offset: 0.66, value: 0.21, easing: "easeInOut" }, 0], {
      duration: 2600,
      easing: "easeInOut",
    });
  };

  /** Half a turn takes this much of a drag. */
  const halfTurn = () => cardWide() * closest() * 0.85;
  let turned = 0;
  const turnHit = (to: number, velocity = 0) => {
    turned = to;
    const card = cards[HIT];
    if (reduceMotion()) return card.turn.x.timing(to * halfTurn(), { duration: 1 });
    return card.turn.x.spring(to * halfTurn(), { stiffness: 70, damping: 16.5, velocity });
  };
  const still = (i: number) => {
    const card = cards[i];
    card.tip.x.timing(0, { duration: 220 });
    card.tip.y.timing(0, { duration: 220 });
  };

  /** Lowers the case over the card, or lifts it off. */
  const toggleCase = async () => {
    const on = !cased();
    const card = cards[HIT];
    learn("last");
    cased.set(on);
    still(HIT);
    card.turn.y.spring(0, HAND);
    if (reduceMotion()) {
      await fade.timing(0, { duration: 120 });
      card.cased.set(on ? 1 : 0);
      zoom.set(on ? caseClose() : closest());
      fade.timing(1, { duration: 180 });
      return;
    }
    if (on) turnHit(Math.round(turned));
    zoom.timing(on ? caseClose() : closest(), { duration: 760, easing: SLOW });
    card.lift.timing(cardWide() * (on ? 0.03 : 0.09), { duration: 700, easing: SLOW });
    card.cased.timing(on ? 1 : 0, { duration: on ? 820 : 620, easing: on ? Easing.out(Easing.cubic) : Easing.in(Easing.cubic) });
  };

  /** Picks a card up from the mat, or puts it back where it was. */
  const pick = async (i: number) => {
    const card = cards[i];
    const board = cardWide() * BOARD;
    const lying = picked();
    if (lying >= 0) {
      const old = cards[lying];
      const to = homes[lying];
      picked.set(-1);
      still(lying);
      old.turn.x.spring(0, HAND);
      old.turn.y.spring(0, HAND);
      const time = reduceMotion() ? 1 : 460;
      old.x.timing(to.x, { duration: time, easing: SLOW });
      old.y.timing(to.y, { duration: time, easing: SLOW });
      old.spin.timing(to.spin, { duration: time, easing: SLOW });
      old.lift.timing(lying * board, { duration: time, easing: SLOW });
      old.rests.timing(Math.max(0, lying * board - 0.5), { duration: time });
      const mine = run;
      setTimeout(() => {
        if (mine === run && picked() !== lying) orders.update((all) => all.map((z, n) => (n === lying ? 4 + lying : z)));
      }, time);
      if (lying === i) return;
    }
    picked.set(i);
    orders.update((all) => all.map((z, n) => (n === i ? 60 : z)));
    const time = reduceMotion() ? 1 : 460;
    homes[i] = homes[i] ?? landing(i, { x: 1, y: 0 });
    card.x.timing(stackAt().x, { duration: time, easing: SLOW });
    card.y.timing(stackAt().y, { duration: time, easing: SLOW });
    card.spin.timing(0, { duration: time, easing: SLOW });
    card.lift.timing(cardWide() * 0.16, { duration: time, easing: SLOW });
    card.rests.timing(cardWide() * 0.12, { duration: time });
  };
  /** Where each taken card came to lie. */
  let homes: (Spot & { spin: number })[] = [];

  /** Turns over the card in the hand. */
  const turnOver = async () => {
    const i = picked();
    if (i < 0) {
      still(HIT);
      turnHit(Math.round(turned) + 1);
      return;
    }
    const card = cards[i];
    const time = reduceMotion() ? 1 : 190;
    await card.flip.timing(Math.PI / 2, { duration: time, easing: Easing.in(Easing.quad) });
    backs.update((all) => all.map((on, n) => (n === i ? !on : on)));
    // Seen edge on while its other side is printed.
    await wait(40);
    card.flip.set(-Math.PI / 2);
    card.flip.timing(0, { duration: time * 1.6, easing: Easing.out(Easing.quad) });
  };

  // ---- Going on ----

  /** Sweeps the desk and lays down a new pack. */
  const another = async () => {
    const mine = ++run;
    step.set("busy");
    const calm = reduceMotion();
    // The old one fades where it lies; nothing large crosses the screen.
    await fade.timing(0, { duration: 240 });
    if (mine !== run) return;
    pack.set((pack() + 1) % props.packs.length);
    taken.set(0);
    made.set(0);
    cased.set(false);
    picked.set(-1);
    homes = [];
    turned = 0;
    backs.set(Array(COUNT).fill(false));
    orders.set([14, 13, 12, 11, 10]);
    frontOver.set(true);
    stripOver.set(true);
    lay();
    dim.set(0);
    zoom.timing(1, { duration: calm ? 1 : 420, easing: SLOW });
    await aim.timing(0, { duration: calm ? 1 : 420, easing: SLOW });
    if (mine !== run) return;
    if (!calm) {
      slide.set(-26);
      slide.timing(0, { duration: 420, easing: STOP });
    }
    await fade.timing(1, { duration: calm ? 200 : 320 });
    if (mine !== run) return;
    step.set("sealed");
    makeFirstSoon();
  };

  /** Enter or Space: whatever comes next. */
  const next = () => {
    if (step() === "sealed") return open();
    if (step() === "cards") return take();
    if (step() !== "last") return;
    if (picked() >= 0) return pick(picked());
    return cased() ? another() : toggleCase();
  };

  /** Straight to the last card. */
  const skip = async () => {
    const mine = run;
    skipping = true;
    if (step() === "sealed") await open();
    while (mine === run && step() === "cards") {
      take();
      await wait(reduceMotion() ? 330 : 240);
    }
    skipping = false;
  };

  const label = () => {
    if (step() === "sealed") return "Tear the pack open";
    if (step() === "cards")
      return `Take the card of ${playerOf(taken()).first} ${playerOf(taken()).last}, ${HIT - taken()} left before the last`;
    if (picked() >= 0) return `Put the card of ${playerOf(picked()).first} ${playerOf(picked()).last} back`;
    if (step() === "last") return cased() ? "Open another pack" : "Put the last card in its case";
    return "Opening";
  };

  /** The button for the keyboard: it lies around what it acts on, so that its ring does. It takes the focus of a button that goes away. */
  let main: ViewRef | undefined;
  const around = () => {
    if (step() === "sealed")
      return {
        ...centered({ width: packWide(), height: packTall() }),
        borderRadius: 6,
        transform: [...camera(origin.add(sealedAt().x), origin.add(sealedAt().y)), { rotate: `${PACK_SPIN}deg` }],
      };
    // The last card is held up, nearer to the eye.
    const near = step() === "last" ? 1.04 : 1;
    const box = cased() ? { width: cardWide() * 1.24, height: cardWide() * 1.68 } : { width: cardWide() * near, height: cardTall() * near };
    return {
      ...centered(box),
      borderRadius: 10,
      transform: camera(origin.add(stackAt().x), origin.add(stackAt().y + (step() === "last" ? cardWide() * 0.02 : 0))),
    };
  };

  // Each hint is there until its step has been done once, by hand or by key,
  // and steps aside while a card is held over it.
  const HINTS = { sealed: "Tear across the top", cards: "Drag the top card away", last: "Drag to turn it, tap for its case" };
  const hint = signal<keyof typeof HINTS | "">("");
  const hintShown = createAnimatedValue(0);
  effect(() => {
    const now = step();
    const wanted = now !== "busy" && !learned()[now] && !held() && picked() < 0 && !(now === "last" && cased());
    if (wanted) {
      hint.set(now);
      hintShown.timing(1, { duration: 240 });
      return;
    }
    hintShown.timing(0, { duration: 140 }).then(({ finished }) => finished && hint.set(""));
  });
  /** Under the pack or the stack; over the last card in a narrow window, where the others lie below it. */
  const hintTop = () => {
    const middle = h() / 2;
    if (hint() === "sealed") return Math.min(middle + sealedAt().y + packTall() / 2 + 18, h() - 34);
    if (hint() !== "last") return middle + stackAt().y + cardTall() / 2 + 20;
    const half = (cardTall() * closest()) / 2;
    return narrow() ? middle - half - 44 : Math.min(middle + half + 16, h() - 34);
  };

  const playerOf = (i: number) => props.players[props.packs[pack()].order[i]];

  // ---- What each card shows ----

  const near = (i: number) => i >= HIT - 1;
  /** Drawn this large; the last two grow with the camera, the others are scaled with the mat. */
  const drawn = (i: number) => (near(i) ? Math.round(cardWide() * closest()) : cardWide());
  const boxOf = (i: number): Size => {
    const wide = drawn(i);
    return { width: Math.round(wide * 2.1), height: Math.round(i === HIT ? Math.max(wide * 2.03, h() + 60) : wide * 2.03) };
  };
  const lookOf = (i: number): CardLook => {
    const card = cards[i];
    const pulled = card.pull.x.mul(card.corner).mul(-0.55).add(card.pull.y.mul(-0.835)).div(near(i) ? zoom.mul(cardWide()) : cardWide());
    const half = i === HIT ? halfTurn() : cardWide() * 1.3;
    return {
      x: near(i) ? seen(card.x, "x").add(card.drag.x) : card.x.add(card.drag.x),
      y: near(i) ? seen(card.y, "y").add(card.drag.y) : card.y.add(card.drag.y),
      spin: card.spin.add(card.drag.x.mul(card.grip)).mul(Math.PI / 180),
      lift: card.lift,
      rests: card.rests,
      pitch: card.turn.y
        .interpolate({ inputRange: [-half, 0, half], outputRange: [-0.85, 0, 0.85] })
        .add(card.hover.y)
        .add(card.tip.x),
      yaw: (i === HIT
        ? card.turn.x.mul(Math.PI / half)
        : card.turn.x.interpolate({ inputRange: [-half, 0, half], outputRange: [-0.9, 0, 0.9] })
      )
        .add(card.hover.x)
        .add(card.tip.y)
        .add(card.flip),
      bend: pulled.interpolate({ inputRange: PULLS, outputRange: BENDS }).add(card.nip),
      corner: card.corner,
      cased: card.cased,
      size: near(i) ? zoom.mul(cardWide()) : cardWide(),
    };
  };

  const camera = (x: AnimatedNode, y: AnimatedNode) => [{ translateX: seen(x, "x") }, { translateY: seen(y, "y") }, { scale: zoom }];
  const centered = (box: Size) => inMiddle(stage(), box);
  /** Room round the mat, for the camera to move in. */
  const spare = () => (narrow() ? Math.round(h() * 0.13) : 12);
  const origin = createAnimatedValue(0);

  let ready = false;
  const layout = (size: Size) => {
    if (ready && size.width === stage().width && size.height === stage().height) return;
    stage.set(size);
    settle();
    if (!ready) {
      foil.showGuide(600);
      makeFirstSoon();
    }
    ready = true;
  };

  return (
    <View style={{ flex: 1, backgroundColor: "#0e1016", overflow: "hidden" }} onLayout={({ bounds }) => layout(bounds.size)}>
      <Shader
        source={MAT}
        uniforms={{ stage: [w(), h()], lamp: LAMP }}
        style={{ pointerEvents: "none", ...centered({ width: w() + 24, height: h() + spare() * 2 }), transform: camera(origin, origin) }}
      />
      <View style={{ pointerEvents: "box-none", ...LAYER, opacity: fade, transform: [{ translateY: slide }] }}>
        <Pack
          foil={foil}
          wide={packWide()}
          stage={stage()}
          home={sealedAt()}
          camera={camera}
          frontOver={frontOver()}
          stripOver={stripOver()}
        />

        <View
          style={{
            pointerEvents: "none",
            position: "absolute",
            left: -40,
            right: -40,
            top: -40,
            bottom: -40,
            zIndex: 9,
            backgroundColor: "#0b0c10",
            opacity: dim,
          }}
        />
        {/* The next step for the keyboard; the pointer has the things themselves. */}
        <View
          ref={(r) => (main = r)}
          role="button"
          accessibilityLabel={label()}
          onPress={(e) => e.clickCount === 0 && next()}
          focusVisibleStyle={RING}
          style={{ zIndex: 9, ...around() }}
        />
        {/* And the cards that lie on the mat, each with its ring over the others. */}
        <Each of={cards}>
          {(card, index) => {
            const i = untracked(index);
            const c = untracked(card);
            return (
              <If when={step() === "last" && i !== HIT && picked() !== i}>
                <View
                  role="button"
                  accessibilityLabel={`Pick up the card of ${playerOf(i).first} ${playerOf(i).last}`}
                  onPress={() => (pick(i), main?.focus())}
                  focusVisibleStyle={RING}
                  style={{
                    pointerEvents: "none",
                    zIndex: 9,
                    ...centered({ width: cardWide(), height: cardTall() }),
                    borderRadius: 10,
                    transform: [...camera(c.x, c.y), { rotate: c.spin }],
                  }}
                />
              </If>
            );
          }}
        </Each>
        <Each of={cards}>
          {(card, index) => {
            const i = untracked(index);
            const c = untracked(card);
            return (
              <View
                style={{
                  pointerEvents: "box-none",
                  zIndex: orders()[i],
                  ...centered(boxOf(i)),
                  transform: [
                    { translateX: (near(i) ? seen(c.x, "x").add(c.drag.x) : seen(c.x.add(c.drag.x), "x")).add(haul.x) },
                    { translateY: (near(i) ? seen(c.y, "y").add(c.drag.y) : seen(c.y.add(c.drag.y), "y")).add(haul.y) },
                    { scale: near(i) ? 1 : zoom },
                  ],
                }}
              >
                <Card
                  player={playerOf(i)}
                  serial={props.packs[pack()].serial}
                  back={backs()[i]}
                  box={boxOf(i)}
                  part={made() > i ? "all" : made() > 0 ? "edge" : "speck"}
                  wide={drawn(i)}
                  packed={cardWide()}
                  stage={stage()}
                  seed={i * 7 + 3}
                  look={lookOf(i)}
                />
                <View
                  style={{
                    pointerEvents: "box-none",
                    position: "absolute",
                    left: boxOf(i).width / 2 - drawn(i) / 2,
                    top: boxOf(i).height / 2 - drawn(i) * 0.7,
                    width: drawn(i),
                    height: drawn(i) * 1.4,
                    transform: [{ rotate: c.spin }, { scale: near(i) ? zoom.div(closest()) : 1 }],
                  }}
                >
                  {/* On top of the stack: dragged off, or a corner lifted. */}
                  {step() === "cards" && taken() === i && (
                    <StackTop
                      card={c}
                      wide={drawn(i)}
                      atRest={cardWide()}
                      onHold={(on) => (on || taken() === i) && raise(i, on)}
                      onLift={(on) => held.set(on)}
                      onPress={() => take()}
                      onThrow={(velocity, to) => {
                        homes[i] = landing(i, to);
                        take(velocity, to);
                      }}
                      onRolledOff={(velocity, way) => take(velocity, way)}
                    />
                  )}
                  {/* In the hand: the last card, or one picked up again. */}
                  {step() === "last" && (i === HIT || picked() === i) && (
                    <InHand
                      card={c}
                      wide={drawn(i)}
                      onTurn={() => still(i)}
                      onTurned={
                        i === HIT
                          ? (e) => turnHit(Math.round(((e.value?.x ?? 0) + e.velocity.x * 0.16) / halfTurn()), e.velocity.x)
                          : undefined
                      }
                      onPress={() => (i === HIT ? toggleCase() : pick(i))}
                    />
                  )}
                  {step() === "last" && i !== HIT && picked() !== i && (
                    <View {...POINTER} onPress={() => (pick(i), main?.focus())} style={{ ...LAYER, cursor: "pointer" }} />
                  )}
                </View>
              </View>
            );
          }}
        </Each>

        {step() === "sealed" && <TearHandle foil={foil} wide={packWide()} stage={stage()} onTouch={makeFirst} onOpen={open} />}
      </View>

      <Text
        style={{
          pointerEvents: "none",
          position: "absolute",
          left: 20,
          right: 20,
          top: hintTop(),
          fontSize: 15,
          lineHeight: 20,
          color: "#d6d9e0",
          textAlign: "center",
          opacity: hintShown,
        }}
      >
        {hint() && HINTS[hint() as keyof typeof HINTS]}
      </Text>
      <View style={{ pointerEvents: "box-none", position: "absolute", right: 16, bottom: 14, flexDirection: "row", gap: 8 }}>
        {step() === "last" && <MatButton label="Turn over" onPress={turnOver} />}
        {step() === "last" ? (
          <MatButton label="Open another" onPress={() => (another(), main?.focus())} />
        ) : (
          <MatButton label="Skip" disabled={step() === "busy"} onPress={() => (skip(), main?.focus())} />
        )}
      </View>
    </View>
  );
}

function App() {
  setColorScheme("dark");
  return <PackOpening players={PLAYERS} packs={PACKS} />;
}

mount(() => <App />);
