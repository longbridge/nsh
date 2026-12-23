import { createAnimatedValue, mount, reduceMotion, Scroll, setColorScheme, Shader, signal, Text, View, windowSize } from "nsh";
import { Slider, Switch } from "nsh/base";
import { focusRing, sliderFill, sliderLook } from "./palette";

// A switch whose knob is a drop of liquid. The control is a real `Switch`
// with an empty track; a shader draws the track and three drops that melt
// into each other, each on a spring of its own: the head leads, the body
// follows and the tail comes last. A drag adds `pull` to all three on the UI
// thread: the head goes with the finger, while the body sticks to its end
// until it is pulled past the point where it lets go.
// Inspired by Gooey toggle that stretches its knob: https://kitesmotion.com/a/gooey-toggle-that-stretches-its-knob-294186
const PAGE = "#0e1016";
const SURFACE = "#14171d";
const TEXT = "#eceef1";
const MUTED = "#9a9ea5";

const LIQUID = /* wgsl */ `
struct Uniforms {
  on: vec4f,
  head: f32, body: f32, tail: f32,
  pull: f32,
  stick: f32, drip: f32, pad: f32,
}

// How far the body and the tail go when the head is pulled by \`a\` (0 to 1).
fn body_pull(a: f32) -> f32 { return mix(a * 0.14, a, smoothstep(uniforms.stick - 0.14, uniforms.stick + 0.14, a)); }
fn tail_pull(a: f32) -> f32 { return mix(a * 0.04, a, smoothstep(uniforms.stick, min(uniforms.stick + 0.36, 1.0), a)); }

fn capsule(p: vec2f, half: vec2f) -> f32 {
  let r = min(half.x, half.y);
  let q = abs(p) - half + vec2f(r);
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn melt(a: f32, b: f32, k: f32) -> f32 {
  let h = max(k - abs(a - b), 0.0) / max(k, 0.001);
  return min(a, b) - h * h * k * 0.25;
}

struct Drops { head: f32, body: f32, tail: f32, r: f32 }

fn liquid(p: vec2f, s: Drops) -> f32 {
  let near = abs(s.head - s.body);
  let far = abs(s.body - s.tail);
  let stretch = clamp(abs(s.head - s.tail) / (s.r * 2.2), 0.0, 1.0);
  let goo = 0.35 + 1.1 * uniforms.stick;
  // The drops share one volume: they thin out as they part. Together they
  // are one circle, so nothing melts (and swells) while they are at rest.
  let a = length(p - vec2f(s.head, 0.0)) - s.r * (1.0 - 0.30 * stretch);
  let b = length(p - vec2f(s.body, 0.0)) - s.r * (1.0 - 0.46 * stretch);
  let c = length(p - vec2f(s.tail, 0.0)) - s.r * (0.24 + 0.34 * uniforms.drip) * (1.0 - 0.2 * stretch);
  let ab = melt(a, b, s.r * goo * min(near / s.r, 1.0));
  return melt(ab, c, s.r * goo * min(far / s.r, 1.0));
}

fn shade(uv: vec2f) -> vec4f {
  let q = uv * nsh.size - nsh.size * 0.5;
  let half = nsh.size * 0.5 - vec2f(uniforms.pad);
  let gap = half.y * 0.13;
  let r = half.y - gap;
  let travel = half.x - half.y;
  let aa = 0.75 / nsh.scale;

  let a = abs(uniforms.pull);
  let way = sign(uniforms.pull);
  let head = clamp(uniforms.head + uniforms.pull, -0.03, 1.03);
  let body = clamp(uniforms.body + way * body_pull(a), -0.03, 1.03);
  let tail = clamp(uniforms.tail + way * tail_pull(a), -0.02, 1.02);
  let s = Drops((head * 2.0 - 1.0) * travel, (body * 2.0 - 1.0) * travel, (tail * 2.0 - 1.0) * travel, r);

  let t = capsule(q, half);
  let track = 1.0 - smoothstep(-aa, aa, t);

  // The track fills with color from its start up to the drop.
  let level = smoothstep(0.0, 0.5, (head + body) * 0.5);
  let reach = mix(s.body, half.x + r, smoothstep(0.55, 1.0, body));
  let filled = level * (1.0 - smoothstep(reach - r * 0.4, reach + r * 0.4, q.x));
  var color = mix(vec3f(0.165, 0.180, 0.212), uniforms.on.rgb, filled);
  color *= 0.94 + 0.10 * (uv.y);
  color *= 1.0 - 0.34 * exp(t / (half.y * 0.10)) * smoothstep(0.35, -0.9, q.y / half.y);
  // A hairline of light under the lower edge.
  let edge = smoothstep(-1.5, -0.3, t);
  color += vec3f(0.10) * edge * smoothstep(-0.2, 1.0, q.y / half.y);

  // The drop's shadow, then the drop.
  let under = liquid(q - vec2f(0.0, r * 0.12), s);
  color *= 1.0 - 0.38 * exp(-max(under, 0.0) / (r * 0.16));
  let d = liquid(q, s);
  // Wide steps: a small drop has no crease at its center.
  let e = max(r * 0.2, 0.6);
  let slope = vec2f(
    liquid(q + vec2f(e, 0.0), s) - liquid(q - vec2f(e, 0.0), s),
    liquid(q + vec2f(0.0, e), s) - liquid(q - vec2f(0.0, e), s)) / (2.0 * e);
  // A dome: flat in the middle, falling away along the edge.
  let rim = pow(clamp(1.0 + d / (r * 0.9), 0.0, 1.0), 2.2);
  let n = normalize(vec3f(slope * rim * 1.1, 1.0));
  let light = normalize(vec3f(-0.35, -0.75, 0.75));
  let lit = clamp(dot(n, light), 0.0, 1.0);
  var drop = mix(vec3f(0.70, 0.73, 0.80), vec3f(1.0), smoothstep(0.0, 0.72, lit));
  // The track's color shows through at the lower edge, and a glint on top.
  drop = mix(drop, color * 1.5 + vec3f(0.12), 0.42 * rim * smoothstep(0.1, 1.0, n.y * 1.4));
  drop += vec3f(0.5) * pow(clamp(dot(reflect(-light, n), vec3f(0.0, 0.0, 1.0)), 0.0, 1.0), 40.0);
  color = mix(color, min(drop, vec3f(1.0)), (1.0 - smoothstep(-aa, aa, d)));

  // A faint glow of the color around the track while it is on.
  let halo = 0.22 * level * exp(-max(t, 0.0) / (uniforms.pad * 0.32)) * (1.0 - smoothstep(uniforms.pad * 0.5, uniforms.pad, t));
  let alpha = track + (1.0 - track) * halo;
  return vec4f((color * track + uniforms.on.rgb * (1.0 - track) * halo) / max(alpha, 0.0001), alpha);
}`;

