// When to sleep and when to get up, set on a landscape that runs from evening to morning: its width is time. The night
// lies exactly over the hours asleep, with stars and a moon in its middle; left of it is the last light, right of it
// the first, and the windows of the village are dark while the night is over them. Drag either end, or the night
// itself. Below, the seven nights of the week stand side by side, and one can be given to its neighbours.
//
// The ends are the two thumbs of a `Slider`, so keys and screen readers have them too. The picture is one WGSL program
// that two native values, `asleep` and `awake`, move; it draws nothing while they rest.
//
// What to take: `createWeek` keeps the nights and copies one to others, `Ends` is the two-thumb slider, and NIGHT draws
// any stretch of time from two numbers.
import { announce, createAnimatedValue, mount, PanResponder, reduceMotion, Scroll, Shader, signal, Text, View, windowSize } from "nsh";
import { Button, Slider } from "nsh/base";

const ui = { page: "#080b14", text: "#f3f1ec", mid: "#a9b0c6", warm: "#f2bd85" };
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#f3f1ec]";

// ---------------------------------------------------------------- the picture

/** The room the ends of the night leave at the sides of the picture, and the room below the horizon. */
const SIDE = 34;
const GROUND = 344;

const NIGHT = /* wgsl */ `
struct Uniforms { asleep: f32, awake: f32, side: f32, ground: f32 }

fn hash(p: vec2f) -> f32 { return fract(sin(dot(p, vec2f(127.1, 311.7))) * 43758.5453); }
fn fill(d: f32) -> f32 { return clamp(0.5 - d * nsh.scale, 0.0, 1.0); }

/** How high the land stands over the horizon at x, for the ridges from far (0) to near (2). */
fn ridge(x: f32, which: i32) -> f32 {
  let k = x / 390.0;
  if (which == 0) { return 34.0 + 15.0 * sin(k * 5.3 + 0.6) + 8.0 * sin(k * 11.7 + 2.0) + 2.5 * sin(k * 27.0); }
  if (which == 1) { return 13.0 + 9.0 * sin(k * 6.9 + 3.4) + 4.0 * sin(k * 15.0 + 1.0); }
  return -9.0 + 7.0 * sin(k * 4.4 + 5.0) + 2.5 * sin(k * 12.0);
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let w = nsh.size.x;
  let horizon = nsh.size.y - uniforms.ground;
  let s = mix(uniforms.side, w - uniforms.side, uniforms.asleep);
  let e = mix(uniforms.side, w - uniforms.side, uniforms.awake);
  let v = clamp(p.y / horizon, 0.0, 1.0);
  // Evening left of the night, morning right of it.
  let evening = 1.0 - smoothstep(s - 70.0, s + 74.0, p.x);
  let morning = smoothstep(e - 84.0, e + 60.0, p.x);
  let light = max(evening, morning);

  var c = mix(vec3f(0.036, 0.055, 0.135), vec3f(0.130, 0.185, 0.375), pow(v, 1.7));
  let dusk = mix(vec3f(0.250, 0.170, 0.360), vec3f(0.910, 0.500, 0.390), smoothstep(0.55, 1.0, v));
  let dawn = mix(vec3f(0.320, 0.430, 0.620), vec3f(1.000, 0.800, 0.560), smoothstep(0.52, 1.0, v));
  c = mix(c, dusk, evening * smoothstep(0.34, 1.0, v));
  c = mix(c, dawn, morning * smoothstep(0.30, 0.95, v));

  // Stars, only where it is night and clear of the words above.
  let cell = p / 21.0;
  let id = floor(cell);
  let at = (id + 0.2 + 0.6 * vec2f(hash(id), hash(id + 31.0))) * 21.0;
  let size = 0.45 + 0.75 * pow(hash(id + 7.0), 4.0);
  let star = fill((length(p - at) - size)) * step(0.42, hash(id + 13.0)) * (0.40 + 0.60 * hash(id + 3.0));
  c = mix(c, vec3f(0.93, 0.94, 1.0), star * (1.0 - light) * smoothstep(196.0, 226.0, p.y) * (1.0 - smoothstep(0.80, 0.97, v)));

  // The moon stands over the middle of the night, higher when the night is longer.
  let long = clamp((e - s) / (w * 0.72), 0.0, 1.0);
  let moon = vec2f((s + e) * 0.5, horizon - mix(76.0, 150.0, long));
  let there = smoothstep(26.0, 90.0, e - s);
  let r = 19.0;
  let d = length(p - moon);
  c += vec3f(0.10, 0.12, 0.17) * exp(-max(d - r, 0.0) / 20.0) * there * 0.8;
  let q = (p - moon) / r;
  let sea = smoothstep(0.42, 0.30, length(q - vec2f(-0.30, -0.22))) + smoothstep(0.30, 0.20, length(q - vec2f(0.26, 0.10))) + smoothstep(0.24, 0.14, length(q - vec2f(-0.18, 0.42)));
  c = mix(c, vec3f(0.955, 0.940, 0.890) - 0.075 * min(sea, 1.0) - 0.07 * smoothstep(0.2, 1.0, length(q - vec2f(-0.25, -0.25))), fill(d - r) * there);

  // The sun comes over the far ridge where the night ends.
  let sun = vec2f(e, horizon - ridge(e, 0) - 3.0);
  let near_sun = length(p - sun);
  c = mix(c, vec3f(1.0, 0.86, 0.62), 0.55 * exp(-max(near_sun - 17.0, 0.0) / 26.0));
  c = mix(c, vec3f(1.0, 0.925, 0.760), fill(near_sun - 17.0));

  // The land takes the light over it.
  let up = horizon - p.y;
  var tint = mix(vec3f(0.095, 0.130, 0.265), vec3f(0.420, 0.250, 0.360), evening);
  tint = mix(tint, vec3f(0.520, 0.480, 0.520), morning);
  c = mix(c, tint, fill(up - ridge(p.x, 0)));
  tint = mix(vec3f(0.062, 0.092, 0.190), vec3f(0.235, 0.150, 0.250), evening);
  tint = mix(tint, vec3f(0.285, 0.310, 0.370), morning);
  c = mix(c, tint, fill(up - ridge(p.x, 1)));

  // The village: roofs, and windows that are lit while somebody is up.
  let houses = array<vec3f, 8>(vec3f(0.075, 13.0, 9.0), vec3f(0.165, 16.0, 11.0), vec3f(0.215, 11.0, 8.0), vec3f(0.395, 14.0, 9.0),
    vec3f(0.515, 12.0, 8.0), vec3f(0.700, 15.0, 10.0), vec3f(0.765, 11.0, 8.0), vec3f(0.925, 14.0, 10.0));
  var dark = mix(vec3f(0.040, 0.060, 0.130), vec3f(0.120, 0.080, 0.150), evening);
  dark = mix(dark, vec3f(0.135, 0.150, 0.205), morning);
  for (var i = 0; i < 8; i++) {
    let h = houses[i];
    let x = h.x * w;
    let base = ridge(x, 2) - 3.0;
    let o = vec2f(p.x - x, up - base);
    let wall = max(abs(o.x) - h.y * 0.5, abs(o.y - h.z * 0.5) - h.z * 0.5);
    let roof = max(abs(o.x) * 0.62 + (o.y - h.z) - h.y * 0.40, h.z - o.y);
    c = mix(c, dark * 1.12, fill(min(wall, roof)));
    let home = max(1.0 - smoothstep(s - 6.0, s + 6.0, x), smoothstep(e - 6.0, e + 6.0, x));
    let pane = max(abs(abs(o.x) - h.y * 0.22) - 1.25, abs(o.y - h.z * 0.52) - 1.7);
    c = mix(c, mix(dark * 1.6, vec3f(1.0, 0.790, 0.470), home), fill(pane));
  }
  // Firs along the near ridge.
  for (var j = -1; j <= 1; j++) {
    let n = floor(p.x / 15.0) + f32(j);
    if (hash(vec2f(n, 5.0)) > 0.50) {
      let x = (n + 0.25 + 0.5 * hash(vec2f(n, 9.0))) * 15.0;
      var free = 1.0;
      for (var i = 0; i < 8; i++) { free = min(free, step(12.0, abs(x - houses[i].x * w))); }
      let tall = 13.0 + 13.0 * hash(vec2f(n, 2.0));
      let o = vec2f(abs(p.x - x), up - ridge(x, 2) + 3.0);
      let t = clamp(o.y / tall, 0.0, 1.0);
      let skirt = tall * 0.24 * (1.0 - t) * (0.72 + 0.28 * (1.0 - fract(t * 4.0)));
      c = mix(c, dark * 0.86, free * fill(max(o.x - skirt, max(o.y - tall, -o.y))));
    }
  }
  let near = mix(dark * 0.86, vec3f(0.034, 0.045, 0.086), smoothstep(-8.0, -64.0, up));
  c = mix(c, near, fill(up - ridge(p.x, 2)));
  return vec4f(c + (hash(p) - 0.5) / 255.0, 1.0);
}`;

