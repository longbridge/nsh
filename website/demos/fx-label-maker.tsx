// Making a label for a jar, a box or a charger. Each letter typed is pressed
// into a strip of tape that comes out of the machine; pulled down, the strip
// tears off and goes onto the thing below, round it if the thing is round.
//
// The letters are a relief: the tape's shader takes the drawn strokes as a
// height, lights it with the one lamp of the scene and whitens the plastic where
// it is stretched, as the real tape does. Typing moves one animated value, the
// number of letters pressed; the finger moves two more. Nothing runs in JS
// while the tape moves.
//
// What to take: `Tape` with TAPE and `DIES` turns a label into an embossed
// strip, at any scale, flat or round something. `createStrip` and `StripView`
// feed it, tear it off and let it fly.
import {
  type AnimatedNode,
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  computed,
  createAnimatedValue,
  Easing,
  effect,
  type InputRef,
  mount,
  reduceMotion,
  safeArea,
  Scroll,
  setColorScheme,
  Shader,
  ShaderEffect,
  signal,
  Text,
  untracked,
  View,
  type ViewRef,
} from "nsh";
import { Button, Input, Radio, RadioGroup } from "nsh/base";

// ---- Light and materials ---------------------------------------------------------

/** Hashes, noise and the lamp, which hangs up on the left. */
const COMMON = /* wgsl */ `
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
  return mix(mix(hash2(i).x, hash2(i + vec2f(1.0, 0.0)).x, u.x), mix(hash2(i + vec2f(0.0, 1.0)).x, hash2(i + vec2f(1.0, 1.0)).x, u.x), u.y);
}
fn cloud(p: vec2f) -> f32 { return noise(p) * 0.55 + noise(p * 2.1 + vec2f(7.0)) * 0.3 + noise(p * 4.3 + vec2f(3.0)) * 0.15; }
fn boxed(p: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
fn over(under: vec4f, c: vec3f, a: f32) -> vec4f {
  let k = a + under.a * (1.0 - a);
  return vec4f((c * a + under.rgb * under.a * (1.0 - a)) / max(k, 0.0001), k);
}
const LAMP = vec3f(-0.48, -0.60, 0.64);
const WARM = vec3f(1.0, 0.965, 0.91);
`;

const TAPE = /* wgsl */ `
struct Uniforms { tint: vec3f, tall: f32, pitch: f32, lead: f32, count: f32, right: f32, curl: f32, lift: f32, spin: f32, zoom: f32, turn: f32, torn: f32, seed: f32 }
${COMMON}
fn mark(at: vec2f) -> f32 { return sample_content(at / nsh.size).a; }

fn shade(uv: vec2f) -> vec4f {
  let tall = uniforms.tall;
  let letters = floor(uniforms.count);
  let fed = letters + smoothstep(0.0, 0.5, uniforms.count - letters);
  let len = uniforms.lead * 2.0 + fed * uniforms.pitch;
  let mid = vec2f(uniforms.right - len * 0.5, nsh.size.y * 0.5);
  let cs = cos(uniforms.spin);
  let sn = sin(uniforms.spin);
  let v = (uv * nsh.size - mid) / uniforms.zoom;
  let q = vec2f(v.x * cs + v.y * sn, v.y * cs - v.x * sn);
  // Round a jar: along the tape is along the arc.
  var along = q.x;
  var bent = 0.0;
  if (uniforms.curl > 0.00001) {
    bent = asin(clamp(q.x * uniforms.curl, -1.0, 1.0));
    along = bent / uniforms.curl;
  }
  let face = cos(bent);
  let s = along + len * 0.5;
  let ragged = (noise(vec2f(q.y * 0.9, 3.0 + uniforms.seed)) - 0.5) * 1.5 * uniforms.torn;
  var d = max(max(-s, s - len + ragged) * max(face, 0.2), abs(q.y) - tall * 0.5);
  if (abs(q.x) * uniforms.curl >= 1.0) { d = 9.0; }
  let px = 0.6 / (nsh.scale * uniforms.zoom);

  // Its shadow: tight where it sticks, wider as it is lifted.
  let far = 0.7 + uniforms.lift * 11.0;
  let drop = vec2f(0.45, 0.80) * far;
  let reach = select(len * 0.5, sin(min(len * 0.5 * uniforms.curl, 1.5)) / max(uniforms.curl, 0.00001), uniforms.curl > 0.00001);
  let under = abs(q - drop) - vec2f(reach, tall * 0.5);
  let ds = length(max(under, vec2f(0.0))) + min(max(under.x, under.y), 0.0);
  var out = vec4f(0.0, 0.0, 0.0, (0.62 - 0.22 * uniforms.lift) * (1.0 - smoothstep(-far * 0.5, far * 1.5 + 0.8, ds)));
  if (d > px * 2.0) { return out; }

  // The relief: strokes softened as a die softens them.
  let at = vec2f(s + nsh.size.x - uniforms.right, nsh.size.y * 0.5 + q.y);
  let pressed = smoothstep(0.42, 0.98, uniforms.count - floor((s - uniforms.lead) / uniforms.pitch));
  let e = tall * 0.030;
  let a = mark(at + vec2f(-e, -e));
  let b = mark(at + vec2f(0.0, -e));
  let c = mark(at + vec2f(e, -e));
  let f = mark(at + vec2f(-e, 0.0));
  let g = mark(at);
  let h = mark(at + vec2f(e, 0.0));
  let i = mark(at + vec2f(-e, e));
  let j = mark(at + vec2f(0.0, e));
  let k = mark(at + vec2f(e, e));
  let slope = vec2f(c + 2.0 * h + k - a - 2.0 * f - i, i + 2.0 * j + k - a - 2.0 * b - c) * 0.25;
  let rise = (a + c + i + k + 2.0 * (b + f + h + j) + 4.0 * g) / 16.0;
  var stretch = 0.0;
  for (var n = 0; n < 6; n++) {
    let w = f32(n) * 1.0472;
    stretch += mark(at + vec2f(cos(w), sin(w)) * e * 2.6);
  }
  stretch = stretch / 6.0;

  // Not quite flat across, and softly uneven along, as plastic tape is.
  let wave = (noise(vec2f(s * 0.045, 2.0 + uniforms.seed)) - 0.5) * 0.07;
  var n = normalize(vec3f(-slope * 1.45 * pressed + vec2f(wave, q.y / tall * 0.20), 1.0));
  n = vec3f(n.x * face + n.z * sin(bent), n.y, n.z * face - n.x * sin(bent));
  let tc = cos(-uniforms.turn);
  let ts = sin(-uniforms.turn);
  let l = normalize(vec3f(LAMP.x * tc - LAMP.y * ts, LAMP.x * ts + LAMP.y * tc, LAMP.z));
  let light = max(dot(n, l), 0.0);
  let shine = max(dot(n, normalize(l + vec3f(0.0, 0.0, 1.0))), 0.0);
  let grain = noise(at * 3.1 + vec2f(uniforms.seed * 9.0)) - 0.5;

  var col = uniforms.tint * (0.34 + 0.92 * light) * (1.0 + grain * 0.05);
  col += WARM * (0.055 * pow(shine, 14.0) + 0.16 * pow(shine, 90.0));
  // Stretched plastic turns white, most on the strokes, a breath of it round them.
  let white = clamp(smoothstep(0.30, 0.78, rise) * (0.95 + grain * 0.10) + 0.10 * stretch, 0.0, 1.0) * pressed;
  col = mix(col, vec3f(0.96, 0.95, 0.925) * (0.36 + 0.86 * light), white);
  col += WARM * 0.20 * pow(shine, 50.0) * white;
  // The cut edges catch the lamp above and lose it below.
  let rim = smoothstep(-1.3, -0.1, d);
  col += WARM * 0.10 * rim * smoothstep(0.0, -tall * 0.4, q.y);
  col *= 1.0 - 0.30 * rim * smoothstep(0.0, tall * 0.4, q.y);
  col *= mix(1.0, 0.72, smoothstep(0.75, 0.15, face));
  return over(out, col, 1.0 - smoothstep(-px, px, d));
}
`;

