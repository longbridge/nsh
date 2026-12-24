// Inspired by AI voice input with a living glow by Jakub Antalik: https://kitesmotion.com/a/ai-voice-input-with-a-living-glow-502264
//
// A repair ticket that is filled in by talking, for a mechanic with oil on both hands. The rule under the line being
// written is the level meter: it ripples with the voice and lies flat in a pause. New words are wet ink and dry to
// black. When the speaker goes on to the next subject, so does the ink. Everything can be typed over, taken back in one
// step, and nothing is saved before the user says so.
//
// The sound is a recorded sample: a level track and the times of its words. In an app, feed `level` from the recognizer
// and call `hear` with each word and the field it belongs to; everything else stays as it is.
//
// What to take: `createTicket` fills the fields from what is heard, and undoes it. RULE is the line that ripples, for
// any level from 0 to 1.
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
  View,
  windowSize,
} from "nsh";
import type { ViewRef } from "nsh";
import { Button, Input, Switch } from "nsh/base";

// ---------------------------------------------------------------- look

const ink = { dry: "#16211d", mid: "#53615b", wet: "#00705c", page: "#e6ecea", paper: "#ffffff", rule: "#c3cdc9", alert: "#9a3412" };
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#00705c]";
const TYPE = { fontSize: 18, lineHeight: 26, color: ink.dry } as const;

const PATHS = {
  mic: '<rect x="9" y="3" width="6" height="11.5" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3M9 21h6"/>',
  stop: '<rect x="6.5" y="6.5" width="11" height="11" rx="2.5" fill="#000"/>',
  check: '<path d="M5.5 12.5l4.5 4.5 8.5-10"/>',
  plus: '<path d="M12 5.5v13M5.5 12h13"/>',
};

function Glyph(props: { name: keyof typeof PATHS; tint: string }) {
  const src = () =>
    `data:image/svg+xml,${encodeURIComponent(
      `<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">${PATHS[props.name]}</svg>`,
    )}`;
  return <Image src={src()} style={{ width: 20, height: 20, tintColor: props.tint, pointerEvents: "none" }} />;
}

// ---------------------------------------------------------------- the rule that listens

const RULE = /* wgsl */ `
struct Uniforms { rule: vec3f, wet: vec3f, level: f32, lit: f32 }

