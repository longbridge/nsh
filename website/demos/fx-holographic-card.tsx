import { Animated, createAnimatedValue, Easing, mount, reduceMotion, setColorScheme, Shader, signal, Text, View, type AnimatedValue } from "nsh";
import { Button, Slider } from "nsh/base";
import { controlSize, focusRing, sliderFill, sliderLook } from "./palette";

// A holographic trading card. The card turns in 3D with the pointer (or a drag
// on touch) and the same two angles go to its shaders, which light the foil:
// each point reflects a small studio of soft boxes and splits it into colors,
// as a grating does. No drawing happens in JS: the pointer writes two animated
// values, springs bring them home, the rest follows natively.
//
// Inspired by Holographic card with material presets: https://kitesmotion.com/a/holographic-card-with-material-presets-657931

// ---- Shaders ---------------------------------------------------------------

/** Noise, the studio the foil reflects, and the turned card's reflection. */
const LIGHT = /* wgsl */ `
fn hash2(c: vec2f) -> vec2f {
  var n = bitcast<vec2u>(vec2i(c)) * vec2u(1597334673u, 3812015801u);
  let h = (n.x ^ n.y) * 1597334673u;
  let k = vec2u(h, h * 48271u) ^ (vec2u(h, h * 48271u) >> vec2u(15u));
  return vec2f(k & vec2u(65535u)) / 65535.0;
}

fn noise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = p - i;
  let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  return mix(
    mix(hash2(i).x, hash2(i + vec2f(1.0, 0.0)).x, u.x),
    mix(hash2(i + vec2f(0.0, 1.0)).x, hash2(i + vec2f(1.0, 1.0)).x, u.x), u.y);
}

fn rounded(p: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// A turn about x, then y, in degrees, as the view's transform makes it.
fn turned(v: vec3f, angles: vec2f) -> vec3f {
  let a = radians(angles);
  let s = sin(a);
  let c = cos(a);
  let q = vec3f(v.x * c.y + v.z * s.y, v.y, v.z * c.y - v.x * s.y);
  return vec3f(q.x, q.y * c.x - q.z * s.x, q.y * s.x + q.z * c.x);
}

// The direction the eye sees reflected at p (in card heights) with normal n.
fn reflected(p: vec2f, n: vec3f, angles: vec2f) -> vec3f {
  let at = turned(vec3f(p, 0.0), angles);
  let view = normalize(at - vec3f(0.0, 0.0, 2.2));
  return reflect(view, turned(n, angles));
}

fn soft_box(r: vec2f, center: vec2f, half: vec2f, blur: f32) -> f32 {
  return 1.0 - smoothstep(-blur, blur, rounded(r - center, half, min(half.x, half.y) * 0.5));
}

// The studio: a window top left, a tall strip on the right, a low glow.
fn studio(r: vec3f) -> f32 {
  let d = r.xy / (0.35 + max(r.z, 0.0));
  var l = 0.16 + 0.22 * smoothstep(0.9, -0.9, d.y);
  l += 0.95 * soft_box(d, vec2f(-0.30, -0.42), vec2f(0.24, 0.20), 0.16);
  l += 0.75 * soft_box(d, vec2f(0.52, 0.02), vec2f(0.07, 0.52), 0.10);
  l += 0.35 * soft_box(d, vec2f(-0.10, 0.62), vec2f(0.50, 0.08), 0.20);
  return l;
}

fn spectrum(t: f32) -> vec3f {
  let c = 0.5 + 0.5 * cos(6.28318 * (vec3f(t) + vec3f(0.0, 0.67, 0.33)));
  return vec3f(0.10) + 0.90 * c * (0.55 + 0.45 * c);
}
`;