const ROOM = /* wgsl */ `
struct Uniforms { shelf: f32 }
${COMMON}
fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let lamp = vec2f(nsh.size.x * 0.5 - 150.0, uniforms.shelf * 0.36);
  let r = length((p - lamp) / vec2f(440.0, 380.0));
  let pool = exp(-r * r * 0.9);
  var c = vec3f(0.092, 0.095, 0.108) * (0.52 + 1.05 * pool) + vec3f(0.018, 0.012, 0.004) * pool;
  c *= 1.0 + (cloud(p * 0.035) - 0.5) * 0.05;
  let y = p.y - uniforms.shelf;
  // Off the wall just above the board the light goes.
  c *= 1.0 - 0.26 * exp(-max(-y, 0.0) / 26.0);
  if (y > 0.0) {
    let edge = smoothstep(17.0, 17.8, y);
    let grain = cloud(vec2f(p.x * 0.012, p.y * mix(0.55, 0.30, edge)) + vec2f(4.0, 11.0)) - 0.5;
    let wood = vec3f(0.315, 0.205, 0.135) * (1.0 + grain * 0.42);
    let glow = 0.30 + 0.95 * exp(-pow((p.x - lamp.x - 60.0) / 460.0, 2.0));
    c = wood * glow * mix(0.92, 0.52, edge);
    c += WARM * 0.05 * exp(-pow((y - 17.6) / 0.8, 2.0)) * glow;
    c *= mix(1.0, 0.10, smoothstep(33.0, 34.0, y));
    c = mix(c, vec3f(0.045, 0.047, 0.055), smoothstep(33.0, 34.0, y));
  }
  return vec4f(c + (hash2(floor(p * nsh.scale)).x - 0.5) * 0.006, 1.0);
}
`;

/** A jar of red lentils with a wooden lid. */
const JAR = /* wgsl */ `
struct Uniforms { k: f32, foot: f32 }
${COMMON}
const R = 112.0;
fn wide_at(y: f32) -> f32 {
  let low = max(15.0 - y, 0.0);
  let base = R - 15.0 + sqrt(max(225.0 - low * low, 0.0));
  return mix(base, 90.0, smoothstep(232.0, 268.0, y));
}
/// The seed that lies on top at this point: how round it is there, how it leans to the lamp, and which it is.
fn lentils(u: vec2f) -> vec4f {
  let g = u / 7.0;
  let i = floor(g);
  var top = -1.0;
  var out = vec4f(0.0);
  for (var y = -1; y <= 1; y++) {
    for (var x = -1; x <= 1; x++) {
      let c = i + vec2f(f32(x), f32(y));
      let h = hash2(c + vec2f(51.0, 17.0));
      let k = hash2(c + vec2f(3.0, 90.0));
      let v = (g - c - 0.2 - h * 0.6) / 0.72;
      let a = k.x * 3.14;
      let w = vec2f(v.x * cos(a) + v.y * sin(a), (v.y * cos(a) - v.x * sin(a)) * (1.0 + 0.7 * k.y));
      let d = dot(w, w);
      if (d < 1.0) {
        let dome = sqrt(1.0 - d);
        let z = k.y + 0.7 * dome;
        if (z > top) { top = z; out = vec4f(dome, dot(v, vec2f(-0.45, 0.70)), k.x, min(z, 1.0)); }
      }
    }
  }
  return out;
}
fn shade(uv: vec2f) -> vec4f {
  let p = vec2f(uv.x * nsh.size.x - nsh.size.x * 0.5, uniforms.foot - uv.y * nsh.size.y) / uniforms.k;
  let px = 0.7 / (nsh.scale * uniforms.k);
  let under = vec2f((p.x - 10.0) / 116.0, (p.y + 3.0) / 9.0);
  var out = vec4f(0.0, 0.0, 0.0, 0.66 * exp(-pow(dot(under, under), 1.3)));
  let r = wide_at(p.y);
  let nx = clamp(p.x / r, -1.0, 1.0);
  let nz = sqrt(max(1.0 - nx * nx, 0.0));
  let n = vec3f(nx, 0.0, nz);
  let light = max(dot(n, normalize(vec3f(LAMP.x, 0.0, LAMP.z))), 0.0);
  let body = max(abs(p.x) - r, max(-p.y, p.y - 270.0));
  if (body < px) {
    // What is behind the glass.
    var c = vec3f(0.075, 0.080, 0.090) * (0.7 + 0.6 * light);
    var a = 0.62;
    let inner = r - 5.5;
    let level = 206.0 + (noise(vec2f(p.x * 0.05, 1.0)) - 0.5) * 7.0;
    let ix = p.x / inner;
    if (abs(ix) < 1.0 && p.y > 8.0) {
      let round_ = asin(ix);
      let rim = 7.0 * sqrt(1.0 - ix * ix);
      let inz = cos(round_);
      let into = max(dot(vec3f(ix, 0.0, inz), normalize(vec3f(LAMP.x, 0.0, LAMP.z))), 0.0);
      if (p.y < level + rim) {
        let top = smoothstep(level - 1.0, level + 1.0, p.y);
        let s = lentils(vec2f(round_ * inner, p.y * mix(1.0, 3.4, top)));
        var seed = mix(vec3f(0.78, 0.35, 0.17), vec3f(0.90, 0.49, 0.25), s.z);
        seed *= (0.34 + 0.66 * smoothstep(0.0, 0.55, s.x)) * (0.90 + 0.28 * s.y) * (0.42 + 0.58 * s.w);
        c = seed * (0.20 + 0.86 * into + 0.10 * top);
        c *= 1.0 - 0.32 * smoothstep(60.0, 0.0, p.y);
        a = 1.0;
      }
    }
    // The glass: thick at its edge and foot, and the lamp in it twice.
    let edge = pow(1.0 - nz, 2.6);
    c = mix(c, vec3f(0.42, 0.46, 0.46) * (0.35 + 0.75 * light), edge * 0.72);
    c = mix(c, vec3f(0.34, 0.38, 0.38), 0.50 * smoothstep(9.0, 5.0, p.y));
    c += WARM * 0.16 * exp(-pow((p.y - 6.5) / 1.6, 2.0)) * nz;
    let tall = smoothstep(18.0, 40.0, p.y) * smoothstep(252.0, 226.0, p.y);
    let strip = smoothstep(0.050, 0.030, abs(nx + 0.70)) * tall;
    let strip2 = smoothstep(0.018, 0.006, abs(nx - 0.84)) * tall;
    let sheen = exp(-pow((nx + 0.52) / 0.26, 2.0)) * tall;
    c += WARM * (0.34 * strip + 0.16 * strip2 + 0.045 * sheen);
    let shoulder = exp(-pow((p.y - 249.0 - 5.0 * nz) / 4.0, 2.0));
    c += WARM * 0.15 * shoulder * light;
    a = max(a, max(edge, 0.7 * (strip + shoulder * 0.4)));
    out = over(out, c, min(a, 1.0) * (1.0 - smoothstep(-px, px, body)));
  }
  // The lid, turned from beech, on its ring.
  let ring = boxed(p - vec2f(0.0, 269.0), vec2f(91.0, 4.0), 3.0);
  out = over(out, vec3f(0.62, 0.62, 0.60) * (0.25 + 0.75 * light), 1.0 - smoothstep(-px, px, ring));
  let lid = boxed(p - vec2f(0.0, 291.0), vec2f(98.0, 19.0), 6.0);
  if (lid < px) {
    let lx = clamp(p.x / 98.0, -1.0, 1.0);
    let lz = sqrt(max(1.0 - lx * lx, 0.02));
    let lit = max(dot(normalize(vec3f(lx, 0.0, lz)), normalize(vec3f(LAMP.x, 0.0, LAMP.z))), 0.0);
    let grain = cloud(vec2f(asin(lx) * 98.0 * 0.030, p.y * 0.62)) - 0.5;
    var c = vec3f(0.735, 0.565, 0.385) * (1.0 + grain * 0.24) * (0.22 + 0.90 * lit);
    c += WARM * 0.13 * smoothstep(-5.0, -1.0, lid) * smoothstep(300.0, 309.0, p.y) * lit;
    c *= 1.0 - 0.35 * smoothstep(-6.0, 0.0, lid) * smoothstep(284.0, 273.0, p.y);
    out = over(out, c, 1.0 - smoothstep(-px, px, lid));
  }
  return out;
}
`;