// ---------------------------------------------------------------- the week

/** Minutes after noon. The picture runs from eight in the evening to eleven in the morning. */
const FROM = 8 * 60;
const TO = 23 * 60;
const STEP = 5;
/** The shortest night: one end pushes the other on from there. */
const LEAST = 3 * 60;
type Night = readonly [asleep: number, awake: number];

const DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"] as const;
/** The nights before a day of work, and the others. */
const WORK = [6, 0, 1, 2, 3];
const FREE = [4, 5];

const clock = (minutes: number) => {
  const h = (12 + Math.floor(minutes / 60)) % 24;
  return { time: `${h % 12 || 12}:${String(minutes % 60).padStart(2, "0")}`, half: h < 12 ? "AM" : "PM" };
};
const say = (minutes: number) => `${clock(minutes).time} ${clock(minutes).half}`;
const length = (minutes: number) => `${Math.floor(minutes / 60)} h ${String(minutes % 60).padStart(2, "0")} min`;
const same = (a: Night, b: Night) => a[0] === b[0] && a[1] === b[1];
const part = (minutes: number) => (minutes - FROM) / (TO - FROM);

function createWeek() {
  const nights = signal<Night[]>(DAYS.map((_, i) => (FREE.includes(i) ? [12 * 60 + 15, 21 * 60] : [10 * 60 + 45, 19 * 60])));
  const day = signal(2);
  const before = signal<Night[] | null>(null);
  const night = () => nights()[day()]!;
  const asleep = createAnimatedValue(part(night()[0]));
  const awake = createAnimatedValue(part(night()[1]));
  const show = (soft: boolean) => {
    const to = night().map(part) as [number, number];
    if (reduceMotion()) return asleep.set(to[0]), awake.set(to[1]);
    const spring = soft ? { stiffness: 130, damping: 23 } : { stiffness: 900, damping: 60 };
    asleep.spring(to[0], spring);
    awake.spring(to[1], spring);
  };
  const group = () => (WORK.includes(day()) ? WORK : FREE);
  return {
    nights, day, night, asleep, awake, before,
    set(asked: Night) {
      let next = asked;
      if (asked[1] - asked[0] < LEAST) {
        const start = asked[1] !== night()[1] ? Math.max(FROM, asked[1] - LEAST) : Math.min(asked[0], TO - LEAST);
        next = [start, start + LEAST];
      }
      if (same(next, night())) return;
      before.set(null);
      nights.set(nights().map((n, i) => (i === day() ? next : n)));
      show(false);
    },
    /** Moves the whole night, as far as the picture goes. */
    move(start: Night, by: number) {
      const d = Math.max(FROM - start[0], Math.min(TO - start[1], Math.round(by / STEP) * STEP));
      this.set([start[0] + d, start[1] + d]);
    },
    pick(which: number) {
      day.set(which);
      show(true);
    },
    others: () =>
      group().some((i) => !same(nights()[i]!, night()))
        ? group() === WORK
          ? "Use for Sunday to Thursday"
          : "Use for Friday and Saturday"
        : null,
    share() {
      const was = nights();
      nights.set(was.map((n, i) => (group().includes(i) ? night() : n)));
      before.set(was);
      announce(group() === WORK ? "Used for Sunday to Thursday" : "Used for Friday and Saturday");
    },
    undo() {
      const was = before();
      if (was) nights.set(was);
      before.set(null);
      show(true);
    },
  };
}
type Week = ReturnType<typeof createWeek>;

