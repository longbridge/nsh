// One hour for four cities. Every city's day is a band, moved by its time difference, so one moment is one vertical
// line through all of them. The hour is dragged over the whole at once, natively; the texts change only when it passes
// a quarter. Where everyone is at work the hour goes in a little ahead of the finger, and comes out a little behind it.
//
// What to take: BAND draws a day from its hours. In `App` the drag moves one animated value, and the texts change when
// it passes a quarter.
import {
  announce,
  cleanup,
  Clipboard,
  computed,
  createAnimatedValue,
  mount,
  reduceMotion,
  Scroll,
  setColorScheme,
  Shader,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

const MEETING = "Design review";
/** The day in the host's city, and the days around it. */
const DAYS = ["Wed 13 Jan", "Thu 14 Jan", "Fri 15 Jan"];
/** Hours ahead of the host, on that day. */
const CITIES = [
  { name: "São Paulo", ahead: -3 },
  { name: "Lisbon", ahead: 0, host: true },
  { name: "Nairobi", ahead: 3 },
  { name: "Mumbai", ahead: 5.5 },
];
const LAST = 23;

type Mood = "good" | "odd" | "asleep";
/** From this hour on, until the next line's. The band changes color at the same hours. */
const DAY: { from: number; word: string; mood: Mood }[] = [
  { from: 0, word: "Asleep", mood: "asleep" },
  { from: 6, word: "Early", mood: "odd" },
  { from: 8, word: "Working", mood: "good" },
  { from: 18, word: "Evening", mood: "odd" },
  { from: 19, word: "Dinner", mood: "odd" },
  { from: 21, word: "Late", mood: "odd" },
  { from: 23, word: "Asleep", mood: "asleep" },
];
const TILE = { good: "#2c8a60", odd: "#d08a2c", asleep: "#59617f" };
const WORD = { good: "#1f6e4b", odd: "#8b5310", asleep: "#4d5575" };
const WORST: Mood[] = ["good", "odd", "asleep"];

const local = (start: number, ahead: number) => (start + ahead + 48) % 24;
const day = (start: number, ahead: number) => DAYS[1 + Math.floor((start + ahead) / 24)];
const at = (hour: number) => DAY.findLast((part) => part.from <= hour) ?? DAY[0];
/** What the hour is for a city: the worse of how it begins and how it ends. */
const part = (start: number, ahead: number) => {
  const begins = at(local(start, ahead));
  const ends = at(local(start + 0.75, ahead));
  return WORST.indexOf(ends.mood) > WORST.indexOf(begins.mood) ? ends : begins;
};
const suits = (start: number) => CITIES.every((city) => part(start, city.ahead).mood === "good");
const clock = (hour: number) => {
  const minutes = Math.round((((hour % 24) + 24) % 24) * 60);
  return `${String(Math.floor(minutes / 60)).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;
};
const span = (start: number, ahead: number) => `${clock(start + ahead)} – ${clock(start + ahead + 1)}`;

/** The stretches of starts that suit everyone. */
const GOOD: { from: number; to: number }[] = [];
for (let start = 0; start <= LAST; start += 0.25) {
  if (!suits(start)) continue;
  const last = GOOD.at(-1);
  if (last && last.to === start - 0.25) last.to = start;
  else GOOD.push({ from: start, to: start });
}
/** The pull: where the finger is, and where the hour is for it. */
const PULL = [
  [-2, 0],
  [0, 0],
  ...GOOD.flatMap(({ from, to }) => [
    [from - 1, from - 1],
    [from - 0.45, from - 0.08],
    [to + 0.45, to + 0.08],
    [to + 1, to + 1],
  ]),
  [LAST, LAST],
  [LAST + 2, LAST],
];
const FINGER = PULL.map((p) => p[0]);
const HOUR = PULL.map((p) => p[1]);
const along = (value: number, from: number[], to: number[]) => {
  const v = Math.min(Math.max(value, 0), LAST);
  const i = Math.max(1, from.findIndex((edge, k) => k > 1 && edge >= v));
  return to[i - 1] + ((v - from[i - 1]) / (from[i] - from[i - 1])) * (to[i] - to[i - 1]);
};
const hourAt = (finger: number) => along(finger, FINGER, HOUR);
const fingerAt = (hour: number) => along(hour, HOUR, FINGER);

const status = (start: number) => {
  const parts = CITIES.map((city) => ({ name: city.name, ...part(start, city.ahead) }));
  const worst = parts.reduce((a, b) => (WORST.indexOf(b.mood) > WORST.indexOf(a.mood) ? b : a));
  if (worst.mood === "good") return { text: "Everyone is at work", mood: worst.mood };
  const names = parts.filter((p) => p.word === worst.word).map((p) => p.name);
  return {
    text: `${worst.word} in ${names.length > 1 ? `${names.slice(0, -1).join(", ")} and ${names.at(-1)}` : names[0]}`,
    mood: worst.mood,
  };
};

/** A day from night through morning to evening, `ahead` hours further on. */
const BAND = /* wgsl */ `
struct Uniforms { ahead: f32 }

fn shade(uv: vec2f) -> vec4f {
  let h = fract((uv.x * 24.0 + uniforms.ahead + 48.0) / 24.0) * 24.0;
  let night = vec3f(0.345, 0.380, 0.500);
  var c = mix(night, vec3f(0.925, 0.800, 0.735), smoothstep(5.6, 6.4, h));
  c = mix(c, vec3f(0.955, 0.915, 0.810), smoothstep(7.6, 8.4, h));
  c = mix(c, vec3f(0.900, 0.745, 0.665), smoothstep(17.6, 18.4, h));
  c = mix(c, vec3f(0.790, 0.625, 0.625), smoothstep(18.6, 19.4, h));
  c = mix(c, vec3f(0.590, 0.520, 0.610), smoothstep(20.6, 21.4, h));
  c = mix(c, night, smoothstep(22.6, 23.4, h));
  // Midnight, a hairline.
  let off = min(h, 24.0 - h) / 24.0 * nsh.size.x;
  c = mix(c, vec3f(1.0), 0.75 * smoothstep(1.0, 0.4, off) * step(0.5, uv.x * nsh.size.x) * step(uv.x * nsh.size.x, nsh.size.x - 1.5));
  return vec4f(c, 1.0);
}`;

const INK = "#20242e";
const QUIET = "#626773";

function App() {
  setColorScheme("light");
  const width = computed(() => Math.min(windowSize().width - 40, 720));
  const hour = computed(() => width() / 24);

  const start = signal(14);
  /** Where the finger would be for the hour as it stands, in hours. */
  const rest = createAnimatedValue(fingerAt(14));
  const dx = createAnimatedValue(0);
  const x = computed(() =>
    rest
      .add(dx.mul(1 / hour()))
      .interpolate({ inputRange: FINGER, outputRange: HOUR, extrapolate: "clamp" })
      .mul(hour()),
  );
  const held = signal(false);
  const copied = signal<"" | "Copied" | "Not copied">("");

  const quarter = (value: number) => Math.min(Math.max(Math.round(value * 4) / 4, 0), LAST);
  const show = (next: number) => {
    if (next === start()) return;
    start.set(next);
    copied.set("");
  };
  const go = (to: number) => {
    const next = quarter(to);
    show(next);
    if (reduceMotion()) rest.set(fingerAt(next));
    else rest.spring(fingerAt(next), { stiffness: 420, damping: 41 });
  };

  // The finger's own way, for the texts; the hour itself follows it natively.
  let from = 0;
  let base = 0;
  const grab = async (pageX: number) => {
    from = pageX;
    base = fingerAt(start());
    base = (await rest.stop()).value;
  };
  const move = (pageX: number) => {
    if (held()) show(quarter(hourAt(base + (pageX - from) / hour())));
  };
  const drop = (moved: number) => {
    held.set(false);
    rest.set(Math.min(Math.max(base + moved / hour(), 0), LAST));
    dx.set(0);
    go(start());
  };
  const best = () =>
    GOOD.map((g) => (start() > g.to ? g.to : Math.max(start(), g.from))).sort((a, b) => Math.abs(a - start()) - Math.abs(b - start()))[0];

  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));
  const copy = async () => {
    const lines = CITIES.map((city) => {
      const other = day(start(), city.ahead) !== DAYS[1] ? `, ${day(start(), city.ahead)}` : "";
      return `${city.name}: ${span(start(), city.ahead)}${other}`;
    });
    const result = await Clipboard.writeText([`${MEETING}, ${DAYS[1]}`, ...lines].join("\n"));
    copied.set(result === "failed" ? "Not copied" : "Copied");
    announce(copied());
    clearTimeout(timer);
    timer = setTimeout(() => copied.set(""), 2000);
  };

  return (
    <Scroll
      style={{ flex: 1, backgroundColor: "#f7f6f3" }}
      contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center", paddingVertical: 16 }}
    >
      <View style={{ width: width() }}>
        <Text style={{ fontSize: 15, color: QUIET }}>{`${MEETING}, ${DAYS[1]}`}</Text>
        <Text style={{ fontSize: 34, lineHeight: 44, fontWeight: "600", color: INK, fontVariant: ["tabular-nums"] }}>
          {span(start(), 0)}
        </Text>
        <Text style={{ fontSize: 17, lineHeight: 24, fontWeight: "500", color: WORD[status(start()).mood] }}>{status(start()).text}</Text>

        <View style={{ height: 24 }} />
        <View
          testID="hour"
          role="adjustable"
          focusable
          accessibilityLabel="Meeting time"
          accessibilityValue={{ min: 0, max: LAST, now: start(), text: `${span(start(), 0)}, ${status(start()).text}` }}
          accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
          onAccessibilityAction={(e) => go(start() + (e.actionName === "increment" ? 0.25 : -0.25))}
          onKeyDown={(e) => {
            const by: Record<string, number> = {
              ArrowRight: 0.25,
              ArrowUp: 0.25,
              ArrowLeft: -0.25,
              ArrowDown: -0.25,
              PageUp: 1,
              PageDown: -1,
              Home: -24,
              End: 24,
            };
            if (by[e.key]) go(start() + by[e.key]);
          }}
          pan={{ x: dx }}
          onTouchStart={(e) => grab(e.nativeEvent.pageX)}
          onTouchMove={(e) => move(e.nativeEvent.pageX)}
          onPanStart={() => held.set(true)}
          onPanEnd={(e) => drop(e.value?.x ?? 0)}
          onPress={(e) => {
            if (e.clickCount > 0) go((e.pagePosition.x - (windowSize().width - width()) / 2) / hour() - 0.5);
          }}
          class="focus-visible:outline-2 focus-visible:outline-offset-8 focus-visible:outline-blue-600"
          style={{ cursor: held() ? "grabbing" : "grab", borderRadius: 6, gap: 14, userSelect: "none" }}
        >
          {CITIES.map((city) => {
            const now = computed(() => part(start(), city.ahead));
            const midnight = (((24 - city.ahead) % 24) + 24) % 24;
            return (
              <View style={{ gap: 6 }}>
                <View style={{ flexDirection: "row", alignItems: "baseline" }}>
                  <Text style={{ fontSize: 16, fontWeight: "600", color: INK }}>{city.name}</Text>
                  <Text style={{ fontSize: 14, color: QUIET, marginLeft: 8 }}>{city.host ? "You" : ""}</Text>
                  <View style={{ flex: 1 }} />
                  <Text style={{ fontSize: 14, fontWeight: "600", color: INK, marginRight: 8 }}>
                    {day(start(), city.ahead) === DAYS[1] ? "" : day(start(), city.ahead).slice(0, 3)}
                  </Text>
                  <Text style={{ fontSize: 16, fontWeight: "600", color: INK, fontVariant: ["tabular-nums"] }}>
                    {clock(start() + city.ahead)}
                  </Text>
                  <Text style={{ width: 72, textAlign: "right", fontSize: 15, fontWeight: "500", color: WORD[now().mood] }}>
                    {now().word}
                  </Text>
                </View>
                <View style={{ height: 32 }}>
                  <View style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, borderRadius: 8, overflow: "hidden" }}>
                    <Shader source={BAND} uniforms={{ ahead: city.ahead }} style={{ flex: 1 }} />
                    <If when={midnight > 0}>
                      <Text
                        style={{
                          position: "absolute",
                          left: midnight * hour() + 6,
                          top: 8,
                          fontSize: 12,
                          lineHeight: 16,
                          fontWeight: "500",
                          color: "#ffffff",
                        }}
                      >
                        {day(midnight, city.ahead).slice(0, 3)}
                      </Text>
                    </If>
                  </View>
                  <View
                    style={{
                      position: "absolute",
                      left: -2,
                      top: -3,
                      bottom: -3,
                      width: hour() + 4,
                      borderRadius: 7,
                      borderWidth: 2,
                      borderColor: "#ffffff",
                      backgroundColor: TILE[now().mood],
                      boxShadow: "0 1px 4px rgba(24,28,44,0.38)",
                      transitionProperty: "background-color",
                      transitionDuration: reduceMotion() ? 0 : 140,
                      translate: [x(), 0],
                    }}
                  />
                </View>
              </View>
            );
          })}

          <View style={{ height: 34, marginTop: -4 }}>
            {GOOD.map((good) => (
              <View
                style={{
                  position: "absolute",
                  left: good.from * hour(),
                  width: (good.to - good.from + 1) * hour(),
                  top: 0,
                  height: 3,
                  borderRadius: 1.5,
                  backgroundColor: TILE.good,
                }}
              />
            ))}
            {[0, 6, 12, 18, 24].map((mark) => (
              <Text
                style={{
                  position: "absolute",
                  left: mark * hour() - (mark === 0 ? 0 : mark === 24 ? 40 : 20),
                  width: 40,
                  top: 9,
                  textAlign: mark === 0 ? "left" : mark === 24 ? "right" : "center",
                  fontSize: 12,
                  color: QUIET,
                  fontVariant: ["tabular-nums"],
                }}
              >
                {`${String(mark).padStart(2, "0")}:00`}
              </Text>
            ))}
          </View>
        </View>

        <View style={{ flexDirection: "row", gap: 10, marginTop: 14 }}>
          <Button
            onPress={() => {
              go(best());
              announce(`${span(start(), 0)}, ${status(start()).text}`);
            }}
            class="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600 active:scale-97 hover:bg-black/8"
            style={{
              flex: 1,
              maxWidth: 190,
              height: 48,
              borderRadius: 12,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: "#e9e7e1",
            }}
          >
            <Text style={{ fontSize: 15, fontWeight: "600", color: INK }}>Nearest good time</Text>
          </Button>
          <Button
            onPress={copy}
            class="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600 active:scale-97"
            style={{
              flex: 1,
              maxWidth: 190,
              height: 48,
              borderRadius: 12,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: INK,
            }}
          >
            <Text style={{ fontSize: 15, fontWeight: "600", color: "#ffffff" }}>{copied() || "Copy times"}</Text>
          </Button>
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
