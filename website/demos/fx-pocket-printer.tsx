// Recreated from Pocket printer that feeds out posters by Best Designs On X: https://kitesmotion.com/a/pocket-printer-that-feeds-out-posters-165882

import {
  Canvas,
  type CanvasGradient,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  Easing,
  mount,
  reduceMotion,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

// A pocket printer that feeds out posters. Print sends the finished sheet away:
// its corner curls over, it comes off and sails out as the next one rises. The
// arrows draw the sheet back in and feed out its neighbor.
//
// The printer and its keys are ordinary views. Over them one `ShaderEffect`
// draws the slot and the paper: its children are the posters, which the shader
// bends, folds and lights. One animated `clock`, in seconds, runs both films.

/** The board the scene is laid out on; it is scaled to fit the window. */
const BOARD = { width: 720, height: 900 };
const COUNT = 4;

/** The size a poster is drawn at, and its picture's place on it. */
const SHEET = { width: 328, height: 384, left: 17, top: 130, wide: 294, tall: 237 };

function drawPoster(cx: CanvasRenderingContext2D, index: number) {
  let seed = 11 + index * 97;
  const rnd = () => ((seed = (seed * 48271) % 2147483647), seed / 2147483647);
  const BLACK = "#171612";
  const CREAM = "#f6f4ea";
  const disc = (x: number, y: number, r: number, color: string | CanvasGradient) => {
    cx.fillStyle = color;
    cx.beginPath();
    cx.arc(x, y, r, 0, Math.PI * 2);
    cx.fill();
  };
  cx.fillStyle = CREAM;
  cx.fillRect(0, 0, SHEET.width, SHEET.height);
  cx.fillStyle = BLACK;
  cx.font = "700 10.5px 'Helvetica Neue', Arial, sans-serif";
  cx.fillText(`N° 0${index + 1}`, 17, 27);
  cx.fillRect(17, 35, 294, 1.3);
  // The title is set to the full measure.
  cx.save();
  cx.font = "900 68px 'Arial Black', 'Helvetica Neue', Arial, sans-serif";
  const title = ["Honk.", "Orbit.", "Citrus.", "Tempo."][index];
  const run = cx.measureText(title).width;
  cx.translate(14, 113);
  cx.scale(Math.min(300 / run, 1.34), 1);
  cx.fillText(title, 0, 0);
  cx.restore();

  const { left, top, wide, tall } = SHEET;
  cx.save();
  cx.beginPath();
  cx.rect(left, top, wide, tall);
  cx.clip();
  cx.translate(left, top);
  if (index === 0) {
    // A goose with something to say.
    cx.fillStyle = "#f7b500";
    cx.fillRect(0, 0, wide, tall);
    cx.fillStyle = CREAM;
    cx.beginPath();
    cx.moveTo(-6, 244);
    cx.bezierCurveTo(-4, 190, 30, 172, 62, 170);
    cx.bezierCurveTo(88, 168, 88, 136, 82, 108);
    cx.bezierCurveTo(70, 50, 98, 22, 136, 22);
    cx.bezierCurveTo(176, 22, 196, 48, 190, 82);
    cx.bezierCurveTo(186, 106, 160, 118, 158, 150);
    cx.bezierCurveTo(156, 186, 172, 206, 168, 244);
    cx.closePath();
    cx.fill();
    // The open bill.
    cx.fillStyle = "#f0501f";
    cx.beginPath();
    cx.moveTo(178, 42);
    cx.bezierCurveTo(210, 36, 240, 34, 268, 20);
    cx.bezierCurveTo(276, 18, 280, 26, 274, 34);
    cx.bezierCurveTo(254, 58, 222, 70, 188, 74);
    cx.closePath();
    cx.fill();
    cx.beginPath();
    cx.moveTo(189, 78);
    cx.bezierCurveTo(212, 80, 236, 90, 256, 108);
    cx.bezierCurveTo(262, 116, 256, 122, 248, 120);
    cx.bezierCurveTo(222, 114, 196, 108, 180, 98);
    cx.closePath();
    cx.fill();
    cx.fillStyle = BLACK;
    cx.beginPath();
    cx.moveTo(184, 74);
    cx.quadraticCurveTo(212, 72, 232, 63);
    cx.quadraticCurveTo(226, 78, 236, 92);
    cx.quadraticCurveTo(212, 80, 184, 82);
    cx.closePath();
    cx.fill();
    cx.fillStyle = BLACK;
    cx.beginPath();
    cx.ellipse(222, 45, 6, 2.6, -0.28, 0, Math.PI * 2);
    cx.fill();
    disc(150, 58, 17, BLACK);
    disc(156, 52, 5.6, CREAM);
    // A bow tie, slightly undone.
    cx.fillStyle = "#1f3fe0";
    [[-1, -0.14], [1, 0.16]].forEach(([side, tilt]) => {
      cx.save();
      cx.translate(118, 160);
      cx.rotate(tilt);
      cx.scale(side, 1);
      cx.beginPath();
      cx.moveTo(0, 0);
      cx.bezierCurveTo(16, -24, 44, -28, 50, -18);
      cx.bezierCurveTo(56, -4, 56, 12, 48, 22);
      cx.bezierCurveTo(38, 28, 16, 20, 0, 0);
      cx.fill();
      cx.restore();
    });
    disc(118, 160, 11, "#17309f");
    // The honk itself.
    cx.fillStyle = BLACK;
    [-0.42, -0.14, 0.14, 0.42].forEach((a, i) => {
      cx.save();
      cx.translate(246, 74);
      cx.rotate(a);
      cx.beginPath();
      cx.moveTo(i % 3 ? 14 : 24, -2);
      cx.lineTo(i % 3 ? 62 : 58, -5.5);
      cx.lineTo(i % 3 ? 62 : 58, 5.5);
      cx.lineTo(i % 3 ? 14 : 24, 2);
      cx.fill();
      cx.restore();
    });
  } else if (index === 1) {
    // One planet, its ring passing behind and in front, and a moon.
    cx.fillStyle = "#e8472a";
    cx.fillRect(0, 0, wide, tall);
    const ring = (start: number, end: number) => {
      cx.lineWidth = 17;
      cx.strokeStyle = BLACK;
      cx.beginPath();
      cx.ellipse(140, 128, 124, 31, -0.34, start, end);
      cx.stroke();
    };
    ring(Math.PI, Math.PI * 2);
    disc(140, 128, 78, CREAM);
    ring(0, Math.PI);
    disc(258, 186, 17, CREAM);
  } else if (index === 2) {
    // Half an orange, larger than the page.
    cx.fillStyle = "#1f7a52";
    cx.fillRect(0, 0, wide, tall);
    disc(147, 250, 190, "#f58a1f");
    disc(147, 250, 170, CREAM);
    cx.fillStyle = "#f58a1f";
    for (let i = 0; i < 5; i++) {
      cx.save();
      cx.translate(147, 250);
      cx.rotate(-Math.PI + (i + 0.5) * (Math.PI / 5));
      cx.beginPath();
      cx.moveTo(26, 0);
      cx.lineTo(134, -34);
      cx.quadraticCurveTo(151, -36, 154, -18);
      cx.quadraticCurveTo(157, 0, 154, 18);
      cx.quadraticCurveTo(151, 36, 134, 34);
      cx.closePath();
      cx.fill();
      cx.restore();
    }
  } else {
    // A metronome of three shapes.
    cx.fillStyle = "#2b46c8";
    cx.fillRect(0, 0, wide, tall);
    cx.fillStyle = CREAM;
    cx.beginPath();
    cx.moveTo(110, 34);
    cx.lineTo(184, 34);
    cx.lineTo(238, 237);
    cx.lineTo(56, 237);
    cx.closePath();
    cx.fill();
    cx.save();
    cx.translate(147, 204);
    cx.rotate(0.44);
    cx.fillStyle = BLACK;
    cx.fillRect(-5, -188, 10, 188);
    cx.beginPath();
    cx.roundRect(-25, -150, 50, 40, 7);
    cx.fill();
    cx.restore();
    disc(147, 204, 15, BLACK);
  }
  cx.restore();

  // Ink sits unevenly on the paper: pale pinholes in it, faint fibers around it.
  for (let i = 0; i < 900; i++) {
    cx.fillStyle = rnd() < 0.72 ? "rgba(255,252,240,0.22)" : "rgba(30,24,10,0.10)";
    const r = 0.25 + rnd() * 0.45;
    cx.fillRect(left + rnd() * wide, top + rnd() * tall, r, r);
  }
  for (let i = 0; i < 260; i++) {
    cx.fillStyle = "rgba(90,78,40,0.05)";
    cx.fillRect(rnd() * SHEET.width, rnd() * SHEET.height, 0.5 + rnd() * 3, 0.5);
  }
}

// Print plays from 0, turning to another poster from TURN.
const PRINTED = 1.06;
const TURN = 2;
const TURNED = 2.66;

/** A smooth curve through points of [time, value], sampled for `interpolate`. */
function through(points: [number, number][]) {
  const inputRange: number[] = [];
  const outputRange: number[] = [];
  const slope = (i: number) => {
    if (i === 0 || i === points.length - 1) return 0;
    const before = (points[i][1] - points[i - 1][1]) / (points[i][0] - points[i - 1][0]);
    const after = (points[i + 1][1] - points[i][1]) / (points[i + 1][0] - points[i][0]);
    return before * after <= 0 ? 0 : (2 * before * after) / (before + after);
  };
  for (let i = 0; i < points.length - 1; i++) {
    const [[t0, v0], [t1, v1]] = [points[i], points[i + 1]];
    const [m0, m1] = [slope(i) * (t1 - t0), slope(i + 1) * (t1 - t0)];
    for (let k = 0; k < 6; k++) {
      const u = k / 6;
      inputRange.push(t0 + (t1 - t0) * u);
      outputRange.push(v0 + m0 * u + (3 * (v1 - v0) - 2 * m0 - m1) * u * u + (2 * (v0 - v1) + m0 + m1) * u * u * u);
    }
  }
  const [t, v] = points[points.length - 1];
  return { inputRange: [...inputRange, t], outputRange: [...outputRange, v] };
}

const PAPER = /* wgsl */ `
struct Uniforms {
  scale: f32, origin: vec2f, clock: f32, old: f32, fresh: f32, fade: f32,
  rise: f32, lip: f32, lean: f32,
  fold: f32, spin: f32, move_x: f32, move_y: f32, gone: f32,
}

const SIZE = vec2f(${SHEET.width}.0, ${SHEET.height}.0);
const FOOT = vec2f(196.0, 557.0);

fn box(p: vec2f, center: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p - center) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}
fn soft(d: f32, blur: f32) -> f32 {
  let x = clamp(0.5 - d / (2.0 * blur), 0.0, 1.0);
  return x * x * (3.0 - 2.0 * x);
}
/** Color with premultiplied alpha, put over what is there. */
fn over(under: vec4f, color: vec3f, a: f32) -> vec4f { return vec4f(color * a, a) + under * (1.0 - a); }

fn poster(slot: f32, p: vec2f) -> vec3f {
  let at = clamp(p, vec2f(0.7), SIZE - 0.7) + vec2f(0.0, slot * SIZE.y);
  let c = sample_content(at * uniforms.scale / nsh.size);
  return mix(vec3f(0.965, 0.957, 0.918), c.rgb, c.a);
}

/** The light on a sheet that stands in the slot, where its foot bends forward. */
fn standing(p: vec2f, foot: f32, lip: f32) -> vec3f {
  let up = foot - p.y;
  let bend = mix(1.0, 0.95 - 0.44 * pow(clamp(1.0 - up / 17.0, 0.0, 1.0), 0.85), 1.0 - smoothstep(15.5, 18.5, up));
  let sheen = 0.040 * exp(-pow((up - 42.0) / 20.0, 2.0));
  let near = 1.0 - 0.18 * exp(-up / 5.0);
  let light = mix(near, bend + sheen, lip) * (1.0 - 0.030 * exp(-p.x / 2.6) - 0.020 * exp(-(SIZE.x - p.x) / 5.0));
  // Shade on cream paper is warm.
  return pow(vec3f(light), vec3f(0.96, 1.0, 1.10));
}

fn feeding(under: vec4f, q: vec2f, slot: f32, px: f32) -> vec4f {
  // Paper moves on line by line: the rollers' steps show a little.
  let rise = uniforms.rise + uniforms.lean * 1.3 * sin(uniforms.rise * 0.52);
  if (rise <= 0.5) { return under; }
  let up = FOOT.y - q.y;
  // Its top leans to the eye while it feeds, so it widens upwards.
  let wide = 1.0 + uniforms.lean * 0.024 * clamp(up / SIZE.y, -0.1, 1.2);
  let x = (q.x - FOOT.x - SIZE.x * 0.5) / wide + SIZE.x * 0.5 - uniforms.lean * 0.6;
  let p = vec2f(x, rise - up + uniforms.lean * 0.0045 * (x - SIZE.x * 0.5));
  let shadow = soft(box(p, vec2f(SIZE.x * 0.5 + 7.0, SIZE.y * 0.5 + 7.0), SIZE * 0.5 - vec2f(3.0, 6.0), 5.0), 12.0) * step(q.y, 552.0);
  var c = over(under, vec3f(0.23, 0.20, 0.14), 0.21 * shadow);
  let edge = min(min(p.x, SIZE.x - p.x), min(p.y, up + 0.5));
  let cover = clamp(edge / px + 0.5, 0.0, 1.0);
  if (cover <= 0.0) { return c; }
  let bow = 1.0 + uniforms.lean * 0.035 * sin(p.y * 0.016 + 0.8) * (p.x / SIZE.x - 0.4);
  return over(c, poster(slot, p) * standing(p, rise, uniforms.lip) * bow, cover);
}

/** The sheet that comes off: its corner rolls over a line that runs down across it. */
fn leaving(under: vec4f, q: vec2f, slot: f32, px: f32) -> vec4f {
  let a = radians(uniforms.spin);
  let r = q - FOOT - vec2f(uniforms.move_x, uniforms.move_y);
  let p = vec2f(r.x * cos(a) + r.y * sin(a), r.y * cos(a) - r.x * sin(a)) + vec2f(0.0, SIZE.y);
  let into = vec2f(-1.0, 1.0) * 0.70711;
  let R = 4.6 * smoothstep(0.0, 90.0, uniforms.fold) + 0.4;
  let n = (SIZE.x - p.x + p.y - uniforms.fold) * 0.70711 + 0.4 * R;
  let lift = smoothstep(0.05, 0.55, uniforms.clock);
  let alpha = 1.0 - uniforms.gone;

  var c = vec4f(0.0);
  let drift = vec2f(7.0 + 10.0 * lift, 7.0 + 16.0 * lift);
  let slid = p - drift;
  let cut = -((SIZE.x - slid.x + slid.y - uniforms.fold) * 0.70711 + R);
  let below = max(box(slid, SIZE * 0.5, SIZE * 0.5 - 6.0, 5.0), cut);
  c = over(c, vec3f(0.23, 0.20, 0.14), (0.21 - 0.05 * lift) * soft(below, 12.0 + 16.0 * lift));

  if (n < -R - px) { return c * alpha + under * (1.0 - c.a * alpha); }
  let angle = asin(clamp(-n / R, 0.0, 1.0));
  // The sheet under the roll.
  let front = select(p - into * (R * angle + n), p, n >= 0.0);
  let edge = min(min(front.x, SIZE.x - front.x), min(front.y, SIZE.y - front.y));
  let cover = clamp(edge / px + 0.5, 0.0, 1.0) * clamp((n + R) / px + 0.5, 0.0, 1.0);
  let still = 1.0 - smoothstep(0.0, 0.05, uniforms.clock);
  // Turned over, the corner lies above it.
  let s = select(R * (3.14159 - angle), 3.14159 * R + n, n >= 0.0);
  let back = p - into * (s + n);
  let flap = min(min(back.x, SIZE.x - back.x), min(back.y, SIZE.y - back.y));
  if (cover > 0.0) {
    var ink = poster(slot, front) * standing(front, SIZE.y, still);
    ink *= 1.0 - 0.40 * sin(angle) * step(n, 0.0);
    // The corner's shadow falls to the left and down.
    let far = p - into * (3.14159 * R + 2.0 * n) + vec2f(-3.0, 3.0);
    let gap = min(SIZE.x - far.x, far.y);
    ink *= 1.0 - 0.34 * smoothstep(3.0, 40.0, uniforms.fold) * exp(-max(-gap, 0.0) / (3.0 + 4.5 * lift)) * step(0.0, n) - 0.10 * soft(-gap - 6.0, 26.0) * step(0.0, n) * lift;
    c = over(c, ink, cover);
  }
  let shown = clamp(flap / px + 0.5, 0.0, 1.0) * clamp((n + R) / px + 0.5, 0.0, 1.0);
  if (shown > 0.0 && uniforms.fold > 0.5) {
    // The back is bare paper, and what is printed on the front shows through a little.
    let ghost = poster(slot, back);
    let bare = vec3f(0.975, 0.962, 0.905);
    let round = clamp((n + R) / (2.0 * R), 0.0, 1.0);
    let away = max(n, 0.0);
    var lit = 0.80 + 0.125 * round + 0.085 * smoothstep(0.0, 34.0, away);
    lit += 0.02 * exp(-pow((away - 46.0) / 22.0, 2.0));
    c = over(c, mix(bare, bare * ghost, 0.17) * lit, shown);
  }
  return c * alpha + under * (1.0 - c.a * alpha);
}

fn shade(uv: vec2f) -> vec4f {
  let q = (uv * nsh.size - uniforms.origin) / uniforms.scale;
  let px = 1.0 / (uniforms.scale * nsh.scale);
  var c = vec4f(0.0);
  // The slot, cut into the body: dark inside, with a lit lower lip.
  let slot = box(q, vec2f(360.0, 558.6), vec2f(188.6, 9.6), 9.6);
  if (slot < 6.0) {
    c = over(c, vec3f(1.0, 1.0, 0.99), 0.95 * smoothstep(3.2, 1.4, slot) * smoothstep(556.0, 566.0, q.y));
    c = over(c, vec3f(0.42, 0.41, 0.38), 0.85 * clamp((1.3 - slot) / px + 0.5, 0.0, 1.0));
    let deep = mix(vec3f(0.090, 0.084, 0.068), vec3f(0.165, 0.155, 0.130), smoothstep(549.0, 568.0, q.y));
    c = over(c, deep, clamp(-slot / px + 0.5, 0.0, 1.0));
  }
  let t = uniforms.clock;
  let turning = t >= ${TURN}.0;
  let up = select(uniforms.fresh, uniforms.old, turning && t < 2.255);
  if (!turning && t < 0.30) {
    c = mix(c, leaving(c, q, uniforms.old, px), uniforms.fade);
  } else {
    if (q.y < FOOT.y + 1.0) { c = mix(c, feeding(c, q, up, px), uniforms.fade); }
    if (!turning && uniforms.gone < 1.0) { c = leaving(c, q, uniforms.old, px); }
  }
  return vec4f(c.rgb / max(c.a, 0.0001), c.a);
}`;

function Mark(props: { size: number }) {
  return (
    <Canvas
      style={{ width: props.size * 1.15, height: props.size }}
      draw={(cx, { height: h }) => {
        cx.fillStyle = "#2a2925";
        cx.beginPath();
        cx.arc(h * 0.5, h * 0.5, h * 0.5, Math.PI / 2, -Math.PI / 2);
        cx.fill();
        cx.beginPath();
        cx.roundRect(h * 0.6, 0, h * 0.5, h * 0.44, [0, h * 0.22, h * 0.22, 0]);
        cx.roundRect(h * 0.6, h * 0.56, h * 0.5, h * 0.44, [0, h * 0.22, h * 0.22, 0]);
        cx.fill();
      }}
    />
  );
}

function Glyph(props: { name: "back" | "next" | "print"; size: number }) {
  return (
    <Canvas
      style={{ width: props.size, height: props.size, pointerEvents: "none" }}
      draw={(cx, { width }) => {
        cx.scale(width / 24, width / 24);
        cx.lineCap = "round";
        cx.lineJoin = "round";
        cx.lineWidth = 2;
        cx.strokeStyle = props.name === "print" ? "#fff6f2" : "#2a2925";
        cx.beginPath();
        if (props.name === "print") {
          cx.moveTo(6.5, 8.5);
          cx.lineTo(6.5, 2.5);
          cx.lineTo(17.5, 2.5);
          cx.lineTo(17.5, 8.5);
          cx.moveTo(6.5, 18);
          cx.lineTo(4.5, 18);
          cx.quadraticCurveTo(2, 18, 2, 15.5);
          cx.lineTo(2, 11);
          cx.quadraticCurveTo(2, 8.5, 4.5, 8.5);
          cx.lineTo(19.5, 8.5);
          cx.quadraticCurveTo(22, 8.5, 22, 11);
          cx.lineTo(22, 15.5);
          cx.quadraticCurveTo(22, 18, 19.5, 18);
          cx.lineTo(17.5, 18);
          cx.rect(6.5, 14, 11, 8);
        } else {
          const d = props.name === "back" ? -1 : 1;
          cx.moveTo(12 - 4 * d, 4);
          cx.lineTo(12 + 4 * d, 12);
          cx.lineTo(12 - 4 * d, 20);
        }
        cx.stroke();
      }}
    />
  );
}

function Printer() {
  const scale = () => Math.min(windowSize().width / 490, windowSize().height / BOARD.height, 1.2);
  const left = () => (windowSize().width - BOARD.width * scale()) / 2;
  const top = () => (windowSize().height - BOARD.height * scale()) / 2;
  const z = (n: number) => n * scale();

  const clock = createAnimatedValue(0);
  const fade = createAnimatedValue(1);
  /** The posters in the two sheets, and which of them stands in the slot. */
  const sheets = [signal(0), signal(1)];
  const old = signal(0);
  const fresh = signal(0);
  const shown = signal(0);
  const busy = signal(false);
  /** One more press while the printer works is kept for when it is done. */
  let queued: (() => void) | undefined;

  const film = (points: [number, number][]) => clock.interpolate(through(points));
  const rise = film([[0, 0], [0.31, 0], [0.35, 11], [0.417, 62], [0.483, 114], [0.55, 170], [0.617, 221], [0.683, 270], [0.75, 316], [0.817, 358], [0.87, 384], [0.91, 388], [0.98, 384], [PRINTED, 384], [TURN, 384], [TURN + 0.02, 372], [TURN + 0.067, 303], [TURN + 0.133, 193], [TURN + 0.2, 73], [TURN + 0.24, 10], [TURN + 0.255, 0], [TURN + 0.30, 45], [TURN + 0.367, 141], [TURN + 0.433, 231], [TURN + 0.50, 316], [TURN + 0.555, 382], [TURN + 0.59, 389], [TURN + 0.635, 384], [TURNED, 384]]);
  const lip = film([[0, 1], [0.05, 0], [0.86, 0], [0.96, 1], [PRINTED, 1], [TURN, 1], [TURN + 0.035, 0], [TURN + 0.53, 0], [TURN + 0.62, 1], [TURNED, 1]]);
  const lean = film([[0, 0], [0.3, 0.6], [0.45, 1], [0.8, 1], [0.95, 0], [PRINTED, 0], [TURN, 0], [TURN + 0.05, 0.7], [TURN + 0.25, 1], [TURN + 0.5, 1], [TURN + 0.61, 0], [TURNED, 0]]);
  const fold = film([[0, 0], [0.05, 16], [0.085, 38], [0.15, 92], [0.217, 148], [0.283, 198], [0.35, 236], [0.417, 252], [0.483, 258], [0.62, 264], [PRINTED, 264]]);
  const spin = film([[0, 0], [0.085, -0.3], [0.15, -2.1], [0.217, -4.3], [0.283, -7.6], [0.35, -11.4], [0.417, -14.6], [0.483, -17.9], [0.55, -22], [0.62, -27], [PRINTED, -27]]);
  const moveX = film([[0, 0], [0.217, -1], [0.283, -5], [0.35, -18], [0.417, -43], [0.483, -76], [0.55, -108], [0.62, -146], [PRINTED, -146]]);
  const moveY = film([[0, 0], [0.05, -1], [0.15, -6], [0.217, -9.5], [0.283, -15], [0.35, -24], [0.417, -41], [0.483, -63], [0.55, -91], [0.62, -124], [PRINTED, -124]]);
  const gone = film([[0, 0], [0.43, 0], [0.483, 0.10], [0.55, 0.50], [0.615, 1], [PRINTED, 1]]);

  const play = async (step: number, from: number, to: number) => {
    if (busy()) {
      queued = () => play(step, from, to);
      return;
    }
    busy.set(true);
    const next = (shown() + step + COUNT) % COUNT;
    const spare = 1 - old();
    if (sheets[spare]() !== next) sheets[spare].set(next);
    if (reduceMotion()) {
      await fade.timing(0, { duration: 140 });
      old.set(spare);
      fresh.set(spare);
      await fade.timing(1, { duration: 180 });
    } else {
      clock.set(from);
      fresh.set(spare);
      await clock.timing(to, { duration: (to - from) * 1000, easing: Easing.linear });
      old.set(spare);
    }
    shown.set(next);
    busy.set(false);
    const more = queued;
    queued = undefined;
    if (more) more();
    // The next poster is ready before Print asks for it.
    else sheets[1 - spare].set((next + 1) % COUNT);
  };
  const print = () => play(1, 0, PRINTED);
  const turn = (step: number) => play(step, TURN, TURNED);

  const key = () =>
    ({
      position: "absolute",
      top: z(644),
      height: z(56),
      borderRadius: z(16),
      alignItems: "center",
      justifyContent: "center",
      transitionProperty: "translate, boxShadow",
      transitionDuration: 90,
    }) as const;
  const pale = () =>
    ({
      ...key(),
      width: z(69.5),
      backgroundImage: "linear-gradient(180deg, #fcfaf6, #e8e6e0)",
      boxShadow: `inset 0 ${z(1.4)}px ${z(1)}px #ffffff, inset 0 0 0 ${z(0.8)}px rgba(120,116,106,0.32), 0 ${z(6)}px 0 #c6c4bd, 0 ${z(7)}px 0 #85837b, 0 ${z(10)}px ${z(9)}px rgba(84,78,64,0.38)`,
    }) as const;
  const palePressed = () => ({ translate: [0, z(4)] as [number, number], boxShadow: `inset 0 ${z(3)}px ${z(4)}px rgba(90,86,74,0.30), inset 0 0 0 ${z(0.8)}px rgba(120,116,106,0.40), 0 ${z(2)}px 0 #c6c4bd, 0 ${z(3)}px 0 #85837b, 0 ${z(4)}px ${z(4)}px rgba(84,78,64,0.34)` });

  return (
    <View style={{ flex: 1, overflow: "hidden", backgroundColor: "#ebe9e5", backgroundImage: "radial-gradient(circle farthest-corner at 50% 36%, #f6f4f2, #f0eeeb 48%, #e5e3df)" }}>
      <View style={{ position: "absolute", left: left(), top: top(), width: z(BOARD.width), height: z(BOARD.height) }}>
        <View
          style={{
            position: "absolute",
            left: z(136),
            top: z(511),
            width: z(448),
            height: z(226),
            borderRadius: z(43),
            backgroundImage: "linear-gradient(180deg, #f3f2ee, #ecebe6 22%, #e0deda 68%, #d4d3cc 90%)",
            boxShadow: `inset 0 ${z(2)}px ${z(2)}px rgba(255,255,255,0.95), inset 0 ${z(-9)}px ${z(9)}px ${z(-3)}px rgba(112,106,90,0.30), inset 0 ${z(-2)}px ${z(2)}px rgba(255,255,255,0.30), 0 ${z(1.5)}px ${z(2.5)}px rgba(70,64,50,0.50), 0 ${z(9)}px ${z(14)}px rgba(84,76,60,0.30), 0 ${z(26)}px ${z(44)}px rgba(96,88,70,0.22)`,
          }}
        />
        <View style={{ position: "absolute", left: z(172), top: z(595), height: z(20), flexDirection: "row", alignItems: "center", gap: z(9) }}>
          <Mark size={z(17)} />
          <Text style={{ fontSize: z(18), lineHeight: z(20), fontWeight: "700", letterSpacing: z(-0.55), color: "#2a2925" }}>Tiny Press</Text>
        </View>
        <View style={{ position: "absolute", right: z(BOARD.width - 548.5), top: z(595), height: z(20), flexDirection: "row", alignItems: "center", gap: z(11) }}>
          <Text accessibilityLiveRegion="polite" accessibilityLabel={`Poster ${shown() + 1} of ${COUNT}`} style={{ fontFamily: "Menlo", fontSize: Math.max(11, z(12)), lineHeight: z(20), letterSpacing: z(1.1), color: "#62605a" }}>{`0${shown() + 1} / 0${COUNT}`}</Text>
          <View
            style={{
              width: z(11.5),
              height: z(11.5),
              borderRadius: z(6),
              backgroundColor: busy() ? "#cfe0c4" : "#8fff5a",
              boxShadow: busy() ? `inset 0 ${z(1)}px ${z(2)}px rgba(60,80,40,0.22), inset 0 0 0 ${z(1)}px rgba(90,120,70,0.18)` : `inset 0 ${z(1.4)}px ${z(2)}px rgba(30,90,10,0.55), inset 0 0 0 ${z(1.2)}px rgba(70,150,40,0.50), 0 0 ${z(5)}px rgba(130,240,80,0.45)`,
              transitionProperty: "backgroundColor, boxShadow",
              transitionDuration: 120,
            }}
          />
        </View>
        <Button accessibilityLabel="Previous poster" testID="back" onPress={() => turn(-1)} class="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2f6db5]" activeStyle={palePressed()} style={{ ...pale(), left: z(172.5) }}>
          <Glyph name="back" size={z(20)} />
        </Button>
        <Button accessibilityLabel="Next poster" testID="next" onPress={() => turn(1)} class="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2f6db5]" activeStyle={palePressed()} style={{ ...pale(), left: z(252) }}>
          <Glyph name="next" size={z(20)} />
        </Button>
        <Button
          testID="print"
          onPress={print}
          class="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2f6db5]"
          activeStyle={{ translate: [0, z(4)], boxShadow: `inset 0 ${z(4)}px ${z(5)}px rgba(110,22,4,0.60), inset 0 0 0 ${z(1)}px rgba(150,34,10,0.55), 0 ${z(2)}px 0 #b93218, 0 ${z(3)}px 0 #7f2412, 0 ${z(4)}px ${z(4)}px rgba(84,58,44,0.34)` }}
          style={{
            ...key(),
            left: z(395),
            width: z(153),
            flexDirection: "row",
            gap: z(14),
            backgroundImage: "linear-gradient(180deg, #ee6741, #f15d35 30%, #ed431f)",
            boxShadow: `inset 0 ${z(1.6)}px ${z(1)}px rgba(255,178,150,0.75), inset 0 0 0 ${z(1)}px rgba(176,50,24,0.42), 0 ${z(6)}px 0 #bd3519, 0 ${z(7)}px 0 #852d19, 0 ${z(10)}px ${z(9)}px rgba(84,66,54,0.40)`,
          }}
        >
          <Glyph name="print" size={z(23)} />
          <Text style={{ fontSize: z(18), lineHeight: z(24), fontWeight: "700", letterSpacing: z(-0.3), color: "#fff6f2", textShadow: `0 ${z(1)}px ${z(1)}px rgba(120,24,4,0.45)` }}>Print</Text>
        </Button>
      </View>
      <ShaderEffect
        source={PAPER}
        uniforms={{ scale: scale(), origin: [left(), top()], clock, old: old(), fresh: fresh(), fade, rise, lip, lean, fold, spin, move_x: moveX, move_y: moveY, gone }}
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, pointerEvents: "none" }}
      >
        <Each of={[0, 1]}>
          {(slot) => (
            <Canvas
              style={{ position: "absolute", left: 0, top: z(SHEET.height * slot()), width: z(SHEET.width), height: z(SHEET.height) }}
              draw={(cx, { width }) => {
                cx.scale(width / SHEET.width, width / SHEET.width);
                drawPoster(cx, sheets[slot()]());
              }}
            />
          )}
        </Each>
      </ShaderEffect>
    </View>
  );
}

function App() {
  setColorScheme("light");
  return <Printer />;
}

mount(App);
