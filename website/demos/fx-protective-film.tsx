// Inspired by Protective Film Button by ozkan: https://memorabl.es/work/protective-film-button
//
// A new card arrives in its protective film, and is activated by taking the
// film off from its corner. The film is one sheet that bends round a roll: the
// pointer holds the tab, and where the roll lies follows from that alone. A
// shader finds, for each point, which layers of the sheet are over it. The card
// and its texts are real.
//
// What to take: FILM bends a sheet round a roll wherever the pointer holds it.
// In `App` the pull moves the tab, and past `LETS_GO` the film comes off.
import {
  announce,
  cleanup,
  computed,
  createAnimatedValue,
  Easing,
  mount,
  type PanEvent,
  reduceMotion,
  setColorScheme,
  Shader,
  signal,
  Text,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

const CARD = { brand: "Debit", holder: "Nora Field", number: "•••• 4821", valid: "09/31" };
const WIDTH = 340;
const HEIGHT = 214;
/** The middle of the tab, from the card's middle: just off its lower right corner. */
const TAB = { x: 170, y: 107 };
/** Pulled this far, the film no longer goes back: it comes off and falls. */
const LETS_GO = 150;

/** The card's face: wide rings pressed into it, the chip, and one gleam at the end. */
const FACE = /* wgsl */ `
struct Uniforms { gleam: f32 }

fn shade(uv: vec2f) -> vec4f {
  let p = uv * vec2f(${WIDTH}.0, ${HEIGHT}.0);
  var c = mix(vec3f(0.72, 0.245, 0.155), vec3f(0.59, 0.16, 0.105), clamp(uv.x * 0.35 + uv.y * 0.75, 0.0, 1.0));

  // Each ring is a shallow step: it catches light on one side, and shades the other.
  let to = p - vec2f(262.0, 246.0);
  let r = length(to);
  let ring = fract(r / 34.0);
  let facing = dot(to / r, normalize(vec2f(-0.5, -0.85)));
  c *= 1.0 + 0.05 * (ring - 0.5) * smoothstep(300.0, 60.0, r);
  let edge = smoothstep(0.035, 0.0, min(ring, 1.0 - ring)) * smoothstep(290.0, 120.0, r);
  c += vec3f(0.050, 0.034, 0.026) * edge * (0.6 + 0.4 * facing);

  let q = abs(p - vec2f(48.0, 96.0)) - vec2f(20.0, 15.5) + vec2f(6.0);
  let chip = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - 6.0;
  let soft = 0.5 * ${WIDTH}.0 / (nsh.size.x * nsh.scale) + 0.15;
  let k = p - vec2f(48.0, 96.0);
  var metal = mix(vec3f(0.93, 0.86, 0.74), vec3f(0.80, 0.70, 0.56), clamp(0.5 + (k.x + k.y) / 60.0, 0.0, 1.0));
  let lines = min(
    min(abs(abs(k.x) - 7.5), abs(abs(k.y) - 5.0) + 100.0 * step(abs(k.x), 7.5)),
    abs(length(max(abs(k) - vec2f(1.5, 2.5), vec2f(0.0))) - 100.0),
  );
  metal *= 1.0 - 0.28 * smoothstep(0.9, 0.3, lines);
  c = mix(c, metal, 1.0 - smoothstep(-soft, soft, chip));

  // Light passes over it once, when the film is off.
  let at = (p.x + p.y * 0.45) - mix(-140.0, 580.0, uniforms.gleam);
  c += vec3f(0.11, 0.09, 0.08) * exp(-at * at / 2400.0);
  return vec4f(c, 1.0);
}`;

const FILM = /* wgsl */ `
struct Uniforms { pull: vec2f, lift: f32, held: f32, fresh: f32, unit: f32 }

const PI = 3.14159265;
const CARD = vec2f(${WIDTH / 2}.0, ${HEIGHT / 2}.0);
const TAB = vec2f(${TAB.x}.0, ${TAB.y}.0);
// The roll the film bends round, once the tab has turned over.
const ROLL = 26.0;

fn box(p: vec2f, half: vec2f, r: f32) -> f32 {
  let q = abs(p) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// The sheet as it was cut: a little smaller than the card, with a round tab.
fn film(p: vec2f) -> f32 {
  let body = box(p, CARD - vec2f(1.5), 18.5);
  let tab = distance(p, TAB) - 16.0;
  let h = max(12.0 - abs(body - tab), 0.0) / 12.0;
  return min(body, tab) - h * h * 3.0;
}

fn over(top: vec4f, under: vec4f) -> vec4f {
  return vec4f(top.rgb * top.a, top.a) + under * (1.0 - top.a);
}

// The larger of two distances, with the corner between them rounded.
fn round_max(a: f32, b: f32, k: f32) -> f32 {
  let h = max(k - abs(a - b), 0.0) / k;
  return max(a, b) + h * h * k * 0.25;
}

fn bump(x: f32, at: f32, wide: f32) -> f32 {
  let d = (x - at) / wide;
  return exp(-d * d);
}

// The arrow printed on the tab shows which way the film goes.
fn arrow(m: vec2f) -> f32 {
  let p = m - TAB - vec2f(1.0, 1.0);
  let along = clamp(-(p.x + p.y) * 0.7071, -5.0, 5.0);
  var d = distance(p, vec2f(-0.7071, -0.7071) * along);
  let tip = p + vec2f(3.6, 3.6);
  d = min(d, distance(tip, vec2f(clamp(tip.x, 0.0, 5.0), 0.0)));
  d = min(d, distance(tip, vec2f(0.0, clamp(tip.y, 0.0, 5.0))));
  return smoothstep(1.15, 0.55, d);
}

// The tab is thicker than the film, and white: it is what to take hold of.
fn tab(m: vec2f) -> f32 {
  return smoothstep(16.4, 14.6, distance(m, TAB));
}

struct Bend { n: vec2f, start: f32, roll: f32, turned: f32 }

// Where the roll lies. The tab stays under the pointer: at first the corner of the
// film only lifts, on a large round, until it has turned over.
fn bend() -> Bend {
  var pull = uniforms.pull + vec2f(-5.0, -4.0) * uniforms.lift;
  let far = length(pull);
  if (far < 0.2) { return Bend(vec2f(1.0, 0.0), 1e4, 1.0, 0.0); }
  // The corner comes up across the card, whichever way the hand sets out.
  pull = mix(normalize(vec2f(-1.0, -0.72)) * far, pull, smoothstep(12.0, 90.0, far));
  let n = -pull / far;
  let end = dot(TAB, n);
  let lifted = PI * ROLL;
  if (far >= lifted) { return Bend(n, end - (far + lifted) * 0.5, ROLL, PI); }
  // sin(u) / u = 1 - far / lifted
  let k = 1.0 - far / lifted;
  var u = sqrt(6.0 * (1.0 - k)) * (1.0 + 0.18 * (1.0 - k));
  for (var i = 0; i < 4; i++) {
    u -= (sin(u) - k * u) / min(cos(u) - k, -0.0005);
    u = clamp(u, 0.02, PI);
  }
  return Bend(n, end - lifted, lifted / u, u);
}

// How far a point is from the part of the sheet that is off the card.
fn raised(q: vec2f, b: Bend) -> f32 {
  let a = dot(q, b.n) - b.start;
  if (b.turned < 1.7) {
    let s = b.roll * asin(clamp(a / b.roll, 0.0, 1.0));
    return max(max(film(q + b.n * (s - a)), 24.0 - a), a - b.roll * sin(min(b.turned, 1.5)));
  }
  let s = select(b.roll * (PI - asin(clamp(a / b.roll, 0.0, 1.0))), PI * b.roll - a, a < 0.0);
  return round_max(film(q + b.n * (s - a)), a - b.roll, 20.0);
}

fn shade(uv: vec2f) -> vec4f {
  let q = (uv - vec2f(0.5)) * nsh.size / uniforms.unit;
  let aa = 0.6 / (uniforms.unit * nsh.scale);
  let b = bend();
  let a = dot(q, b.n) - b.start;
  let v = dot(q, vec2f(-b.n.y, b.n.x));
  let on_card = 1.0 - smoothstep(-aa, aa, box(q, CARD, 20.0));
  var c = vec4f(0.0);

  // The film that still sticks: a cool veil with one broad sheen, and its cut edge.
  let veil = vec4f(0.80, 0.84, 0.92, 0.13);
  let paper = vec4f(0.62, 0.65, 0.70, 0.30);
  if (a <= 0.0) {
    let d = film(q);
    let here = 1.0 - smoothstep(-aa, aa, d);
    if (here > 0.0) {
      c = over(mix(paper, veil, on_card), c);
      let x = q.x + q.y * 0.55;
      let sheen = smoothstep(10.0, 40.0, x) * smoothstep(104.0, 74.0, x) + 0.8 * smoothstep(114.0, 118.0, x) * smoothstep(131.0, 127.0, x);
      c = over(vec4f(0.90, 0.93, 1.0, 0.10 * sheen), c);
      c = over(vec4f(0.93, 0.95, 1.0, mix(0.0, 0.26, on_card) * smoothstep(-1.5, -0.4, d)), c);
      c = over(vec4f(0.99, 0.99, 1.0, 0.92 * tab(q)), c);
      c = over(vec4f(0.20, 0.17, 0.16, 0.9 * arrow(q)), c);
      c *= here;
    }
  }

  // What is off the card throws a soft shade below it.
  let height = min(b.turned / PI, 1.0);
  let wide = raised(q - vec2f(3.0, 17.0) * height, b);
  let close = raised(q - vec2f(2.5, 4.0), b);
  let under = smoothstep(2.0, -3.0, raised(q, b));
  let dark = (0.15 * smoothstep(15.0, -10.0, wide) + 0.13 * smoothstep(6.0, -4.0, close) * on_card) * (1.0 - 0.8 * under);
  c = over(vec4f(0.10, 0.04, 0.03, dark * smoothstep(0.02, 0.5, b.turned) * mix(0.35, 1.0, smoothstep(1.0, 2.4, b.turned))), c);

  // The lower half of the roll, still facing up.
  if (a > 0.0 && a < b.roll) {
    let turn = asin(a / b.roll);
    let m = q + b.n * (b.roll * turn - a);
    let d = film(m);
    let here = (1.0 - smoothstep(-aa, aa, d)) * step(turn, b.turned + 0.4);
    if (here > 0.0) {
      let wave = 0.03 * sin(v * 0.045 + 1.0) * smoothstep(0.6, 2.6, b.turned);
      let shine = smoothstep(0.0, 0.07, turn + wave) * (1.0 - smoothstep(0.16, 0.44, turn + wave)) * smoothstep(0.02, 0.5, b.turned);
      c = over(mix(paper, veil, on_card) * vec4f(1.0, 1.0, 1.0, here), c);
      c = over(vec4f(0.93, 0.95, 1.0, here * 0.42 * shine), c);
      c = over(vec4f(0.99, 0.99, 1.0, here * 0.92 * tab(m)), c);
      c = over(vec4f(0.20, 0.17, 0.16, here * 0.9 * arrow(m)), c);
      c = over(vec4f(0.96, 0.97, 1.0, here * smoothstep(-1.4, -0.4, d) * 0.5), c);
    }
  }

  // The upper half and what has turned over: the film's back, a little milky.
  if (a < b.roll) {
    let t = a / b.roll;
    let bent = a > 0.0;
    let turn = select(PI, PI - asin(clamp(t, 0.0, 1.0)), bent);
    let s = select(PI * b.roll - a, b.roll * turn, bent);
    let m = q + b.n * (s - a);
    let d = film(m);
    let here = (1.0 - smoothstep(-aa, aa, d)) * step(turn, b.turned + 0.35) * smoothstep(0.0, 2.0 * aa, b.roll - a);
    if (here > 0.0) {
      let wave = 0.06 * sin(v * 0.030 + 0.6) + 0.02 * sin(v * 0.083);
      c = over(vec4f(mix(vec3f(0.70, 0.73, 0.78), vec3f(0.86, 0.87, 0.90), on_card), here * mix(0.34, 0.26, on_card)), c);
      // It lies less flat towards the hand, and there it takes more light.
      let rise = uniforms.held * smoothstep(120.0, 10.0, distance(m, TAB));
      c = over(vec4f(1.0, 1.0, 1.0, here * 0.30 * rise), c);
      let glare = 0.62 * bump(t + wave, 0.42, 0.16) + 0.42 * bump(t + wave * 1.4, -0.55, 0.30) + 0.16 * bump(t + wave, -1.7, 0.45);
      c = over(vec4f(1.0, 0.99, 0.98, here * glare), c);
      let rim = smoothstep(-1.4, -0.4, d);
      c = over(mix(vec4f(0.52, 0.55, 0.60, here * rim * 0.45), vec4f(1.0, 1.0, 1.0, here * rim * 0.5), on_card), c);
      c = over(vec4f(0.97, 0.97, 0.98, here * 0.80 * tab(m)), c);
      // The fold itself: a bright hairline where the film turns out of sight.
      c = over(vec4f(1.0, 1.0, 1.0, here * smoothstep(b.roll - 1.5, b.roll - 0.7, a) * 0.85), c);
    }
  }
  c *= uniforms.fresh;
  return vec4f(c.rgb / max(c.a, 0.0001), c.a);
}`;

function App() {
  setColorScheme("light");
  const zoom = computed(() => Math.min(Math.max(Math.min(windowSize().width / 400, windowSize().height / 480), 0.85), 1.4));
  const u = (points: number) => points * zoom();

  const active = signal(false);
  const x = createAnimatedValue(0);
  const y = createAnimatedValue(0);
  // At rest the corner already stands up a little: it asks to be taken.
  const REST = 1;
  const lift = createAnimatedValue(REST);
  const held = createAnimatedValue(0);
  const fresh = createAnimatedValue(1);
  const gleam = createAnimatedValue(0);
  const after = createAnimatedValue(0);

  // Pulled outwards, away from the card, the film gives only a little.
  const pull = computed(() => [
    x.interpolate({ inputRange: [u(-4000), 0, u(80)], outputRange: [-4000, 0, 6], extrapolate: "clamp" }),
    y.interpolate({ inputRange: [u(-4000), u(4000)], outputRange: [-4000, 4000] }),
  ]);

  const done = () => {
    fresh.set(0);
    x.set(0);
    y.set(0);
    lift.set(0);
    held.set(0);
  };
  const activate = () => {
    active.set(true);
    announce("Your card is ready to use");
    after.set(0);
    after.timing(1, { duration: 240, delay: 450 });
    if (reduceMotion()) return;
    gleam.set(0);
    gleam.timing(1, { duration: 900, delay: 260, easing: Easing.inOut(Easing.quad) });
  };
  const fall = async (speed: number) => {
    activate();
    held.timing(0, { duration: 120 });
    const drop = windowSize().height / 2 + u(420);
    // A sheet this light soon falls no faster: the air carries it.
    x.decay({ velocity: Math.max(Math.min(speed, 0) * 0.3, -500) - 60, deceleration: 0.993 });
    const at = await y.getValue();
    const { finished } = await y.timing(at + drop, { duration: 160 + drop / 0.95, easing: Easing.bezier(0.32, 0, 0.7, 0.72) });
    if (finished) done();
  };
  const release = (e: PanEvent) => {
    const at = { x: Math.min(e.value?.x ?? 0, 0), y: e.value?.y ?? 0 };
    if (!e.cancelled && Math.hypot(at.x, at.y) > u(LETS_GO)) {
      fall(e.velocity.x);
      return;
    }
    held.timing(0, { duration: 200 });
    if (reduceMotion()) {
      x.set(0);
      y.set(0);
      lift.set(REST);
      return;
    }
    x.spring(0, { stiffness: 210, damping: 28, velocity: e.velocity.x });
    y.spring(0, { stiffness: 210, damping: 28, velocity: e.velocity.y });
    lift.timing(REST, { duration: 300 });
  };
  const hold = () => {
    held.timing(1, { duration: 160 });
    lift.timing(2, { duration: 160, easing: Easing.out(Easing.quad) });
  };
  const press = async (e: { clickCount: number }) => {
    if (active()) return;
    if (e.clickCount > 0) {
      nudge();
      return;
    }
    // From the keyboard or a screen reader the film comes off on its own, and the tab goes with it.
    if (reduceMotion()) {
      activate();
      focusing = setTimeout(() => again?.focus(), 0);
      await fresh.timing(0, { duration: 160 });
      done();
      return;
    }
    hold();
    y.timing(u(-90), { duration: 560, easing: Easing.inOut(Easing.cubic) });
    const { finished } = await x.timing(u(-330), { duration: 620, easing: Easing.inOut(Easing.cubic) });
    if (!finished) return;
    fall(-200);
    focusing = setTimeout(() => again?.focus(), 0);
  };
  // A tap only stirs the corner, and shows the way.
  const nudge = async () => {
    held.timing(0, { duration: 200 });
    if (reduceMotion()) return;
    await lift.timing(5, { duration: 170, easing: Easing.out(Easing.cubic) });
    lift.spring(REST, { stiffness: 260, damping: 20 });
  };
  const startOver = () => {
    active.set(false);
    x.set(0);
    y.set(0);
    lift.set(REST);
    fresh.set(0);
    fresh.timing(1, { duration: reduceMotion() ? 0 : 320, easing: Easing.out(Easing.quad) });
  };

  // The buttons that take the keyboard's focus from each other.
  let again: ViewRef | undefined;
  let focusing: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(focusing));
  let tab: ViewRef | undefined;

  const ink = "#ffffff";
  return (
    <View style={{ flex: 1, alignItems: "center", justifyContent: "center", backgroundColor: "#ecebe8", overflow: "hidden" }}>
      <View style={{ height: u(84), alignItems: "center", gap: u(6) }}>
        <Text style={{ fontSize: u(22), fontWeight: "600", color: "#211d1b" }}>{active() ? "Ready to use" : "Your new card is here"}</Text>
        <Text style={{ fontSize: u(15), color: "#665f5a" }}>
          {active() ? "You can pay with it now" : "Peel off the film to activate it"}
        </Text>
      </View>

      <View
        onPress={() => !active() && nudge()}
        accessible={false}
        focusable={false}
        style={{
          width: u(WIDTH),
          height: u(HEIGHT),
          borderRadius: u(20),
          boxShadow: "0 1px 2px rgba(60,24,14,0.18), 0 14px 30px rgba(60,24,14,0.16)",
        }}
      >
        <View style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, borderRadius: u(20), overflow: "hidden" }}>
          <Shader source={FACE} uniforms={{ gleam }} style={{ flex: 1 }} />
        </View>
        <Text style={{ position: "absolute", left: u(26), top: u(22), fontSize: u(21), fontWeight: "700", color: ink }}>{CARD.brand}</Text>
        <Text
          style={{
            position: "absolute",
            left: u(26),
            top: u(134),
            fontSize: u(18),
            fontWeight: "500",
            color: ink,
            fontVariant: ["tabular-nums"],
          }}
        >
          {CARD.number}
        </Text>
        <Text style={{ position: "absolute", left: u(26), bottom: u(22), fontSize: u(14), fontWeight: "500", color: ink }}>
          {CARD.holder}
        </Text>
        <Text
          style={{
            position: "absolute",
            left: u(150),
            bottom: u(22),
            fontSize: u(14),
            fontWeight: "500",
            color: ink,
            fontVariant: ["tabular-nums"],
          }}
        >
          {CARD.valid}
        </Text>
      </View>

      <View style={{ height: u(84), justifyContent: "flex-end" }}>
        <If when={active()}>
          <View style={{ opacity: after }}>
            <Button
              ref={again}
              testID="again"
              onPress={() => {
                startOver();
                focusing = setTimeout(() => tab?.focus(), 0);
              }}
              class="focus-visible:outline-2 focus-visible:outline-blue-600 hover:bg-black/5 active:bg-black/10"
              style={{ height: 44, paddingHorizontal: u(18), borderRadius: 22, alignItems: "center", justifyContent: "center" }}
            >
              <Text style={{ fontSize: u(14), color: "#665f5a" }}>Start over</Text>
            </Button>
          </View>
        </If>
      </View>

      <View style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, pointerEvents: "none" }}>
        <Shader source={FILM} uniforms={{ pull: pull(), lift, held, fresh, unit: zoom() }} style={{ flex: 1 }} />
      </View>
      <If when={!active()}>
        <View
          ref={tab}
          testID="tab"
          role="button"
          focusable
          accessibilityLabel="Peel off the film to activate the card"
          onPress={press}
          pan={{ x, y }}
          onPressDown={hold}
          onPanStart={hold}
          onPanEnd={release}
          hitSlop={6}
          class="focus-visible:outline-2 focus-visible:outline-blue-600"
          style={{
            position: "absolute",
            left: "50%",
            top: "50%",
            width: u(36),
            height: u(36),
            marginLeft: u(TAB.x - 18),
            marginTop: u(TAB.y - 18),
            borderRadius: u(18),
            cursor: "grab",
            translate: [x, y],
          }}
        />
      </If>
    </View>
  );
}

mount(App);