/** The five foils: each gives the color of the point p with normal n. */
const FOILS = /* wgsl */ `
// Bright film with broad bands of color that sweep over it.
fn rainbow(p: vec2f, n: vec3f, a: vec2f) -> vec3f {
  // Off the noise's own axes, so its cells do not show.
  let s = vec2f(p.x * 0.8 - p.y * 0.6, p.x * 0.6 + p.y * 0.8) * 2.8;
  let flow = 0.7 * vec2f(noise(s + vec2f(3.0)), noise(s + vec2f(17.0))) + 0.3 * vec2f(noise(s.yx * 2.1 + vec2f(5.0)), noise(s.yx * 2.1 + vec2f(11.0))) - vec2f(0.5);
  let r = reflected(p, normalize(n + vec3f(flow * 0.34, 0.0)), a);
  let u = dot(r.xy, vec2f(0.86, -0.62)) * 1.55 + dot(p, vec2f(0.55, 0.85)) * 0.75 + flow.x * 0.55;
  let l = studio(r);
  let lines = 0.94 + 0.06 * sin((p.x * 0.8 + p.y) * 900.0);
  return (mix(vec3f(0.86, 0.90, 1.0) * l, spectrum(u) * (0.72 + 0.62 * l), 0.76) + vec3f(0.08) + vec3f(0.26) * l * l) * lines;
}

// Crumpled mylar: creases cross at random, and between them the film is
// flat, so each facet reflects one part of the studio.
fn creases(p: vec2f) -> vec2f {
  var slope = vec2f(0.0);
  let w = p + (vec2f(noise(p * 5.0), noise(p * 5.0 + vec2f(9.0))) - vec2f(0.5)) * 0.05;
  for (var i = 0; i < 22; i++) {
    let h = hash2(vec2f(f32(i), 7.0));
    let k = hash2(vec2f(f32(i), 23.0));
    let dir = vec2f(cos(h.x * 6.28318), sin(h.x * 6.28318));
    let at = w - (k - vec2f(0.5)) * vec2f(0.8, 1.1);
    let across = dot(at, dir);
    let along = dot(at, vec2f(-dir.y, dir.x));
    // A crease runs out along its length and flattens away from it.
    let reach = exp(-(along * along * 7.0 + across * across * 16.0));
    slope += dir * across / sqrt(across * across + 0.000012) * reach * (0.35 + 0.65 * h.y);
  }
  return slope;
}

fn silver(p: vec2f, n: vec3f, a: vec2f) -> vec3f {
  let r = reflected(p, normalize(n + vec3f(creases(p) * 0.25, 0.0)), a);
  let l = studio(r);
  let tint = spectrum(dot(r.xy, vec2f(0.9, 0.5)) * 1.3 + p.y * 0.5);
  return mix(vec3f(0.80, 0.85, 0.93), tint * 1.25, 0.16) * (0.08 + 1.22 * l) + vec3f(0.20) * l * l * l;
}

// Engraved gold: fine rosette lines over a warm metal.
fn gold(p: vec2f, n: vec3f, a: vec2f) -> vec3f {
  let c = p - vec2f(0.0, -0.10);
  let angle = atan2(c.y, c.x);
  let d = length(c) + 0.012 * sin(angle * 14.0);
  let wave = cos(d * 460.0);
  let along = c / max(length(c), 0.02);
  let r = reflected(p, normalize(n + vec3f(along * wave * 0.12, 0.0) + vec3f((noise(p * 5.0) - 0.5) * 0.24, 0.0, 0.0)), a);
  let l = studio(r);
  let metal = mix(vec3f(0.24, 0.12, 0.03), vec3f(0.96, 0.66, 0.20), smoothstep(0.05, 0.75, l));
  // A sheen turns around the rosette with the angle.
  let sheen = pow(0.5 + 0.5 * cos(2.0 * (angle - (a.x + a.y) * 0.07)), 6.0);
  return mix(metal, vec3f(1.0, 0.95, 0.74), smoothstep(0.70, 1.45, l)) + vec3f(0.42, 0.28, 0.08) * sheen;
}

// Shards: every cell is a small mirror with a grating of its own.
fn cracked(p: vec2f, n: vec3f, a: vec2f) -> vec3f {
  let q = p * 7.5;
  let cell = floor(q);
  var best = 9.0;
  var second = 9.0;
  var id = vec2f(0.0);
  for (var y = -1; y <= 1; y++) {
    for (var x = -1; x <= 1; x++) {
      let c = cell + vec2f(f32(x), f32(y));
      let d = distance(q, c + 0.1 + 0.8 * hash2(c));
      if (d < best) { second = best; best = d; id = c; } else if (d < second) { second = d; }
    }
  }
  let h = hash2(id + vec2f(31.0));
  let r = reflected(p, normalize(n + vec3f((h - vec2f(0.5)) * 0.62, 0.0)), a);
  let l = studio(r);
  let dir = vec2f(cos(h.x * 6.28), sin(h.x * 6.28));
  let u = h.y + dot(r.xy, dir) * 2.1 + dot(p, dir) * 0.5;
  let edge = smoothstep(0.0, 0.07, second - best);
  let face = mix(vec3f(0.74, 0.90, 1.0) * (0.12 + l), spectrum(u) * (0.42 + 0.95 * l), 0.60) + vec3f(0.45) * l * l * l;
  return mix(vec3f(0.92, 0.98, 1.0) * (0.35 + 0.8 * l), face, edge);
}

// Night blue, clouds of color, and flakes that flash one after another.
fn flakes(p: vec2f, density: f32, depth: f32, a: vec2f) -> vec3f {
  let q = (p + a.yx * vec2f(1.0, -1.0) * depth) * density;
  let cell = floor(q);
  let h = hash2(cell);
  let k = hash2(cell + vec2f(57.0));
  let d = distance(q - cell, 0.25 + 0.5 * h);
  // Each flake lies at an angle of its own and flashes when it faces the light.
  let facing = 0.5 + 0.5 * cos((dot(a, vec2f(cos(k.y * 6.28), sin(k.y * 6.28))) * 0.16 + k.x) * 6.28318);
  let flash = 0.10 + pow(facing, 10.0);
  let size = 0.05 + 0.13 * k.y;
  return mix(vec3f(1.0), spectrum(k.x * 3.0), 0.45) * flash * (1.0 - smoothstep(size * 0.35, size, d)) * step(0.45, h.x);
}

fn starfield(p: vec2f, n: vec3f, a: vec2f) -> vec3f {
  let r = reflected(p, n, a);
  let l = studio(r);
  let w = p * 2.4 + a.yx * vec2f(0.004, -0.004);
  let cloud = noise(w + vec2f(noise(w * 1.7) * 1.4)) * 0.6 + noise(w * 3.1) * 0.3 + noise(w * 7.0) * 0.1;
  var c = vec3f(0.018, 0.028, 0.085) + vec3f(0.05, 0.07, 0.16) * l;
  c += spectrum(0.62 + cloud * 0.55 + dot(r.xy, vec2f(0.5, 0.3))) * pow(cloud, 2.1) * (0.70 + 0.95 * l);
  c += flakes(p, 17.0, 0.0010, a) * 1.6;
  c += flakes(p + vec2f(0.37), 34.0, 0.0018, a) * 1.1;
  c += flakes(p + vec2f(0.71), 72.0, 0.0024, a) * 0.8;
  return c;
}

fn foil(kind: i32, p: vec2f, n: vec3f, a: vec2f) -> vec3f {
  switch kind {
    case 0: { return rainbow(p, n, a); }
    case 1: { return silver(p, n, a); }
    case 2: { return gold(p, n, a); }
    case 3: { return cracked(p, n, a); }
    default: { return starfield(p, n, a); }
  }
}
`;

