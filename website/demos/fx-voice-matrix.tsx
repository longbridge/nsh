// Inspired by Dot matrix voice assistant by Kelvin: https://kitesmotion.com/a/dot-matrix-voice-assistant-009808
//
// A kitchen timer for busy hands. One field of dots is the whole display: the clock while nothing runs, hills of sound
// while it listens, a spark along the bottom row while it thinks, a moving line while it talks; and the answer stands
// up out of that line as the time that is left. The bottom row then runs down with the timer.
//
// The voices are recorded samples: a level track and the times of the words. In an app, feed `level` from the
// recognizer and from the speech you play, and give `answer` what was heard. The timers are real, and typing works.
//
// What to take: `createField` and DOTS are the display, `createTimers` and `answer` the timers and what they say.
// `createSession` joins them.
import {
  announce,
  cleanup,
  createAnimatedValue,
  effect,
  Image,
  keymap,
  mount,
  reduceMotion,
  Scroll,
  Shader,
  signal,
  Text,
  untracked,
  View,
  windowSize,
} from "nsh";
import type { AnimatedValue, ViewRef } from "nsh";
import { Button, Input } from "nsh/base";

// ---------------------------------------------------------------- look

const ink = {
  high: "#f4ead8",
  mid: "#b3a995",
  page: "#0f0e0c",
  panel: "#191714",
  control: "#2a2622",
  accent: "#ff8f63",
  onAccent: "#24130b",
};
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#f4ead8]/70";

const PATHS = {
  mic: '<rect x="9" y="3" width="6" height="11.5" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3M9 21h6"/>',
  close: '<path d="M6.5 6.5l11 11M17.5 6.5l-11 11"/>',
  keyboard: '<rect x="3" y="6" width="18" height="12" rx="3"/><path d="M7 10h.01M10.3 10h.01M13.7 10h.01M17 10h.01M8.5 14h7"/>',
};

function Glyph(props: { name: keyof typeof PATHS; size?: number; tint: string }) {
  const src = () =>
    `data:image/svg+xml,${encodeURIComponent(
      `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">${PATHS[props.name]}</svg>`,
    )}`;
  return <Image src={src()} style={{ width: props.size ?? 20, height: props.size ?? 20, tintColor: props.tint, pointerEvents: "none" }} />;
}

// ---------------------------------------------------------------- the dots

const COLUMNS = 35;
const ROWS = 15;

const DOTS = /* wgsl */ `
struct Uniforms {
  off: vec3f, ink: vec3f, accent: vec3f,
  time: f32, hear: f32, think: f32, talk: f32,
  level: f32, rise: f32, left: f32, urgent: f32,
  a: i32, b: i32, c: i32, d: i32,
}

// Digits five dots wide and seven high, a row to a number.
const DIGITS = array<i32, 70>(
  14, 17, 17, 17, 17, 17, 14,   4, 12, 4, 4, 4, 4, 14,       14, 17, 1, 6, 8, 16, 31,     30, 1, 1, 14, 1, 1, 30,     2, 6, 10, 18, 31, 2, 2,
  31, 16, 30, 1, 1, 17, 14,     6, 8, 16, 30, 17, 17, 14,    31, 1, 2, 4, 4, 8, 8,        14, 17, 17, 14, 17, 17, 14, 14, 17, 17, 15, 1, 2, 12);

fn digit(n: i32, x: i32, y: i32) -> f32 {
  if (n < 0 || x < 0 || x > 4 || y < 0 || y > 6) { return 0.0; }
  var table = DIGITS;
  return f32((table[n * 7 + y] >> u32(4 - x)) & 1);
}

fn hash(n: f32) -> f32 {
  var h = bitcast<u32>(i32(n) * 374761393);
  h = (h ^ (h >> 13u)) * 1274126177u;
  return f32((h ^ (h >> 16u)) & 65535u) / 65535.0;
}

