// A pot of tea that is its own timer. The leaves go in, the water takes their color, and when it looks right a press
// lifts them out. The cup that is left keeps that color. Next time the cup chosen marks the place on the scale, and the
// pot says when it is there. Taken out too early, the leaves go back in and the tea steeps on from where it was.
//
// The pot is one WGSL program. `brew` is the time the leaves have been in, a native value that runs by itself, and
// `basket` is how far they are down. The program's clock runs only while tea is drawn out, for the slow threads under
// the leaves; a finished pot is a still picture.
//
// What to take: `createPot` is the timer with its cups. POT draws the tea from `brew` and `basket`; `colorAt` gives the
// same color to the views.
import { announce, cleanup, createAnimatedValue, mount, reduceMotion, Scroll, Shader, signal, Text, View, windowSize } from "nsh";
import { Button, Tab, Tabs } from "nsh/base";

const ui = { page: "#e9e6de", text: "#2a2723", mid: "#5d584f", line: "#cfc9bc" };
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2a2723]";

// ---------------------------------------------------------------- the tea

/** `colors`: the water at the start, and after a third, two thirds and all of `longest`, in seconds. */
const TEAS = [
  { id: "sencha", name: "Sencha", longest: 180, bitter: 120, leaf: "#4d5a2c", colors: ["#eef0e6", "#e3e3a6", "#cfc766", "#aa9a3a"], cups: [75] },
  { id: "assam", name: "Assam", longest: 360, bitter: 300, leaf: "#3a241a", colors: ["#eef0ea", "#e0a052", "#b25a22", "#6d2712"], cups: [210, 165] },
  { id: "rooibos", name: "Rooibos", longest: 480, bitter: 9999, leaf: "#7a3018", colors: ["#f0eeea", "#e59a5c", "#c65228", "#8a2615"], cups: [] as number[] },
] as const;
type Tea = (typeof TEAS)[number];

/** A real pot takes minutes. Here one passes in three seconds; an app sets this to 1. */
const FASTER = 20;

const channels = (hex: string) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
/** The tea's color after `seconds`, as the pot draws it. */
function colorAt(tea: Tea, seconds: number) {
  const k = Math.min(2.9999, Math.max(0, (seconds / tea.longest) * 3));
  const [a, b] = [channels(tea.colors[Math.floor(k)]!), channels(tea.colors[Math.floor(k) + 1]!)];
  return `rgb(${a.map((v, i) => Math.round(v + (b[i]! - v) * (k % 1))).join(", ")})`;
}
const clock = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
const strength = (tea: Tea, s: number) => {
  const k = s / tea.longest;
  return s >= tea.bitter ? "Strong, soon bitter" : k < 0.12 ? "Hardly tea yet" : k < 0.36 ? "Light" : k < 0.62 ? "Medium" : "Strong";
};

// ---------------------------------------------------------------- the drawing

const RAMP = /* wgsl */ `
fn ramp(t: f32) -> vec3f {
  let k = clamp(t, 0.0, 0.99999) * 3.0;
  let i = i32(floor(k));
  return mix(uniforms.colors[i].rgb, uniforms.colors[i + 1].rgb, fract(k));
}`;