// ---------------------------------------------------------------- its parts

function Hours(props: { week: Week }) {
  const w = props.week;
  const slept = () => w.night()[1] - w.night()[0];
  const average = () => Math.round(w.nights().reduce((sum, n) => sum + n[1] - n[0], 0) / 7 / STEP) * STEP;
  const big = (text: string) => (
    <Text style={{ fontSize: 68, lineHeight: 76, fontWeight: "300", fontVariant: ["tabular-nums"], color: ui.text }}>{text}</Text>
  );
  const unit = (text: string) => <Text style={{ fontSize: 22, lineHeight: 50, fontWeight: "400", color: ui.mid }}>{text}</Text>;
  return (
    <View style={{ alignItems: "center", paddingTop: 34 }}>
      <Text role="header" style={{ fontSize: 16, lineHeight: 22, fontWeight: "600", color: ui.text }}>{`${DAYS[w.day()]} night`}</Text>
      <View
        role="image"
        accessibilityLabel={`${length(slept())} of sleep`}
        style={{ flexDirection: "row", alignItems: "flex-end", gap: 5 }}
      >
        {big(String(Math.floor(slept() / 60)))}
        {unit("h")}
        <View style={{ width: 4 }} />
        {big(String(slept() % 60).padStart(2, "0"))}
        {unit("min")}
      </View>
      <Text style={{ fontSize: 14, lineHeight: 20, color: slept() < 6 * 60 ? ui.warm : ui.mid }}>
        {slept() < 6 * 60 ? "A short night" : `Average this week ${length(average())}`}
      </Text>
    </View>
  );
}