/** The card's face: the foil, a raised frame, a ringed planet and the matte caption. */
const CARD = /* wgsl */ `
struct Uniforms { rx: f32, ry: f32, old_kind: i32, kind: i32, wipe: f32 }
${LIGHT}
${FOILS}

// The wipe carries a new material over the old one from corner to corner.
fn material(p: vec2f, n: vec3f, a: vec2f) -> vec3f {
  let along = dot(p, vec2f(0.64, 0.77)) + 0.02 * sin(p.x * 30.0 - p.y * 16.0);
  let edge = along - mix(-0.72, 0.72, uniforms.wipe);
  if (edge < -0.03 || uniforms.wipe >= 1.0) { return foil(uniforms.kind, p, n, a); }
  let glow = vec3f(1.0) * exp(-abs(edge) * 38.0) * step(0.001, uniforms.wipe);
  if (edge > 0.03) { return foil(uniforms.old_kind, p, n, a) + glow; }
  return mix(foil(uniforms.kind, p, n, a), foil(uniforms.old_kind, p, n, a), smoothstep(-0.03, 0.03, edge)) + glow;
}

fn shade(uv: vec2f) -> vec4f {
  let unit = nsh.size.y;
  let p = (uv - vec2f(0.5)) * nsh.size / unit;
  let half = nsh.size * 0.5 / unit;
  let a = vec2f(uniforms.rx, uniforms.ry);
  let px = 1.0 / (unit * nsh.scale);
  let flat_n = vec3f(0.0, 0.0, 1.0);

  // The bevels: the card's edge and the art window's.
  let outer = rounded(p, half, 0.048);
  let art_center = vec2f(0.0, -0.085);
  let art_half = vec2f(half.x - 0.036, half.y - 0.036 - 0.085);
  let art = rounded(p - art_center, art_half, 0.026);
  var n = flat_n;
  let rim = smoothstep(-0.012, 0.0, outer);
  n = normalize(n + vec3f(normalize(p / half + vec2f(0.0001)), 0.0) * rim * 0.7);
  let groove = exp(-pow(art / 0.0035, 2.0));
  let side = select(vec2f(0.0, sign(p.y - art_center.y)), vec2f(sign(p.x), 0.0), abs(p.x) / art_half.x > abs(p.y - art_center.y) / art_half.y);
  n = normalize(n + vec3f(side * groove * 0.9, 0.0));

  // The planet floats over the foil: it moves with the tilt.
  let lift = a.yx * vec2f(0.0010, -0.0010);
  let c = p - vec2f(0.0, -0.092) - lift;
  let radius = 0.148;
  let d = length(c) - radius;
  var color = vec3f(0.0);
  let in_ball = 1.0 - smoothstep(-px, px, d);

  // Its ring: an ellipse seen from a little above, in front below the middle.
  let tilt = vec2f(0.940, -0.342);
  let q = vec2f(dot(c, tilt), dot(c, vec2f(-tilt.y, tilt.x)));
  let ring_r = length(vec2f(q.x, q.y * 3.6));
  let ring_at = ring_r - 0.236;
  let ring_aa = px * 2.4;
  let ring = 1.0 - smoothstep(0.034 - ring_aa, 0.034 + ring_aa, abs(ring_at));
  let gap = smoothstep(0.0022, 0.0022 + ring_aa, abs(ring_at + 0.010));
  let front = select(1.0 - in_ball, 1.0, q.y > 0.0);
  let on_ring = ring * gap * front;

  if (in_ball < 1.0 || on_ring < 1.0) {
    color = material(p, n, a);
    // Outside the window the frame is calmer; inside, the art is a touch deeper.
    let inside = 1.0 - smoothstep(-px, px, art);
    color = mix(mix(color, vec3f(dot(color, vec3f(0.3, 0.6, 0.1))), 0.35) * 0.92 + 0.06, color * 0.86, inside);
    color *= 1.0 - 0.40 * exp(-max(length(c - vec2f(0.012, 0.024) + lift * 6.0) - radius, 0.0) * 26.0) * inside;
  }
  if (in_ball > 0.0) {
    let e = c / radius;
    let z = sqrt(max(1.0 - dot(e, e), 0.0));
    let ball = normalize(vec3f(e, z));
    let r = reflected(p, ball, a);
    let l = studio(r);
    let fresnel = pow(1.0 - z, 3.0);
    // Bands of cloud bend around it.
    let v = q.y / radius;
    let bands = 0.5 + 0.5 * sin(v * 15.0 + noise(vec2f(q.x / radius * 1.6, v * 4.0)) * 4.0);
    var s = material(p * 0.35 + ball.xy * 0.16, normalize(vec3f(ball.xy * 0.55, 1.0)), a);
    s = s * (0.50 + 0.40 * bands) * (0.34 + 0.95 * smoothstep(0.95, -0.55, dot(ball.xy, vec2f(0.45, 0.80)))) + vec3f(0.05, 0.06, 0.09) * (0.5 + bands) * smoothstep(0.9, -0.7, ball.y) + vec3f(0.62) * pow(l, 2.4) + vec3f(0.85, 0.92, 1.0) * fresnel * 0.42;
    // The ring's shadow on the ball.
    s *= 1.0 - 0.45 * (1.0 - smoothstep(0.0, 0.035, abs(length(vec2f(q.x, (q.y + 0.018) * 3.6)) - 0.236) - 0.022)) * step(-0.018, q.y);
    color = mix(color, s, in_ball);
  }
  if (on_ring > 0.0) {
    let tangent = vec2f(-q.y * 3.6, q.x) / max(ring_r, 0.01);
    let r = reflected(p, normalize(vec3f(tangent * 0.5, 0.8)), a);
    let grooves = 0.78 + 0.22 * sin(ring_r * 620.0);
    let hue = spectrum(ring_r * 9.0 + dot(r.xy, tangent) * 1.2);
    let s = (material(p + tangent * 0.1, normalize(vec3f(tangent * 0.28, 1.0)), a) * 0.55 + hue * 0.30 + vec3f(0.95) * pow(studio(r), 2.0) * 0.55 + 0.10) * grooves;
    let shade_ball = 1.0 - 0.55 * (1.0 - smoothstep(-0.01, 0.03, length(c - vec2f(0.03, 0.05)) - radius)) * (1.0 - step(0.0, q.y));
    color = mix(color, s * shade_ball, on_ring);
  }

  // The caption: matte ink, which only the coat over the card shines on.
  let plate_half = vec2f(half.x - 0.036, 0.066);
  let plate = rounded(p - vec2f(0.0, half.y - 0.036 - 0.066), plate_half, 0.026);
  let ink = 1.0 - smoothstep(-px, px, plate);
  let grain = (hash2(floor(uv * nsh.size * nsh.scale)).x - 0.5) * 0.012;
  color = mix(color, vec3f(0.050, 0.056, 0.074) + grain, ink * 0.97);
  color += vec3f(0.16) * exp(-pow((plate + 0.0025) / 0.0018, 2.0)) * ink;

  // The cut edge catches the light on the side turned to it.
  let facing = 0.5 + 0.5 * dot(normalize(p / half + vec2f(0.0001)), normalize(vec2f(a.y, -a.x) + vec2f(-0.4, -0.8)));
  color += vec3f(0.75) * smoothstep(-0.0050, -0.0015, outer) * facing * facing;
  return vec4f(clamp(color, vec3f(0.0), vec3f(1.0)), 1.0);
}`;