const POT = /* wgsl */ `
struct Uniforms { colors: array<vec4f, 4>, leaf: vec3f, brew: f32, basket: f32 }
${RAMP}
var<private> px: f32;
fn hash(p: vec2f) -> f32 { return fract(sin(dot(p, vec2f(127.1, 311.7))) * 43758.5453); }
fn noise(p: vec2f) -> f32 {
  let i = floor(p); let f = fract(p); let s = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2f(1.0, 0.0)), s.x), mix(hash(i + vec2f(0.0, 1.0)), hash(i + vec2f(1.0, 1.0)), s.x), s.y);
}
fn fill(d: f32) -> f32 { return clamp(0.5 - d / px, 0.0, 1.0); }
fn box(p: vec2f, r: vec2f, c: f32) -> f32 { let q = abs(p) - r + c; return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - c; }
fn blend(a: f32, b: f32, k: f32) -> f32 { let h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0); return mix(b, a, h) - k * h * (1.0 - h); }

/** The body: round, flat at the foot, open at the neck. y grows upwards from the table. */
fn body(p: vec2f) -> f32 {
  let q = (p - vec2f(0.0, 66.0)) / vec2f(86.0, 72.0);
  let round = (pow(pow(abs(q.x), 2.35) + pow(abs(q.y), 2.35), 1.0 / 2.35) - 1.0) * 72.0;
  let neck = box(p - vec2f(0.0, 132.0), vec2f(35.0, 14.0), 3.0);
  return max(blend(round, neck, 12.0), 1.5 - p.y);
}
/** The spout: a tapering tube from the belly up to the right. */
fn spout(p: vec2f) -> f32 {
  let a = vec2f(66.0, 56.0); let b = vec2f(104.0, 72.0); let c = vec2f(120.0, 128.0);
  var best = 1000.0;
  var last = a;
  for (var i = 1; i <= 10; i++) {
    let t = f32(i) / 10.0;
    let to = mix(mix(a, b, t), mix(b, c, t), t);
    let e = to - last;
    let h = clamp(dot(p - last, e) / dot(e, e), 0.0, 1.0);
    best = min(best, length(p - last - e * h) - mix(15.0, 6.0, t - 0.1 + 0.1 * h));
    last = to;
  }
  return max(best, dot(p - vec2f(119.0, 122.0), normalize(vec2f(0.25, 1.0))));
}

fn shade(uv: vec2f) -> vec4f {
  let unit = min(nsh.size.x / 330.0, nsh.size.y / 282.0);
  px = 1.2 / (unit * nsh.scale);
  let table = 34.0;
  let p = vec2f((uv.x - 0.5) * nsh.size.x / unit - 2.0, (1.0 - uv.y) * nsh.size.y / unit - table);
  let tea = ramp(uniforms.brew);
  let steeped = smoothstep(0.0, 0.5, uniforms.brew);
  var c = vec3f(0.914, 0.902, 0.871);

  // On the table: the pot's shadow, and in it the light that came through the tea.
  let s = p - vec2f(16.0, -4.0);
  let shadow = 1.0 - smoothstep(0.15, 1.0, length(s / vec2f(118.0, 15.0)));
  c *= 1.0 - 0.34 * shadow;
  let through = 1.0 - smoothstep(0.0, 1.0, length((p - vec2f(26.0, -7.0)) / vec2f(66.0, 9.0)));
  c = mix(c, mix(vec3f(1.0), tea, 0.35 + 0.65 * steeped) * 1.04, through * 0.85);

  // The handle behind the pot.
  let grip = abs(box(p - vec2f(-92.0, 74.0), vec2f(34.0, 41.0), 30.0)) - 5.0;
  c = mix(c, vec3f(0.945, 0.955, 0.945), 0.55 * fill(grip));
  c = mix(c, vec3f(0.60, 0.63, 0.615), 0.7 * fill(abs(grip) - 0.45));
  c = mix(c, vec3f(1.0), 0.75 * fill(abs(grip + 6.4) - 0.9) * step(p.x, -70.0));

  let pot = body(p);
  let pipe = spout(p);
  let glass = blend(pot, pipe, 7.0);
  c = mix(c, vec3f(0.945, 0.955, 0.945), 0.62 * fill(glass));

  // The water, up to the same height in the spout.
  let level = 104.0;
  let inside = max(glass + 4.2, p.y - level);
  let deep = clamp((level - p.y) / level, 0.0, 1.0);
  // Threads of color sink from the leaves and spread at the foot.
  let t = nsh.time * 0.16;
  let drift = vec2f(p.x * 0.050 + 0.9 * noise(vec2f(p.x * 0.03, p.y * 0.022 + t)), p.y * 0.017 + t * 1.5);
  let threads = noise(drift * 1.6) * 0.6 + noise(drift * 3.4 + 7.0) * 0.4;
  let under = smoothstep(62.0, 10.0, abs(p.x)) * smoothstep(100.0, 60.0, p.y);
  let young = (1.0 - smoothstep(0.05, 0.85, uniforms.brew)) * smoothstep(0.0, 0.03, uniforms.brew) * uniforms.basket;
  let here = uniforms.brew + young * (0.30 * under * smoothstep(0.42, 0.80, threads) + 0.10 * smoothstep(0.45, 1.0, deep) - 0.05);
  var water = ramp(max(here, 0.0));
  // Thick glass and more tea to look through toward the edge.
  water *= 1.0 - 0.20 * steeped * smoothstep(-26.0, -4.0, glass) - 0.10 * deep * steeped;
  water += 0.03 * smoothstep(40.0, 0.0, length((p - vec2f(-34.0, 34.0)) / vec2f(1.0, 0.7)));
  c = mix(c, water, fill(inside) * mix(0.80, 0.965, steeped));
  let top = box(p - vec2f(0.0, level), vec2f(200.0, 1.0), 1.0);
  c = mix(c, mix(water, vec3f(1.0), 0.45), fill(max(top, glass + 4.2)) * 0.85);

  // The basket: glass with slits, its leaves, and the lid it hangs from.
  let up = (1.0 - uniforms.basket) * 63.0;
  let b = p - vec2f(0.0, up);
  let sieve = box(b - vec2f(0.0, 95.0), vec2f(27.0, 50.0), 9.0);
  let wet = fill(max(p.y - level, glass + 4.2));
  // Rolled leaves: thin, a little bent, thrown over each other in three layers.
  let heap = b.y - (71.0 + 3.0 * sin(b.x * 0.10 + 1.0) + 2.4 * (noise(vec2f(b.x * 0.35, 2.0)) - 0.5) * 2.0);
  var leaves = uniforms.leaf * 0.46;
  for (var k = 0; k < 3; k++) {
    let f = f32(k);
    let grid = (b + vec2f(3.7, 2.3) * f) / vec2f(7.6, 5.0);
    for (var j = -1; j <= 1; j++) { for (var i = -1; i <= 1; i++) {
      let id = floor(grid) + vec2f(f32(i), f32(j));
      let at = (id + 0.5) * vec2f(7.6, 5.0) - vec2f(3.7, 2.3) * f + 3.0 * (vec2f(hash(id + f * 5.0), hash(id + 40.0 + f)) - 0.5);
      let turn = (hash(id + 11.0 * f) - 0.5) * 2.6;
      let g = b - at;
      let q = vec2f(g.x * cos(turn) + g.y * sin(turn), g.y * cos(turn) - g.x * sin(turn));
      let bent = q.y + (hash(id + 2.0) - 0.5) * 0.16 * q.x * q.x;
      let blade = abs(bent) - 1.05 * (1.0 - pow(min(abs(q.x) / 5.4, 1.0), 2.0));
      leaves = mix(leaves, uniforms.leaf * (0.62 + 0.26 * f + 0.55 * hash(id + 9.0 + f)), fill(max(blade, abs(q.x) - 5.2)));
    } }
  }
  c = mix(c, vec3f(0.96, 0.97, 0.96), 0.20 * fill(sieve));
  c = mix(c, mix(leaves, water, 0.22 * wet * steeped), fill(max(sieve + 3.0, heap)));
  c = mix(c, vec3f(1.0), 0.50 * fill(abs(sieve + 0.8) - 0.7));
  c = mix(c, vec3f(0.42, 0.45, 0.43), 0.40 * fill(abs(sieve) - 0.35));
  let slit = max(abs(fract(b.x / 7.0) - 0.5) * 7.0 - 0.45, max(abs(b.y - 100.0) - 17.0, sieve + 5.0));
  c = mix(c, vec3f(1.0), 0.30 * fill(slit));
  let lid = box(b - vec2f(0.0, 147.0), vec2f(40.0, 4.2), 3.6);
  let dome = max(length((b - vec2f(0.0, 149.0)) / vec2f(33.0, 13.0)) * 13.0 - 13.0, 149.0 - b.y);
  let knob = length((b - vec2f(0.0, 169.0)) / vec2f(8.5, 7.5)) * 7.5 - 7.5;
  let wood = vec3f(0.690, 0.500, 0.335) * (1.06 - 0.10 * smoothstep(-34.0, 40.0, b.x) + 0.035 * sin(b.y * 2.2 + sin(b.x * 0.08) * 2.0));
  c = mix(c, wood * 0.90, fill(min(dome, knob)));
  c = mix(c, wood, fill(lid));
  c = mix(c, vec3f(0.92, 0.76, 0.58), 0.55 * fill(max(abs(b.y - 150.2) - 0.45, abs(b.x) - 37.0)));

  // The glass in front of it all.
  c = mix(c, vec3f(1.0), 0.62 * fill(abs(glass + 1.7) - 1.3));
  c = mix(c, vec3f(0.40, 0.43, 0.41), 0.42 * fill(abs(glass) - 0.45));
  let shine = abs(length((p - vec2f(6.0, 64.0)) / vec2f(1.0, 0.86)) - 73.0) - 2.3 * smoothstep(58.0, 92.0, p.y)
    * smoothstep(118.0, 92.0, p.y) * step(p.x, -20.0);
  c = mix(c, vec3f(1.0), 0.62 * fill(shine) * step(p.x, -20.0) * step(58.0, p.y) * step(p.y, 118.0));
  return vec4f(c + (hash(uv * nsh.size) - 0.5) / 255.0, 1.0);
}`;