const smoothstep = (a: number, b: number, x: number) => {
  const t = Math.min(1, Math.max(0, (x - a) / (b - a)));
  return t * t * (3 - 2 * t);
};
const clamp = (x: number) => Math.min(1, Math.max(0, x));

const stick = signal(50);
const tail = signal(60);
/** How far the knob is pulled, 0 to 1, before it lets go. */
const letGo = () => 0.3 + (stick() / 100) * 0.34;

function GooeySwitch(props: { label: string; checked: boolean; onChange: (checked: boolean) => void; color: string; width: number; height: number; pad: number }) {
  const { width, height, pad } = props;
  const travel = width - height;
  const start = props.checked ? 1 : 0;
  const head = createAnimatedValue(start);
  const body = createAnimatedValue(start);
  const end = createAnimatedValue(start);
  // The drag, in points: 0 unless a finger holds the knob.
  const pull = createAnimatedValue(0);

  const settle = (to: number, velocity?: number) => {
    if (reduceMotion()) {
      for (const v of [head, body, end]) v.set(to);
      return;
    }
    const lag = tail() / 100;
    head.spring(to, { stiffness: 420, damping: 30, velocity });
    body.spring(to, { stiffness: 190 - stick() * 0.9, damping: 21 });
    end.spring(to, { stiffness: 130 - lag * 85, damping: 19 - lag * 6 });
  };
  const change = (checked: boolean, velocity?: number) => {
    if (checked !== props.checked) props.onChange(checked);
    settle(checked ? 1 : 0, velocity);
  };

  let held: Promise<{ value: number }[]> | undefined;
  const release = async (x: number, speed: number) => {
    const p = x / travel;
    const a = Math.abs(p);
    const s = letGo();
    const [h, b, t] = await held!;
    // Take the drag into the springs, so they go on from what is shown.
    const at = clamp(h.value + p);
    head.set(at);
    body.set(clamp(b.value + Math.sign(p) * (a * 0.14 + (a - a * 0.14) * smoothstep(s - 0.14, s + 0.14, a))));
    end.set(clamp(t.value + Math.sign(p) * (a * 0.04 + (a - a * 0.04) * smoothstep(s, Math.min(s + 0.36, 1), a))));
    pull.set(0);
    const from = props.checked ? 1 : 0;
    const crossed = Math.abs(at + (speed / travel) * 0.08 - from) > s;
    change(crossed ? !props.checked : props.checked, speed / travel);
  };

  return (
    <Shader
      source={LIQUID}
      uniforms={{ on: props.color, head, body, tail: end, pull: pull.div(travel), stick: letGo(), drip: tail() / 100, pad }}
      style={{ pointerEvents: "box-none", width: width + pad * 2, height: height + pad * 2, padding: pad, margin: -pad }}
    >
      <View
        pan={{ x: pull }}
        onPanStart={() => {
          held = Promise.all([head.stop(), body.stop(), end.stop()]);
        }}
        onPanEnd={(e) => release(e.value?.x ?? 0, e.velocity.x)}
      >
        <Switch
          checked={props.checked}
          onChange={({ checked }) => change(checked)}
          accessibilityLabel={props.label}
          hitSlop={height < 44 ? (44 - height) / 2 : 0}
          style={{ borderRadius: height / 2, cursor: "pointer" }}
          focusVisibleStyle={focusRing(3)}
          trackStyle={{ width, height }}
          thumbStyle={{ width: 0, height: 0 }}
        />
      </View>
    </Shader>
  );
}