/** The clear coat over the whole card, its caption included. */
const COAT = /* wgsl */ `
struct Uniforms { rx: f32, ry: f32, gloss: f32 }
${LIGHT}
fn shade(uv: vec2f) -> vec4f {
  let p = (uv - vec2f(0.5)) * nsh.size / nsh.size.y;
  let r = reflected(p, vec3f(0.0, 0.0, 1.0), vec2f(uniforms.rx, uniforms.ry) * 1.25);
  let d = r.xy / (0.35 + max(r.z, 0.0));
  // A window's two panes, and a thin strip after them.
  let slant = dot(d, normalize(vec2f(0.92, 0.40)));
  let pane = soft_box(vec2f(slant, 0.0), vec2f(-0.36, 0.0), vec2f(0.13, 1.0), 0.035)
    + 0.55 * soft_box(vec2f(slant, 0.0), vec2f(-0.155, 0.0), vec2f(0.028, 1.0), 0.020)
    + 0.30 * soft_box(vec2f(slant, 0.0), vec2f(0.46, 0.0), vec2f(0.10, 1.0), 0.06);
  let falloff = smoothstep(0.85, -0.75, p.y + p.x * 0.4);
  let haze = 0.10 * exp(-dot(d + vec2f(0.25, 0.35), d + vec2f(0.25, 0.35)) * 5.0);
  return vec4f(1.0, 1.0, 1.0, clamp((pane * falloff * 0.40 + haze) * uniforms.gloss, 0.0, 0.85));
}`;