/** A lidded box of brown card. */
const CARTON = /* wgsl */ `
struct Uniforms { k: f32, foot: f32 }
${COMMON}
fn card(p: vec2f, seed: f32) -> vec3f {
  let fibre = noise(vec2f(p.x * 0.16, p.y * 1.9) + vec2f(seed)) * 0.5 + noise(p * vec2f(0.9, 2.6) + vec2f(seed * 3.0)) * 0.5 - 0.5;
  let flute = sin(p.x * 1.05) * 0.010;
  let blot = cloud(p * 0.030 + vec2f(seed)) - 0.5;
  return vec3f(0.640, 0.485, 0.330) * (1.0 + fibre * 0.15 + blot * 0.10 + flute);
}
fn shade(uv: vec2f) -> vec4f {
  let p = vec2f(uv.x * nsh.size.x - nsh.size.x * 0.5, uniforms.foot - uv.y * nsh.size.y) / uniforms.k;
  let px = 0.7 / (nsh.scale * uniforms.k);
  let under = vec2f((p.x - 8.0) / 139.0, (p.y + 2.0) / 8.0);
  var out = vec4f(0.0, 0.0, 0.0, 0.68 * exp(-pow(dot(under, under), 1.6)));
  let falls = 0.98 - 0.26 * smoothstep(-140.0, 150.0, p.x) - 0.10 * smoothstep(190.0, 0.0, p.y);
  let body = boxed(p - vec2f(0.0, 92.0), vec2f(134.0, 92.0), 2.5);
  if (body < px) {
    var c = card(p, 5.0) * falls;
    // In the shade of the lid.
    c *= 1.0 - 0.52 * exp(-max(146.0 - p.y, 0.0) / 6.5);
    c *= 1.0 - 0.18 * smoothstep(-5.0, 0.0, body);
    c += WARM * 0.07 * exp(-pow((p.x + 132.6) / 0.9, 2.0));
    out = over(out, c, 1.0 - smoothstep(-px, px, body));
  }
  let lid = boxed(p - vec2f(0.0, 170.0), vec2f(139.0, 24.0), 3.0);
  if (lid < px) {
    var c = card(p + vec2f(300.0, 40.0), 21.0) * falls * 1.06;
    c += WARM * 0.15 * smoothstep(190.5, 193.0, p.y);
    c *= 1.0 - 0.30 * smoothstep(150.0, 146.5, p.y);
    c += WARM * 0.06 * exp(-pow((p.x + 137.6) / 0.9, 2.0));
    out = over(out, c, 1.0 - smoothstep(-px, px, lid));
  }
  return out;
}
`;

/** A charger with its cable coiled behind it. */
const CHARGER = /* wgsl */ `
struct Uniforms { k: f32, foot: f32 }
${COMMON}
fn shade(uv: vec2f) -> vec4f {
  let p = vec2f(uv.x * nsh.size.x - nsh.size.x * 0.5, uniforms.foot - uv.y * nsh.size.y) / uniforms.k;
  let px = 0.7 / (nsh.scale * uniforms.k);
  let under = vec2f((p.x - 8.0) / 127.0, (p.y + 2.0) / 8.0);
  var out = vec4f(0.0, 0.0, 0.0, 0.66 * exp(-pow(dot(under, under), 1.5)));
  let ink = vec3f(0.66, 0.655, 0.635);
  // Turns of cable, each lying a little off the last.
  for (var i = 0; i < 5; i++) {
    let h = hash2(vec2f(f32(i), 4.0));
    let v = p - vec2f(6.0 + (h.x - 0.5) * 16.0, 96.0 + (h.y - 0.5) * 9.0);
    let r = 82.0 + f32((i * 3) % 5) * 5.2;
    let across = length(v) - r;
    let d = abs(across) - 4.6;
    if (d < 5.0 && p.y > 0.0) {
      out = over(out, vec3f(0.0), 0.32 * (1.0 - smoothstep(-1.0, 5.0, d)));
      let t = clamp(across / 4.6, -1.0, 1.0);
      let n = vec3f(vec2f(v.x, -v.y) / length(v) * t, sqrt(max(1.0 - t * t, 0.0)));
      let light = max(dot(n, LAMP), 0.0);
      let c = ink * 0.80 * (0.16 + 0.86 * light) + WARM * 0.10 * pow(light, 16.0);
      out = over(out, c, 1.0 - smoothstep(-px, px, d));
    }
  }
  // A strap holds them.
  let strap = boxed(p - vec2f(4.0, 190.0), vec2f(13.0, 18.0), 4.0);
  if (strap < px) {
    let weave = noise(p * vec2f(1.4, 2.4)) - 0.5;
    let c = vec3f(0.17, 0.175, 0.19) * (1.0 + weave * 0.35) * (0.55 + 0.7 * smoothstep(170.0, 206.0, p.y));
    out = over(out, c, 1.0 - smoothstep(-px, px, strap));
  }
  let v = p - vec2f(0.0, 64.0);
  let half = vec2f(124.0, 64.0);
  let d = boxed(v, half, 20.0);
  out = over(out, vec3f(0.0), 0.42 * (1.0 - smoothstep(-2.0, 12.0, boxed(v - vec2f(3.0, -1.0), half, 22.0))) * smoothstep(0.0, 6.0, p.y));
  if (d < px) {
    let e = 0.6;
    let g = vec2f(boxed(v + vec2f(e, 0.0), half, 20.0) - boxed(v - vec2f(e, 0.0), half, 20.0), boxed(v + vec2f(0.0, e), half, 20.0) - boxed(v - vec2f(0.0, e), half, 20.0)) / (2.0 * e);
    let t = smoothstep(-13.0, 0.0, d);
    let n = normalize(vec3f(vec2f(g.x, -g.y) * t * t * 1.5, 1.0));
    let light = max(dot(n, LAMP), 0.0);
    let grain = noise(p * 2.6) - 0.5;
    var c = vec3f(0.80, 0.795, 0.775) * (0.24 + 0.92 * light) * (1.0 + grain * 0.035);
    c *= 1.0 - 0.16 * smoothstep(-60.0, 130.0, v.x);
    c += WARM * 0.12 * pow(max(dot(n, normalize(LAMP + vec3f(0.0, 0.0, 1.0))), 0.0), 40.0);
    let lamp_ = length(p - vec2f(104.0, 108.0)) - 2.0;
    c = mix(c, vec3f(0.36, 0.40, 0.38), 1.0 - smoothstep(-px, px, lamp_));
    out = over(out, c, 1.0 - smoothstep(-px, px, d));
  }
  return out;
}
`;