function End(props: { label: string; at: number; right?: boolean }) {
  return (
    <View style={{ alignItems: props.right ? "flex-end" : "flex-start" }}>
      <Text style={{ fontSize: 13, lineHeight: 18, color: ui.mid }}>{props.label}</Text>
      <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 4 }}>
        <Text style={{ fontSize: 28, lineHeight: 34, fontWeight: "500", fontVariant: ["tabular-nums"], color: ui.text }}>
          {clock(props.at).time}
        </Text>
        <Text style={{ fontSize: 14, lineHeight: 26, fontWeight: "500", color: ui.mid }}>{clock(props.at).half}</Text>
      </View>
    </View>
  );
}

/** Drags the whole night by steps of time; `width` is what the picture's hours take. */
function nightPan(week: Week, width: () => number) {
  let start: Night = [0, 0];
  return PanResponder.create({
    onStartShouldSetPanResponder: () => true,
    onPanResponderGrant: () => (start = week.night()),
    onPanResponderMove: (_, g) => week.move(start, (g.dx / width()) * (TO - FROM)),
  }).panHandlers;
}

function Ends(props: { week: Week; width: number }) {
  const w = props.week;
  const inner = () => props.width - 2 * SIDE;
  const left = () => part(w.night()[0]) * inner();
  const wide = () => (part(w.night()[1]) - part(w.night()[0])) * inner();
  return (
    <View style={{ height: 84 }}>
      <Slider
        value={[...w.night()]}
        min={FROM}
        max={TO}
        step={STEP}
        onChange={({ value }) => w.set(value as [number, number])}
        onChangeEnd={() => announce(`${say(w.night()[0])} to ${say(w.night()[1])}, ${length(w.night()[1] - w.night()[0])}`)}
        startAccessibilityLabel={`Asleep at ${say(w.night()[0])}`}
        accessibilityLabel={`Up at ${say(w.night()[1])}`}
        style={{ width: props.width }}
        trackStyle={{ height: 52, justifyContent: "center", paddingHorizontal: SIDE }}
        indicatorStyle={{ height: 6, borderRadius: 3, backgroundColor: "rgba(255, 255, 255, 0.10)" }}
        rangeStyle={{ borderRadius: 3, backgroundColor: "#6f7fb8" }}
        thumbClass={`size-10 rounded-full transition duration-150 active:scale-[1.06] ${FOCUS}`}
        thumbStyle={{ backgroundColor: ui.text, boxShadow: "0 2px 10px rgba(0, 0, 0, 0.45)" }}
        renderThumb={({ start }) => (
          <View style={{ width: 40, height: 40, alignItems: "center", justifyContent: "center" }}>
            {start ? (
              <View style={{ width: 16, height: 16, borderRadius: 8, overflow: "hidden", backgroundColor: "#33406f" }}>
                <View
                  style={{ position: "absolute", left: 5, top: -5, width: 17, height: 17, borderRadius: 8.5, backgroundColor: ui.text }}
                />
              </View>
            ) : (
              <View style={{ width: 14, height: 14, borderRadius: 7, backgroundColor: "#d98a3d" }} />
            )}
          </View>
        )}
      />
      <View
        {...nightPan(w, inner)}
        style={{
          position: "absolute",
          left: SIDE + left() + 24,
          top: 4,
          width: wide() - 48,
          height: 44,
          alignItems: "center",
          justifyContent: "center",
          cursor: "grab",
        }}
      >
        <View
          style={{
            width: 28,
            height: 14,
            borderRadius: 7,
            opacity: wide() > 92 ? 1 : 0,
            backgroundColor: "#6f7fb8",
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "center",
            gap: 4,
          }}
        >
          <View style={{ width: 2, height: 6, borderRadius: 1, backgroundColor: ui.text }} />
          <View style={{ width: 2, height: 6, borderRadius: 1, backgroundColor: ui.text }} />
        </View>
      </View>
      <Each of={[8, 11, 14, 17, 20, 23]}>
        {(h) => (
          <Text
            accessibilityElementsHidden
            style={{
              position: "absolute",
              top: 54,
              left: SIDE + part(h() * 60) * inner() - 24,
              width: 48,
              textAlign: "center",
              fontSize: 12,
              lineHeight: 16,
              color: ui.mid,
            }}
          >
            {`${h() % 12 || 12}${h() === 8 ? " PM" : h() === 23 ? " AM" : ""}`}
          </Text>
        )}
      </Each>
    </View>
  );
}