/** A smooth value of a moving place. */
fn hills(x: f32) -> f32 {
  let k = floor(x);
  let f = x - k;
  return mix(hash(k), hash(k + 1.0), f * f * (3.0 - 2.0 * f));
}

fn shade(uv: vec2f) -> vec4f {
  let pitch = nsh.size.x / ${COLUMNS}.0;
  let p = uv * nsh.size / pitch;
  let cell = floor(p);
  let x = cell.x;
  let up = ${ROWS - 1}.0 - cell.y;                       // rows above the bottom one
  let middle = (x - ${(COLUMNS - 1) / 2}.0) / ${(COLUMNS - 1) / 2}.0;
  let t = nsh.time;

  // The time: it stands up row by row out of the bottom one, a bright edge first.
  let gx = i32(x) - 4 + select(0, 3, uniforms.a < 0);        // one digit of minutes stays in the middle
  let gy = i32(cell.y) - 3;
  var glyph = digit(uniforms.a, gx, gy) + digit(uniforms.b, gx - 6, gy) + digit(uniforms.c, gx - 16, gy) + digit(uniforms.d, gx - 22, gy);
  if (gx == 13 && (gy == 2 || gy == 4)) { glyph = 1.0; }
  let front = uniforms.rise * 13.0 - up;
  let calm = 0.86 - 0.30 * uniforms.urgent * (0.5 + 0.5 * cos(t * 3.0));
  let shown = glyph * smoothstep(0.0, 1.2, front) * calm * uniforms.time;

  // Listening: hills along the bottom, drifting by, as high as the voice is loud. Only the ridge is bright.
  let land = 0.15
    + uniforms.level * 11.0 * (1.0 - 0.75 * middle * middle) * (0.12 + 0.88 * hills(x * 0.42 + t * 1.6) * (0.55 + 0.45 * hills(x * 0.9 - t * 1.1 + 40.0)));
  let ground = smoothstep(land + 0.7, land - 0.3, up);
  let heard = ground * mix(0.34, 0.95, smoothstep(2.4, 0.0, land - up)) * uniforms.hear;

  // Thinking: a spark that goes to and fro along the bottom row.
  let phase = t * 2.4;
  let spark = 15.0 * sin(phase);
  let trail = (x - 17.0 - spark) * -sign(cos(phase));
  let glow = select(exp(trail * 1.4), exp(-trail / (0.4 + 3.6 * abs(cos(phase)))), trail > 0.0);
  let thought = step(up, 0.5) * (0.28 + 0.72 * glow) * uniforms.think;

  // Talking: the bottom row becomes a line that swings with the voice.
  let swing = 2.6 + uniforms.level * 3.4 * sin(x * 0.42 - t * 4.2) * (1.0 - middle * middle);
  let rests = mix(0.0, swing, smoothstep(0.0, 0.5, uniforms.talk) * (1.0 - smoothstep(0.0, 0.35, uniforms.rise)));
  let spoken = smoothstep(1.05, 0.15, abs(up - rests)) * uniforms.talk * (1.0 - smoothstep(0.35, 0.7, uniforms.rise));

  // What is left of the timer, on the bottom row.
  let run = step(up, 0.5) * uniforms.time * (0.16 + 0.70 * smoothstep(0.0, 1.0, uniforms.left * ${COLUMNS}.0 - x)) * step(0.0001, uniforms.left);

  let plain = max(shown, max(heard, thought));
  let warm = max(spoken, run);
  let v = max(plain, warm);
  let radius = pitch * mix(0.10, 0.40, smoothstep(0.0, 0.6, v));
  let d = distance(p, cell + 0.5) * pitch - radius;
  let soft = 0.6 / nsh.scale;
  let lit = mix(uniforms.ink, uniforms.accent, smoothstep(-0.05, 0.05, warm - plain));
  return vec4f(mix(uniforms.off, lit, smoothstep(0.0, 0.9, v)), 1.0 - smoothstep(-soft, soft, d));
}`;

type Picture = "time" | "hear" | "think" | "talk";

function createField() {
  const still = reduceMotion();
  const pictures: Record<Picture, AnimatedValue> = {
    time: createAnimatedValue(1),
    hear: createAnimatedValue(0),
    think: createAnimatedValue(0),
    talk: createAnimatedValue(0),
  };
  const level = createAnimatedValue(0);
  const rise = createAnimatedValue(1);
  return {
    ...pictures, level, rise,
    show(...next: Picture[]) {
      for (const name of Object.keys(pictures) as Picture[])
        pictures[name].timing(next.includes(name) ? 1 : 0, { duration: still ? 100 : 220, easing: "easeOut" });
    },
    follow(track: number[], duration: number) {
      if (still) level.set(0.4);
      else level.keyframes(track, { duration, easing: "linear" });
    },
    hush: () => level.timing(0, { duration: 200, easing: "easeOut" }),
    stand() {
      if (still) return rise.set(1);
      rise.timing(1, { duration: 620, easing: "easeOut" });
    },
    lie: () => rise.timing(0, { duration: still ? 0 : 180, easing: "easeOut" }),
  };
}

// ---------------------------------------------------------------- the timers

type Timer = { id: number; name: string; total: number; ends: number };

const clock = (seconds: number) => `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
const cap = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/** "8 minutes", "1 minute and 30 seconds": as one says it. */
function spokenTime(seconds: number) {
  const part = (n: number, unit: string) => (n ? `${n} ${unit}${n === 1 ? "" : "s"}` : "");
  return [part(Math.floor(seconds / 60), "minute"), part(seconds % 60, "second")].filter(Boolean).join(" and ") || "no time";
}