/** What the time does to the color, from no tea to the darkest. */
const SCALE = /* wgsl */ `
struct Uniforms { colors: array<vec4f, 4> }
${RAMP}
fn shade(uv: vec2f) -> vec4f { return vec4f(ramp(uv.x), 1.0); }`;

// ---------------------------------------------------------------- the pot's state

type Cup = { id: number; tea: string; seconds: number };
type Stage = "ready" | "steeping" | "done";

function createPot() {
  let ids = 0;
  const tea = signal<Tea>(TEAS[1]);
  const stage = signal<Stage>("ready");
  const seconds = signal(0);
  const cups = signal<Cup[]>(TEAS.flatMap((t) => t.cups.map((s) => ({ id: ids++, tea: t.id, seconds: s }))));
  const mine = () => cups().filter((c) => c.tea === tea().id);
  const aim = signal<number | null>(mine()[0]?.id ?? null);
  const target = () => mine().find((c) => c.id === aim())?.seconds;
  const brew = createAnimatedValue(0);
  const basket = createAnimatedValue(0);
  /** Whether the pot that is done left a cup. */
  const kept = signal(false);
  let earlier: number | null = null;
  let base = 0;
  let since = 0;
  let tick: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(tick));

  const now = () => Math.min(tea().longest, base + ((Date.now() - since) / 1000) * FASTER);
  const dip = (down: number) => {
    if (reduceMotion()) basket.set(down);
    else basket.spring(down, { stiffness: 90, damping: 19 });
  };
  /** The words follow every five seconds of tea; the color runs natively. */
  const count = () => {
    const was = seconds();
    const s = Math.floor(now() / 5) * 5;
    seconds.set(s);
    const at = target();
    if (at !== undefined && was < at && s >= at) announce(`${tea().name} is as you like it`);
    if (s < tea().longest) tick = setTimeout(count, ((s + 5 - now()) / FASTER) * 1000 + 8);
    else pot.stop(false);
  };
  const pot = {
    tea, stage, seconds, kept, cups: mine, aim, target, brew, basket,
    /** As the chosen cup was: from its color until a little after. */
    there: () => target() !== undefined && seconds() >= target()! && seconds() <= target()! + Math.max(15, target()! * 0.12),
    steep() {
      clearTimeout(tick);
      if (stage() === "ready") {
        base = 0;
        brew.set(0);
        seconds.set(0);
      }
      // Taken out too early: the cup it gave goes, and the tea steeps on.
      else if (stage() === "done" && kept()) {
        cups.set(cups().slice(1));
        aim.set(earlier);
      }
      since = Date.now();
      stage.set("steeping");
      dip(1);
      brew.timing(1, { duration: ((tea().longest - base) / FASTER) * 1000, easing: "linear" });
      count();
    },
    /** Takes the leaves out. A cup is kept unless it was forgotten (`meant` false) or is hardly tea. */
    stop(meant = true) {
      clearTimeout(tick);
      if (stage() !== "steeping") return;
      base = Math.max(1, now());
      brew.set(base / tea().longest);
      seconds.set(Math.round(base));
      stage.set("done");
      dip(0);
      kept.set(meant && base >= tea().longest * 0.12);
      announce(`${strength(tea(), base)}, ${clock(base)}${kept() ? ". Kept for next time." : ""}`);
      if (!kept()) return;
      earlier = aim();
      const cup = { id: ids++, tea: tea().id, seconds: Math.round(base) };
      cups.set([cup, ...cups()]);
      aim.set(cup.id);
    },
    empty() {
      clearTimeout(tick);
      stage.set("ready");
      seconds.set(0);
      base = 0;
      dip(0);
      if (reduceMotion()) brew.set(0);
      else brew.timing(0, { duration: 420, easing: "easeOut" });
    },
    choose(next: Tea) {
      if (next.id === tea().id) return;
      tea.set(next);
      pot.empty();
      aim.set(mine()[0]?.id ?? null);
    },
  };
  return pot;
}
type Pot = ReturnType<typeof createPot>;