/** The machine: a dark case with the wheel that picks the letter and the mouth the tape comes out of. */
const MACHINE = /* wgsl */ `
struct Uniforms { mouth: vec2f, tall: f32, wheel: f32 }
${COMMON}
fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size - uniforms.mouth;
  let px = 0.7 / nsh.scale;
  let half = vec2f(82.0, 47.0);
  let v = p - vec2f(half.x - 2.0, 0.0);
  var out = vec4f(0.0, 0.0, 0.0, 0.50 * (1.0 - smoothstep(-6.0, 22.0, boxed(v - vec2f(6.0, 12.0), half, 26.0))));
  let d = boxed(v, half, 20.0);
  if (d < px) {
    let e = 0.6;
    let g = vec2f(boxed(v + vec2f(e, 0.0), half, 20.0) - boxed(v - vec2f(e, 0.0), half, 20.0), boxed(v + vec2f(0.0, e), half, 20.0) - boxed(v - vec2f(0.0, e), half, 20.0)) / (2.0 * e);
    let t = smoothstep(-11.0, 0.0, d);
    var n = normalize(vec3f(g * t * t * 1.4, 1.0));
    let grain = noise(p * 2.4) - 0.5;
    var ink = vec3f(0.235, 0.242, 0.262);
    let w = v - vec2f(2.0, 0.0);
    let r = length(w);
    // The wheel: a dished disc with a notch for every letter.
    let on = 1.0 - smoothstep(-px, px, r - 34.0);
    let a = atan2(w.y, w.x) - uniforms.wheel;
    let turn = fract(a / 6.28318 * 27.0 + 0.5) - 0.5;
    if (r < 36.0) {
      let bevel = smoothstep(29.0, 34.0, r) - smoothstep(26.0, 22.0, r) * smoothstep(18.0, 22.0, r) * 0.6;
      n = normalize(vec3f(w / max(r, 1.0) * bevel * 0.9, 1.0));
      ink = mix(ink, vec3f(0.30, 0.31, 0.335), on);
    }
    let light = max(dot(n, LAMP), 0.0);
    var c = ink * (0.30 + 0.95 * light) * (1.0 + grain * 0.05) + WARM * 0.05 * pow(max(dot(n, normalize(LAMP + vec3f(0.0, 0.0, 1.0))), 0.0), 24.0);
    c *= 1.0 - 0.42 * (smoothstep(33.0, 34.6, r) - smoothstep(34.6, 38.0, r));
    let tick = (1.0 - smoothstep(0.055, 0.055 + 0.9 * px, abs(turn) * r * 0.2327 / 27.0 * 6.0)) * smoothstep(25.5, 26.5, r) * smoothstep(31.5, 30.5, r);
    let first = 1.0 - smoothstep(0.10, 0.13, abs(atan2(sin(a), cos(a))));
    c = mix(c, mix(vec3f(0.55, 0.56, 0.58), vec3f(0.93, 0.62, 0.30), first), tick * 0.85 * on);
    // The mark the wheel turns to, on the side of the mouth.
    let mark = boxed(v - vec2f(-38.0, 0.0), vec2f(2.6, 0.9), 0.9);
    c = mix(c, vec3f(0.80, 0.80, 0.80), (1.0 - smoothstep(-px, px, mark)) * 0.9);
    // The mouth and its steel cutter.
    let slot = boxed(p - vec2f(4.0, 0.0), vec2f(8.0, uniforms.tall * 0.5 + 3.0), 2.0);
    c = mix(c, vec3f(0.035, 0.036, 0.042), 1.0 - smoothstep(-px, px, slot));
    let blade = boxed(p - vec2f(9.0, 0.0), vec2f(1.5, uniforms.tall * 0.5 + 2.0), 0.6);
    c = mix(c, vec3f(0.62, 0.63, 0.65) * (0.7 + 0.5 * smoothstep(20.0, -20.0, p.y)), 1.0 - smoothstep(-px, px, blade));
    out = over(out, c, 1.0 - smoothstep(-px, px, d));
  }
  return out;
}
`;

// ---- The letters of the dies ------------------------------------------------------

/** Single strokes on a field 8 wide and 12 tall, as an embosser's letters are cut. */
const O = "M4 0 C6.2 0 8 1.8 8 4 L8 8 C8 10.2 6.2 12 4 12 C1.8 12 0 10.2 0 8 L0 4 C0 1.8 1.8 0 4 0";
const P = "M0 12 L0 0 L4.6 0 C6.5 0 8 1.5 8 3.4 C8 5.3 6.5 6.8 4.6 6.8 L0 6.8";
const DIES: Record<string, string> = {
  A: "M0 12 L4 0 L8 12 M1.4 8 L6.6 8",
  B: "M0 0 L0 12 L4.8 12 C6.6 12 8 10.6 8 8.9 C8 7.2 6.6 5.8 4.8 5.8 L0 5.8 M4.6 5.8 C6.2 5.8 7.4 4.5 7.4 2.9 C7.4 1.3 6.2 0 4.6 0 L0 0",
  C: "M8 3 C7.6 1.2 6 0 4.1 0 C1.8 0 0 1.8 0 4 L0 8 C0 10.2 1.8 12 4.1 12 C6 12 7.6 10.8 8 9",
  D: "M0 0 L0 12 L3.6 12 C6 12 8 10 8 7.6 L8 4.4 C8 2 6 0 3.6 0 L0 0",
  E: "M7.4 0 L0.4 0 L0.4 12 L7.4 12 M0.4 5.8 L6.2 5.8",
  F: "M7.4 0 L0.4 0 L0.4 12 M0.4 5.8 L6.2 5.8",
  G: "M8 3 C7.6 1.2 6 0 4.1 0 C1.8 0 0 1.8 0 4 L0 8 C0 10.2 1.8 12 4 12 C6.2 12 8 10.3 8 8 L8 6.6 L4.6 6.6",
  H: "M0 0 L0 12 M8 0 L8 12 M0 5.8 L8 5.8",
  I: "M4 0 L4 12",
  J: "M6.6 0 L6.6 8.6 C6.6 10.6 5.2 12 3.4 12 C1.6 12 0.4 10.8 0.2 9",
  K: "M0.2 0 L0.2 12 M7.6 0 L0.2 7.4 M2.9 4.8 L8 12",
  L: "M0.8 0 L0.8 12 L7.4 12",
  M: "M0 12 L0 0 L4 7 L8 0 L8 12",
  N: "M0 12 L0 0 L8 12 L8 0",
  O,
  P,
  Q: `${O} M5 8.8 L8.3 12.5`,
  R: `${P} M4.2 6.8 L8 12`,
  S: "M7.6 2.7 C7.1 1 5.7 0 4 0 C1.9 0 0.4 1.3 0.4 3 C0.4 7 7.8 4.9 7.8 9 C7.8 10.8 6.1 12 4 12 C2 12 0.5 10.9 0 9.1",
  T: "M0 0 L8 0 M4 0 L4 12",
  U: "M0 0 L0 8 C0 10.2 1.8 12 4 12 C6.2 12 8 10.2 8 8 L8 0",
  V: "M0 0 L4 12 L8 0",
  W: "M-0.9 0 L1.9 12 L4 4.4 L6.1 12 L8.9 0",
  X: "M0.2 0 L7.8 12 M7.8 0 L0.2 12",
  Y: "M0 0 L4 6 L8 0 M4 6 L4 12",
  Z: "M0.2 0 L7.8 0 L0.2 12 L7.8 12",
  0: O,
  1: "M1.6 2.6 L4.6 0 L4.6 12",
  2: "M0.3 3.2 C0.5 1.3 2 0 4 0 C6.2 0 7.7 1.4 7.7 3.4 C7.7 6.4 0.2 8 0.2 12 L7.8 12",
  3: "M0.4 2.6 C0.9 1 2.3 0 4 0 C6 0 7.4 1.2 7.4 2.9 C7.4 4.6 6.1 5.7 4 5.7 L3.2 5.7 M4 5.7 C6.3 5.7 7.8 7 7.8 8.9 C7.8 10.8 6.2 12 4 12 C2.1 12 0.6 11 0.1 9.3",
  4: "M6 12 L6 0 L0 8.4 L8 8.4",
  5: "M7 0 L1.2 0 L0.6 5.6 C1.5 4.8 2.6 4.4 3.8 4.4 C6.2 4.4 7.8 6 7.8 8.2 C7.8 10.4 6.1 12 3.9 12 C2 12 0.6 11 0.1 9.4",
  6: "M7.2 2.2 C6.6 0.8 5.5 0 4.1 0 C1.6 0 0 2.4 0 6.4 L0 8.2 C0 10.4 1.8 12 4 12 C6.2 12 8 10.5 8 8.3 C8 6.1 6.2 4.6 4 4.6 C1.8 4.6 0 5.9 0 8.1",
  7: "M0.2 0 L7.8 0 L3 12",
  8: "M4 5.6 C2 5.6 0.7 4.4 0.7 2.8 C0.7 1.2 2 0 4 0 C6 0 7.3 1.2 7.3 2.8 C7.3 4.4 6 5.6 4 5.6 C1.7 5.6 0 7 0 8.8 C0 10.7 1.7 12 4 12 C6.3 12 8 10.7 8 8.8 C8 7 6.3 5.6 4 5.6",
  9: "M0.8 9.8 C1.4 11.2 2.5 12 3.9 12 C6.4 12 8 9.6 8 5.6 L8 3.8 C8 1.6 6.2 0 4 0 C1.8 0 0 1.5 0 3.7 C0 5.9 1.8 7.4 4 7.4 C6.2 7.4 8 6.1 8 3.9",
  "&": "M8 12 L1.6 3.9 C0.4 2.2 1.4 0 3.4 0 C5.3 0 6.2 1.9 5 3.4 C4 4.6 0 5.6 0 8.8 C0 10.8 1.5 12 3.4 12 C5.6 12 7.2 10.2 7.8 7.4",
  "-": "M1.4 6.4 L6.6 6.4",
  "+": "M0.8 6.4 L7.2 6.4 M4 3.2 L4 9.6",
  ".": "M4 11.9 L4 12",
  ",": "M4.4 11.6 L3.4 13.8",
  "/": "M0.8 12.6 L7.2 -0.6",
  "'": "M4 0 L4 2.8",
  "!": "M4 0 L4 8 M4 11.9 L4 12",
  "?": "M0.3 3 C0.6 1.2 2 0 4 0 C6.2 0 7.6 1.3 7.6 3.1 C7.6 5.6 4 5.8 4 8.2 M4 11.9 L4 12",
};