const NUMBERS = [
  "zero",
  "one",
  "two",
  "three",
  "four",
  "five",
  "six",
  "seven",
  "eight",
  "nine",
  "ten",
  "eleven",
  "twelve",
  "thirteen",
  "fourteen",
  "fifteen",
];

function createTimers() {
  const list = signal<Timer[]>([]);
  const now = signal(Date.now());
  const tick = setInterval(() => now.set(Date.now()), 250);
  cleanup(() => clearInterval(tick));
  let ids = 0;
  const left = (timer: Timer) => Math.max(0, Math.ceil((timer.ends - now()) / 1000));
  return {
    list, now, left,
    /** The one that ends first is the one on the display. */
    next: () => [...list()].sort((a, b) => a.ends - b.ends)[0] as Timer | undefined,
    start(name: string, seconds: number) {
      now.set(Date.now());
      list.set([...list(), { id: ++ids, name, total: seconds, ends: Date.now() + seconds * 1000 }]);
    },
    extend: (id: number, seconds: number) =>
      list.set(
        list().map((t) => (t.id === id ? { ...t, total: t.total + seconds, ends: Math.max(t.ends, Date.now()) + seconds * 1000 } : t)),
      ),
    remove: (id: number) => list.set(list().filter((t) => t.id !== id)),
    restore: (timer: Timer) => list.set([...list(), timer]),
  };
}
type Timers = ReturnType<typeof createTimers>;