fn shade(uv: vec2f) -> vec4f {
  let x = uv.x * nsh.size.x;
  let t = nsh.time;
  // Two slow waves against each other, held still at both ends of the line.
  let ends = smoothstep(0.0, 60.0, x) * smoothstep(0.0, 60.0, nsh.size.x - x);
  let wave = (sin(x * 0.055 - t * 7.0) * 0.6 + sin(x * 0.031 + t * 4.3) * 0.4) * (0.6 + 0.4 * sin(x * 0.012 - t * 1.7));
  let tall = (nsh.size.y * 0.5 - 1.5) * uniforms.level * uniforms.lit * ends;
  let y = nsh.size.y * 0.5 + wave * tall;
  // The distance to the curve, not only up and down, so that the stroke keeps its width on a slope.
  let slope = cos(x * 0.055 - t * 7.0) * 0.033 * tall;
  let d = abs(uv.y * nsh.size.y - y) / sqrt(1.0 + slope * slope);
  let thick = mix(0.5, 1.1, uniforms.lit);
  let soft = 0.5 / nsh.scale;
  return vec4f(mix(uniforms.rule, uniforms.wet, uniforms.lit), 1.0 - smoothstep(thick - soft, thick + soft, d));
}`;

// ---------------------------------------------------------------- the recorded samples

const FIELDS = [
  { label: "Problem", hint: "What is wrong with it" },
  { label: "Work", hint: "What to do" },
  { label: "Ready", hint: "When it is needed" },
] as const;
const BIKES = [
  { bike: "Green touring bike", owner: "Mara" },
  { bike: "Folding bike", owner: "Tomas" },
];
const NONE = FIELDS.map(() => "");

/** What is said, by the field it belongs to; a number is a pause in milliseconds. */
type Part = { field: number; say: (string | number)[] };
const FIRST: Part[] = [
  { field: 0, say: ["Rear", "brake", "squeals,", 500, "and", "the", "back", "wheel", "is", "out", "of", "true."] },
  { field: 1, say: [700, "New", "pads,", "true", "the", "wheel,", "then", "a", "test", "ride."] },
  { field: 2, say: [600, "Thursday", "before", "noon."] },
];
const LATER: Part[][] = [
  [{ field: 1, say: ["Also", "clean", "and", "oil", "the", "chain."] }],
  [{ field: 0, say: ["The", "front", "light", "flickers", "too."] }, { field: 1, say: [600, "Check", "the", "wiring."] }],
];
const STEP = 60;

/** When each word is heard, and how loud the voice is every `STEP` milliseconds. */
function record(parts: Part[]) {
  const words: { text: string; at: number; field: number }[] = [];
  const beats: { at: number; until: number; loud: number }[] = [];
  let at = 260;
  for (const part of parts) {
    for (const word of part.say) {
      if (typeof word === "number") {
        at += word;
        continue;
      }
      const syllables = Math.max(1, Math.round(word.length / 3.2));
      for (let i = 0; i < syllables; i++)
        beats.push({ at: at + i * 130, until: at + i * 130 + 190, loud: 0.6 + 0.4 * Math.abs(Math.sin(at * 0.013 + i * 2.1)) });
      words.push({ text: word, at: at + 120, field: part.field });
      at += syllables * 130 + 100;
    }
  }
  const track: number[] = [];
  let level = 0;
  for (let t = 0; t <= at + 900; t += STEP) {
    const target = beats.reduce((loudest, b) => (t >= b.at && t < b.until ? Math.max(loudest, b.loud) : loudest), 0);
    level += (target - level) * (target > level ? 0.42 : 0.2); // quick to rise, slow to fall
    track.push(level);
  }
  return { words, track, duration: (track.length - 1) * STEP };
}

// ---------------------------------------------------------------- the ticket

type Phase = "writing" | "listening" | "saved";
type InkWord = { text: string; wet: boolean };

function createTicket(blocked: () => boolean) {
  const phase = signal<Phase>("writing");
  const refused = signal(false);
  const number = signal(214);
  const text = signal<string[]>(NONE);
  const words = signal<InkWord[][]>([]);
  const at = signal(-1);
  const quiet = signal(false);
  /** The text before the last dictation, to go back to. */
  const before = signal<string[] | null>(null);
  const level = createAnimatedValue(0);
  let takes = 0;
  let timers: ReturnType<typeof setTimeout>[] = [];
  const later = (ms: number, run: () => void) => timers.push(setTimeout(run, ms));
  const halt = () => {
    timers.forEach(clearTimeout);
    timers = [];
    level.timing(0, { duration: 200, easing: "easeOut" });
    at.set(-1);
    quiet.set(false);
  };
  cleanup(halt);

  const hear = (field: number, word: string) => {
    quiet.set(false);
    at.set(field);
    words.set(words().map((line, i) => (i === field ? [...line, { text: word, wet: true }] : line)));
  };
  const ticket = {
    phase, refused, number, text, words, at, quiet, before, level,
    empty: () => text().every((line) => !line.trim()),
    dictate() {
      halt();
      refused.set(blocked());
      if (blocked()) return;
      const sound = record(takes === 0 ? FIRST : LATER[(takes - 1) % LATER.length]);
      takes++;
      before.set(text());
      words.set(text().map((line) => (line.trim() ? line.trim().split(/\s+/).map((word) => ({ text: word, wet: false })) : [])));
      at.set(sound.words[0].field);
      phase.set("listening");
      announce("Listening");
      if (reduceMotion()) level.set(0);
      else level.keyframes(sound.track, { duration: sound.duration, easing: "linear" });
      sound.words.forEach((word, i) => {
        later(word.at, () => hear(word.field, word.text));
        const next = sound.words[i + 1];
        if (next && next.at - word.at > 900) later(word.at + 600, () => quiet.set(true));
      });
      later(sound.duration, ticket.stop);
    },
    /** Keeps what was heard; the words can be changed where they stand. */
    stop() {
      if (phase() !== "listening") return;
      halt();
      const heard = words().map((line) => line.map((word) => word.text).join(" "));
      if (heard.join() === text().join()) before.set(null);
      text.set(heard);
      phase.set("writing");
      announce("Stopped. Read it through, then save.");
    },
    /** Takes the last dictation back, also while it is going on. */
    undo() {
      halt();
      const old = before();
      if (old) text.set(old);
      if (old && old.every((line) => !line)) takes = 0;
      before.set(null);
      phase.set("writing");
    },
    write(field: number, value: string) {
      before.set(null);
      refused.set(false);
      text.set(text().map((line, i) => (i === field ? value : line)));
    },
    save() {
      before.set(null);
      phase.set("saved");
      announce(`Ticket ${number()} saved`);
    },
    next() {
      number.set(number() + 1);
      text.set(NONE);
      takes = 0;
      phase.set("writing");
    },
  };
  return ticket;
}
type Ticket = ReturnType<typeof createTicket>;

// ---------------------------------------------------------------- the parts

/** A word as it is written: wet at first, dry a moment later. Both colors read well on the paper. */
function Word(props: { word: InkWord }) {
  const here = signal(!props.word.wet || reduceMotion());
  const dry = signal(!props.word.wet);
  if (!here()) {
    const frame = requestAnimationFrame(() => here.set(true));
    cleanup(() => cancelAnimationFrame(frame));
  }
  if (!dry()) {
    const drying = setTimeout(() => dry.set(true), 700);
    cleanup(() => clearTimeout(drying));
  }
  return (
    <Text
      style={{
        ...TYPE,
        color: dry() ? ink.dry : ink.wet,
        opacity: here() ? 1 : 0,
        transitionProperty: "opacity, color",
        transitionDuration: dry() ? 900 : 140,
        transitionTimingFunction: "ease-out",
      }}
    >
      {props.word.text}
    </Text>
  );
}

function Field(props: { ticket: Ticket; index: number; wide: boolean }) {
  const t = props.ticket;
  const height = signal<number>(TYPE.lineHeight);
  const focused = signal(false);
  const lit = createAnimatedValue(0);
  const here = () => t.at() === props.index;
  effect(() => {
    lit.timing(here() || (focused() && t.phase() === "writing") ? 1 : 0, { duration: 180, easing: "easeOut" });
  });
  return (
    <View style={{ flexDirection: props.wide ? "row" : "column", gap: props.wide ? 0 : 4 }}>
      <Text
        style={{
          width: props.wide ? 112 : "auto",
          fontSize: 14,
          lineHeight: 26,
          fontWeight: "500",
          color: here() ? ink.wet : ink.mid,
          transitionProperty: "color",
          transitionDuration: 180,
        }}
      >
        {FIELDS[props.index].label}
      </Text>
      <View style={props.wide ? { flex: 1 } : { width: "100%" }}>
        <If
          when={t.phase() === "writing"}
          else={
            <View
              onPress={t.phase() === "listening" ? t.stop : undefined}
              accessibilityLabel={`${FIELDS[props.index].label}: ${t.phase() === "saved" ? t.text()[props.index] : (t.words()[props.index] ?? []).map((w) => w.text).join(" ")}`}
              style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 4.6, minHeight: TYPE.lineHeight }}
            >
              <If when={t.phase() === "listening"} else={<Text style={TYPE}>{t.text()[props.index] || "–"}</Text>}>
                <Each of={t.words()[props.index] ?? []} key={(_, i) => i}>
                  {(word) => <Word word={word()} />}
                </Each>
              </If>
            </View>
          }
        >
          <Input
            multiline
            scrollbar={false}
            value={t.text()[props.index]}
            onChange={({ value }) => t.write(props.index, value)}
            onFocus={() => focused.set(true)}
            onBlur={() => focused.set(false)}
            submitBehavior="blurAndSubmit"
            returnKeyType="done"
            placeholder={FIELDS[props.index].hint}
            accessibilityLabel={FIELDS[props.index].label}
            onContentSizeChange={({ size }) => height.set(Math.max(TYPE.lineHeight, size.height))}
            style={{
              ...TYPE,
              width: "100%",
              height: height(),
              placeholderColor: "#66746e",
              caretColor: ink.wet,
              selectionColor: "rgba(0,112,92,0.22)",
              padding: 0,
              borderWidth: 0,
              backgroundColor: "transparent",
              outlineStyle: "none",
            }}
          />
        </If>
        <Shader
          source={RULE}
          paused={!here() || reduceMotion()}
          uniforms={{ rule: ink.rule, wet: ink.wet, level: t.level, lit }}
          style={{ width: "100%", height: 18, pointerEvents: "none" }}
        />
      </View>
    </View>
  );
}

type Step = { icon: keyof typeof PATHS; label: string; run: () => void };

/** One button that stays in place, and keeps the focus, from talking to saving; the other choice stands before it. */
function Controls(props: { ticket: Ticket; wide: boolean; main: (ref: ViewRef) => void; focusMain: () => void }) {
  const t = props.ticket;
  // These buttons go as they are pressed, so the focus moves to the one that stays.
  const go = (run: () => void) => {
    run();
    props.focusMain();
  };
  const step = (): Step => {
    if (t.phase() === "listening") return { icon: "stop", label: "Stop", run: t.stop };
    if (t.phase() === "saved") return { icon: "plus", label: "New ticket", run: t.next };
    if (t.empty()) return { icon: "mic", label: "Dictate", run: t.dictate };
    return { icon: "check", label: "Save ticket", run: t.save };
  };
  const status = () => {
    if (t.phase() === "listening") return t.quiet() ? "Paused. Go on when you like." : "Listening";
    if (t.phase() === "saved") return `Ticket ${t.number()} is saved.`;
    return t.empty() ? "Dictate it, or type." : "Read it through, then save.";
  };
  return (
    <View style={{ flexDirection: props.wide ? "row" : "column", alignItems: props.wide ? "center" : "stretch", gap: props.wide ? 8 : 14 }}>
      <Text style={{ flex: props.wide ? 1 : undefined, fontSize: 15, lineHeight: 22, color: ink.mid }}>{status()}</Text>
      <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>
        <If when={t.phase() === "writing" && !t.empty()}>
          <Button
            accessibilityLabel="Dictate more"
            onPress={() => go(t.dictate)}
            class={`size-12 items-center justify-center rounded-lg bg-[#e6ecea] transition duration-150 hover:bg-[#d9e2df] active:scale-[0.97] ${FOCUS}`}
          >
            <Glyph name="mic" tint={ink.dry} />
          </Button>
        </If>
        <If when={t.phase() === "listening" || (t.phase() === "writing" && t.before() !== null)}>
          <Button
            onPress={() => go(t.undo)}
            class={`h-12 items-center justify-center rounded-lg px-4 transition duration-150 hover:bg-[#eaf0ee] active:scale-[0.97] ${FOCUS}`}
          >
            <Text style={{ fontSize: 16, fontWeight: "500", color: ink.dry }}>{t.phase() === "listening" ? "Cancel" : "Undo"}</Text>
          </Button>
        </If>
        <Button
          ref={props.main}
          onPress={() => step().run()}
          class={`h-12 ${props.wide ? "w-40" : "flex-1"} flex-row items-center justify-center gap-2 rounded-lg bg-[#00705c] transition duration-150 hover:bg-[#005f4e] active:scale-[0.97] ${FOCUS}`}
        >
          <Glyph name={step().icon} tint="#ffffff" />
          <Text style={{ fontSize: 16, fontWeight: "600", color: "#ffffff" }}>{step().label}</Text>
        </Button>
      </View>
    </View>
  );
}