/** A material's sample: the foil on a disc. */
const SWATCH = /* wgsl */ `
struct Uniforms { rx: f32, ry: f32, kind: i32 }
${LIGHT}
${FOILS}
fn shade(uv: vec2f) -> vec4f {
  let e = (uv - vec2f(0.5)) * 2.0;
  let a = vec2f(uniforms.rx, uniforms.ry);
  let n = normalize(vec3f(e * 0.45, 1.0));
  let c = foil(uniforms.kind, e * 0.16 + vec2f(0.05, -0.04), n, a);
  return vec4f(clamp(c * (1.05 - 0.35 * dot(e, e)), vec3f(0.0), vec3f(1.0)), 1.0);
}`;

/** The stage: a pool of light, and the card's shadow, which slides away from it. */
const STAGE = /* wgsl */ `
struct Uniforms { rx: f32, ry: f32, card: vec2f, tint: vec3f }
fn shade(uv: vec2f) -> vec4f {
  let p = (uv - vec2f(0.5)) * nsh.size;
  let half = uniforms.card * 0.5;
  let pool = exp(-dot(p, p) / (half.y * half.y * 3.4));
  var c = mix(vec3f(0.055, 0.063, 0.086), vec3f(0.128, 0.142, 0.180), pool);
  // The foil throws a little of its color back.
  let throw_at = p + vec2f(uniforms.ry, -uniforms.rx) * 5.0;
  c += uniforms.tint * 0.10 * exp(-dot(throw_at, throw_at) / (half.y * half.y * 1.5));
  let q = abs(p - vec2f(-uniforms.ry * 1.5, 26.0 + uniforms.rx * 1.3)) - half + vec2f(30.0);
  let d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - 30.0;
  c *= 1.0 - 0.72 * (1.0 - smoothstep(-26.0, 44.0, d));
  // Dither: the gradient is wide and dark.
  let n = fract(52.9829189 * fract(dot(floor(uv * nsh.size * nsh.scale), vec2f(0.06711056, 0.00583715))));
  return vec4f(c + (n - 0.5) / 255.0, 1.0);
}`;