/** Understands a length and a name ("8 minutes for the pasta"), more time ("two more"), and "how long is left". */
function answer(text: string, timers: Timers): string {
  const plain = text
    .toLowerCase()
    .replace(/[.,?!]/g, "")
    .replace(/\b[a-z]+\b/g, (word) => (NUMBERS.includes(word) ? String(NUMBERS.indexOf(word)) : word));
  const more = /\bmore\b|\badd\b/.test(plain);
  const asked = /how long|left/.test(plain);
  const known = timers.list().find((t) => plain.includes(t.name));
  const other = plain.match(/\b(?:give|to|for|on)(?: the| my)? ([a-z ]+?)(?= \d|$)/)?.[1];
  if ((more || asked) && !known && other && other !== "me" && other !== "it") return `There is no timer for the ${other}.`;
  const named = known ?? timers.next();
  if (asked) return named ? `${cap(spokenTime(timers.left(named)))} left on the ${named.name}.` : "Nothing is running.";
  const seconds = [...plain.matchAll(/(\d+)\s*(more\s*)?(m|min|mins|minute|minutes|s|sec|secs|second|seconds)?\b/g)].reduce(
    (sum, [, n, , unit]) => sum + Number(n) * (unit?.startsWith("s") ? 1 : 60),
    0,
  );
  if (!seconds || seconds > 5999) return "Tell me how long, and what for. Up to 99 minutes.";
  if (more) {
    if (!named) return "Nothing is running to add to.";
    timers.extend(named.id, seconds);
    return `${cap(spokenTime(seconds))} more for the ${named.name}.`;
  }
  const name = plain.match(/(?:for|to)(?: the| my| a)? (.+)$/)?.[1]?.replace(/^bloom the /, "").trim() || "timer";
  timers.start(name, seconds);
  return `${cap(spokenTime(seconds))} for the ${name}. I’ll call you.`;
}

// ---------------------------------------------------------------- the recorded samples

const SAMPLES = [
  "Eight minutes for the pasta.",
  "Fifteen seconds to bloom the coffee.",
  "Give the pasta two more minutes.",
  "How long is left on the pasta?",
];
const STEP = 60;

/** When each word is spoken, and how loud the voice is every `STEP` milliseconds. */
function record(text: string, pace: number) {
  const words: { text: string; at: number }[] = [];
  const beats: { at: number; until: number; loud: number }[] = [];
  let at = 160;
  for (const word of text.split(" ")) {
    const syllables = Math.max(1, Math.round(word.length / 3.2));
    for (let i = 0; i < syllables; i++)
      beats.push({ at: at + i * pace, until: at + (i + 1.4) * pace, loud: 0.6 + 0.4 * Math.abs(Math.sin(at * 0.013 + i * 2.1)) });
    words.push({ text: word, at });
    at += syllables * pace + 90 + (/[.?,]$/.test(word) ? 260 : 0);
  }
  const track: number[] = [];
  let level = 0;
  for (let t = 0; t <= at + 300; t += STEP) {
    const target = beats.reduce((loudest, b) => (t >= b.at && t < b.until ? Math.max(loudest, b.loud) : loudest), 0);
    level += (target - level) * (target > level ? 0.4 : 0.22);
    track.push(level);
  }
  return { words, track, duration: (track.length - 1) * STEP };
}

// ---------------------------------------------------------------- the session

type Phase = "idle" | "typing" | "listening" | "thinking" | "speaking";

function createSession(timers: Timers) {
  const phase = signal<Phase>("idle");
  const caption = signal<string[]>([]);
  const heard = signal(false);
  const draft = signal("");
  const field = createField();
  let sample = 0;
  let pending: ReturnType<typeof setTimeout>[] = [];
  const later = (ms: number, run: () => void) => pending.push(setTimeout(run, ms));
  const halt = () => {
    pending.forEach(clearTimeout);
    pending = [];
  };
  cleanup(halt);
  const say = (text: string, pace: number, done: () => void) => {
    const sound = record(text, pace);
    caption.set([]);
    field.follow(sound.track, sound.duration);
    for (const word of sound.words) later(word.at, () => caption.set([...caption(), word.text]));
    later(sound.duration, done);
  };
  const session = {
    phase, caption, heard, draft, field,
    /** Also interrupts: it stops talking and listens at once. */
    listen() {
      halt();
      const text = SAMPLES[sample++ % SAMPLES.length];
      phase.set("listening");
      heard.set(true);
      field.lie();
      field.show("hear");
      announce("Listening");
      say(text, 125, () => session.think(text));
    },
    think(text: string = SAMPLES[(sample - 1) % SAMPLES.length]) {
      halt();
      caption.set(text.split(" ")); // all of it, also when stopped early
      phase.set("thinking");
      field.hush();
      field.show("think");
      later(1100, () => {
        const reply = answer(text, timers);
        phase.set("speaking");
        heard.set(false);
        announce(reply);
        field.show("talk", "time");
        say(reply, 105, session.rest);
        // The time stands up while the first words are said.
        later(520, field.stand);
      });
    },
    /** A timer has ended. */
    call(name: string) {
      announce(`The ${name} is ready`);
      if (phase() !== "idle") return;
      heard.set(false);
      caption.set(`The ${name} is ready.`.split(" "));
    },
    rest() {
      halt();
      phase.set("idle");
      field.hush();
      field.show("time");
      field.stand();
    },
    type() {
      session.rest();
      caption.set([]);
      phase.set("typing");
    },
    ask() {
      const text = draft().trim();
      if (!text) return;
      draft.set("");
      caption.set(text.split(" "));
      heard.set(true);
      field.lie();
      session.think(text);
    },
    end() {
      caption.set([]);
      draft.set("");
      session.rest();
    },
  };
  return session;
}
type Session = ReturnType<typeof createSession>;