const run = (path: string, cx: CanvasRenderingContext2D) => {
  for (const [, kind, rest] of path.matchAll(/([MLC])([^MLC]*)/g)) {
    const n = rest.trim().split(/\s+/).map(Number);
    if (kind === "M") cx.moveTo(n[0], n[1]);
    else if (kind === "L") cx.lineTo(n[0], n[1]);
    else cx.bezierCurveTo(n[0], n[1], n[2], n[3], n[4], n[5]);
  }
};

/** The word in white, a letter to a step: what the tape's shader takes as its relief. */
function drawWord(cx: CanvasRenderingContext2D, label: Label, left: number, middle: number, m: Measure) {
  const unit = (m.tall * 0.50) / 12;
  cx.strokeStyle = "#ffffff";
  cx.fillStyle = "#ffffff";
  cx.lineCap = "round";
  cx.lineJoin = "round";
  [...label.text.toUpperCase()].forEach((letter, i) => {
    const at = left + m.lead + (i + 0.5) * m.pitch;
    const die = DIES[letter];
    if (die) {
      cx.save();
      cx.translate(at - 4 * unit * 0.94, middle - 6 * unit);
      cx.scale(unit * 0.94, unit);
      cx.lineWidth = 1.95;
      cx.beginPath();
      run(die, cx);
      cx.stroke();
      cx.restore();
      return;
    }
    // Letters there is no die for come from the system's font.
    cx.font = `700 ${m.tall * 0.62}px sans-serif`;
    cx.textAlign = "center";
    cx.textBaseline = "middle";
    cx.fillText(letter, at, middle);
  });
}

// ---- Labels -----------------------------------------------------------------------

const TINTS = [
  { name: "Brick", ink: "#a5342a" },
  { name: "Navy", ink: "#23457f" },
  { name: "Forest", ink: "#22603f" },
  { name: "Black", ink: "#26272b" },
  { name: "Plum", ink: "#6a3560" },
];
/** Tape widths in millimetres, and what a millimetre is on the screen. */
const SIZES = [6, 9, 12];
const MM = 3.5;
interface Label {
  text: string;
  tint: number;
  size: number;
}
interface Made extends Label {
  id: number;
}
interface Measure {
  tall: number;
  pitch: number;
  lead: number;
}

const measure = (size: number, scale = 1): Measure => {
  const tall = size * MM * scale;
  return { tall, pitch: tall * 0.60, lead: tall * 0.42 };
};
const lengthOf = (label: Label, scale = 1) => {
  const m = measure(label.size, scale);
  return m.lead * 2 + [...label.text].length * m.pitch;
};
/** How many letters of this size a strip of this length holds. */
const fits = (size: number, longest: number) => Math.floor((longest - measure(size).lead * 2) / measure(size).pitch);
const letters = (text: string) => [...text].length;

/** Room round the tape for its shadow and its slant. */
const PAD = 30;

interface TapeProps {
  label: Label;
  width: number;
  scale?: number;
  count: AnimatedNode | number;
  curl?: AnimatedNode | number;
  lift?: AnimatedNode | number;
  spin?: AnimatedNode | number;
  zoom?: AnimatedNode | number;
  turn?: AnimatedNode | number;
  torn?: AnimatedNode | number;
  seed?: number;
}

/** A strip of tape, its right end `PAD` from the right of its box. */
function Tape(props: TapeProps) {
  const m = () => measure(props.label.size, props.scale);
  const box = () => ({ width: props.width, height: Math.ceil(SIZES[2] * MM * (props.scale ?? 1)) + PAD * 2 });
  return (
    <ShaderEffect
      source={TAPE}
      uniforms={{
        tint: TINTS[props.label.tint].ink,
        ...m(),
        count: props.count,
        right: props.width - PAD,
        curl: props.curl ?? 0,
        lift: props.lift ?? 0,
        spin: props.spin ?? 0,
        zoom: props.zoom ?? 1,
        turn: props.turn ?? 0,
        torn: props.torn ?? 1,
        seed: props.seed ?? 0,
      }}
      style={{ pointerEvents: "none", ...box() }}
    >
      <Canvas draw={(cx, { height }) => drawWord(cx, props.label, PAD, height / 2, m())} style={box()} />
    </ShaderEffect>
  );
}

/** A label that has been made: as long as its word. */
function Sticker(props: { label: Label; scale?: number; curl?: number; spin?: number; seed?: number }) {
  return (
    <Tape
      label={props.label}
      width={Math.ceil(lengthOf(props.label, props.scale)) + PAD * 2}
      scale={props.scale}
      count={[...props.label.text].length}
      curl={props.curl}
      spin={props.spin}
      seed={props.seed}
    />
  );
}

// ---- The machine's strip ------------------------------------------------------------