// ---------------------------------------------------------------- its parts

function Words(props: { pot: Pot }) {
  const p = props.pot;
  const top = () =>
    p.stage() === "ready" ? "Ready to steep" : p.stage() === "steeping" && p.there() ? "As you like it" : strength(p.tea(), p.seconds());
  const under = () => {
    if (p.stage() === "ready")
      return p.target() === undefined ? "Stop it when the color looks right" : `Aiming for your cup of ${clock(p.target()!)}`;
    return p.stage() === "done" ? `${clock(p.seconds())}, ${p.kept() ? "kept for next time" : "not kept"}` : clock(p.seconds());
  };
  return (
    <View style={{ alignItems: "center", height: 64 }}>
      <Text role="header" style={{ fontSize: 28, lineHeight: 36, fontWeight: "600", color: ui.text }}>{top()}</Text>
      <Text style={{ fontSize: 17, lineHeight: 24, fontVariant: ["tabular-nums"], color: ui.mid }}>{under()}</Text>
    </View>
  );
}

function Scale(props: { pot: Pot; width: number }) {
  const p = props.pot;
  return (
    <View role="image" accessibilityLabel={`Color scale up to ${clock(p.tea().longest)}`} style={{ width: props.width, height: 46 }}>
      <Shader
        source={SCALE}
        paused
        uniforms={{ colors: [...p.tea().colors] }}
        style={{ position: "absolute", left: 0, right: 0, top: 6, height: 14, borderRadius: 7 }}
      />
      <View
        style={{
          position: "absolute",
          left: -10,
          top: 3,
          width: 20,
          height: 20,
          borderRadius: 10,
          borderWidth: 3,
          borderColor: ui.text,
          boxShadow: `0 0 0 2px ${ui.page}`,
          backgroundColor: "rgba(255, 255, 255, 0.35)",
          transform: [{ translateX: p.brew.interpolate({ inputRange: [0, 1], outputRange: [0, props.width] }) }],
        }}
      />
      <If when={p.target() !== undefined && !(p.stage() === "done" && p.kept())}>
        <View
          style={{
            position: "absolute",
            left: ((p.target() ?? 0) / p.tea().longest) * props.width - 50,
            top: 23,
            width: 100,
            alignItems: "center",
          }}
        >
          <View style={{ width: 2, height: 5, borderRadius: 1, backgroundColor: ui.text }} />
          <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "500", color: ui.text }}>{clock(p.target() ?? 0)}</Text>
        </View>
      </If>
    </View>
  );
}