/** A parameter: its name and value over a slider. */
function Param(props: { label: string; value: number; onChange: (value: number) => void }) {
  return (
    <View style={{ flex: 1, minWidth: 220, gap: 6 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
        <Text style={{ fontSize: 13, color: MUTED }}>{props.label}</Text>
        <Text style={{ fontSize: 13, color: TEXT, fontVariant: ["tabular-nums"] }}>{`${props.value}%`}</Text>
      </View>
      <Slider
        value={props.value}
        onChange={({ value }) => props.onChange(value as number)}
        accessibilityLabel={props.label}
        rangeStyle={sliderFill(0, props.value / 100)}
        {...sliderLook()}
      />
    </View>
  );
}

const ROWS = [
  { label: "Quiet hours", detail: ["Until 7:00", "Off"], color: "#8b7bff" },
  { label: "Warm light", detail: ["Sunset to sunrise", "Off"], color: "#ff9d4d" },
  { label: "Sync over cellular", detail: ["Uses mobile data", "Wi-Fi only"], color: "#35b8f5" },
];

function App() {
  setColorScheme("dark");
  const on = signal(false);
  const rows = [signal(true), signal(false), signal(true)];
  return (
    <Scroll style={{ flex: 1, backgroundColor: PAGE }} contentStyle={{ padding: 16, alignItems: "center", minHeight: windowSize().height, justifyContent: "center" }}>
      <View style={{ width: "100%", maxWidth: 720, gap: 12 }}>
        <View style={{ height: 300, borderRadius: 24, backgroundColor: SURFACE, alignItems: "center", justifyContent: "center", overflow: "hidden" }}>
          <GooeySwitch label="Gooey switch" checked={on()} onChange={(v) => on.set(v)} color="#22c98a" width={264} height={112} pad={28} />
        </View>
        <View style={{ borderRadius: 24, backgroundColor: SURFACE, paddingHorizontal: 20, overflow: "hidden" }}>
          <Each of={ROWS}>
            {(row, index) => (
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  height: 64,
                  borderTopWidth: index() ? 1 : 0,
                  borderColor: "rgba(255,255,255,0.06)",
                }}
              >
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={{ fontSize: 15, fontWeight: "500", color: TEXT }}>{row().label}</Text>
                  <Text style={{ fontSize: 13, color: MUTED }}>{row().detail[rows[index()]() ? 0 : 1]}</Text>
                </View>
                <GooeySwitch
                  label={row().label}
                  checked={rows[index()]()}
                  onChange={(v) => rows[index()].set(v)}
                  color={row().color}
                  width={64}
                  height={32}
                  pad={10}
                />
              </View>
            )}
          </Each>
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 28, rowGap: 12, borderRadius: 24, backgroundColor: SURFACE, padding: 20 }}>
          <Param label="Stickiness" value={stick()} onChange={(v) => stick.set(v)} />
          <Param label="Tail" value={tail()} onChange={(v) => tail.set(v)} />
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