const DIAL = [..."ABCDEFGHIJKLMNOPQRSTUVWXYZ"];
/** Where the strip gives, in points of pull. */
const GIVES = 34;
const HOME = { stiffness: 420, damping: 38 };
const FLY = { stiffness: 210, damping: 27 };
/** How the strip follows the finger: it resists until it gives, then is under it again. */
const hang = (pull: number) => (pull < 0 ? pull * 0.15 : pull < 28 ? pull * 0.42 : pull < 64 ? 11.76 + ((pull - 28) * 52.24) / 36 : pull);
const HANG = { inputRange: [-100, 0, 28, 64, 164], outputRange: [-15, 0, 11.76, 64, 164] };

function createStrip() {
  const v = () => createAnimatedValue(0);
  return {
    label: signal<Label>({ text: "", tint: 0, size: 9 }),
    count: v(),
    pullX: v(),
    pullY: v(),
    free: v(),
    restX: v(),
    restY: v(),
    zoom: createAnimatedValue(1),
    curl: v(),
    lift: v(),
  };
}
type Strip = ReturnType<typeof createStrip>;

/** A strip where it hangs, or on its way to the thing it goes onto. */
function StripView(props: { strip: Strip; idle: boolean; loose: boolean; left: number; top: number; longest: number; seed: number }) {
  const { strip } = props;
  const lean = () => Math.min(0.15, 11.76 / Math.max(lengthOf(strip.label()) / 2, 40));
  return (
    <View
      accessibilityElementsHidden
      importantForAccessibility="no-hide-descendants"
      style={{
        position: "absolute",
        pointerEvents: "none",
        zIndex: props.loose ? 2 : 1,
        opacity: props.idle ? 0 : 1,
        left: props.left - PAD,
        top: props.top - (SIZES[2] * MM) / 2 - PAD,
        transform: [
          { translateX: strip.pullX.mul(strip.free).add(strip.restX) },
          { translateY: strip.pullY.interpolate(HANG).add(strip.restY) },
        ],
      }}
    >
      <Tape
        label={strip.label()}
        width={props.longest + PAD * 2}
        count={strip.count}
        curl={strip.curl}
        zoom={strip.zoom}
        lift={strip.pullY.interpolate({ inputRange: [0, GIVES], outputRange: [0, 0.7], extrapolate: "clamp" }).add(strip.lift)}
        spin={strip.pullY
          .interpolate({ inputRange: [0, 28], outputRange: [0, -lean()], extrapolate: "clamp" })
          .mul(strip.free.mul(-1).add(1))}
        seed={props.seed}
      />
    </View>
  );
}

// ---- The things on the shelf ----------------------------------------------------------

/** `at` is where a label goes, above the foot; `round` the radius it is bent to. */
const THINGS = [
  { name: "Jar", source: JAR, at: 122, round: 112 },
  { name: "Box", source: CARTON, at: 74, round: 0 },
  { name: "Charger", source: CHARGER, at: 62, round: 0 },
];
const THING = 330;

// ---- The screen -------------------------------------------------------------------------

const INK = "#f4f5f7";
const QUIET = "#a9afba";
/** The keyboard's focus: close to the control, and light enough for a dark ground. */
const FOCUS = { outlineWidth: 2, outlineStyle: "solid", outlineColor: "#8fc1ff", outlineOffset: 2 } as const;
const quick = { transitionProperty: "background-color, border-color, scale, opacity", transitionDuration: 120 } as const;

interface Stage {
  width: number;
  height: number;
}