// ---------------------------------------------------------------- the screen

function App() {
  const blocked = signal(false);
  const ticket = createTicket(blocked);
  let main: ViewRef | undefined;
  const bike = () => BIKES[(ticket.number() - 214) % BIKES.length];
  const wide = () => windowSize().width >= 700;
  // Escape takes the dictation back; the main button is there to go on from.
  effect(() => {
    if (ticket.phase() !== "listening") return;
    cleanup(
      keymap.bind("escape", () => {
        ticket.undo();
        main?.focus();
      }, { scope: "app", when: "always" }),
    );
  });
  return (
    // Placed from the top: a line that wraps pushes down what is under it and moves nothing above.
    <Scroll
      style={{ flex: 1, backgroundColor: ink.page }}
      contentStyle={{
        flexGrow: 1,
        minHeight: 640,
        alignItems: "center",
        gap: 20,
        paddingHorizontal: wide() ? 24 : 12,
        paddingBottom: 20,
        paddingTop: Math.max(20, (windowSize().height - (wide() ? 450 : 560)) / 2),
      }}
    >
      <View style={{ width: "100%", maxWidth: 660, padding: wide() ? 32 : 20, gap: 24, borderRadius: 14, backgroundColor: ink.paper }}>
        <View style={{ flexDirection: "row", alignItems: "flex-start", justifyContent: "space-between", gap: 16 }}>
          <View style={{ flex: 1, gap: 2 }}>
            <Text style={{ fontSize: 24, lineHeight: 30, fontWeight: "600", color: ink.dry }}>{bike().bike}</Text>
            <Text style={{ fontSize: 15, lineHeight: 22, color: ink.mid }}>{`Brought in today by ${bike().owner}`}</Text>
          </View>
          <Text style={{ fontSize: 24, lineHeight: 30, fontWeight: "600", fontVariant: ["tabular-nums"], color: ink.mid }}>
            {ticket.number()}
          </Text>
        </View>
        <If when={ticket.refused()}>
          <Text role="alert" style={{ fontSize: 15, lineHeight: 22, color: ink.alert }}>
            The microphone is blocked. Allow it in the site settings, or type into the lines.
          </Text>
        </If>
        <View style={{ gap: 14 }}>
          <Each of={FIELDS}>{(_, i) => <Field ticket={ticket} index={i()} wide={wide()} />}</Each>
        </View>
        <Controls ticket={ticket} main={(ref) => (main = ref)} focusMain={() => main?.focus()} wide={wide()} />
      </View>
      <View style={{ alignItems: "center", gap: 10 }}>
        <Text style={{ fontSize: 13, lineHeight: 18, color: ink.mid, textAlign: "center" }}>
          Plays a recorded voice. Your microphone is never used.
        </Text>
        <Switch
          checked={blocked()}
          onChange={({ checked }) => blocked.set(checked)}
          class={`flex-row items-center gap-2.5 rounded-full py-1 ${FOCUS}`}
          trackClass="h-5 w-8 rounded-full bg-[#7b8983] p-0.5 transition-colors checked:bg-[#00705c]"
          thumbClass="size-4 rounded-full bg-white transition-transform checked:translate-x-3"
        >
          <Text style={{ fontSize: 13, color: ink.mid }}>Try it with the microphone blocked</Text>
        </Switch>
      </View>
    </Scroll>
  );
}

mount(App);