// ---- The demo --------------------------------------------------------------

const MATERIALS = [
  { name: "Rainbow", tint: "#a78bfa" },
  { name: "Silver", tint: "#b8c4d6" },
  { name: "Gold", tint: "#f0b040" },
  { name: "Cracked ice", tint: "#7dd3fc" },
  { name: "Starfield", tint: "#6366f1" },
];

/** Lets go: a little under-damped, so the card rocks before it rests. */
const HOME = { stiffness: 110, damping: 9 };
const GRAB = { stiffness: 380, damping: 36 };

/** What turns the card: the pointer over it, a finger's drag, or a slow sway when nobody does. */
function createTilt(max: AnimatedValue) {
  const hover = [createAnimatedValue(0), createAnimatedValue(0)];
  const held = createAnimatedValue(0);
  const drag = [createAnimatedValue(0), createAnimatedValue(0)];
  const sway = [createAnimatedValue(-0.55), createAnimatedValue(0.4)];
  const idle = createAnimatedValue(1);
  if (!reduceMotion()) {
    const swing = (value: AnimatedValue, reach: number, duration: number) =>
      Animated.loop(
        Animated.sequence([
          Animated.timing(value, { toValue: reach, duration, easing: Easing.inOut(Easing.sin) }),
          Animated.timing(value, { toValue: -reach, duration, easing: Easing.inOut(Easing.sin) }),
        ]),
      ).start();
    swing(sway[0], 0.55, 3400);
    swing(sway[1], -0.4, 2600);
  }
  const axis = (i: number) => {
    const pulled = drag[i].interpolate({ inputRange: [-150, 150], outputRange: [-1, 1] });
    return Animated.add(Animated.add(hover[i].mul(held), pulled), sway[i].mul(idle)).mul(max);
  };
  const release = (value: AnimatedValue, velocity?: number) =>
    reduceMotion() ? value.timing(0, { duration: 200 }) : value.spring(0, velocity === undefined ? HOME : { ...HOME, velocity });
  return {
    ry: axis(0),
    rx: axis(1).mul(-1),
    pan: { x: drag[0], y: drag[1] },
    // The pointer's place over the card, -1 to 1 each way: written as it is, never animated.
    point: (x: number, y: number) => {
      hover[0].set(Math.max(-1, Math.min(1, x)));
      hover[1].set(Math.max(-1, Math.min(1, y)));
    },
    enter: () => {
      held.spring(1, GRAB);
      idle.timing(0, { duration: 240 });
    },
    leave: () => {
      release(held);
      idle.timing(1, { duration: 1400, delay: 900 });
    },
    dragStart: () => idle.timing(0, { duration: 160 }),
    dragEnd: (velocity: { x: number; y: number }) => {
      release(drag[0], velocity.x);
      release(drag[1], velocity.y);
      idle.timing(1, { duration: 1400, delay: 900 });
    },
  };
}