function Screen(props: { stage: Stage }) {
  const still = reduceMotion();
  const wide = () => props.stage.width >= 900;
  /** Under the shelf there is always room for the controls; a low window scrolls. */
  const shelf = () => Math.min(500, Math.max(320, props.stage.height - 372 - safeArea().top));
  const k = () => Math.min(0.92, (shelf() - 190) / 312);
  const stuck = () => (0.68 * k()) / 0.92;
  const mouth = () => Math.round(Math.min(props.stage.width - 60, props.stage.width / 2 + 140));
  const longest = () => Math.min(296, mouth() - 18);
  const tapeY = 132;

  const text = signal("Red lentils");
  const tint = signal(0);
  const size = signal(9);
  const chosen = signal(0);
  const sheet = signal<Made[]>([{ id: 1, text: "Winter hats", tint: 1, size: 9 }]);
  const onThings = signal<(Made | undefined)[]>([undefined, sheet()[0], undefined]);
  const history = signal<{ made: Made; thing: number; before?: Made }[]>([]);
  const said = signal("");
  const learned = signal(false);
  const held = signal(false);
  let ids = 1;

  const strips = [createStrip(), createStrip()];
  const now = signal(0);
  /** The strip on its way to a thing, or just there. */
  const flown = signal(-1);
  const wheel = createAnimatedValue(0);
  let turned = 0;
  let pace = 120;
  let flight: { strip: Strip; land: () => void } | undefined;
  let landing: ReturnType<typeof setTimeout> | undefined;
  let gone: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => (clearTimeout(landing), clearTimeout(gone)));
  let field: InputRef | undefined;
  let tape: ViewRef | undefined;
  let takeOff: ViewRef | undefined;
  let grip = 0;

  const slide = createAnimatedValue(0);
  const spread = () => 300 * k();
  const slid = () => (wide() ? 0 : -chosen() * spread());
  effect(() => {
    const to = slid();
    untracked(() => (still ? slide.set(to) : slide.timing(to, { duration: 280, easing: Easing.bezier(0.22, 1, 0.36, 1) })));
  });
  const thingX = (i: number) => props.stage.width / 2 + (wide() ? i - 1 : i) * spread();

  // What is typed goes into the strip, a letter at a time.
  effect(() => {
    const label = { text: text(), tint: tint(), size: size() };
    untracked(() => {
      const strip = strips[now()];
      const count = letters(label.text);
      strip.label.set(label);
      if (still) strip.count.set(count);
      else strip.count.timing(count, { duration: pace, easing: Easing.linear });
      pace = 120;
      const letter = DIAL.indexOf(label.text.slice(-1).toUpperCase());
      if (letter < 0 || still) return;
      const step = ((letter - turned) % 27 + 27) % 27;
      turned += step > 13 ? step - 27 : step;
      wheel.timing((-turned / 27) * Math.PI * 2, { duration: 110, easing: Easing.out(Easing.quad) });
    });
  });

  const rest = (strip: Strip) => {
    for (const value of [strip.count, strip.pullX, strip.pullY, strip.free, strip.restX, strip.restY, strip.curl, strip.lift]) value.set(0);
    strip.zoom.set(1);
  };
  /** Where a strip lies on a thing, from where it hangs in the machine. */
  const place = (label: Label, thing: number) => {
    const s = stuck();
    const { at, round } = THINGS[thing];
    return {
      x: thingX(thing) + slid() - (mouth() - lengthOf(label) / 2),
      y: shelf() - at * k() - tapeY,
      zoom: s,
      curl: round ? s / (round * k()) : 0,
    };
  };

  const stick = (from?: { x: number; y: number; speedX: number; speedY: number }) => {
    const word = text().trim();
    if (!word) return;
    flight?.land();
    const thing = chosen();
    const made: Made = { id: ++ids, text: word, tint: tint(), size: size() };
    const strip = strips[now()];
    const landed = () => {
      onThings.set(onThings().map((was, i) => (i === thing ? made : was)));
    };
    history.set([...history(), { made, thing, before: onThings()[thing] }].slice(-20));
    sheet.set([made, ...sheet()].slice(0, 12));
    said.set(`On the ${THINGS[thing].name.toLowerCase()}`);
    learned.set(true);
    held.set(false);
    if (still) {
      rest(strip);
      text.set("");
      landed();
      return;
    }
    strip.label.set(made);
    strip.count.set(letters(word));
    const x = from?.x ?? 0;
    const y = from?.y ?? 0;
    strip.pullX.set(0);
    strip.pullY.set(0);
    strip.free.set(1);
    strip.restX.set(x);
    strip.restY.set(y);
    strip.lift.set(0.7);
    flown.set(now());
    now.set(1 - now());
    rest(strips[now()]);
    // The next bit of tape is fed out behind it.
    strips[now()].count.set(-1);
    text.set("");

    const to = place(made, thing);
    const down = !from;
    let over = false;
    const mine = setTimeout(() => land(), 460);
    landing = mine;
    const land = () => {
      if (over) return;
      over = true;
      clearTimeout(mine);
      flight = undefined;
      landed();
      // The label on the thing is drawn before the strip over it goes.
      gone = setTimeout(() => !flight && flown.set(-1), 60);
    };
    flight = { strip, land };
    strip.restX.spring(to.x, { ...FLY, velocity: from?.speedX ?? 0 });
    strip.restY.spring(to.y, { ...FLY, velocity: from?.speedY ?? 0 });
    strip.zoom.spring(to.zoom, FLY);
    const wait = down ? 190 : 150;
    const middle = wait / (wait + 200);
    strip.lift.keyframes([0.7, { value: 1, offset: middle }, 0], { duration: wait + 200, easing: Easing.out(Easing.quad) });
    strip.curl.timing(to.curl, { delay: wait, duration: 200, easing: Easing.out(Easing.quad) });
  };

  const undo = () => {
    flight?.land();
    const last = history()[history().length - 1];
    if (!last) return;
    history.set(history().slice(0, -1));
    onThings.set(onThings().map((was, i) => (i === last.thing ? last.before : was)));
    sheet.set(sheet().filter((made) => made.id !== last.made.id));
    said.set(`${last.made.text} taken off`);
    if (text().trim()) return;
    chosen.set(last.thing);
    // Back the way it came, into the machine.
    const strip = strips[now()];
    const at = place(last.made, last.thing);
    pace = 0;
    tint.set(last.made.tint);
    size.set(last.made.size);
    pace = 0;
    text.set(last.made.text);
    strip.count.set(letters(last.made.text));
    if (still) return;
    strip.restX.set(at.x);
    strip.restY.set(at.y);
    strip.zoom.set(at.zoom);
    strip.curl.set(at.curl);
    strip.lift.keyframes([0, { value: 0.8, offset: 0.35 }, 0], { duration: 340 });
    strip.curl.timing(0, { duration: 120 });
    strip.restX.spring(0, FLY);
    strip.restY.spring(0, FLY);
    strip.zoom.spring(1, FLY);
  };

  const again = (made: Made) => {
    const strip = strips[now()];
    size.set(made.size);
    tint.set(made.tint);
    text.set("");
    strip.count.set(0);
    pace = Math.min(700, letters(made.text) * 55);
    text.set(made.text);
    said.set("");
  };

  const strip = () => strips[now()];
  const full = () => fits(size(), longest());
  const count = () => letters(text());
  const word = () => text().trim();
  const status = () => {
    if (count() >= full()) {
      const smaller = SIZES.filter((other) => fits(other, longest()) > full()).pop();
      return smaller ? `Strip full. ${smaller} mm tape takes ${fits(smaller, longest())}` : "Strip full";
    }
    if (count() > 0) return `${size()} mm tape, ${Math.round(lengthOf({ text: text(), tint: 0, size: size() }) / MM)} mm long`;
    return said() || "Tap a label below to print it again";
  };

  const Pill = (pill: { on: boolean; label: string; id: string; off?: boolean; onPick: () => void }) => (
    <Radio
      testID={pill.id}
      checked={pill.on}
      disabled={pill.off}
      onChange={pill.onPick}
      activeStyle={{ scale: 0.97 }}
      focusVisibleStyle={FOCUS}
      style={{
        height: 36,
        minWidth: 44,
        flexGrow: 1,
        paddingHorizontal: 12,
        borderRadius: 18,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: pill.on ? "#3a404c" : "#3a404c00",
        opacity: pill.off ? 0.4 : 1,
        ...quick,
      }}
    >
      <Text style={{ fontSize: 15, fontWeight: "500", color: pill.on ? INK : QUIET }}>{pill.label}</Text>
    </Radio>
  );
  /** The strip outside the machine, for the frame of the focus. */
  const ribbon = () => Math.max(24, lengthOf({ text: text(), tint: 0, size: size() }));
  const track = { flexDirection: "row", padding: 4, borderRadius: 22, backgroundColor: "#1a1d25" } as const;

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ paddingTop: safeArea().top, paddingBottom: "env(keyboard-inset-height)" }}>
      <View style={{ height: shelf() + 34, overflow: "hidden" }}>
        <Shader
          source={ROOM}
          uniforms={{ shelf: shelf() }}
          style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, pointerEvents: "none" }}
        />

        <View style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, transform: [{ translateX: slide }] }}>
          {THINGS.map((thing, i) => {
            const side = () => THING * k();
            return (
              <Button
                focusable={false}
                accessibilityLabel={`${thing.name}, ${onThings()[i] ? `labelled ${onThings()[i]!.text}` : "no label"}`}
                onPress={() => chosen.set(i)}
                style={{
                  position: "absolute",
                  left: thingX(i) - side() / 2,
                  top: shelf() + 8 - side(),
                  width: side(),
                  height: side() + 16,
                }}
              >
                <Shader
                  source={thing.source}
                  uniforms={{ k: k(), foot: side() }}
                  style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, pointerEvents: "none" }}
                />
                {onThings()[i] && (
                  <View
                    style={{
                      position: "absolute",
                      left: 0,
                      right: 0,
                      top: side() - thing.at * k() - 8 + 8 - (SIZES[2] * MM * stuck()) / 2 - PAD,
                      alignItems: "center",
                      pointerEvents: "none",
                    }}
                  >
                    <Sticker
                      label={onThings()[i]!}
                      scale={stuck()}
                      curl={thing.round ? 1 / (thing.round * k()) : 0}
                      seed={onThings()[i]!.id}
                    />
                  </View>
                )}
              </Button>
            );
          })}
        </View>

        {strips.map((each, i) => (
          <StripView
            strip={each}
            idle={i !== now() && i !== flown()}
            loose={i === flown()}
            left={mouth() - longest()}
            top={tapeY}
            longest={longest()}
            seed={ids + 1}
          />
        ))}
        <Shader
          source={MACHINE}
          uniforms={{ mouth: [26, 76], tall: 42, wheel }}
          style={{ position: "absolute", left: mouth() - 26, top: tapeY - 76, zIndex: 3, width: 230, height: 170, pointerEvents: "none" }}
        />

        <View
          ref={(it: ViewRef) => (tape = it)}
          class="group"
          accessible
          role="button"
          accessibilityLabel={
            word()
              ? `Label ${word()}, ${TINTS[tint()].name}, ${size()} millimetres. Pull down to stick it on the ${THINGS[chosen()].name.toLowerCase()}`
              : "Empty tape. Type a word"
          }
          onPress={() => (word() ? stick() : field?.focus())}
          pan={{ x: strip().pullX, y: strip().pullY }}
          onPanStart={() => {
            flight?.land();
            strip().free.set(0);
            held.set(true);
          }}
          onTouchStart={(e) => (grip = e.pageY)}
          onTouchMove={(e) => {
            if (!held() || !word() || e.pageY - grip < GIVES) return;
            held.set(false);
            learned.set(true);
            strip().free.timing(1, { duration: 90, easing: Easing.out(Easing.quad) });
          }}
          onPanEnd={(e) => {
            const torn = !held();
            held.set(false);
            // Not torn yet, or brought back to the machine: it goes home.
            if (e.cancelled || (e.velocity.y < 350 && (!torn || e.translation.y < GIVES))) {
              const each = strip();
              const y = hang(e.translation.y);
              each.pullX.set(0);
              each.pullY.set(0);
              each.free.set(0);
              each.restX.set(torn ? e.translation.x : 0);
              each.restX.spring(0, HOME);
              each.restY.set(y);
              each.restY.spring(0, HOME);
              return;
            }
            stick({ x: e.translation.x, y: hang(e.translation.y), speedX: e.velocity.x, speedY: e.velocity.y });
          }}
          style={{
            position: "absolute",
            left: 0,
            top: tapeY - 38,
            zIndex: 4,
            width: mouth() + 100,
            height: 76,
            cursor: word() ? "grab" : "text",
          }}
        >
          <View
            class="hidden group-focus-visible:flex"
            style={{
              pointerEvents: "none",
              position: "absolute",
              left: mouth() - ribbon() - 5,
              top: 38 - measure(size()).tall / 2 - 5,
              width: ribbon() + 10,
              height: measure(size()).tall + 10,
              borderRadius: 5,
              borderWidth: 2,
              borderColor: FOCUS.outlineColor,
            }}
          />
        </View>
        <View
          style={{
            position: "absolute",
            left: 0,
            top: tapeY + 40,
            width: mouth(),
            pointerEvents: "none",
            alignItems: "flex-end",
            paddingRight: 8,
            opacity: !learned() && word() !== "" && !held() ? 1 : 0,
            transitionProperty: "opacity",
            transitionDuration: 160,
          }}
        >
          <Text style={{ fontSize: 15, lineHeight: 20, color: "#c3c8d1" }}>Pull the strip down to tear it off</Text>
        </View>
      </View>

      <View style={{ width: "100%", maxWidth: 680, alignSelf: "center", paddingHorizontal: 20, paddingTop: 12, gap: 12 }}>
        <View style={{ flexDirection: "row", gap: 10 }}>
          <Input
            ref={(it: InputRef) => (field = it)}
            testID="word"
            accessibilityLabel="Label text"
            value={text()}
            placeholder="Type a word"
            maxLength={full()}
            autoCorrect={false}
            autoCapitalize="none"
            returnKeyType="done"
            submitBehavior="submit"
            onChange={({ value }) => text.set(value)}
            onSubmit={() => stick()}
            focusStyle={{ borderColor: "#8b93a3" }}
            style={{
              flex: 1,
              minWidth: 0,
              height: 48,
              paddingHorizontal: 16,
              borderRadius: 14,
              borderWidth: 1,
              borderColor: "#2c313c",
              backgroundColor: "#181b22",
              placeholderColor: "#949ba8",
              fontSize: 17,
              color: INK,
            }}
          />
          <Button
            testID="stick"
            disabled={!word()}
            onPress={() => {
              stick();
              // This button is off until there is a word again: the keyboard goes on.
              takeOff?.focus();
            }}
            activeStyle={{ scale: 0.97 }}
            hoverStyle={{ backgroundColor: "#ffffff" }}
            disabledStyle={{ backgroundColor: "#23272f" }}
            focusVisibleStyle={FOCUS}
            style={{
              height: 48,
              paddingHorizontal: 20,
              borderRadius: 14,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: "#eceef2",
              ...quick,
            }}
          >
            <Text style={{ fontSize: 16, fontWeight: "600", color: word() ? "#14171d" : QUIET }}>Stick on</Text>
          </Button>
        </View>

        <View style={{ height: 24, flexDirection: "row", alignItems: "center", gap: 12 }}>
          <Text accessibilityLiveRegion="polite" style={{ flex: 1, numberOfLines: 1, fontSize: 15, lineHeight: 20, color: QUIET }}>
            {status()}
          </Text>
          <Button
            ref={(it: ViewRef) => (takeOff = it)}
            testID="undo"
            disabled={history().length === 0}
            hitSlop={12}
            onPress={() => {
              undo();
              // Nothing left to undo: on to the label that came back.
              if (history().length === 0) tape?.focus();
            }}
            focusVisibleStyle={{ ...FOCUS, borderRadius: 4 }}
            style={{ opacity: history().length ? 1 : 0, ...quick }}
          >
            <Text style={{ fontSize: 15, fontWeight: "600", color: INK }}>Undo</Text>
          </Button>
        </View>

        <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
          <RadioGroup axis="horizontal" accessibilityLabel="Tape colour" style={{ flexDirection: "row", marginLeft: -5 }}>
            {TINTS.map((each, i) => (
              <Radio
                checked={tint() === i}
                accessibilityLabel={each.name}
                onChange={() => tint.set(i)}
                activeStyle={{ scale: 0.97 }}
                focusVisibleStyle={{ ...FOCUS, outlineOffset: -1, borderRadius: 12 }}
                style={{ width: 38, height: 44, alignItems: "center", justifyContent: "center", ...quick }}
              >
                <View
                  style={{
                    width: 32,
                    height: 32,
                    borderRadius: 16,
                    borderWidth: 2,
                    borderColor: tint() === i ? INK : "#ffffff00",
                    alignItems: "center",
                    justifyContent: "center",
                    ...quick,
                  }}
                >
                  <View
                    style={{ width: 22, height: 22, borderRadius: 11, borderWidth: 1, borderColor: "#ffffff38", backgroundColor: each.ink }}
                  />
                </View>
              </Radio>
            ))}
          </RadioGroup>
          <RadioGroup axis="horizontal" accessibilityLabel="Tape width" style={track}>
            {SIZES.map((each) => (
              <Pill
                id={`size-${each}`}
                label={wide() ? `${each} mm` : `${each}`}
                on={size() === each}
                off={count() > fits(each, longest())}
                onPick={() => size.set(each)}
              />
            ))}
          </RadioGroup>
          <RadioGroup axis="horizontal" accessibilityLabel="Stick it on" style={{ ...track, flexGrow: wide() ? 0 : 1 }}>
            {THINGS.map((thing, i) => (
              <Pill id={`on-${i}`} label={thing.name} on={chosen() === i} onPick={() => chosen.set(i)} />
            ))}
          </RadioGroup>
        </View>
      </View>

      <Scroll
        horizontal
        scrollbar={false}
        accessibilityLabel="Labels you made"
        style={{ width: "100%", maxWidth: 680, alignSelf: "center", height: 76 }}
        contentStyle={{ flexDirection: "row", paddingHorizontal: 10, alignItems: "center" }}
      >
        {sheet().map((made) => {
          const s = 0.72;
          return (
            <Button
              accessibilityLabel={`Print ${made.text} again`}
              onPress={() => again(made)}
              activeStyle={{ scale: 0.97 }}
              hoverStyle={{ backgroundColor: "#1f232c" }}
              focusVisibleStyle={{ ...FOCUS, outlineOffset: -7, borderRadius: 11 }}
              style={{
                height: 52,
                width: lengthOf(made, s) + 20,
                borderRadius: 12,
                alignItems: "center",
                justifyContent: "center",
                ...quick,
              }}
            >
              <View style={{ margin: -PAD, pointerEvents: "none" }}>
                <Sticker label={made} scale={s} seed={made.id} />
              </View>
            </Button>
          );
        })}
      </Scroll>
    </Scroll>
  );
}

function App() {
  setColorScheme("dark");
  const stage = signal<Stage>({ width: 0, height: 0 });
  // Changes once, so the screen keeps its labels when the window changes size.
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
