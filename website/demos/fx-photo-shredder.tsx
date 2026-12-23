// Recreated from Photo Shredder by Gabriel Obholz: https://memorabl.es/work/photo-shredder

import {
  Animated,
  Canvas,
  type CanvasGradient,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  Easing,
  type GestureResponderEvent,
  mount,
  type PanEvent,
  reduceMotion,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";

// A shredder that gives you time to change your mind. Push the print into the
// slot and let go: it feeds, and comes out below in strips that part and sway.
// While its top still shows you can pull it back up, and the cuts close again.
//
// One `ShaderEffect` draws the scene. Its child, the print, is an ordinary
// view: the shader reads it as a picture and cuts it. The drag and the motor
// both move one animated value, `y`; where every strip hangs follows from it.

/** The scene is laid out on a board of this size, and scaled to fit the window. */
const BOARD = { width: 1080, height: 810 };
const PRINT = { x: 359.5, y: 60, width: 361, height: 428, border: 16.2, picture: 328.6 };
const SLOT = 526;
/** Where the print rests against the cutters, and where its last edge has left them. */
const GRIP = 118;
const DONE = 577;
/** Pushed in this far, the motor takes the print. */
const BITE = 52;
/** How fast it feeds, per second. */
const SPEED = 110;
const SETTLE = { stiffness: 220, damping: 24 };

const SCENE = /* wgsl */ `
struct Uniforms { scale: f32, origin: vec2f, y: f32, limit: f32, cut: f32, fall: f32, swing: f32, side: f32, motor: f32, veil: f32 }

const PAGE = vec3f(249.0, 251.0, 249.0) / 255.0;
const STRIPS = 22.0;
const SIZE = vec2f(${PRINT.width}.0, ${PRINT.height}.0);
const LEFT = ${PRINT.x};
const TOP = ${PRINT.y}.0;
const SLOT = ${SLOT}.0;
const BLADES = 575.0;
const EXIT = 634.0;

fn hash(n: f32, seed: f32) -> f32 {
  let q = bitcast<vec2u>(vec2i(vec2f(n, seed)));
  var h = q.x * 0x9E3779B1u ^ q.y * 0x85EBCA77u;
  h = (h ^ (h >> 15u)) * 0x2C1B3C6Du;
  h = (h ^ (h >> 12u)) * 0x297A2D39u;
  return f32((h ^ (h >> 15u)) >> 8u) / 16777216.0;
}
fn grain(p: vec2f) -> f32 { return hash(floor(p.x), floor(p.y) + 9.0) - 0.5; }
fn box(p: vec2f, center: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p - center) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
/** The blurred edge of a shadow: 1 inside, 0 outside. */
fn soft(d: f32, blur: f32) -> f32 {
  let x = clamp(0.5 - d / (2.0 * blur), 0.0, 1.0);
  return x * x * (3.0 - 2.0 * x);
}
fn over(under: vec3f, color: vec3f, a: f32) -> vec3f { return mix(under, color, a); }

/** The print at a point of its own, in the board's units. */
fn print(p: vec2f) -> vec3f {
  let at = clamp(p, vec2f(1.0), SIZE - 1.0) * uniforms.scale / nsh.size;
  let c = sample_content(at);
  return mix(vec3f(0.996, 0.998, 0.994), c.rgb, c.a);
}

/** How a strip leans at a distance from the blades: neighbors lean in groups. */
fn lean(i: f32, d: f32) -> f32 {
  let u = max(d, 0.0) / 170.0;
  let edge = (i - (STRIPS - 1.0) * 0.5) / (STRIPS * 0.5);
  let group = floor((i + 1.0) / 3.0);
  let push = (hash(group, 3.0) - 0.5) * 25.0 + (hash(i, 5.0) - 0.5) * 30.0 - edge * abs(edge) * 14.0;
  let open = pow(u, 2.1) / (1.0 + 0.42 * u * u);
  let wave = sin(nsh.time * (1.1 + hash(i, 7.0)) + i * 1.7) * 1.5 + sin(nsh.time * 0.8 + i * 0.4) * 1.6;
  return push * open + (wave + uniforms.swing * (0.6 + 0.8 * hash(i, 11.0))) * u * u / (1.0 + 0.5 * u);
}
fn turn(i: f32, d: f32) -> f32 { return (hash(i, 13.0) - 0.5) * 1.5 * smoothstep(20.0, 260.0, d); }
fn dropped(i: f32) -> f32 {
  let t = max(uniforms.fall - 0.05 - 0.20 * hash(i, 17.0), 0.0);
  return 1300.0 * t * t;
}

/** The strips below the machine, over what is behind them. */
fn strips(under: vec3f, q: vec2f, y: f32, px: f32) -> vec3f {
  var c = under;
  let wide = SIZE.x / STRIPS;
  let middle = floor((q.x - LEFT) / wide);
  for (var layer = 0; layer < 2; layer++) {
    for (var k = -4; k <= 4; k++) {
      let i = middle + f32(k);
      if (i < 0.0 || i >= STRIPS || (hash(i, 19.0) < 0.5) != (layer == 0)) { continue; }
      let gone = dropped(i);
      let d = q.y - EXIT - gone;
      let v = q.y - gone - TOP - y;
      let twist = turn(i, d);
      let half = wide * 0.5 * (0.32 + 0.66 * cos(twist)) * (1.0 - 0.07 * smoothstep(0.0, 160.0, d));
      let spin = (hash(i, 23.0) - 0.5) * 60.0 * uniforms.fall * uniforms.fall;
      let slope = (lean(i, d + 6.0) - lean(i, d - 6.0)) / 12.0;
      let x = q.x - LEFT - (i + 0.5) * wide - lean(i, d) - spin * (0.3 + d / 300.0);
      // The end is cut square to the strip, so it tips as the strip leans.
      let last = SIZE.y - v - (hash(i, 29.0)) * 2.5 + x * slope;
      let first = max(v + x * slope, 0.0);
      let side = half - abs(x) / sqrt(1.0 + slope * slope);
      let shadow = soft(-min(half + 1.0 - abs(x - 2.0), last + 3.0), 4.0) * step(-1.0, v);
      c *= 1.0 - 0.09 * shadow * smoothstep(0.0, 60.0, d);
      let cover = clamp(min(side, min(last, v + x * slope + 1.0)) / px + 0.5, 0.0, 1.0);
      if (cover <= 0.0) { continue; }
      let u = (i + 0.5) * wide + x / max(half, 0.1) * wide * 0.5;
      var ink = print(vec2f(u, first));
      // Each strip curls a little: it is lit across its width, and by how far it has turned.
      let across = x / max(half, 0.1);
      let lit = 0.905 + 0.055 * (hash(i, 31.0) - 0.5) + 0.15 * twist * across - 0.09 * abs(twist) + 0.05 * sin(d * 0.018 + i * 2.3) * smoothstep(10.0, 90.0, d);
      let rim = smoothstep(px * 2.2, 0.0, side) * 0.07;
      ink *= vec3f(0.985, 1.0, 0.985) * (lit - rim) * (1.0 - 0.30 * exp(-max(q.y - EXIT, 0.0) / 9.0) * step(uniforms.fall, 0.0001));
      c = over(c, ink, cover);
    }
  }
  return c;
}

/** The print above the machine: whole down to the cut, in strips below it. */
fn sheet(under: vec3f, q: vec2f, y: f32, whole: f32, px: f32) -> vec3f {
  var p = q - vec2f(LEFT, TOP + y);
  let clear = 1.0 - smoothstep(20.0, 60.0, y);
  p.x -= uniforms.side * clear;
  p = p + vec2f(-(p.y - 214.0), p.x - 180.5) * uniforms.side * 0.0011 * clear;
  let d = box(p, SIZE * 0.5, SIZE * 0.5, 1.5);
  let body = vec2f(SIZE.x, min(whole, SIZE.y)) * 0.5;
  let fallen = box(p, body + vec2f(0.0, 4.0), body - vec2f(2.0), 3.0);
  var c = under * (1.0 - 0.115 * soft(fallen, 9.0) - 0.035 * soft(fallen - 8.0, 22.0));
  if (d > 1.0) { return c; }
  let card = clamp(0.5 - d / px, 0.0, 1.0);
  let line = whole - p.y;
  if (line > 0.0) {
    c = over(c, print(p), card);
    if (whole < SIZE.y) { c *= 1.0 - 0.05 * exp(-line / 1.2); }
    return c;
  }
  let wide = SIZE.x / STRIPS;
  let i = clamp(floor(p.x / wide), 0.0, STRIPS - 1.0);
  let far = smoothstep(0.0, 90.0, -line);
  let x = p.x - (i + 0.5) * wide - (hash(i, 3.0) - 0.5) * 2.6 * far;
  let gap = wide * 0.5 - 0.35 - 0.9 * hash(i, 5.0) * (0.35 + 0.65 * far);
  let slip = hash(i, 29.0) * 4.0 * far;
  let cover = clamp(min(gap - abs(x), min(SIZE.y - slip - p.y, p.y)) / px + 0.5, 0.0, 1.0);
  var ink = print(vec2f((i + 0.5) * wide + x, p.y + slip));
  let lit = 0.905 + 0.075 * (hash(i, 31.0) - 0.5) + 0.05 * (hash(i, 13.0) - 0.5) * x / wide;
  ink *= vec3f(0.988, 1.0, 0.988) * lit * (1.0 - 0.06 * exp(line / 3.0));
  return over(c, ink, cover);
}

fn machine(under: vec3f, q: vec2f, px: f32) -> vec3f {
  let d = box(q, vec2f(540.0, 575.5), vec2f(293.0, 61.5), 28.0);
  if (d > 1.0) { return under; }
  let h = (q.y - 514.0) / 123.0;
  var c = mix(vec3f(0.335, 0.348, 0.342), vec3f(0.250, 0.268, 0.263), smoothstep(0.0, 0.24, h));
  let front = mix(vec3f(0.204, 0.222, 0.210), vec3f(0.098, 0.116, 0.104), smoothstep(0.25, 1.0, h));
  c = mix(c, front, smoothstep(544.6, 545.6, q.y));
  c *= 1.0 - 0.55 * exp(-pow((q.y - 545.6) / 0.75, 2.0));
  c += 0.030 * exp(-pow((q.y - 543.7) / 0.7, 2.0));
  // A broad light from the upper left rounds the body off towards its ends.
  let across = (q.x - 505.0) / 330.0;
  c *= 1.0 - 0.36 * pow(abs(across), 2.6);
  c *= 1.0 - 0.32 * smoothstep(20.0, 0.0, -d) * smoothstep(0.25, 0.9, h);
  c += 0.05 * smoothstep(3.0, 0.0, -d) * (1.0 - smoothstep(0.0, 0.12, h));
  // The slot, its lit lip, and the slit it all leaves by.
  let slot = box(q, vec2f(540.0, 528.3), vec2f(216.5, 3.3), 3.3);
  c += 0.075 * exp(-pow((slot - 0.9) / 0.8, 2.0)) * step(528.0, q.y);
  c = mix(vec3f(0.002, 0.005, 0.004), c, clamp(slot / px + 0.5, 0.0, 1.0));
  let slit = box(q, vec2f(540.0, 636.0), vec2f(212.0, 6.0), 3.0);
  c = mix(vec3f(0.004, 0.010, 0.007), c, clamp(slit / px + 0.5, 0.0, 1.0));
  // The lamp.
  let r = distance(q, vec2f(786.2, 580.0));
  let on = uniforms.motor;
  let lamp = mix(vec3f(0.258, 0.282, 0.274), vec3f(0.26, 0.94, 0.42) + vec3f(0.35) * exp(-r * r / 3.0), on);
  c += vec3f(0.08, 0.62, 0.22) * on * exp(-max(r - 3.0, 0.0) / 3.4) * 0.42;
  c = mix(lamp, c, clamp((r - 3.9) / px + 0.5, 0.0, 1.0));
  c += grain(q / px) * 0.007;
  return over(under, c, clamp(0.5 - d / px, 0.0, 1.0));
}

fn shade(uv: vec2f) -> vec4f {
  let q = (uv * nsh.size - uniforms.origin) / uniforms.scale;
  let px = 1.0 / (uniforms.scale * nsh.scale);
  let free = uniforms.y / uniforms.scale;
  // Held at the blades, the print gives a little but does not go through by hand.
  let y = min(free, uniforms.limit) + 0.16 * max(free - uniforms.limit, 0.0);
  let whole = BLADES - TOP - max(uniforms.cut, y);
  var c = PAGE;
  if (q.y > 600.0 && q.y < 730.0) {
    c *= 1.0 - 0.215 * soft(box(q, vec2f(540.0, 610.0), vec2f(271.0, 60.0), 34.0), 27.0);
  }
  if (q.y > EXIT - 2.0 && q.y < TOP + y + SIZE.y + 4.0 + 1300.0 * uniforms.fall * uniforms.fall && abs(q.x - 540.0) < 250.0) { c = mix(c, strips(c, q, y, px), uniforms.veil); }
  if (q.y > 512.0 && q.y < 639.0) { c = machine(c, q, px); }
  if (q.y < SLOT && uniforms.fall <= 0.0) { c = mix(c, sheet(c, q, y, select(SIZE.y + 9.0, whole, whole < SIZE.y), px), uniforms.veil); }
  return vec4f(c, 1.0);
}`;

function drawCape(cx: CanvasRenderingContext2D, size: number) {
  let seed = 7;
  const rnd = () => ((seed = (seed * 48271) % 2147483647), seed / 2147483647);
  const span = (a: number, b: number) => a + (b - a) * rnd();
  const INK = "#14233f";
  const wash = (y0: number, y1: number, stops: [number, string][]) => {
    const g = cx.createLinearGradient(0, y0, 0, y1);
    stops.forEach(([at, color]) => g.addColorStop(at, color));
    return g;
  };
  const line = (points: [number, number][]) => {
    cx.beginPath();
    points.forEach(([x, y], i) => (i ? cx.lineTo(x, y) : cx.moveTo(x, y)));
  };
  const closed = (points: [number, number][], color: string | CanvasGradient) => {
    line(points);
    cx.closePath();
    cx.fillStyle = color;
    cx.fill();
  };
  cx.save();
  cx.scale(size / 1000, size / 1000);
  cx.beginPath();
  cx.rect(0, 0, 1000, 1000);
  cx.clip();
  cx.lineJoin = "round";
  cx.lineCap = "round";

  // Sky, printed in graded bands.
  cx.fillStyle = wash(0, 620, [[0, "#1d3557"], [0.1, "#3f6078"], [0.26, "#a9b9a6"], [0.42, "#ecdfbf"], [0.72, "#f0c795"], [1, "#e79a6c"]]);
  cx.fillRect(0, 0, 1000, 640);
  for (let i = 0; i < 260; i++) {
    const y = span(0, 600);
    const x = span(-200, 1000);
    cx.strokeStyle = rnd() < 0.5 ? "rgba(255,246,220,0.10)" : "rgba(30,40,70,0.05)";
    cx.lineWidth = span(0.8, 2.4);
    line([[x, y], [x + span(60, 420), y + span(-3, 3)]]);
    cx.stroke();
  }

  // The sun.
  cx.fillStyle = wash(120, 470, [[0, "#bf3524"], [0.55, "#d9502f"], [1, "#ef9560"]]);
  cx.beginPath();
  cx.arc(612, 300, 168, 0, 7);
  cx.fill();

  // Banks of mist: bars with round ends.
  const mist = (x: number, y: number, w: number, h: number, color: string | CanvasGradient) => {
    cx.fillStyle = color;
    cx.beginPath();
    cx.roundRect(x, y, w, h, h / 2);
    cx.fill();
  };
  [[330, 214, 250, 15], [560, 229, 330, 16], [700, 245, 420, 14], [370, 372, 330, 20], [250, 392, 520, 22], [540, 414, 520, 20], [-60, 118, 260, 14], [40, 132, 330, 15], [760, 92, 330, 13]].forEach(([x, y, w, h], i) => mist(x, y, w, h, i < 6 ? "#f2e3c2" : "#c9d0b8"));

  // Hills far away, each paler at its foot.
  const ridge = (base: number, tall: number, rough: number, colors: [number, string][], step: number) => {
    const top: [number, number][] = [];
    const phase = span(0, 9);
    for (let x = -20; x <= 1020; x += step) {
      const u = x / 1000;
      const y = base - tall * (0.55 + 0.45 * Math.sin(u * 5.1 + phase)) * (0.7 + 0.3 * Math.sin(u * 13 + phase * 2)) - span(0, rough);
      top.push([x, y]);
    }
    closed([...top, [1020, 640], [-20, 640]], wash(base - tall, base + 60, colors));
    cx.strokeStyle = "rgba(20,35,63,0.55)";
    cx.lineWidth = 2;
    line(top);
    cx.stroke();
    return top;
  };
  ridge(560, 120, 10, [[0, "#7d93a0"], [0.6, "#b9bda9"], [1, "#eacba0"]], 26);
  const near = ridge(590, 96, 12, [[0, "#35566f"], [0.7, "#7f9794"], [1, "#dcc09a"]], 20);
  cx.strokeStyle = "rgba(20,35,63,0.35)";
  cx.lineWidth = 1.6;
  near.forEach(([x, y], i) => {
    if (i % 2) return;
    for (let k = 0; k < 3; k++) {
      line([[x + k * 7, y + 8 + k * 6], [x + k * 7 + span(8, 20), y + span(26, 46) + k * 6]]);
      cx.stroke();
    }
  });
  mist(-80, 556, 520, 24, "#f0d3a6");
  mist(520, 566, 640, 22, "#f0d3a6");

  // The sea: rows of swell that grow towards us.
  const DEEP = ["#1b3a63", "#24517b", "#16305a", "#2d6488"];
  const PALE = ["#7fb0b4", "#9cc4bd", "#6ea3ae", "#8cb8b5"];
  cx.fillStyle = "#2d6488";
  cx.fillRect(0, 588, 1000, 420);
  const swell = (i: number) => {
    const t = i / 11;
    const y = 592 + 340 * t * (0.35 + 0.65 * t);
    const tall = 5 + 78 * t * t;
    const length = 60 + 250 * t;
    const shift = [0.1, 0.5, 0.85, 0.3, 0.62, 0.08, 0.44, 0.9, 0.36, 0.78, 0.18, 0.56][i];
    const at = (x: number) => {
      const p = (((x / length + shift) % 1) + 1) % 1;
      // Slow up the back, steep down the face.
      const rise = p < 0.68 ? Math.sin((Math.pow(p / 0.68, 1.5) * Math.PI) / 2) : Math.pow(Math.cos(((p - 0.68) / 0.32) * Math.PI * 0.5), 1.4);
      return y - tall * rise + 4 * t * Math.sin(x * 0.02 + i);
    };
    const top: [number, number][] = [];
    const step = 3 + 3 * t;
    for (let x = -10; x <= 1012; x += step) top.push([x, at(x)]);
    closed([...top, [1012, 1010], [-10, 1010]], wash(y - tall, y + tall * 1.2 + 26, [[0, PALE[i % 4]], [0.32, DEEP[i % 4]], [1, i % 2 ? "#142c54" : "#1f4a75"]]));
    // Engraved lines follow the back of each swell.
    for (let k = 1; k < 3 + 7 * t; k++) {
      const drop = k * (3.5 + 8 * t);
      cx.strokeStyle = k % 3 === 1 ? "rgba(205,228,214,0.80)" : k % 3 === 2 ? "rgba(12,26,54,0.55)" : "rgba(126,176,184,0.60)";
      cx.lineWidth = (0.9 + 2.2 * t) * (k % 3 === 1 ? 1 : 0.8);
      for (let x = -10 - k * 9; x < 1010; ) {
        const run = length * span(0.25, 0.75);
        const piece: [number, number][] = [];
        for (let q = x; q < x + run; q += 5) piece.push([q, at(q) + drop + drop * 0.25 * Math.sin(q * 0.013 + k)]);
        line(piece);
        cx.stroke();
        x += run + length * span(0.05, 0.3);
      }
    }
    // Foam on the crest: thick on the lip, then it runs out.
    const foam: [number, number][] = [];
    const under: [number, number][] = [];
    top.forEach(([x, h]) => {
      const p = (((x / length + shift) % 1) + 1) % 1;
      const lip = Math.exp(-Math.pow((p - 0.70) / 0.15, 2));
      foam.push([x, h - 1.5 * t]);
      under.push([x, h + (1.4 + 3.5 * t) + lip * tall * 0.30 * (0.8 + 0.2 * Math.sin(x * 0.21))]);
    });
    closed([...foam, ...under.reverse()], "#f4ecd6");
    cx.strokeStyle = INK;
    cx.lineWidth = 0.9 + 1.5 * t;
    line(foam);
    cx.stroke();
    if (t < 0.3) return;
    // The lip breaks into scallops that hang over the face, and throws spray.
    for (let c = Math.floor(-shift) - 1; (c + 0.4 - shift) * length < 1060; c++) {
      const x0 = (c + 0.68 - shift) * length;
      const teeth = Math.round(4 + 5 * t);
      const hang = (p: number, deep: number) => Math.pow(Math.sin(Math.PI * Math.min(Math.max(p, 0), 1)), 0.8) * tall * deep;
      const cap = (deep: number, color: string | CanvasGradient, grow: number) => {
        const edge: [number, number][] = [];
        for (let k = 0; k <= 72; k++) {
          const p = k / 72;
          const x = x0 + (p - 0.36) * length * 0.5;
          const bite = Math.abs(Math.sin(p * teeth * Math.PI));
          edge.push([x + bite * 3 * t, at(x) + hang(p, deep) * (0.55 + 0.45 * Math.sqrt(bite)) + grow]);
        }
        const crest = edge.map(([x]): [number, number] => [x, at(x) - 2.5 * t]);
        closed([...crest, ...edge.slice().reverse()], color);
        return edge;
      };
      cap(0.66, "#86b8bb", 0);
      cx.strokeStyle = INK;
      cx.lineWidth = 0.7 + 1.3 * t;
      line(cap(0.46, "#f6eed9", 0));
      cx.stroke();
      // Small curls inside the foam.
      for (let k = 0; k < teeth; k++) {
        const p = (k + 0.5) / teeth;
        const x = x0 + (p - 0.36) * length * 0.5;
        const r = hang(p, 0.46) * 0.36;
        if (r < 2) continue;
        cx.lineWidth = 0.6 + 0.9 * t;
        cx.beginPath();
        cx.arc(x + 1, at(x) + r * 1.35, r, Math.PI * 0.75, Math.PI * 2.1);
        cx.arc(x + 1 + r * 0.32, at(x) + r * 1.5, r * 0.5, Math.PI * 1.9, Math.PI * 3.1);
        cx.stroke();
      }
      for (let k = 0; k < 14 * t; k++) {
        const far = span(0, 1);
        cx.fillStyle = "#f7f0dc";
        cx.beginPath();
        cx.arc(x0 + (far * 0.5 - 0.16) * length, at(x0) + tall * 0.1 - span(2, 10 + 40 * t) * (1 - far * 0.4), span(1, 1.6 + 2.8 * t), 0, 7);
        cx.fill();
      }
    }
  };
  for (let i = 0; i < 5; i++) swell(i);

  // A boat under sail.
  const boat = (x: number, y: number, s: number) => {
    cx.save();
    cx.translate(x, y);
    cx.scale(s, s);
    cx.rotate(-0.05);
    closed([[-62, -8], [-46, 12], [44, 12], [70, -14], [40, -4], [-40, -2]], "#8d4a2c");
    cx.strokeStyle = INK;
    cx.lineWidth = 2.4;
    cx.stroke();
    line([[0, -4], [0, -128]]);
    cx.stroke();
    cx.beginPath();
    cx.moveTo(-34, -118);
    cx.lineTo(40, -124);
    cx.quadraticCurveTo(58, -70, 44, -18);
    cx.lineTo(-38, -14);
    cx.quadraticCurveTo(-20, -70, -34, -118);
    cx.fillStyle = "#f6ecd2";
    cx.fill();
    cx.stroke();
    cx.lineWidth = 1.5;
    for (let k = 1; k < 5; k++) {
      cx.beginPath();
      cx.moveTo(-34 + k * 15, -119);
      cx.quadraticCurveTo(-18 + k * 15.5, -70, -38 + k * 16.4, -14);
      cx.stroke();
    }
    cx.restore();
  };
  boat(770, 650, 0.86);
  boat(905, 612, 0.42);
  for (let i = 5; i < 8; i++) swell(i);

  // The cape: a rock face in facets, with pines leaning out to sea.
  const cape: [number, number][] = [[-10, 300], [36, 292], [70, 318], [118, 322], [150, 352], [206, 362], [232, 398], [226, 440], [262, 474], [280, 540], [316, 582], [322, 640], [356, 694], [372, 760], [-10, 800]];
  closed(cape, wash(290, 780, [[0, "#6f7f4d"], [0.12, "#4f6a52"], [0.3, "#4b5a5c"], [0.7, "#2b3f55"], [1, "#16294a"]]));
  cx.save();
  cx.clip();
  for (let i = 0; i < 90; i++) {
    const x = span(-10, 350);
    const y = span(360, 780);
    const w = span(14, 54);
    const h = span(26, 90);
    closed([[x, y], [x + w * 0.6, y + h * 0.2], [x + w, y + h], [x + w * 0.3, y + h * 0.8]], rnd() < 0.42 ? "rgba(214,178,128,0.42)" : rnd() < 0.5 ? "rgba(14,26,52,0.45)" : "rgba(120,146,140,0.32)");
    cx.strokeStyle = "rgba(14,26,52,0.75)";
    cx.lineWidth = span(1.2, 2.6);
    line([[x, y], [x + w * 0.6, y + h * 0.2], [x + w, y + h]]);
    cx.stroke();
  }
  for (let i = 0; i < 170; i++) {
    const x = span(-10, 230);
    const y = 296 + x * 0.32 + span(-8, 34);
    cx.strokeStyle = rnd() < 0.5 ? "#9aa35c" : "#33513f";
    cx.lineWidth = 2.2;
    line([[x, y], [x + span(-3, 3), y - span(7, 15)]]);
    cx.stroke();
  }
  cx.restore();
  cx.strokeStyle = INK;
  cx.lineWidth = 3.4;
  line(cape);
  cx.stroke();
  const pine = (x: number, y: number, s: number, lean: number) => {
    const trunk: [number, number][] = [];
    for (let k = 0; k <= 10; k++) {
      const u = k / 10;
      trunk.push([x + s * (lean * u * u + 0.10 * Math.sin(u * 7)), y - s * u]);
    }
    cx.strokeStyle = "#3a2420";
    trunk.slice(1).forEach((p, k) => {
      cx.lineWidth = s * 0.075 * (1.15 - k / 11);
      line([trunk[k], p]);
      cx.stroke();
    });
    const pad = (px: number, py: number, w: number) => {
      const h = w * 0.34;
      const shape: [number, number][] = [];
      for (let a = 0; a <= 24; a++) {
        const q = (a / 24) * Math.PI * 2;
        const r = 1 + 0.10 * Math.sin(q * 7 + px);
        shape.push([px + Math.cos(q) * w * 0.5 * r, py + Math.sin(q) * h * 0.5 * r * (Math.sin(q) > 0 ? 0.55 : 1)]);
      }
      closed(shape, "#21463f");
      cx.lineWidth = 1.7;
      for (let k = 0; k < w * 0.55; k++) {
        const bx = px + span(-0.47, 0.47) * w;
        const edge = Math.sqrt(Math.max(0, 1 - Math.pow((bx - px) / (w * 0.52), 2)));
        const by = py - span(-0.1, 0.95) * h * 0.5 * edge;
        cx.strokeStyle = rnd() < 0.36 ? "#8fa65f" : rnd() < 0.6 ? "#4b7558" : "#122c33";
        const tilt = (bx - px) / w * 9;
        line([[bx, by + 4], [bx + tilt + span(-3, 3), by - span(4, 9)]]);
        cx.stroke();
      }
    };
    [[0.42, -0.30, 0.42], [0.55, 0.32, 0.52], [0.72, -0.16, 0.50], [0.82, 0.30, 0.46], [0.97, 0.06, 0.56]].forEach(([u, side, w]) => {
      const [tx, ty] = trunk[Math.round(u * 10)];
      cx.strokeStyle = "#3a2420";
      cx.lineWidth = s * 0.026;
      cx.beginPath();
      cx.moveTo(tx, ty + s * 0.05);
      cx.quadraticCurveTo(tx + side * s * 0.5, ty + s * 0.05, tx + side * s, ty - s * 0.02);
      cx.stroke();
      pad(tx + side * s, ty - s * 0.04, w * s);
    });
  };
  pine(44, 304, 176, 0.42);
  pine(128, 336, 214, 0.74);
  pine(196, 372, 132, 0.62);

  for (let i = 8; i < 12; i++) swell(i);

  // Geese cross the sun.
  cx.strokeStyle = INK;
  [[520, 268], [556, 250], [592, 235], [632, 226], [560, 288], [604, 278], [672, 232]].forEach(([x, y], i) => {
    const s = 11 + (i % 3) * 2;
    cx.lineWidth = 3;
    cx.beginPath();
    cx.moveTo(x - s * 1.5, y - s * 0.5);
    cx.quadraticCurveTo(x - s * 0.5, y - s * 0.75, x, y);
    cx.quadraticCurveTo(x + s * 0.6, y - s * 0.9, x + s * 1.6, y - s * 0.35);
    cx.stroke();
  });

  // The printer's seal.
  cx.fillStyle = "#b5321f";
  cx.beginPath();
  cx.roundRect(918, 40, 44, 62, 7);
  cx.fill();
  cx.strokeStyle = "#f3e6c8";
  cx.lineWidth = 4;
  cx.beginPath();
  cx.arc(940, 60, 9, 0, 7);
  cx.stroke();
  [78, 89].forEach((y) => {
    cx.beginPath();
    cx.moveTo(926, y);
    cx.quadraticCurveTo(933, y - 7, 940, y);
    cx.quadraticCurveTo(947, y + 7, 954, y);
    cx.stroke();
  });

  // Wood grain and worn ink.
  for (let i = 0; i < 420; i++) {
    const y = span(0, 1000);
    const x = span(-100, 1000);
    cx.strokeStyle = rnd() < 0.6 ? "rgba(255,248,226,0.10)" : "rgba(18,24,44,0.07)";
    cx.lineWidth = span(0.6, 1.8);
    cx.beginPath();
    cx.moveTo(x, y);
    cx.quadraticCurveTo(x + 60, y + span(-6, 6), x + span(80, 260), y + span(-3, 3));
    cx.stroke();
  }
  cx.restore();
}

function Print(props: { scale: number }) {
  const k = () => props.scale;
  const caption = () => ({ position: "absolute", top: 368 * k(), fontFamily: "Menlo", fontSize: 14 * k(), lineHeight: 20 * k(), color: "#7a7d7a" }) as const;
  return (
    <View style={{ position: "absolute", left: 0, top: 0, width: PRINT.width * k(), height: PRINT.height * k(), backgroundColor: "#fefefd" }}>
      <Canvas draw={(cx, { width }) => drawCape(cx, width)} style={{ position: "absolute", left: PRINT.border * k(), top: PRINT.border * k(), width: PRINT.picture * k(), height: PRINT.picture * k() }} />
      <Text style={{ ...caption(), left: 17.5 * k() }}>pine-cape.jpg</Text>
      <Text style={{ ...caption(), right: 17.5 * k() }}>2.4 MB</Text>
    </View>
  );
}

function Shredder() {
  const scale = () => Math.min(windowSize().width / 640, windowSize().height / BOARD.height, 1.25);
  const left = () => (windowSize().width - BOARD.width * scale()) / 2;
  const top = () => (windowSize().height - BOARD.height * scale()) * 0.4;

  /** How far the print has come down, in points: the drag, the motor and the springs all move it. */
  const y = createAnimatedValue(0);
  const side = createAnimatedValue(0);
  /** The deepest the print has been, which is how far it is cut. */
  const cut = createAnimatedValue(0);
  const fall = createAnimatedValue(0);
  const swing = createAnimatedValue(0);
  const motor = createAnimatedValue(0);
  const veil = createAnimatedValue(1);
  const limit = signal(GRIP);
  const phase = signal<"rest" | "held" | "feeding" | "gone">("rest");

  let deepest = 0;
  let grabbed = 0;
  let page = 0;
  let touched = false;
  let dragged = false;
  /** Counts what happens to the print, so that what was waiting knows it is out of date. */
  let turn = 0;

  const wait = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
  const swung = (velocity: number) => {
    if (!reduceMotion()) swing.spring(0, { stiffness: 60, damping: 2.6, velocity });
  };

  /** The cuts close from where they begin down to the print's end. */
  const mend = (delay = 0) => {
    if (deepest <= GRIP - 30) return;
    deepest = 0;
    cut.timing(80, { duration: reduceMotion() ? 0 : 540, delay, easing: Easing.in(Easing.quad) });
  };

  const home = (velocity = 0) => {
    phase.set("rest");
    limit.set(GRIP);
    y.spring(0, { ...SETTLE, velocity });
    side.spring(0, SETTLE);
    mend(180);
  };

  const feed = async (from: number) => {
    const mine = ++turn;
    phase.set("feeding");
    limit.set(DONE);
    y.set(from * scale());
    side.spring(0, SETTLE);
    motor.timing(1, { duration: 90 });
    if (reduceMotion()) {
      await veil.timing(0, { duration: 220 });
      if (mine !== turn) return;
      phase.set("gone");
      await wait(400);
    } else {
      // The rollers snatch it, then draw it in at their own pace.
      const { finished } = await Animated.sequence([
        Animated.timing(y, { toValue: (from + 18) * scale(), duration: 110, easing: Easing.linear }),
        Animated.timing(y, { toValue: DONE * scale(), duration: ((DONE - from - 18) / SPEED) * 1000, easing: Easing.linear }),
      ]).start();
      if (!finished || mine !== turn) return;
      phase.set("gone");
      motor.timing(0, { duration: 120 });
      await fall.timing(1.36, { duration: 1360, easing: Easing.linear });
    }
    motor.set(0);
    // A fresh print drops in from above.
    deepest = 0;
    cut.set(0);
    limit.set(GRIP);
    y.set(reduceMotion() ? 0 : -(PRINT.y + PRINT.height + 24) * scale() - top());
    fall.set(0);
    phase.set("rest");
    if (reduceMotion()) veil.timing(1, { duration: 220 });
    else y.spring(0, SETTLE);
  };

  /** Takes hold of the print where it is, and the motor lets go. */
  const hold = (at: number) => {
    turn++;
    deepest = Math.max(deepest, at);
    cut.set(deepest);
    limit.set(Math.max(at, GRIP));
    if (phase() === "feeding") swung(-40);
    phase.set("held");
    motor.timing(0, { duration: 90 });
    veil.set(1);
  };

  const press = async (e: GestureResponderEvent) => {
    touched = true;
    dragged = false;
    page = e.pageY;
    if (phase() !== "feeding") return;
    const { value } = await y.stop();
    grabbed = value;
    if (!dragged) hold(value / scale());
  };

  const grab = (e: PanEvent) => {
    dragged = true;
    grabbed = e.value?.y ?? 0;
    hold(grabbed / scale());
  };

  // Out of the slot, the cuts close while the print is still in the hand.
  const watch = (e: GestureResponderEvent) => {
    if (dragged && phase() === "held" && grabbed + e.pageY - page < 38 * scale()) mend();
  };

  const release = async () => {
    if (dragged || phase() !== "held") return;
    const at = (await y.getValue()) / scale();
    if (!dragged && phase() === "held") feed(at);
  };

  const drop = (e: PanEvent) => {
    const free = (e.value?.y ?? 0) / scale();
    const at = Math.min(free, limit()) + 0.16 * Math.max(free - limit(), 0);
    if (at > BITE && e.velocity.y > -700) feed(at);
    else home(e.velocity.y);
  };

  /** Without a drag: a press sends the print down, and a key also calls it back. */
  const toggle = async () => {
    const byHand = touched;
    touched = false;
    if (phase() === "rest") {
      const mine = ++turn;
      phase.set("held");
      await y.timing(90 * scale(), { duration: reduceMotion() ? 0 : 420, easing: Easing.inOut(Easing.quad) });
      if (mine === turn) feed(90);
    } else if (phase() === "feeding" && !byHand) {
      const { value } = await y.stop();
      hold(value / scale());
      home();
    }
  };

  return (
    <View style={{ flex: 1, overflow: "hidden", backgroundColor: "#f9fbf9" }}>
      <ShaderEffect
        source={SCENE}
        paused={reduceMotion() || phase() === "rest"}
        uniforms={{ scale: scale(), origin: [left(), top()], y, limit: limit(), cut, fall, swing, side: side.interpolate({ inputRange: [-400, 0, 400], outputRange: [-34, 0, 34] }), motor, veil }}
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, pointerEvents: "none" }}
      >
        <Print scale={scale()} />
      </ShaderEffect>
      {/* What the hand holds: the part of the print above the slot. */}
      <View style={{ position: "absolute", left: 0, right: 0, top: 0, height: top() + SLOT * scale(), overflow: "hidden", pointerEvents: "box-none" }}>
        <View
          role="button"
          focusable
          testID="print"
          accessibilityLabel={phase() === "feeding" ? "Pull pine-cape.jpg back out" : "Shred pine-cape.jpg"}
          pan={{ x: side, y }}
          onPanStart={grab}
          onPanEnd={drop}
          onTouchStart={press}
          onTouchMove={watch}
          onTouchEnd={release}
          onPress={toggle}
          class="focus-visible:outline-2 focus-visible:outline-[#2f6db5]"
          style={{
            position: "absolute",
            left: left() + PRINT.x * scale(),
            top: top() + PRINT.y * scale(),
            width: PRINT.width * scale(),
            height: PRINT.height * scale(),
            borderRadius: 2,
            cursor: phase() === "held" ? "grabbing" : "grab",
            translate: [0, y],
          }}
        />
      </View>
    </View>
  );
}

function App() {
  setColorScheme("light");
  return <Shredder />;
}

mount(App);