// ---------------------------------------------------------------- the parts

function Display(props: { session: Session; timers: Timers; pitch: number }) {
  const f = props.session.field;
  const timer = () => props.timers.next();
  const digits = (): [number, number, number, number] => {
    const t = timer();
    if (!t) {
      const at = new Date(props.timers.now());
      return [Math.floor(at.getHours() / 10), at.getHours() % 10, Math.floor(at.getMinutes() / 10), at.getMinutes() % 10];
    }
    const left = props.timers.left(t);
    const m = Math.floor(left / 60);
    return [m > 9 ? Math.floor(m / 10) : -1, m % 10, Math.floor((left % 60) / 10), left % 10];
  };
  const urgent = () => (timer() && props.timers.left(timer()!) === 0 ? 1 : 0);
  const label = () =>
    timer()
      ? `${cap(timer()!.name)}, ${spokenTime(props.timers.left(timer()!))} left`
      : `The time is ${digits().slice(0, 2).join("")}:${digits().slice(2).join("")}`;
  return (
    <View role="image" accessibilityLabel={label()}>
      <Shader
        source={DOTS}
        paused={(props.session.phase() === "idle" || props.session.phase() === "typing" ? !urgent() : false) || reduceMotion()}
        uniforms={{
          off: "#2b2722",
          ink: ink.high,
          accent: ink.accent,
          time: f.time,
          hear: f.hear,
          think: f.think,
          talk: f.talk,
          level: f.level,
          rise: f.rise,
          urgent: urgent(),
          left: timer() ? props.timers.left(timer()!) / timer()!.total : 0,
          a: digits()[0],
          b: digits()[1],
          c: digits()[2],
          d: digits()[3],
        }}
        style={{ width: COLUMNS * props.pitch, height: ROWS * props.pitch }}
      />
    </View>
  );
}

/** Every running timer, with the way to stop it. */
function TimerChip(props: { timer: Timer; left: number; onRemove: () => void }) {
  const done = () => props.left === 0;
  return (
    <View
      style={{
        height: 40,
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingLeft: 16,
        paddingRight: 4,
        borderRadius: 20,
        backgroundColor: done() ? ink.accent : ink.control,
      }}
    >
      <Text style={{ fontSize: 15, fontWeight: "500", color: done() ? ink.onAccent : ink.high }}>{cap(props.timer.name)}</Text>
      <Text style={{ fontSize: 15, fontVariant: ["tabular-nums"], color: done() ? ink.onAccent : ink.mid }}>
        {done() ? "ready" : clock(props.left)}
      </Text>
      <Button
        accessibilityLabel={`${done() ? "Dismiss" : "Cancel"} ${props.timer.name}`}
        onPress={props.onRemove}
        hitSlop={6}
        class={`size-8 items-center justify-center rounded-full transition duration-150 hover:bg-white/10 active:scale-[0.97] ${FOCUS}`}
      >
        <Glyph name="close" size={16} tint={done() ? ink.onAccent : ink.mid} />
      </Button>
    </View>
  );
}