function Level(props: { label: string; value: number; min?: number; max: number; unit: string; onChange: (value: number) => void }) {
  const min = () => props.min ?? 0;
  return (
    <View style={{ flex: 1, gap: 10 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
        <Text style={{ fontSize: controlSize.label, color: "#eceef1" }}>{props.label}</Text>
        <Text style={{ fontSize: controlSize.label, color: "#9a9ea5", fontVariant: ["tabular-nums"] }}>{`${props.value}${props.unit}`}</Text>
      </View>
      <Slider
        value={props.value}
        min={min()}
        max={props.max}
        accessibilityLabel={props.label}
        onChange={({ value }) => props.onChange(value as number)}
        rangeStyle={sliderFill(0, (props.value - min()) / (props.max - min()))}
        {...sliderLook()}
      />
    </View>
  );
}

function App() {
  setColorScheme("dark");
  const stage = signal({ width: 390, height: 520 });
  const mouse = signal(false);
  const degrees = signal(18);
  const gloss = signal(70);
  const kinds = signal({ old: 0, now: 0 });
  const wipe = createAnimatedValue(1);
  const max = createAnimatedValue(18);
  const tilt = createTilt(max);
  const { rx, ry } = tilt;

  const height = () => Math.round(Math.max(240, Math.min(500, stage().height - 72, (stage().width - 88) * 1.4)));
  const width = () => Math.round(height() / 1.4);
  const k = () => width() / 300;

  const pick = (index: number) => {
    if (index === kinds().now) return;
    kinds.set({ old: kinds().now, now: index });
    if (reduceMotion()) return;
    wipe.set(0);
    wipe.timing(1, { duration: 720, easing: Easing.inOut(Easing.quad) });
  };

  return (
    <View style={{ flex: 1, backgroundColor: "#0e1016" }}>
      <Shader
        source={STAGE}
        renderScale={0.5}
        uniforms={{ rx, ry, card: [width(), height()], tint: MATERIALS[kinds().now].tint }}
        onLayout={({ bounds }) => stage.set(bounds.size)}
        style={{ flex: 1, minHeight: 320, alignItems: "center", justifyContent: "center", overflow: "hidden" }}
      >
        <View
          testID="card"
          role="image"
          accessibilityLabel={`Perihelion, a holographic card in ${MATERIALS[kinds().now].name}`}
          pan={mouse() ? undefined : tilt.pan}
          onPanStart={mouse() ? undefined : () => tilt.dragStart()}
          onPanEnd={mouse() ? undefined : (e) => tilt.dragEnd(e.velocity)}
          onMouseEnter={(e) => {
            mouse.set(true);
            tilt.point((e.position.x / width()) * 2 - 1, (e.position.y / height()) * 2 - 1);
            tilt.enter();
          }}
          onMouseMove={(e) => tilt.point((e.position.x / width()) * 2 - 1, (e.position.y / height()) * 2 - 1)}
          onMouseLeave={() => {
            mouse.set(false);
            tilt.leave();
          }}
          style={{ width: width(), height: height() }}
        >
          <View
            style={{
              pointerEvents: "none",
              width: width(),
              height: height(),
              transform: [{ perspective: 1000 }, { rotateX: rx }, { rotateY: ry }],
            }}
          >
            <Shader
              testID="foil"
              source={CARD}
              uniforms={{ rx, ry, old_kind: kinds().old, kind: kinds().now, wipe }}
              style={{ width: width(), height: height(), borderRadius: height() * 0.048, overflow: "hidden", justifyContent: "flex-end" }}
            >
              <View
                style={{
                  height: height() * 0.132,
                  marginHorizontal: height() * 0.036 + 14 * k(),
                  marginBottom: height() * 0.036,
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                }}
              >
                <View style={{ gap: 2 * k() }}>
                  <Text style={{ fontSize: 19 * k(), lineHeight: 23 * k(), fontWeight: "700", color: "#f3f5f8" }}>Perihelion</Text>
                  <Text style={{ fontSize: 11.5 * k(), lineHeight: 15 * k(), color: "#a3a9b5" }}>{MATERIALS[kinds().now].name}</Text>
                </View>
                <Text style={{ fontSize: 12 * k(), color: "#a3a9b5", fontVariant: ["tabular-nums"] }}>07 / 50</Text>
              </View>
              <Shader
                source={COAT}
                uniforms={{ rx, ry, gloss: gloss() / 100 }}
                style={{ position: "absolute", left: 0, top: 0, width: width(), height: height(), borderRadius: height() * 0.048 }}
              />
            </Shader>
          </View>
        </View>
      </Shader>

      <View style={{ backgroundColor: "#14171d", borderTopWidth: 1, borderTopColor: "#ffffff14", alignItems: "center" }}>
        <View style={{ width: "100%", maxWidth: 620, padding: 20, gap: 20 }}>
          <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
            <Each of={MATERIALS}>
              {(material, index) => (
                <Button
                  testID={`material-${index()}`}
                  accessibilityLabel={material().name}
                  accessibilityState={{ selected: kinds().now === index() }}
                  onPress={() => pick(index())}
                  focusVisibleStyle={focusRing()}
                  style={{ width: 66, alignItems: "center", gap: 7, borderRadius: 12, paddingVertical: 2 }}
                >
                  <View
                    style={{
                      padding: 3,
                      borderRadius: 24,
                      borderWidth: 2,
                      borderColor: kinds().now === index() ? "#eceef1" : "#eceef100",
                      transitionProperty: "colors",
                      transitionDuration: 160,
                    }}
                  >
                    <Shader source={SWATCH} uniforms={{ rx: 6, ry: -8, kind: index() }} style={{ width: 34, height: 34, borderRadius: 17 }} />
                  </View>
                  <Text style={{ fontSize: 11, color: kinds().now === index() ? "#eceef1" : "#9a9ea5", numberOfLines: 1 }}>{material().name}</Text>
                </Button>
              )}
            </Each>
          </View>
          <View style={{ flexDirection: "row", gap: 28 }}>
            <Level
              label="Tilt"
              value={degrees()}
              max={30}
              unit="°"
              onChange={(value) => {
                degrees.set(value);
                max.set(value);
              }}
            />
            <Level label="Gloss" value={gloss()} max={100} unit="%" onChange={(value) => gloss.set(value)} />
          </View>
        </View>
      </View>
    </View>
  );
}

mount(App);
