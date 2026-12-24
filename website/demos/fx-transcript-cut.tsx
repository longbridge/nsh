// The transcript is the timeline. Draw across some words and let go: they are
// struck out, their stretch of the sound folds away and the two sides close up.
// A press on the fold, or on the struck words, brings them back. The sound
// itself is simulated here: every word has a time, nothing is played.
//
// The bars are views with a transition on their place, so a new cut midway
// starts from where they are. The words keep their places in the text.
//
// What to take: `Editor` takes the turns of a talk. `timeline` gives every word
// its time; with a real recording, use the times that came with it.
import {
  cleanup,
  colorScheme,
  computed,
  createAnimatedValue,
  Easing,
  type GestureResponderEvent,
  type KeyEvent,
  mount,
  reduceMotion,
  Scroll,
  signal,
  Text,
  untracked,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

type Turn = { who: string; text: string };

const TURNS: Turn[] = [
  { who: "Ines", text: "So, um, how long have you been baking for the whole street?" },
  { who: "Jonah", text: "Well, um, it started with one loaf too many. I gave it to the neighbour, and, uh, she told everyone. Sorry, can you hear the fridge? I can move. By Friday there were nine people at the door." },
  { who: "Ines", text: "And you, um, said yes to all of them?" },
  { who: "Jonah", text: "I did. The trick is, uh, the trick is to start the night before. You mix flour, water and a little patience, um, and you let it sit while you sleep. In the morning the dough has done most of the work." },
];

type Word = { text: string; turn: number; sentence: number; filler: boolean; start: number; end: number };

/** Every word with its time: longer words take longer, and a stop takes a breath. */
function timeline(turns: Turn[]) {
  const words: Word[] = [];
  let at = 0;
  let sentence = 0;
  turns.forEach((turn, t) => {
    for (const text of turn.text.split(" ")) {
      const filler = /^(um|uh),?$/i.test(text);
      const spoken = filler ? 0.42 : 0.13 + text.replace(/\W/g, "").length * 0.052;
      const breath = /[.?]$/.test(text) ? 0.42 : /,$/.test(text) ? 0.2 : 0.05;
      words.push({ text, turn: t, sentence, filler, start: at, end: at + spoken });
      at += spoken + breath;
      if (/[.?]$/.test(text)) sentence++;
    }
  });
  /** A word's stretch runs up to the next word. */
  const starts = words.map((w) => w.start);
  const total = words[words.length - 1].end + 0.4;
  const until = (i: number) => starts[i + 1] ?? total;
  const wordAt = (time: number) => {
    let i = starts.length - 1;
    while (i > 0 && starts[i] > time) i--;
    return i;
  };
  const fillers = words.flatMap((w, i) => (w.filler ? [i] : []));
  /** How loud it is at a time, from 0 to 1. */
  const loudness = (time: number, n: number) => {
    const w = words[wordAt(time)];
    if (time > w.end) return 0.05;
    const through = (time - w.start) / (w.end - w.start);
    const body = Math.sin(Math.PI * Math.min(1, through * 0.9 + 0.1));
    return Math.max(0.07, (w.filler ? 0.36 : 0.62 + 0.3 * noise(w.start)) * (0.45 + 0.55 * body) * (0.55 + 0.45 * noise(n)));
  };
  return { all: words, starts, total, until, wordAt, fillers, loudness };
}

const noise = (n: number) => {
  const s = Math.sin(n * 127.1 + 11.7) * 43758.5453;
  return s - Math.floor(s);
};

const LIGHT = {
  page: "#f6f6f3",
  card: "#ffffff",
  ink: "#22262a",
  soft: "#646a70",
  faint: "#6c7176",
  line: "#e8e8e4",
  quiet: "#f0f0ec",
  bar: "#596269",
  accent: "#c03d2c",
  tint: "#fbe4df",
  now: "#ffe9a6",
  strong: "#22262a",
  onStrong: "#ffffff",
};
const DARK: typeof LIGHT = {
  page: "#131516",
  card: "#1d2022",
  ink: "#e9ebec",
  soft: "#a0a7ac",
  faint: "#90979c",
  line: "#2e3235",
  quiet: "#2a2e31",
  bar: "#98a1a7",
  accent: "#f08672",
  tint: "#4a2a24",
  now: "#5e4d16",
  strong: "#e9ebec",
  onStrong: "#1d2022",
};
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2d6fb0] dark:focus-visible:outline-[#8abcf0]";

const WAVE = 92;
const FOLD = 260;
const EASE = "cubic-bezier(0.22, 1, 0.36, 1)";
const clock = (time: number) =>
  `${Math.floor(time / 60)}:${(Math.floor(time * 10) / 10 - Math.floor(time / 60) * 60).toFixed(1).padStart(4, "0")}`;

type Box = { x: number; y: number; width: number; height: number };

/** The transcript with its sound: a stroke over words cuts them. */
function Editor(props: { turns: Turn[] }) {
  const { turns } = props;
  const { all, starts, total, until, wordAt, fillers, loudness } = timeline(turns);
  const c = () => (colorScheme() === "dark" ? DARK : LIGHT);
  const wide = () => windowSize().width >= 720;
  const width = () => Math.min(820, windowSize().width - (wide() ? 112 : 56));
  /** Points for a second of sound. */
  const pace = () => width() / total;

  /** The words that are out. */
  const cut = signal<ReadonlySet<number>>(new Set());
  const past = signal<ReadonlySet<number>[]>([]);
  const future = signal<ReadonlySet<number>[]>([]);
  /** The words under the stroke, or picked with the keyboard. */
  const stroke = signal<[number, number] | undefined>(undefined);
  /** Whether the stroke brings words back: it does when it starts on a struck one. */
  const restoring = signal(false);
  /** The fillers about to go, while they are being looked over. */
  const review = signal<ReadonlySet<number> | undefined>(undefined);
  const cursor = signal(0);
  const typing = signal(false);
  const playing = signal(false);
  /** Where the playhead is, in the time of the whole recording. */
  const position = signal(0);
  const head = createAnimatedValue(0);

  /** How much is kept before each word. */
  const before = () => {
    const out = cut();
    let sum = 0;
    return all.map((_, i) => {
      const at = sum;
      if (!out.has(i)) sum += until(i) - starts[i];
      return at;
    });
  };
  const kept = signal(before());
  const keptAt = (time: number) => {
    const i = wordAt(time);
    return kept()[i] + (cut().has(i) ? 0 : time - starts[i]);
  };
  const length = () => kept()[all.length - 1] + (cut().has(all.length - 1) ? 0 : until(all.length - 1) - starts[all.length - 1]);
  const seconds = (words: Iterable<number>) => [...words].reduce((sum, i) => sum + until(i) - starts[i], 0);

  // The length runs to its new value along with the fold.
  const shownLength = signal(total);
  let counting: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(counting));
  const count = () => {
    clearTimeout(counting);
    const from = untracked(shownLength);
    const to = untracked(length);
    const steps = reduceMotion() ? 1 : 8;
    let n = 0;
    const next = () => {
      n++;
      shownLength.set(n >= steps ? to : from + (to - from) * (1 - (1 - n / steps) ** 3));
      if (n < steps) counting = setTimeout(next, FOLD / steps);
    };
    next();
  };

  // Playing: the line moves by itself, and a timer names the word it is on.
  let ticking: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(ticking));
  let since = 0;
  let base = 0;
  /** The time of the whole recording that a time of the edit stands for. */
  const wholeAt = (edited: number) => {
    const list = untracked(kept);
    const out = untracked(cut);
    for (let i = 0; i < all.length; i++) {
      const long = out.has(i) ? 0 : until(i) - starts[i];
      if (long > 0 && edited < list[i] + long) return starts[i] + Math.max(0, edited - list[i]);
    }
    return total;
  };
  const now = () =>
    untracked(playing) ? Math.min(untracked(length), base + (Date.now() - since) / 1000) : untracked(() => keptAt(position()));
  const pause = () => {
    if (!untracked(playing)) return;
    const at = now();
    clearTimeout(ticking);
    playing.set(false);
    position.set(wholeAt(at));
    head.set(at * untracked(pace));
  };
  const tick = () => {
    const at = now();
    if (at >= untracked(length) - 0.01) {
      clearTimeout(ticking);
      playing.set(false);
      position.set(total);
      return;
    }
    const whole = wholeAt(at);
    position.set(whole);
    const rest = until(wordAt(whole)) - whole;
    ticking = setTimeout(tick, Math.max(16, rest * 1000 + 4));
  };
  const play = () => {
    if (untracked(length) < 0.1) return;
    if (untracked(position) >= total - 0.01 || untracked(() => keptAt(position())) >= untracked(length) - 0.02) position.set(0);
    base = untracked(() => keptAt(position()));
    since = Date.now();
    playing.set(true);
    head.set(base * untracked(pace));
    head.timing(untracked(length) * untracked(pace), { duration: (untracked(length) - base) * 1000, easing: Easing.linear });
    tick();
  };
  const toggle = () => (playing() ? pause() : play());
  const seek = (time: number) => {
    const going = untracked(playing);
    pause();
    position.set(time);
    head.set(untracked(() => keptAt(time)) * untracked(pace));
    if (going) play();
  };

  /** Every change to the cuts goes through here. */
  const put = (next: ReadonlySet<number>) => {
    const going = untracked(playing);
    if (going) pause();
    cut.set(next);
    kept.set(untracked(before));
    const at = untracked(() => keptAt(position()));
    if (reduceMotion()) head.set(at * pace());
    else head.timing(at * pace(), { duration: going ? 0 : FOLD, easing: Easing.bezier(0.22, 1, 0.36, 1) });
    count();
    if (going) play();
  };
  const change = (next: ReadonlySet<number>) => {
    past.set([...past(), cut()]);
    future.set([]);
    put(next);
  };
  const undo = () => {
    const last = past()[past().length - 1];
    if (!last) return;
    future.set([...future(), cut()]);
    past.set(past().slice(0, -1));
    put(last);
  };
  const redo = () => {
    const next = future()[future().length - 1];
    if (!next) return;
    past.set([...past(), cut()]);
    future.set(future().slice(0, -1));
    put(next);
  };

  const inStroke = (i: number) => {
    const range = stroke();
    return range !== undefined && i >= Math.min(...range) && i <= Math.max(...range);
  };
  /** The same for what is on the screen: only the words that come under the stroke or leave it are styled again. */
  const strokes = all.map((_, i) => computed(() => inStroke(i)));
  const stroking = computed(() => stroke() !== undefined);
  /** The words take the keyboard's focus from a button that goes or has nothing left to do. */
  let transcript: ViewRef | undefined;
  let keyed = false;
  let handing: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(handing));
  const hand = (over = true) => {
    if (over && keyed) handing = setTimeout(() => transcript?.focus(), 0);
  };
  /** Strikes the words of the stroke out, or brings them back. */
  const finish = () => {
    const words = all.map((_, i) => i).filter(inStroke);
    stroke.set(undefined);
    if (words.length === 0) return;
    const back = restoring() || words.every((i) => cut().has(i));
    const next = new Set(cut());
    words.forEach((i) => (back ? next.delete(i) : next.add(i)));
    if (next.size !== cut().size) change(next);
  };
  /** The run of struck words around one of them. */
  const run = (i: number) => {
    let first = i;
    let last = i;
    while (cut().has(first - 1)) first--;
    while (cut().has(last + 1)) last++;
    return all.map((_, n) => n).slice(first, last + 1);
  };
  const restore = (i: number) => {
    const group = run(i);
    change(new Set([...cut()].filter((n) => !group.includes(n))));
  };
  const quote = (words: number[]) => {
    const text = words.map((i) => all[i].text).join(" ").replace(/[,.]$/, "");
    return text.length > 40 ? `${text.slice(0, 38).trimEnd()}…` : text;
  };

  // Where the words are.
  const wordBoxes: Box[] = [];
  /** Where each turn is among the words, and its text in the turn. */
  const turnAt: number[][] = [];
  const textAt: number[][] = [];
  const hit = (x: number, y: number) => {
    let best = 0;
    let least = Infinity;
    all.forEach((word, i) => {
      const box = wordBoxes[i];
      const turn = turnAt[word.turn];
      const text = textAt[word.turn];
      if (!box || !turn || !text) return;
      const left = turn[0] + text[0] + box.x;
      const top = turn[1] + text[1] + box.y;
      const dx = Math.max(left - x, 0, x - left - box.width);
      const dy = Math.max(top - y, 0, y - top - box.height);
      const far = dx + dy * 60;
      if (far < least) {
        least = far;
        best = i;
      }
    });
    return best;
  };

  let origin = [0, 0];
  let start = [0, 0];
  let from = 0;
  let moved = false;
  let pressed = 0;
  let pressedWord = -1;
  const down = (e: GestureResponderEvent) => {
    origin = [e.pageX - e.locationX, e.pageY - e.locationY];
    start = [e.pageX, e.pageY];
    from = hit(e.locationX, e.locationY);
    moved = false;
    typing.set(false);
    restoring.set(cut().has(from));
  };
  const move = (e: GestureResponderEvent) => {
    const x = e.pageX - origin[0];
    const y = e.pageY - origin[1];
    const i = hit(x, y);
    if (!moved && Math.abs(e.pageX - start[0]) + Math.abs(e.pageY - start[1]) < 4) return;
    moved = true;
    if (review()) review.set(undefined);
    const range = stroke();
    if (!range || range[1] !== i) stroke.set([from, i]);
  };
  const up = () => {
    if (moved) return finish();
    const again = pressedWord === from && Date.now() - pressed < 350;
    pressed = Date.now();
    pressedWord = again ? -1 : from;
    const looking = review();
    if (looking && all[from].filler) {
      const next = new Set(looking);
      if (!next.delete(from)) next.add(from);
      review.set(next);
    } else if (cut().has(from)) restore(from);
    else if (again) {
      // A second press takes the whole sentence.
      const whole = all.flatMap((w, i) => (w.sentence === all[from].sentence ? [i] : []));
      change(new Set([...cut(), ...whole]));
    } else {
      cursor.set(from);
      seek(starts[from]);
    }
  };

  const keys = (e: KeyEvent) => {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key as "ArrowRight"];
    const last = all.length - 1;
    if (e.modifiers.platform || e.modifiers.control) return;
    typing.set(true);
    if (step || e.key === "ArrowDown" || e.key === "ArrowUp") {
      const at = stroke()?.[1] ?? cursor();
      const mine = all[at].sentence;
      let to = at + (step ?? 0);
      // Up and down go by the sentence.
      if (e.key === "ArrowDown")
        to = e.modifiers.shift
          ? all.findLastIndex((w) => w.sentence === (all[at + 1]?.sentence ?? mine))
          : all.findIndex((w) => w.sentence === mine + 1);
      if (e.key === "ArrowUp")
        to = all.findIndex(
          (w) => w.sentence === (all[at].start === all.find((w) => w.sentence === mine)!.start ? Math.max(0, mine - 1) : mine),
        );
      if (to < 0 && e.key === "ArrowDown") to = last;
      to = Math.max(0, Math.min(last, to));
      restoring.set(false);
      if (e.modifiers.shift) stroke.set([stroke()?.[0] ?? cursor(), to]);
      else {
        stroke.set(undefined);
        cursor.set(to);
      }
    } else if (e.key === "Backspace" || e.key === "Delete") {
      if (!stroke()) stroke.set([cursor(), cursor()]);
      const end = Math.max(...stroke()!);
      finish();
      cursor.set(Math.min(last, end + 1));
    } else if (e.key === "Escape") {
      stroke.set(undefined);
      review.set(undefined);
    } else if (e.key === "Enter") {
      seek(starts[cursor()]);
      if (!playing()) play();
    } else if (e.key === " ") toggle();
  };

  const looseFillers = () => fillers.filter((i) => !cut().has(i));
  const marked = (i: number) => strokes[i]() || (review()?.has(i) ?? false);
  const speaking = () => (playing() ? wordAt(position()) : -1);
  const status = () => {
    const looking = review();
    if (looking)
      return looking.size
        ? `${looking.size} ${looking.size === 1 ? "filler" : "fillers"}, ${seconds(looking).toFixed(1)} s. Press one to keep it.`
        : "None picked. Press one to pick it.";
    const words = all.map((_, i) => i).filter(inStroke);
    if (words.length)
      return `${restoring() ? "Bring back" : "Cut"} ${words.length} ${words.length === 1 ? "word" : "words"}, ${seconds(words).toFixed(1)} s`;
    if (cut().size === all.length) return "Everything is cut";
    if (cut().size) return `${(total - length()).toFixed(1)} s cut. Press a fold to bring it back.`;
    return "Draw across words to cut them";
  };

  const bars = () => {
    const n = Math.floor(width() / 3.5);
    return Array.from({ length: n }, (_, i) => {
      const time = ((i + 0.5) / n) * total;
      return { time, word: wordAt(time), high: Math.round(loudness(time, i) * (WAVE - 12)) + 2 };
    });
  };
  const shape = signal(bars());
  let drawn = width();

  const tool = (props: { id: string; label: string; onPress: () => void; disabled?: () => boolean; strong?: boolean }) => (
    <Button
      testID={props.id}
      disabled={props.disabled?.() ?? false}
      onPress={props.onPress}
      class={FOCUS}
      activeStyle={{ scale: 0.97 }}
      style={{
        height: 36,
        justifyContent: "center",
        paddingLeft: 13,
        paddingRight: 13,
        borderRadius: 10,
        backgroundColor: props.strong ? c().accent : c().quiet,
      }}
    >
      <Text
        style={{
          fontSize: 13.5,
          lineHeight: 18,
          fontWeight: 600,
          color: props.strong ? c().card : props.disabled?.() ? c().faint : c().ink,
        }}
      >
        {props.label}
      </Text>
    </Button>
  );

  return (
    <Scroll
      style={{ flex: 1, backgroundColor: c().page }}
      contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center", paddingTop: 12, paddingBottom: 12 }}
    >
      <View
        onTouchStart={() => (keyed = false)}
        onKeyDown={(e) => {
          keyed = true;
          if ((e.modifiers.platform || e.modifiers.control) && e.key.toLowerCase() === "z") e.modifiers.shift ? redo() : undo();
        }}
        onLayout={() => {
          if (drawn !== width()) {
            drawn = width();
            shape.set(bars());
            head.set(untracked(() => keptAt(position())) * pace());
          }
        }}
        style={{
          width: width() + (wide() ? 64 : 32),
          borderRadius: 18,
          backgroundColor: c().card,
          paddingLeft: wide() ? 32 : 16,
          paddingRight: wide() ? 32 : 16,
          paddingTop: wide() ? 26 : 16,
          paddingBottom: wide() ? 24 : 14,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <View style={{ flex: 1, minWidth: 0 }}>
            <Text role="header" style={{ fontSize: 16, lineHeight: 22, fontWeight: 600, color: c().ink, numberOfLines: 1 }}>
              One loaf too many
            </Text>
            <Text style={{ fontSize: 13, lineHeight: 18, fontVariant: ["tabular-nums"], color: c().soft }}>{clock(shownLength())}</Text>
          </View>
          {tool({ id: "undo", label: "Undo", onPress: () => (undo(), hand(!past().length)), disabled: () => past().length === 0 })}
          {tool({ id: "redo", label: "Redo", onPress: () => (redo(), hand(!future().length)), disabled: () => future().length === 0 })}
        </View>

        {/* The sound. */}
        <View style={{ height: WAVE + 26, marginTop: wide() ? 16 : 8 }}>
          <View
            accessibilityLabel={`Sound, ${clock(length())} long`}
            onStartShouldSetResponder={() => true}
            onResponderGrant={(e) => seek(wholeAt(e.locationX / pace()))}
            style={{ position: "absolute", left: 0, top: 18, width: width(), height: WAVE }}
          >
            <Each of={shape()}>
              {(bar) => {
                const { time, word, high } = untracked(bar);
                return (
                  <View
                    style={{
                      position: "absolute",
                      left: -1,
                      top: (WAVE - high) / 2,
                      width: 2,
                      height: high,
                      borderRadius: 1,
                      pointerEvents: "none",
                      backgroundColor: marked(word) ? c().accent : c().bar,
                      translate: [keptAt(time) * pace(), 0],
                      opacity: cut().has(word) ? 0 : 1,
                      scale: [1, cut().has(word) ? 0.1 : 1],
                      transitionProperty: "translate, scale, opacity",
                      transitionDuration: reduceMotion() ? 0 : FOLD,
                      transitionTimingFunction: EASE,
                    }}
                  />
                );
              }}
            </Each>
          </View>
          {/* A fold wherever something is out. */}
          {all.map((_, i) => {
            const here = () => cut().has(i) && !cut().has(i - 1);
            return (
              <View
                style={{
                  position: "absolute",
                  left: -11,
                  top: 0,
                  width: 22,
                  height: WAVE + 26,
                  translate: [kept()[i] * pace(), 0],
                  pointerEvents: here() ? "auto" : "none",
                  transitionProperty: "translate",
                  transitionDuration: reduceMotion() ? 0 : FOLD,
                  transitionTimingFunction: EASE,
                }}
              >
                <If when={here()}>
                  <Button
                    accessibilityLabel={`Bring back ${quote(run(i))}, ${seconds(run(i)).toFixed(1)} seconds`}
                    onPress={() => (restore(i), hand())}
                    class={`group rounded-md ${FOCUS}`}
                    style={{ width: 22, height: WAVE + 22, alignItems: "center" }}
                  >
                    <View
                      class="group-hover:scale-125"
                      style={{
                        marginTop: 4,
                        width: 9,
                        height: 9,
                        borderRadius: 2,
                        rotate: "45deg",
                        backgroundColor: c().accent,
                        transitionProperty: "transform",
                        transitionDuration: 120,
                      }}
                    />
                    <View style={{ width: 1, flex: 1, marginTop: 2, backgroundColor: c().accent, opacity: 0.55 }} />
                  </Button>
                </If>
              </View>
            );
          })}
          <View
            style={{
              position: "absolute",
              left: -1,
              top: 14,
              width: 2,
              height: WAVE + 8,
              borderRadius: 1,
              backgroundColor: c().ink,
              translate: [head, 0],
              pointerEvents: "none",
            }}
          />
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 12, marginTop: 8 }}>
          <Button
            accessibilityLabel={playing() ? "Pause" : "Play"}
            disabled={length() < 0.1}
            onPress={toggle}
            class={FOCUS}
            activeStyle={{ scale: 0.95 }}
            style={{
              width: 44,
              height: 44,
              borderRadius: 22,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: c().strong,
              opacity: length() < 0.1 ? 0.4 : 1,
            }}
          >
            <If
              when={playing()}
              else={
                <View
                  style={{
                    marginLeft: 3,
                    width: 0,
                    height: 0,
                    borderTopWidth: 7,
                    borderBottomWidth: 7,
                    borderLeftWidth: 12,
                    borderTopColor: "transparent",
                    borderBottomColor: "transparent",
                    borderLeftColor: c().onStrong,
                  }}
                />
              }
            >
              <View style={{ flexDirection: "row", gap: 4 }}>
                <View style={{ width: 4, height: 14, borderRadius: 1, backgroundColor: c().onStrong }} />
                <View style={{ width: 4, height: 14, borderRadius: 1, backgroundColor: c().onStrong }} />
              </View>
            </If>
          </Button>
          <Text
            accessibilityLiveRegion="polite"
            style={{
              flex: 1,
              minWidth: 0,
              fontSize: 13.5,
              lineHeight: 18,
              fontVariant: ["tabular-nums"],
              color: c().soft,
              numberOfLines: 2,
            }}
          >
            {status()}
          </Text>
          <If when={review() !== undefined}>{tool({ id: "keep", label: "Cancel", onPress: () => (review.set(undefined), hand()) })}</If>
          {tool({
            id: "fillers",
            get label() {
              const looking = review();
              return looking
                ? wide()
                  ? `Cut ${looking.size}`
                  : "Cut"
                : looseFillers().length
                  ? looseFillers().length === 1
                    ? "Find 1 um"
                    : `Find ${looseFillers().length} ums`
                  : "No ums left";
            },
            get strong() {
              return (review()?.size ?? 0) > 0;
            },
            disabled: () => (review() ? review()!.size === 0 : looseFillers().length === 0),
            onPress: () => {
              const looking = review();
              if (!looking) {
                stroke.set(undefined);
                review.set(new Set(looseFillers()));
              } else {
                review.set(undefined);
                change(new Set([...cut(), ...looking]));
                hand(!looseFillers().length);
              }
            },
          })}
        </View>

        {/* The words. */}
        <View
          ref={transcript}
          testID="words"
          focusable
          role="group"
          accessibilityLabel="Transcript. Arrow keys move by word and by sentence, Shift picks, Delete cuts or brings back, Return plays from here."
          onKeyDown={keys}
          captureKeys={["left", "right", "up", "down", "shift+left", "shift+right", "shift+up", "shift+down", "space", "backspace"]}
          onFocus={() => typing.set(true)}
          onBlur={() => {
            typing.set(false);
            stroke.set(undefined);
          }}
          onStartShouldSetResponder={() => true}
          onResponderGrant={down}
          onResponderMove={move}
          onResponderRelease={up}
          onResponderTerminate={() => stroke.set(undefined)}
          class="outline-none"
          style={{
            marginTop: wide() ? 18 : 10,
            paddingTop: wide() ? 18 : 10,
            borderTopWidth: 1,
            borderTopColor: c().line,
            gap: wide() ? 14 : 8,
            cursor: "text",
            userSelect: "none",
          }}
        >
          {turns.map((turn, t) => (
            <View
              onLayout={(e) => {
                turnAt[t] = [e.bounds.origin.x, e.bounds.origin.y];
              }}
              style={{ flexDirection: wide() ? "row" : "column", pointerEvents: "none" }}
            >
              <Text style={{ width: 64, paddingTop: wide() ? 6 : 0, fontSize: 13, lineHeight: 20, fontWeight: 600, color: c().soft }}>
                {turn.who}
              </Text>
              <View
                onLayout={(e) => {
                  textAt[t] = [e.bounds.origin.x, e.bounds.origin.y];
                }}
                style={{ flex: wide() ? 1 : undefined, flexDirection: "row", flexWrap: "wrap" }}
              >
                {all.map((word, i) => {
                  if (word.turn !== t) return null;
                  const out = () => cut().has(i);
                  /** The line runs on through the gap when the next word goes too. */
                  const struck = (n: number) =>
                    all[n]?.turn === t && (restoring() && strokes[n]() ? false : cut().has(n) || strokes[n]() || (review()?.has(n) ?? false));
                  const tinted = (n: number) => all[n]?.turn === t && marked(i) && marked(n);
                  return (
                    <View
                      onLayout={(e) => {
                        wordBoxes[i] = {
                          x: e.bounds.origin.x,
                          y: e.bounds.origin.y,
                          width: e.bounds.size.width,
                          height: e.bounds.size.height,
                        };
                      }}
                      style={{
                        height: wide() ? 32 : 29,
                        justifyContent: "center",
                        paddingLeft: 1,
                        paddingRight: 1,
                        borderTopLeftRadius: tinted(i - 1) ? 0 : 5,
                        borderBottomLeftRadius: tinted(i - 1) ? 0 : 5,
                        borderTopRightRadius: tinted(i + 1) ? 0 : 5,
                        borderBottomRightRadius: tinted(i + 1) ? 0 : 5,
                        backgroundColor: marked(i) ? c().tint : speaking() === i ? c().now : "transparent",
                        borderWidth: 1.5,
                        borderColor: typing() && !stroking() && cursor() === i ? "#2d6fb0" : "transparent",
                      }}
                    >
                      <Text
                        style={{
                          fontSize: wide() ? 17 : 16,
                          lineHeight: 24,
                          color: out() && !(restoring() && strokes[i]()) ? c().faint : c().ink,
                        }}
                      >
                        {word.text}
                      </Text>
                      <View
                        style={{
                          position: "absolute",
                          left: struck(i - 1) ? -1.5 : 0,
                          right: struck(i + 1) ? -1.5 : 0,
                          top: wide() ? 14.5 : 13,
                          height: 1.5,
                          backgroundColor: c().accent,
                          transformOrigin: "left center",
                          scale: [struck(i) ? 1 : 0, 1],
                          transitionProperty: "transform",
                          transitionDuration: reduceMotion() ? 0 : 110,
                          transitionTimingFunction: "ease-out",
                        }}
                      />
                    </View>
                  );
                })}
              </View>
            </View>
          ))}
        </View>
        <Text style={{ marginTop: wide() ? 18 : 10, fontSize: 12.5, lineHeight: 17, color: c().soft }}>
          The sound on this page is simulated.
        </Text>
      </View>
    </Scroll>
  );
}

mount(() => <Editor turns={TURNS} />);