function TimerRow(props: { timers: Timers; centered: boolean }) {
  const t = props.timers;
  const removed = signal<Timer | null>(null);
  let forget: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(forget));
  const remove = (timer: Timer) => {
    const running = t.left(timer) > 0;
    t.remove(timer.id);
    clearTimeout(forget);
    removed.set(running ? timer : null);
    if (running) forget = setTimeout(() => removed.set(null), 6000);
  };
  const undo = () => {
    const timer = removed();
    removed.set(null);
    if (timer) t.restore(timer);
  };
  return (
    <View
      accessibilityLiveRegion="polite"
      style={{ minHeight: 40, flexDirection: "row", flexWrap: "wrap", gap: 8, justifyContent: props.centered ? "center" : "flex-start" }}
    >
      <Each of={t.list()} key={(timer) => timer.id}>
        {(timer) => <TimerChip timer={timer()} left={t.left(timer())} onRemove={() => remove(timer())} />}
      </Each>
      <If when={removed() !== null}>
        <Button
          onPress={undo}
          class={`h-10 flex-row items-center gap-2 rounded-full px-3 transition duration-150 hover:bg-white/6 active:scale-[0.97] ${FOCUS}`}
        >
          <Text style={{ fontSize: 15, color: ink.mid }}>{`${cap(removed()?.name ?? "")} cancelled`}</Text>
          <Text style={{ fontSize: 15, fontWeight: "600", color: ink.high }}>Undo</Text>
        </Button>
      </If>
    </View>
  );
}

const TYPE = { fontSize: 20, lineHeight: 28 } as const;

function Word(props: { text: string; dim: boolean }) {
  const here = signal(reduceMotion());
  if (!here()) {
    const frame = requestAnimationFrame(() => here.set(true));
    cleanup(() => cancelAnimationFrame(frame));
  }
  return (
    <Text
      style={{
        ...TYPE,
        color: props.dim ? ink.mid : ink.high,
        opacity: here() ? 1 : 0,
        transitionProperty: "opacity",
        transitionDuration: 160,
        transitionTimingFunction: "ease-out",
      }}
    >
      {props.text}
    </Text>
  );
}

function Caption(props: { session: Session; centered: boolean; focusMain: () => void }) {
  const s = props.session;
  return (
    <If
      when={s.phase() === "typing"}
      else={
        <View style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 5.5, justifyContent: props.centered ? "center" : "flex-start" }}>
          <If when={s.phase() === "idle" && s.caption().length === 0}>
            <Text style={{ ...TYPE, color: ink.mid, textAlign: props.centered ? "center" : "left" }}>Say how long, and what for.</Text>
          </If>
          <Each of={s.caption()} key={(_, i) => i}>
            {(word) => <Word text={word()} dim={s.heard()} />}
          </Each>
        </View>
      }
    >
      <Input
        autoFocus
        value={s.draft()}
        onChange={({ value }) => s.draft.set(value)}
        onSubmit={() => {
          s.ask();
          if (s.phase() !== "typing") props.focusMain();
        }}
        submitBehavior="submit"
        returnKeyType="send"
        placeholder="5 minutes for the rice"
        accessibilityLabel="Timer"
        style={{
          width: "100%",
          height: 48,
          borderRadius: 14,
          paddingHorizontal: 16,
          fontSize: 18,
          color: ink.high,
          backgroundColor: ink.control,
          borderWidth: 0,
          placeholderColor: ink.mid,
          caretColor: ink.accent,
          outlineStyle: "none",
        }}
      />
    </If>
  );
}

function SideButton(props: { icon: keyof typeof PATHS; label: string; onPress: () => void }) {
  return (
    <Button
      accessibilityLabel={props.label}
      onPress={props.onPress}
      class={`size-12 items-center justify-center rounded-full bg-[#2a2622] transition duration-150 hover:bg-[#38332d] active:scale-[0.97] ${FOCUS}`}
    >
      <Glyph name={props.icon} tint={ink.high} />
    </Button>
  );
}

