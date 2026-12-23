// Inspired by Lift to Pay by Charles Postiaux: https://memorabl.es/work/lift-to-pay
//
// A release goes live by being lifted from staging into production. Over half the way the place above is ready for it,
// and letting go releases; lowered again, nothing happened. The version it replaces comes down in its place, one press
// from going back.
//
// What to take: PLACE draws the place that answers the hand. In `App`, `letGo` decides whether a lift was enough,
// `release` and `goBack` do the rest.
import {
  announce,
  cleanup,
  computed,
  createAnimatedValue,
  Easing,
  type JSX,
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

const SERVICE = "checkout-api";
const NEXT = { version: "2.4.0", note: "14 changes · checks passed" };
const LAST = { version: "2.3.1", note: "Live for 6 days" };
/** How long this demo's rollout takes; a product would follow its real progress. */
const ROLLOUT = 1800;

const SLOT = 92;
const GAP = 44;
/** From one place to the other. */
const WAY = SLOT + GAP;
const INSET = 6;

// The place in production: its outline takes color as the release comes near, and
// during the rollout a line runs round it from below and closes at the top.
const PLACE = /* wgsl */ `
struct Uniforms { near: f32, run: f32, live: f32, unit: f32 }

fn shade(uv: vec2f) -> vec4f {
  let size = nsh.size / uniforms.unit;
  let half = size * 0.5;
  let p = uv * size - half;
  let q = abs(p) - half + vec2f(27.0);
  let d = length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - 26.0;
  let soft = 0.6 / (uniforms.unit * nsh.scale);
  let green = vec3f(0.09, 0.44, 0.28);

  let inner = 1.0 - smoothstep(-soft, soft, d);
  let a = inner * 0.09 * max(uniforms.near, uniforms.live);
  let line = 1.0 - smoothstep(0.75 - soft, 0.75 + soft, abs(d + 0.75));
  let calm = mix(vec4f(0.87, 0.86, 0.827, 1.0), vec4f(green, 1.0), 0.55 * max(uniforms.near, uniforms.live));
  // Half the way round, from the middle of the foot: 0 there, 1 at the top.
  let flat_way = half.x - 26.0;
  let x = abs(p.x);
  var s = min(x, flat_way);
  if (x > flat_way) { s = flat_way + 26.0 * 1.5708 + (half.y - 26.0) - clamp(p.y, -half.y + 26.0, half.y - 26.0); }
  if (x > flat_way && p.y > half.y - 26.0) { s = flat_way + 26.0 * atan2(x - flat_way, p.y - half.y + 26.0); }
  if (x > flat_way && p.y < 26.0 - half.y) { s = flat_way + 26.0 * 1.5708 + size.y - 52.0 + 26.0 * atan2(26.0 - half.y - p.y, x - flat_way); }
  if (x <= flat_way && p.y < 0.0) { s = flat_way * 2.0 + 26.0 * 3.1416 + size.y - 52.0 - x; }
  let whole = flat_way * 2.0 + 26.0 * 3.1416 + size.y - 52.0;
  let reached = uniforms.run * (whole + 4.0) - s;
  let drawn = smoothstep(-1.0, 1.0, reached) * step(0.001, uniforms.run) * (1.0 - uniforms.live);
  let thick = (1.0 - smoothstep(1.25 - soft, 1.25 + soft, abs(d + 1.25))) * drawn;

  var c = vec4f(green * a, a);
  c = vec4f(calm.rgb, 1.0) * line + c * (1.0 - line);
  c = vec4f(green, 1.0) * thick + c * (1.0 - thick);
  return vec4f(c.rgb / max(c.a, 0.0001), c.a);
}`;

// The sign on the release: an arrow up, then a tick that is written.
const SIGN = /* wgsl */ `
struct Uniforms { arrow: f32, tick: f32 }

fn stroke(p: vec2f, a: vec2f, b: vec2f) -> f32 {
  let d = b - a;
  return distance(p, a + d * clamp(dot(p - a, d) / max(dot(d, d), 0.0001), 0.0, 1.0));
}

fn shade(uv: vec2f) -> vec4f {
  let p = (uv - vec2f(0.5)) * 20.0;
  let soft = 10.0 / (nsh.size.x * nsh.scale);
  let shaft = stroke(p, vec2f(0.0, 5.4), vec2f(0.0, -5.0));
  let head = stroke(vec2f(abs(p.x), p.y), vec2f(0.0, -5.2), vec2f(4.4, -0.8));
  var a = (1.0 - smoothstep(0.9 - soft, 0.9 + soft, min(shaft, head))) * uniforms.arrow;
  if (uniforms.tick > 0.0) {
    let first = clamp(uniforms.tick / 0.36, 0.0, 1.0);
    let second = clamp((uniforms.tick - 0.36) / 0.64, 0.0, 1.0);
    let corner = vec2f(-1.5, 4.0);
    var d = stroke(p, vec2f(-5.4, 0.2), mix(vec2f(-5.4, 0.2), corner, first));
    if (second > 0.0) { d = min(d, stroke(p, corner, mix(corner, vec2f(5.8, -4.2), second))); }
    a = max(a, 1.0 - smoothstep(0.95 - soft, 0.95 + soft, d));
  }
  return vec4f(vec3f(1.0), a);
}`;

type Step = "staged" | "rolling" | "live";

function App() {
  setColorScheme("light");
  const zoom = computed(() => Math.min(Math.max(Math.min(windowSize().height / 560, windowSize().width / 460), 1), 1.3));
  const u = (points: number) => points * zoom();
  const width = computed(() => Math.min(windowSize().width - 40, u(380)));

  const step = signal<Step>("staged");
  /** The release, from its place in staging; the hand and the springs drive it. */
  const y = createAnimatedValue(0);
  /** The version it replaces: 0 in production, 1 below. */
  const down = createAnimatedValue(0);
  const held = createAnimatedValue(0);
  const run = createAnimatedValue(0);
  const live = createAnimatedValue(0);

  // Past either place the release gives a little, no more.
  const lifted = computed(() =>
    y.interpolate({
      inputRange: [u(-WAY - 200), u(-WAY), 0, u(200)],
      outputRange: [u(-WAY - 16), u(-WAY), 0, u(16)],
      extrapolate: "clamp",
    }),
  );
  /** From the share of the way up to a value, for what answers the hand. */
  const along = (shares: number[], values: number[]) =>
    y.interpolate({ inputRange: shares.map((s) => u(-WAY * s)).reverse(), outputRange: [...values].reverse(), extrapolate: "clamp" });

  let timer: number | undefined;
  cleanup(() => clearTimeout(timer));

  const settle = (to: number, velocity = 0) =>
    reduceMotion() ? y.set(to) : y.spring(to, { stiffness: 300, damping: 32, velocity });
  const swap = (to: number) => (reduceMotion() ? down.set(to) : down.spring(to, { stiffness: 210, damping: 28 }));

  // For the keyboard: the button that comes when the release has gone up, and the release itself.
  let back: ViewRef | undefined;
  let next: ViewRef | undefined;

  const release = (velocity = 0) => {
    if (step() !== "staged") return;
    step.set("rolling");
    announce(`Releasing ${NEXT.version} to production`);
    settle(u(-WAY), velocity);
    swap(1);
    run.set(0);
    run.timing(1, { duration: ROLLOUT, easing: Easing.bezier(0.3, 0.1, 0.3, 1) });
    timer = setTimeout(() => {
      step.set("live");
      announce(`${NEXT.version} is live`);
      live.timing(1, { duration: reduceMotion() ? 0 : 320, easing: Easing.out(Easing.cubic) });
    }, ROLLOUT) as unknown as number;
  };
  // Stopping a rollout and rolling back are the same way home.
  const goBack = () => {
    clearTimeout(timer);
    announce(`${LAST.version} is live again`);
    step.set("staged");
    settle(0);
    swap(0);
    run.stop();
    run.set(0);
    live.timing(0, { duration: reduceMotion() ? 0 : 160 });
  };

  const letGo = (e: PanEvent) => {
    held.timing(0, { duration: 160 });
    if (step() !== "staged") return;
    const at = -(e.value?.y ?? 0) / u(WAY);
    const thrown = -e.velocity.y / u(WAY);
    // Half the way is enough, unless the hand is on its way down again.
    if (!e.cancelled && at > 0.5 && thrown > -2.5) release(e.velocity.y);
    else settle(0, e.velocity.y);
  };
  const tap = async (e: { clickCount: number }) => {
    // The keyboard and screen readers have nothing to lift: they release at once.
    if (e.clickCount === 0) {
      release();
      setTimeout(() => back?.focus(), 0);
      return;
    }
    if (reduceMotion()) return;
    // A tap shows the way.
    const { finished } = await y.timing(u(-18), { duration: 150, easing: Easing.out(Easing.cubic) });
    if (finished && step() === "staged") settle(0);
  };

  /** One of several texts in the same place; they change through a little blur. */
  const Note = (props: { when: boolean; color?: string; children: string }) => (
    <View
      accessibilityElementsHidden={!props.when}
      style={{
        position: "absolute",
        left: 0,
        opacity: props.when ? 1 : 0,
        filter: props.when || reduceMotion() ? "blur(0px)" : "blur(2px)",
        transitionProperty: "opacity, filter",
        transitionDuration: 180,
        transitionTimingFunction: "ease-out",
      }}
    >
      <Text style={{ fontSize: u(14), color: props.color ?? "#66635b" }}>{props.children}</Text>
    </View>
  );
  const Version = (props: { name: string; children?: JSX.Element }) => (
    <View style={{ flex: 1, gap: u(3) }}>
      <Text style={{ fontSize: u(20), fontWeight: "600", color: "#1d1c19", fontVariant: ["tabular-nums"] }}>{props.name}</Text>
      <View style={{ height: u(20) }}>{props.children}</View>
    </View>
  );
  const Label = (props: { top: number; children: string }) => (
    <Text style={{ position: "absolute", left: u(INSET + 18), top: props.top, fontSize: u(13), fontWeight: "500", color: "#66635b" }}>
      {props.children}
    </Text>
  );
  const row = { position: "absolute", left: 0, right: 0, height: u(SLOT) } as const;
  const inner = {
    position: "absolute",
    left: u(INSET),
    right: u(INSET),
    top: u(INSET),
    bottom: u(INSET),
    borderRadius: u(21),
    paddingHorizontal: u(18),
    flexDirection: "row",
    alignItems: "center",
  } as const;
  const top = 26;

  return (
    <View style={{ flex: 1, alignItems: "center", justifyContent: "center", backgroundColor: "#f3f2ed", overflow: "hidden" }}>
      <View style={{ width: width() }}>
        <Text style={{ fontSize: u(24), fontWeight: "600", color: "#1d1c19", marginBottom: u(24), marginLeft: u(INSET + 18) }}>
          {SERVICE}
        </Text>

        <View style={{ height: u(top + WAY + SLOT) }}>
          <Label top={0}>Production</Label>
          {/* It makes way for the version that comes down past it. */}
          <View
            style={{
              position: "absolute",
              left: 0,
              right: 0,
              top: u(WAY),
              opacity: down.interpolate({ inputRange: [0, 0.12, 0.75, 1], outputRange: [1, 0, 0, 1], extrapolate: "clamp" }),
            }}
          >
            <Label top={0}>Staging</Label>
          </View>
          <View
            style={{ ...row, top: u(top + WAY), borderRadius: u(27), borderWidth: 1.5, borderColor: "#dedbd3", backgroundColor: "#eceae4" }}
          />
          <View style={{ ...row, top: u(top), borderRadius: u(27), backgroundColor: "#eceae4" }}>
            <Shader
              source={PLACE}
              uniforms={{ near: step() === "staged" ? along([0.3, 0.55], [0, 1]) : 1, run, live, unit: zoom() }}
              style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0 }}
            />
          </View>

          <View
            style={{
              ...row,
              top: u(top),
              pointerEvents: "none",
              translate: [0, down.interpolate({ inputRange: [0, 1], outputRange: [0, u(WAY)] })],
            }}
          >
            <View style={inner}>
              <Version name={LAST.version}>
                <Note when={step() === "staged"}>{LAST.note}</Note>
                <Note when={step() !== "staged"}>Previous version, kept ready</Note>
              </Version>
            </View>
          </View>

          <View
            ref={next}
            testID="release"
            role="button"
            focusable={step() === "staged"}
            accessibilityLabel={
              step() === "staged"
                ? `Release ${NEXT.version} to production`
                : `${NEXT.version}, ${step() === "live" ? "live" : "rolling out"}`
            }
            disabled={step() !== "staged"}
            onPress={tap}
            pan={step() === "staged" ? { y } : undefined}
            onPressDown={() => held.timing(1, { duration: 120 })}
            onPressUp={() => held.timing(0, { duration: 160 })}
            onPanStart={() => held.timing(1, { duration: 120 })}
            onPanEnd={letGo}
            class="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-emerald-700"
            style={{
              ...row,
              top: u(top + WAY),
              borderRadius: u(27),
              cursor: step() === "staged" ? "grab" : "default",
              translate: [0, lifted()],
            }}
          >
            <View
              style={{ ...inner, backgroundColor: "#ffffff", boxShadow: "0 0 0 1px rgba(40,36,24,0.07), 0 1px 3px rgba(40,36,24,0.10)" }}
            >
              <View
                style={{
                  position: "absolute",
                  left: 0,
                  right: 0,
                  top: 0,
                  bottom: 0,
                  borderRadius: u(21),
                  boxShadow: "0 14px 30px rgba(40,36,24,0.18), 0 4px 8px rgba(40,36,24,0.08)",
                  opacity: held.add(along([0, 0.12, 0.85, 1], [0, 1, 1, 0])),
                }}
              />
              <Version name={NEXT.version}>
                <Note when={step() === "staged"}>{NEXT.note}</Note>
                <Note when={step() === "rolling"}>Rolling out</Note>
                <Note when={step() === "live"} color="#17704a">
                  Live just now
                </Note>
              </Version>
              <View
                style={{
                  width: u(40),
                  height: u(40),
                  borderRadius: u(20),
                  alignItems: "center",
                  justifyContent: "center",
                  backgroundColor: "#1d1c19",
                  overflow: "hidden",
                }}
              >
                <View style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, backgroundColor: "#17704a", opacity: live }} />
                <Shader
                  source={SIGN}
                  uniforms={{
                    arrow: live.interpolate({ inputRange: [0, 0.3], outputRange: [1, 0], extrapolate: "clamp" }),
                    tick: live.interpolate({ inputRange: [0.2, 1], outputRange: [0, 1], extrapolate: "clamp" }),
                  }}
                  style={{ width: u(20), height: u(20) }}
                />
              </View>
            </View>
          </View>
        </View>

        <View style={{ height: u(44), marginTop: u(16), alignItems: "center", justifyContent: "center" }}>
          <If
            when={step() === "staged"}
            else={
              <Button
                ref={back}
                onPress={() => {
                  goBack();
                  setTimeout(() => next?.focus(), 0);
                }}
                class="focus-visible:outline-2 focus-visible:outline-emerald-700 hover:bg-black/5 active:bg-black/10"
                style={{ height: u(44), paddingHorizontal: u(18), borderRadius: u(22), alignItems: "center", justifyContent: "center" }}
              >
                <Text style={{ fontSize: u(15), fontWeight: "500", color: "#1d1c19" }}>
                  {step() === "rolling" ? "Stop" : `Roll back to ${LAST.version}`}
                </Text>
              </Button>
            }
          >
            <View style={{ position: "absolute", opacity: along([0.3, 0.46], [1, 0]) }}>
              <Text style={{ fontSize: u(15), color: "#66635b" }}>Drag up to release</Text>
            </View>
            <View style={{ position: "absolute", opacity: along([0.48, 0.58], [0, 1]) }}>
              <Text style={{ fontSize: u(15), fontWeight: "600", color: "#17704a" }}>Let go to release</Text>
            </View>
          </If>
        </View>
      </View>
    </View>
  );
}

mount(App);