/** The cups had of this tea, the latest first. A press makes one the aim. */
function Cups(props: { pot: Pot }) {
  const p = props.pot;
  return (
    <View accessibilityLabel="Cups you had" style={{ height: 84, flexDirection: "row", justifyContent: "center", gap: 4 }}>
      <If when={p.cups().length} else={<Text style={{ fontSize: 14, lineHeight: 84, color: ui.mid }}>Your cups will stand here</Text>}>
        <Each of={p.cups().slice(0, 5)} key={(cup) => cup.id}>
          {(cup) => {
            const on = () => p.aim() === cup().id;
            return (
              <Button
                selected={on()}
                accessibilityState={{ pressed: on() }}
                disabled={p.stage() === "done"}
                accessibilityLabel={`Steep like the cup of ${clock(cup().seconds)}`}
                onPress={() => p.aim.set(cup().id)}
                class={`h-21 w-16 items-center justify-end rounded-2xl pb-2 transition duration-150 hover:bg-black/4 active:scale-[0.97] selected:bg-black/6 ${FOCUS}`}
              >
                <View style={{ width: 46, height: 36, marginBottom: 6 }}>
                  <View
                    style={{
                      position: "absolute",
                      left: 32,
                      top: 6,
                      width: 13,
                      height: 16,
                      borderRadius: 7,
                      borderWidth: 2.5,
                      borderColor: "#fbfaf7",
                    }}
                  />
                  <View
                    style={{
                      position: "absolute",
                      left: 3,
                      top: 0,
                      width: 34,
                      height: 31,
                      borderTopLeftRadius: 4,
                      borderTopRightRadius: 4,
                      borderBottomLeftRadius: 15,
                      borderBottomRightRadius: 15,
                      backgroundColor: "#fbfaf7",
                      padding: 3,
                      paddingTop: 6,
                    }}
                  >
                    <View
                      style={{
                        flex: 1,
                        borderTopLeftRadius: 2,
                        borderTopRightRadius: 2,
                        borderBottomLeftRadius: 12,
                        borderBottomRightRadius: 12,
                        backgroundColor: colorAt(p.tea(), cup().seconds),
                      }}
                    />
                  </View>
                  <View
                    style={{ position: "absolute", left: 0, top: 32, width: 40, height: 3, borderRadius: 2, backgroundColor: ui.line }}
                  />
                </View>
                <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: on() ? "700" : "500", color: on() ? ui.text : ui.mid }}>
                  {clock(cup().seconds)}
                </Text>
              </Button>
            );
          }}
        </Each>
      </If>
    </View>
  );
}

