// Inspired by Frosted album case with a spinning disc by 渣渣的赛博宇宙 (@leppppp1): https://kitesmotion.com/a/frosted-album-case-with-a-spinning-disc-122642
//
// Tickets kept in a frosted wallet. Its cover hides the seat and the code from
// people nearby; lift it, with a tap or by its edge, and the ticket comes into
// focus while the pass for the gate slides out below.
//
// One shader draws the wallet by meeting a ray per point with four sheets: the
// back, the pass, the ticket and the hinged cover, which blurs what lies behind
// it. One animated value is the cover's edge, so the finger holds it directly
// and it can be stopped or turned back at any moment. The shader's children are
// never seen: they are the printed ticket, its pass and the words on the cover.
//
// What to take: SCENE draws the wallet from the cover's edge. `ticket`, `code`,
// `pass` and `words` print what it holds, on canvases.
import {
  Canvas,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  Easing,
  mount,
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

type Event = {
  title: [string, string];
  kind: string;
  venue: string;
  /** What the cover says for everyone to see. */
  day: string;
  time: string;
  doors: string;
  gate: string;
  row: string;
  seat: string;
  ink: string;
  paper: string;
  accent: string;
  /** The frosted cover's color. */
  haze: [number, number, number];
  draw(cx: CanvasRenderingContext2D, event: Event): void;
};

const round = (cx: CanvasRenderingContext2D, x: number, y: number, r: number, from = 0, to = Math.PI * 2) => {
  cx.beginPath();
  cx.arc(x, y, r, from, to);
  cx.fill();
};

const EVENTS: Event[] = [
  {
    title: ["Paper", "Lanterns"],
    kind: "Concert",
    venue: "Main Hall",
    day: "Tonight",
    time: "20:00",
    doors: "19:15",
    gate: "C",
    row: "8",
    seat: "14",
    ink: "#fbf3e2",
    paper: "#1f5a46",
    accent: "#f2b64c",
    haze: [0.8, 0.87, 0.83],
    draw(cx, e) {
      cx.fillStyle = e.accent;
      round(cx, 246, 58, 32);
      cx.fillStyle = "#e9824a";
      round(cx, 212, 112, 20);
      cx.fillStyle = "#f7dca0";
      round(cx, 266, 124, 13);
    },
  },
  {
    title: ["The Small", "Hours"],
    kind: "Theatre",
    venue: "Small Stage",
    day: "Fri 14 Jan",
    time: "19:30",
    doors: "19:00",
    gate: "A",
    row: "3",
    seat: "21",
    ink: "#fff1e8",
    paper: "#a8452f",
    accent: "#ffc9a3",
    haze: [0.9, 0.82, 0.77],
    draw(cx, e) {
      cx.fillStyle = e.accent;
      round(cx, 242, 84, 42);
      cx.fillStyle = e.paper;
      round(cx, 259, 72, 39);
    },
  },
  {
    title: ["Open", "Water"],
    kind: "Film",
    venue: "Screen 4",
    day: "Sun 2 Feb",
    time: "17:45",
    doors: "17:20",
    gate: "2",
    row: "F",
    seat: "9",
    ink: "#eef4fb",
    paper: "#24407a",
    accent: "#8fc1ee",
    haze: [0.8, 0.85, 0.91],
    draw(cx, e) {
      cx.fillStyle = e.accent;
      round(cx, 236, 92, 46, Math.PI, 0);
      cx.fillRect(190, 100, 92, 7);
      cx.fillRect(204, 114, 64, 7);
      cx.fillRect(218, 128, 36, 7);
    },
  },
];

const FACE = "'Avenir Next', Avenir, Montserrat, 'Segoe UI', system-ui, sans-serif";

// Sizes in points on a 390 wide phone. The prints lie one under the other.
const WALLET = { width: 334, height: 226 };
const TICKET = { width: 306, height: 200 };
const PASS = { width: 290, height: 188 };
const WORDS = 52;
const PASSES = 2 * TICKET.height + 4;
const LINES = PASSES + 2 * PASS.height + 4;
const PRINT = { width: 380, height: LINES + 2 * WORDS };
const SOFT = 0.2; // the ticket's small copy, for the blur

function ticket(cx: CanvasRenderingContext2D, e: Event) {
  cx.fillStyle = e.paper;
  cx.fillRect(0, 0, TICKET.width, TICKET.height);
  e.draw(cx, e);
  cx.fillStyle = e.ink;
  cx.textAlign = "left";
  cx.textBaseline = "alphabetic";
  cx.font = `600 13px ${FACE}`;
  cx.fillText(e.kind, 20, 33);
  cx.font = `700 34px ${FACE}`;
  cx.fillText(e.title[0], 19, 84);
  cx.fillText(e.title[1], 19, 121);
  cx.globalAlpha = 0.3;
  cx.fillRect(20, 147, TICKET.width - 40, 1);
  cx.globalAlpha = 1;
  cx.font = `600 14px ${FACE}`;
  cx.fillText(e.venue, 20, 174);
  cx.textAlign = "right";
  cx.fillText(`Doors ${e.doors}`, TICKET.width - 20, 174);
}

/** A stand-in for the gate's code: three corners to find it by, and a pattern of its own per event. */
function code(cx: CanvasRenderingContext2D, x: number, y: number, size: number, seed: number) {
  const n = 25, u = size / n;
  let state = seed * 7919 + 17;
  const next = () => (state = (state * 48271) % 2147483647) / 2147483647;
  const corner = (i: number, j: number) => (i < 8 && j < 8) || (i > n - 9 && j < 8) || (i < 8 && j > n - 9);
  cx.beginPath();
  for (let j = 0; j < n; j++)
    for (let i = 0; i < n; i++) if (next() > 0.52 && !corner(i, j)) cx.rect(x + i * u, y + j * u, u + 0.05, u + 0.05);
  for (const [i, j] of [
    [0, 0],
    [n - 7, 0],
    [0, n - 7],
  ]) {
    cx.rect(x + i * u, y + j * u, 7 * u, u);
    cx.rect(x + i * u, y + (j + 6) * u, 7 * u, u);
    cx.rect(x + i * u, y + (j + 1) * u, u, 5 * u);
    cx.rect(x + (i + 6) * u, y + (j + 1) * u, u, 5 * u);
    cx.rect(x + (i + 2) * u, y + (j + 2) * u, 3 * u, 3 * u);
  }
  cx.fill();
}

function pass(cx: CanvasRenderingContext2D, e: Event, index: number) {
  cx.fillStyle = "#fffdf8";
  cx.fillRect(0, 0, PASS.width, PASS.height);
  cx.fillStyle = "#17191c";
  code(cx, 18, 40, 130, index + 1);
  cx.textBaseline = "alphabetic";
  cx.textAlign = "left";
  const label = (text: string, value: string, x: number, y: number) => {
    cx.fillStyle = "#5f635f";
    cx.font = `500 12px ${FACE}`;
    cx.fillText(text, x, y);
    cx.fillStyle = "#17191c";
    cx.font = `700 26px ${FACE}`;
    cx.fillText(value, x, y + 28);
  };
  label("Gate", e.gate, 172, 52);
  label("Row", e.row, 172, 124);
  label("Seat", e.seat, 226, 124);
}

function words(cx: CanvasRenderingContext2D, e: Event) {
  cx.fillStyle = "#1d211f";
  cx.textAlign = "left";
  cx.textBaseline = "alphabetic";
  cx.font = `700 22px ${FACE}`;
  cx.fillText(e.day, 22, 24);
  cx.font = `500 14px ${FACE}`;
  cx.fillText(e.venue, 22, 44);
  cx.textAlign = "right";
  cx.font = `700 22px ${FACE}`;
  cx.fillText(e.time, WALLET.width - 22, 24);
}

const v2 = (x: number, y: number) => `vec2f(${x.toFixed(2)}, ${y.toFixed(2)})`;
const SCENE = /* wgsl */ `
struct Uniforms {
  scale: f32, edge: f32, swap: f32,
  mid: vec2f,
  haze: array<vec4f, 2>,
}
const PI = 3.14159265;
const EYE = 1500.0;
const HALF = ${v2(WALLET.width / 2, WALLET.height / 2)};
const TICKET = ${v2(TICKET.width / 2, TICKET.height / 2)};
const PASS = ${v2(PASS.width / 2, PASS.height / 2)};

var<private> col: vec3f;
var<private> px: f32;
var<private> at: vec2f;

fn hash(p: vec2f) -> f32 {
  var q = bitcast<vec2u>(vec2i(floor(p)));
  q = q * vec2u(1597334677u, 3812015801u);
  var n = (q.x ^ q.y) * 1597334677u;
  n = n ^ (n >> 15u);
  return f32(n & 0xffffffu) / 16777215.0;
}
fn put(c: vec3f, a: f32) { col = mix(col, c, clamp(a, 0.0, 1.0)); }
fn box(p: vec2f, h: vec2f, r: f32) -> f32 { let q = abs(p) - h + r; return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r; }
fn cut(d: f32) -> f32 { return clamp(0.5 - d / px, 0.0, 1.0); }
fn print(p: vec2f) -> vec4f { return sample_content(p * uniforms.scale / nsh.size); }
/** One of two prints of a size, one under the other from top: the event before and the one now. */
fn both(p: vec2f, h: vec2f, top: f32) -> vec3f {
  let q = clamp(p + h, vec2f(0.6), 2.0 * h - 0.6);
  return mix(print(q + vec2f(0.0, top)).rgb, print(q + vec2f(0.0, top + 2.0 * h.y)).rgb, uniforms.swap);
}
/** The ticket out of focus, read from its small copy. */
fn misty(p: vec2f, r: f32) -> vec3f {
  var s = vec3f(0.0);
  var w = 0.0;
  for (var i = 0; i < 22; i++) {
    let f = f32(i) + 0.5;
    let k = sqrt(f / 22.0);
    let g = exp(-1.7 * k * k);
    let q = clamp((p + TICKET + r * k * vec2f(cos(f * 2.39996), sin(f * 2.39996))) * ${SOFT}, vec2f(1.0), TICKET * ${2 * SOFT} - 1.0);
    s += g * mix(print(vec2f(312.0, 2.0) + q), print(vec2f(312.0, 52.0) + q), uniforms.swap).rgb;
    w += g;
  }
  return s / w;
}
/** A point of the plane z, in the wallet's own points. */
fn plane(z: f32) -> vec2f { return at * (1.0 - z / EYE); }
/** The soft shadow of a sheet that lies h above what it falls on: light comes from the upper left. */
fn fall(p: vec2f, size: vec2f, r: f32, h: f32, dark: f32) {
  let d = box(p - vec2f(0.22, 0.60) * h, size, r);
  let blur = 1.5 + h * 0.85;
  put(col * vec3f(0.60, 0.585, 0.56), dark * smoothstep(blur, -blur, d));
}
/** Frosted plastic over what is behind it: denser and brighter at its edge. */
fn frost(behind: vec3f, haze: vec3f, thick: f32, d: f32, y: f32) -> vec3f {
  let edge = exp(d / 9.0);
  let light = haze * (1.10 - 0.07 * y);
  var c = mix(behind, light, thick + 0.28 * edge * (1.0 - thick));
  c = mix(c, vec3f(1.0), 0.62 * exp(-pow((d + 1.3) / 0.9, 2.0)));
  return c;
}

fn shade(uv: vec2f) -> vec4f {
  let U = uniforms;
  at = (uv * nsh.size - U.mid) / U.scale;
  px = 1.0 / (nsh.scale * U.scale);
  // The cover's edge is where the finger holds it, from below to above the hinge.
  let turnBy = acos(clamp(1.0 + U.edge / (2.0 * HALF.y), -0.985, 1.0));
  let o = clamp(turnBy / 2.97, 0.0, 1.0);
  let haze = mix(U.haze[0].rgb, U.haze[1].rgb, U.swap);

  // A desk under soft light.
  col = mix(vec3f(0.925, 0.912, 0.886), vec3f(0.875, 0.860, 0.830), smoothstep(-420.0, 460.0, at.y + 0.35 * at.x));

  // The cover: hinged on the wallet's upper edge.
  let hinge = vec2f(-HALF.y, 5.0);                     // y, z
  let U_ = vec2f(cos(turnBy), sin(turnBy));
  let N = vec2f(-U_.y, U_.x);
  let ray = vec2f(at.y, -EYE);
  let facing = dot(ray, N);
  let t = dot(hinge - vec2f(0.0, EYE), N) / facing;
  let hit = vec2f(0.0, EYE) + ray * t;
  let c = vec2f(at.x * t, dot(hit - hinge, U_) - HALF.y);
  let cd = box(c, HALF, 18.0);
  let high = 2.0 * HALF.y * U_.y;                      // how far its edge stands up

  let b = plane(0.0);
  let bd = box(b, HALF, 18.0);
  // Shadows on the desk: the wallet's, and the lifted cover's.
  fall(b, HALF, 18.0, 7.0, 0.55);
  let reach = 2.0 * HALF.y * U_.x * 0.5;
  fall(b - vec2f(0.0, -HALF.y + reach), vec2f(HALF.x, abs(reach) + 1.0), 18.0, 4.0 + high * 0.35, 0.34 * smoothstep(0.0, 0.25, o));
  put(frost(col, haze, 0.78, bd, 0.5 + 0.5 * b.y / HALF.y), cut(bd));

  // The pass slides out of the pocket, under the ticket.
  let out = smoothstep(0.30, 1.0, o);
  let p = plane(3.0) - vec2f(0.0, 176.0 * out);
  let pd = box(p, PASS, 8.0);
  fall(p, PASS, 8.0, 5.0, 0.55);
  put(both(p, PASS, ${PASSES}.0), cut(pd));
  // The pocket's lower edge lies over it.
  let lip = max(bd, HALF.y - 15.0 - b.y);
  put(frost(col, haze, 0.62, max(bd, -100.0), 1.0), cut(lip));
  put(vec3f(1.0), 0.65 * cut(abs(b.y - HALF.y + 15.0) - 0.5) * cut(bd));

  // The ticket.
  let q = plane(5.0) - vec2f(0.0, -5.0);
  let qd = box(q, TICKET, 9.0);
  fall(q, TICKET, 9.0, 4.0, 0.45);
  put(both(q, TICKET, 0.0), cut(qd));

  // The cover's shade on what is under it.
  put(col * vec3f(0.70, 0.69, 0.67), 0.42 * smoothstep(0.02, 0.2, o) * smoothstep(0.62, 0.42, o) * smoothstep(12.0 + high * 0.2, -high * 0.2 - 12.0, box(b - vec2f(high * 0.10, -HALF.y + reach + high * 0.16), vec2f(HALF.x, abs(reach) + 1.0), 16.0)));

  let squeeze = min(EYE / max(abs(facing), 1.0), 60.0);
  let a = clamp(0.5 - cd / (px * min(squeeze, 6.0)), 0.0, 1.0);
  if (a > 0.0) {
    // What is behind it, out of focus: more the higher the cover stands.
    let inside = smoothstep(9.0, -9.0, bd);
    var behind = mix(col, haze * 1.02, inside);
    behind = mix(behind, vec3f(1.0, 0.99, 0.97), smoothstep(8.0, -8.0, pd) * inside * 0.4);
    let over = smoothstep(9.0, -9.0, qd);
    behind = mix(behind, misty(q, 15.0), over);
    let outer = facing < 0.0;
    let y = c.y / HALF.y;
    // Denser below, where the words are printed, so nothing shows through behind them.
    var f = frost(behind, haze, mix(mix(0.76, 0.50, over), 0.93, smoothstep(0.02, 0.36, y)), cd, 0.5 + 0.5 * c.y / HALF.y);
    // Light runs over it once as it turns.
    f += 0.07 * exp(-pow((c.y / HALF.y + 1.6 - turnBy * 1.5) / 0.45, 2.0)) * smoothstep(0.0, 0.12, o) * smoothstep(1.0, 0.75, o);
    let w = vec2f(c.x + HALF.x, c.y + HALF.y - 158.0);
    if (w.y > 0.0 && w.y < ${WORDS}.0 && w.x > 0.0 && w.x < 2.0 * HALF.x) {
      let ink = mix(print(w + vec2f(0.0, ${LINES}.0)).a, print(w + vec2f(0.0, ${LINES + WORDS}.0)).a, U.swap);
      f = mix(f, vec3f(0.115, 0.13, 0.122), ink * select(0.10, 1.0, outer));
    }
    put(clamp(f, vec3f(0.0), vec3f(1.0)), a);
  }
  col += (hash(uv * nsh.size * nsh.scale) - 0.5) / 255.0;
  return vec4f(clamp(col, vec3f(0.0), vec3f(1.0)), 1.0);
}`;

const OPEN = -2 * WALLET.height * 0.9925; // how far the cover's edge travels, in points

function App() {
  setColorScheme("light");
  const width = () => windowSize().width;
  const height = () => Math.max(windowSize().height, 560);
  const scale = () => Math.min(width() / 390, height() / 800, 1.12);
  const middle = () => height() / 2 + 8 * scale();

  const edge = createAnimatedValue(0);
  const swap = createAnimatedValue(1);
  const now = signal(0);
  const was = signal(0);
  const opened = signal(false);
  const event = () => EVENTS[now()];

  const swing = (to: boolean, velocity = 0) => {
    opened.set(to);
    const end = to ? OPEN : 0;
    if (reduceMotion()) edge.timing(end, { duration: 1 });
    else edge.spring(end, { stiffness: 170, damping: 26.5, velocity: velocity / scale() });
  };
  const choose = (index: number) => {
    if (index === now()) return;
    const again = opened();
    if (again) swing(false);
    was.set(now());
    now.set(index);
    swap.set(0);
    swap.timing(1, { duration: reduceMotion() ? 1 : 220, delay: again && !reduceMotion() ? 200 : 0, easing: Easing.out(Easing.quad) });
  };

  let wallet: ViewRef | undefined;
  const cover = () => ({ left: width() / 2 - (WALLET.width / 2) * scale(), width: WALLET.width * scale() });
  return (
    <Scroll style={{ flex: 1, backgroundColor: "#e6e2d9" }}>
      <View
        onKeyDown={(e) => {
          if (e.key === "Escape" && opened()) swing(false);
        }}
        style={{ height: height(), overflow: "hidden", backgroundColor: "#e6e2d9" }}
      >
        <ShaderEffect
          source={SCENE}
          uniforms={{ scale: scale(), edge, swap, mid: [width() / 2, middle()], haze: [[...EVENTS[was()].haze, 1], [...event().haze, 1]] }}
          accessibilityElementsHidden
          importantForAccessibility="no-hide-descendants"
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            width: width(),
            height: Math.max(height(), PRINT.height * scale()),
            pointerEvents: "none",
          }}
        >
          <Canvas
            style={{ position: "absolute", left: 0, top: 0, width: PRINT.width * scale(), height: PRINT.height * scale() }}
            draw={(cx) => {
              cx.scale(scale(), scale());
              const at = (x: number, y: number, k: number, draw: () => void) => {
                cx.save();
                cx.translate(x, y);
                cx.scale(k, k);
                draw();
                cx.restore();
              };
              [was(), now()].forEach((index, i) => {
                const e = EVENTS[index];
                at(0, i * TICKET.height, 1, () => ticket(cx, e));
                at(312, 2 + i * 50, SOFT, () => ticket(cx, e));
                at(0, PASSES + i * PASS.height, 1, () => pass(cx, e, index));
                at(0, LINES + i * WORDS, 1, () => words(cx, e));
              });
            }}
          />
        </ShaderEffect>

        <View
          style={{
            position: "absolute",
            left: cover().left + 4,
            top: middle() - 336 * scale(),
            pointerEvents: "none",
            opacity: edge.interpolate({ inputRange: [OPEN * 0.55, OPEN * 0.25], outputRange: [0, 1] }),
          }}
        >
          <Text role="header" style={{ fontSize: 22, lineHeight: 28, fontWeight: "700", color: "#1d211f" }}>
            Tickets
          </Text>
        </View>

        <View
          ref={wallet}
          testID="wallet"
          role="button"
          accessibilityLabel={
            opened()
              ? `${event().title.join(" ")} at ${event().venue}, ${event().day} ${event().time}. Gate ${event().gate}, row ${event().row}, seat ${event().seat}. Close the wallet`
              : `Ticket for ${event().day} ${event().time}, ${event().venue}. Open the wallet`
          }
          accessibilityState={{ expanded: opened() }}
          focusable
          onPress={() => {
            wallet?.focus();
            swing(!opened());
          }}
          pan={{ y: edge }}
          onPanStart={() => wallet?.focus()}
          onPanEnd={(e) => {
            // Where the hand would carry it.
            const far = ((e.value?.y ?? 0) + e.velocity.y * 0.12) / OPEN;
            swing(far > (opened() ? 0.7 : 0.3), e.velocity.y);
          }}
          class="focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-[#1d211f]"
          style={{
            position: "absolute",
            ...cover(),
            top: middle() - (opened() ? 345 : 113) * scale(),
            height: (opened() ? 621 : 226) * scale(),
            borderRadius: 18,
            cursor: "pointer",
          }}
        />

        <View
          role="radiogroup"
          accessibilityLabel="Event"
          style={{
            position: "absolute",
            left: 0,
            right: 0,
            top: middle() + 312 * scale(),
            flexDirection: "row",
            justifyContent: "center",
            gap: 6,
          }}
        >
          <Each of={EVENTS}>
            {(item, i) => (
              <Button
                role="radio"
                accessibilityLabel={`${item().day}, ${item().venue}`}
                accessibilityState={{ checked: now() === i() }}
                onPress={() => choose(i())}
                class="focus-visible:outline-2 focus-visible:outline-[#1d211f] active:opacity-70"
                style={{
                  height: 40,
                  borderRadius: 20,
                  paddingHorizontal: 16,
                  justifyContent: "center",
                  backgroundColor: now() === i() ? "#1d211f" : "rgba(29,33,31,0.07)",
                }}
              >
                <Text style={{ fontSize: 14, fontWeight: "600", color: now() === i() ? "#f7f4ec" : "#3d423f" }}>{item().day}</Text>
              </Button>
            )}
          </Each>
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