/** The seven nights, evening at the top and morning at the bottom. */
function Days(props: { week: Week }) {
  const w = props.week;
  const tall = 50;
  return (
    <View accessibilityLabel="Nights of the week" style={{ flexDirection: "row", paddingHorizontal: 14 }}>
      <Each of={DAYS}>
        {(name, i) => {
          const on = () => w.day() === i();
          const night = () => w.nights()[i()]!;
          return (
            <Button
              selected={on()}
              accessibilityState={{ pressed: on() }}
              accessibilityLabel={`${name()}, ${say(night()[0])} to ${say(night()[1])}`}
              onPress={() => w.pick(i())}
              class={`h-21 flex-1 items-center justify-end rounded-xl pb-2 transition duration-150 hover:bg-white/5 active:scale-[0.97] selected:bg-white/10 ${FOCUS}`}
            >
              <View style={{ width: 8, height: tall, borderRadius: 4, backgroundColor: "rgba(255, 255, 255, 0.08)" }}>
                <View
                  class="transition-all duration-200 motion-reduce:transition-none"
                  style={{
                    position: "absolute",
                    left: 0,
                    width: 8,
                    borderRadius: 4,
                    top: part(night()[0]) * tall,
                    height: Math.max(3, (part(night()[1]) - part(night()[0])) * tall),
                    backgroundColor: on() ? ui.text : "#6f7fb8",
                  }}
                />
              </View>
              <Text
                style={{ marginTop: 5, fontSize: 13, lineHeight: 16, fontWeight: on() ? "700" : "500", color: on() ? ui.text : ui.mid }}
              >
                {name().slice(0, 3)}
              </Text>
            </Button>
          );
        }}
      </Each>
    </View>
  );
}

// ---------------------------------------------------------------- the screen

function App() {
  const week = createWeek();
  const phone = () => windowSize().width < 600;
  const width = () => (phone() ? windowSize().width : 420);
  const height = () => Math.max(700, phone() ? windowSize().height : Math.min(780, windowSize().height - 32));
  const offer = () => (week.before() ? "Undo" : week.others());
  return (
    <Scroll style={{ flex: 1, backgroundColor: ui.page }} contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center" }}>
      <View style={{ width: width(), height: height(), borderRadius: phone() ? 0 : 36, overflow: "hidden" }}>
        <Shader
          source={NIGHT}
          paused
          uniforms={{ asleep: week.asleep, awake: week.awake, side: SIDE, ground: GROUND }}
          style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0 }}
        />
        <Hours week={week} />
        <View {...nightPan(week, () => width() - 2 * SIDE)} accessibilityElementsHidden style={{ flex: 1, cursor: "grab" }} />
        <View style={{ height: GROUND - 30 }}>
          <View style={{ height: 60, flexDirection: "row", justifyContent: "space-between", paddingHorizontal: 22 }}>
            <End label="Asleep" at={week.night()[0]} />
            <End label="Up" at={week.night()[1]} right />
          </View>
          <Ends week={week} width={width()} />
          <Days week={week} />
          <View style={{ height: 68, alignItems: "center", justifyContent: "center" }}>
            {/* One button for both, so that the keyboard stays on it. */}
            <If when={!!offer()}>
              <Button
                onPress={() => (week.before() ? week.undo() : week.share())}
                class={`h-11 justify-center rounded-full bg-white/10 px-5 transition duration-150 hover:bg-white/15 active:scale-[0.97] ${FOCUS}`}
              >
                <Text style={{ fontSize: 15, fontWeight: "600", color: ui.text }}>{offer()}</Text>
              </Button>
            </If>
          </View>
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