// ---------------------------------------------------------------- the screen

/** All that stands above and below the pot in one column. */
const AROUND = 400;

function App() {
  const pot = createPot();
  const width = () => Math.min(windowSize().width, 430);
  const tall = () => Math.round(width() * 0.84);
  // Wide, but not high enough for one column: the pot stands to the left of the rest. It is the same pot in both, so a
  // window that changes size keeps it, and the focus.
  const beside = () => windowSize().width >= 720 && windowSize().height < AROUND + tall();
  const high = () =>
    beside() ? Math.max(260, Math.min(460, windowSize().height - 48)) : Math.max(260, Math.min(tall(), windowSize().height - AROUND));
  const wide = () => (beside() ? Math.min(Math.round(high() * 1.17), windowSize().width - 384) : width());
  const inner = () => (beside() ? 312 : width() - 48);
  const main = () => (pot.stage() === "ready" ? "Put the leaves in" : pot.stage() === "steeping" ? "Take the leaves out" : "New pot");
  return (
    <Scroll
      style={{ flex: 1, backgroundColor: ui.page }}
      contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center", paddingVertical: 16 }}
    >
      <View
        style={{
          width: beside() ? wide() + 360 : width(),
          minHeight: beside() ? high() : 0,
          paddingLeft: beside() ? wide() + 24 : 0,
          alignItems: "center",
          justifyContent: "center",
          gap: beside() ? 14 : 10,
        }}
      >
        <Tabs accessibilityLabel="Tea" class="h-11 flex-row rounded-full bg-black/5 p-1" indicatorClass="inset-y-1 rounded-full bg-white">
          <Each of={TEAS}>
            {(tea) => (
              <Tab
                selected={pot.tea().id === tea().id}
                onPress={() => pot.choose(tea())}
                class={`h-9 justify-center rounded-full px-4 ${FOCUS}`}
              >
                <Text style={{ fontSize: 15, fontWeight: "600", color: pot.tea().id === tea().id ? ui.text : ui.mid }}>{tea().name}</Text>
              </Tab>
            )}
          </Each>
        </Tabs>
        <Words pot={pot} />
        <View
          role="image"
          accessibilityLabel={`A glass pot of ${pot.tea().name}, ${pot.stage() === "ready" ? "clear water" : strength(pot.tea(), pot.seconds())}`}
          style={{ position: beside() ? "absolute" : "relative", left: 0, top: 0, width: wide(), height: high() }}
        >
          <Shader
            source={POT}
            paused={pot.stage() !== "steeping" || reduceMotion()}
            uniforms={{ colors: [...pot.tea().colors], leaf: pot.tea().leaf, brew: pot.brew, basket: pot.basket }}
            style={{ flex: 1 }}
          />
        </View>
        <Scale pot={pot} width={inner()} />
        <View style={{ height: 52, flexDirection: "row", gap: 8 }}>
          <Button
            onPress={() => (pot.stage() === "ready" ? pot.steep() : pot.stage() === "steeping" ? pot.stop() : pot.empty())}
            class={`h-13 w-52 items-center justify-center rounded-full bg-[#2a2723] transition duration-150 hover:bg-[#3a3630] active:scale-[0.97] ${FOCUS}`}
          >
            <Text style={{ fontSize: 17, fontWeight: "600", color: "#fbfaf7" }}>{main()}</Text>
          </Button>
          <If when={pot.stage() === "done" && pot.seconds() < pot.tea().longest}>
            <Button
              onPress={() => pot.steep()}
              class={`h-13 items-center justify-center rounded-full bg-black/6 px-5 transition duration-150 hover:bg-black/10 active:scale-[0.97] ${FOCUS}`}
            >
              <Text style={{ fontSize: 17, fontWeight: "600", color: ui.text }}>Steep on</Text>
            </Button>
          </If>
        </View>
        <Cups pot={pot} />
        <Text style={{ fontSize: 13, lineHeight: 18, color: ui.mid }}>{`Shown ${FASTER} times faster`}</Text>
      </View>
    </Scroll>
  );
}

mount(App);