function Controls(props: { session: Session; main: (button: ViewRef) => void }) {
  const s = props.session;
  const quiet = () => s.phase() === "idle";
  const step = (): { label: string; run: () => void } => {
    switch (s.phase()) {
      case "listening": return { label: "Done", run: () => s.think() };
      case "thinking": return { label: "Stop", run: s.end };
      case "speaking": return { label: "Interrupt", run: s.listen };
      case "typing": return { label: "Set", run: s.ask };
      default: return { label: "Speak", run: s.listen };
    }
  };
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
      <SideButton
        icon={quiet() ? "keyboard" : "close"}
        label={quiet() ? "Type instead" : "Close"}
        onPress={() => (quiet() ? s.type() : s.end())}
      />
      <Button
        ref={props.main}
        onPress={() => step().run()}
        class={`h-12 w-36 flex-row items-center justify-center gap-2 rounded-full bg-[#ff8f63] transition duration-150 hover:bg-[#ffa07b] active:scale-[0.97] ${FOCUS}`}
      >
        <If when={quiet()}>
          <Glyph name="mic" tint={ink.onAccent} />
        </If>
        <Text style={{ fontSize: 16, fontWeight: "600", color: ink.onAccent }}>{step().label}</Text>
      </Button>
    </View>
  );
}

// ---------------------------------------------------------------- the screen

function App() {
  const timers = createTimers();
  const session = createSession(timers);
  let main: ViewRef | undefined;
  // Escape leaves whatever is going on, also from inside the text field.
  const leave = () => {
    const typing = session.phase() === "typing";
    session.end();
    if (typing) requestAnimationFrame(() => main?.focus());
  };
  effect(() => {
    if (session.phase() !== "idle") cleanup(keymap.bind("escape", leave, { scope: "app", when: "always" }));
  });
  // A timer that ends is said once, unless something else is being said.
  const called = new Set<number>();
  effect(() => {
    for (const timer of timers.list()) {
      if (timers.left(timer) > 0) called.delete(timer.id);
      else if (!called.has(timer.id)) {
        called.add(timer.id);
        untracked(() => session.call(timer.name));
      }
    }
  });
  const wide = () => windowSize().width >= 820;
  const pitch = () => (wide() ? 20 : Math.min(16, Math.floor((windowSize().width - 40) / COLUMNS)));
  return (
    <Scroll
      style={{ flex: 1, backgroundColor: ink.page }}
      contentStyle={{ flexGrow: 1, minHeight: 600, alignItems: "center", justifyContent: "center", gap: 16, paddingVertical: 20 }}
    >
      <View
        style={{
          padding: wide() ? 36 : 20,
          borderRadius: wide() ? 36 : 0,
          backgroundColor: wide() ? ink.panel : "transparent",
          gap: wide() ? 24 : 28,
        }}
      >
        <Display session={session} timers={timers} pitch={pitch()} />
        <View style={{ width: COLUMNS * pitch(), gap: wide() ? 20 : 28 }}>
          <TimerRow timers={timers} centered={!wide()} />
          <View style={wide() ? { flexDirection: "row", alignItems: "center", gap: 24, minHeight: 56 } : { gap: 28, alignItems: "center" }}>
            <View style={wide() ? { flex: 1 } : { width: "100%", height: 56, justifyContent: "center" }}>
              <Caption session={session} centered={!wide()} focusMain={() => main?.focus()} />
            </View>
            <Controls session={session} main={(button) => (main = button)} />
          </View>
        </View>
      </View>
      <Text style={{ fontSize: 13, lineHeight: 18, color: "#958c7b" }}>Speak plays a recorded voice. Typing sets real timers too.</Text>
    </Scroll>
  );
}

mount(App);
