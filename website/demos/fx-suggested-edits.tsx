// Someone has proposed changes to a letter. Each stands in its line, the old
// words struck and the new ones after them. A stroke forward over a change
// takes it, a stroke backward leaves the text as it was; one stroke can run
// over many, and nothing is settled before it is let go. A press on a change
// asks with two buttons right below it. On the keyboard the right and left
// arrows do the same.
//
// The lines are broken once, with old and new words both in them. Settling a
// change only ever makes its line shorter, and a line left empty stays open, so
// nothing below it moves until the letter is finished.
//
// What to take: `Review` takes a letter and its notes. `parse` reads the
// changes from `[old|new]` in the text.
import {
  Canvas,
  colorScheme,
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

/** `[old|new]` is a change; the notes say why, in the same order. */
const LETTER = [
  "Dear neighbours,",
  "From Monday we will [be carrying out the replacement of|replace] the old water pipe under the courtyard. The work [is expected to take|takes] about two weeks[, weather permitting|].",
  "[In the event that|If] your window faces the yard, please keep it closed [during the daytime|between 8 and 4], as there will be dust. The bicycle stands move to the front gate[| until 14 June].",
  "Water will be off [on one occasion|once], on Wednesday morning. [We would like to take this opportunity to apologise|We are sorry] for the noise. If [you have any questions whatsoever|anything is unclear], [do not hesitate to contact|ask] Petra on the ground floor.",
  "The house committee",
];
const NOTES = [
  "Shorter",
  "Shorter",
  "Takes out a doubt",
  "Plainer",
  "Says when",
  "Adds a date",
  "Shorter",
  "Plainer",
  "Plainer",
  "Shorter",
];

type Side = "both" | "old" | "new";
type Word = { text: string; paragraph: number; change: number; side: Side; space: boolean; first: boolean };

/** The letter word by word, each knowing whether a space goes before it. */
function parse(letter: string[]): Word[] {
  const words: Word[] = [];
  let change = -1;
  letter.forEach((text, paragraph) => {
    const add = (part: string, side: Side, gap: boolean) => {
      const at = side === "both" ? -1 : change;
      let first = true;
      let space = gap;
      for (const piece of part.split(/(\s+)/)) {
        if (piece === "") continue;
        if (/^\s+$/.test(piece)) {
          space = true;
          continue;
        }
        words.push({ text: piece, paragraph, change: at, side, space, first });
        first = false;
        space = false;
      }
      return space;
    };
    let gap = false;
    for (const part of text.split(/(\[[^\]]*\])/)) {
      if (!part.startsWith("[")) {
        gap = add(part, "both", gap);
        continue;
      }
      change++;
      const [before, after] = part.slice(1, -1).split("|");
      add(before, "old", gap);
      add(after, "new", gap);
      gap = false;
    }
  });
  return words;
}

type Verdict = "taken" | "left";
type Verdicts = Readonly<Record<number, Verdict>>;

const LIGHT = {
  page: "#f3f4f1",
  card: "#ffffff",
  ink: "#23272a",
  soft: "#5f666a",
  line: "#e7e9e5",
  quiet: "#eff1ed",
  fresh: "#17695a",
  take: "#dcefe8",
  leave: "#f6e7da",
  here: "#eceff3",
  ring: "#2d6fb0",
  strong: "#17695a",
  onStrong: "#ffffff",
};
const DARK: typeof LIGHT = {
  page: "#121514",
  card: "#1c201f",
  ink: "#e8ebea",
  soft: "#9fa7a5",
  line: "#2d3331",
  quiet: "#2a2f2d",
  fresh: "#7fd3bd",
  take: "#1d3f37",
  leave: "#45321f",
  here: "#2a3138",
  ring: "#8abcf0",
  strong: "#7fd3bd",
  onStrong: "#12201c",
};
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2d6fb0] dark:focus-visible:outline-[#8abcf0]";
const FONT = "system-ui";
const SLIDE = 180;
/** How wide the two answers are together. */
const ANSWERS = 160;

type Place = { x: number; line: number; width: number };

/** A letter with proposed changes, settled by strokes; `notes` says why, one for each change. */
function Review(props: { letter: string[]; notes: string[] }) {
  const { notes } = props;
  const words = parse(props.letter);
  const total = notes.length;
  const all = Array.from({ length: total }, (_, i) => i);
  const sideOf = (change: number, side: Side) => words.filter((w) => w.change === change && w.side === side).map((w) => w.text).join(" ");
  /** New words set after the old ones they replace. */
  const follows = (word: Word) => word.side === "new" && word.first && sideOf(word.change, "old") !== "";

  const c = () => (colorScheme() === "dark" ? DARK : LIGHT);
  const wide = () => windowSize().width >= 720;
  const size = () => (wide() ? 17 : 16);
  const leading = () => (wide() ? 32 : 28);
  const width = () => Math.min(620, windowSize().width - (wide() ? 120 : 40));

  const verdicts = signal<Verdicts>({});
  const past = signal<Verdicts[]>([]);
  /** What the stroke would settle if it were let go now. */
  const stroke = signal<{ changes: number[]; verdict: Verdict } | undefined>(undefined);
  /** The rest, laid out to be looked over before it is taken. */
  const preview = signal<ReadonlySet<number> | undefined>(undefined);
  /** The change that was pressed, with its two answers standing below it. */
  const asking = signal<{ change: number; x: number } | undefined>(undefined);
  const current = signal(0);
  const typing = signal(false);
  const finished = signal(false);
  /** How wide every word and a space are, by the size of the type. */
  const measured = signal<Record<number, { words: number[]; space: number }>>({});

  const open = () => all.filter((i) => !verdicts()[i]);
  /** How a change shows: settled, about to be, or still open. */
  const leaning = (change: number): Verdict | undefined => {
    const s = stroke();
    if (s?.changes.includes(change)) return s.verdict;
    return preview()?.has(change) ? "taken" : undefined;
  };
  const shown = (word: Word) =>
    word.change < 0 || !verdicts()[word.change] || (verdicts()[word.change] === "taken" ? word.side === "new" : word.side === "old");

  const widths = () => measured()[size()];
  /** Breaks the words that count into lines. */
  const wrap = (counts: (word: Word) => boolean) => {
    const measure = widths();
    if (!measure) return [];
    const lines: number[] = [];
    let line = -1;
    let x = 0;
    let paragraph = -1;
    words.forEach((word, i) => {
      if (word.paragraph !== paragraph) {
        paragraph = word.paragraph;
        line++;
        x = 0;
      }
      if (counts(word)) {
        const gap = x > 0 && (word.space || follows(word)) ? measure.space : 0;
        // A comma goes along with the word before it.
        const next = words[i + 1];
        const tail = next && !next.space && !follows(next) && next.paragraph === paragraph ? measure.words[i + 1] : 0;
        if (gap > 0 && x + gap + measure.words[i] + tail > width()) {
          line++;
          x = 0;
        }
        x += (x > 0 ? gap : 0) + measure.words[i];
      }
      lines[i] = line;
    });
    return lines;
  };
  const broken = signal<{ lines: number[]; words: number[]; space: number } | undefined>(undefined);
  const lay = () => {
    const measure = widths();
    if (measure) broken.set({ lines: wrap(finished() ? shown : () => true), ...measure });
  };
  /** Where every word stands now. */
  const places = (): Place[] => {
    const at = broken();
    if (!at) return [];
    let line = -1;
    let x = 0;
    return words.map((word, i) => {
      const fresh = at.lines[i] > line;
      // Words that are gone take no line, and a full stop left alone goes up
      // to the word it belongs to.
      const stays = !shown(word) || (x > 0 && !word.space && !follows(word) && word.paragraph === words[i - 1]?.paragraph);
      if (fresh && !stays) {
        line = at.lines[i];
        x = 0;
      }
      const both = follows(word) && !verdicts()[word.change];
      const start = x > 0 && (word.space || both) ? x + at.space : x;
      if (shown(word)) x = start + at.words[i];
      return { x: start, line, width: at.words[i] };
    });
  };
  const placed = signal<Place[]>([]);
  const replace = () => placed.set(places());
  const paragraphGap = () => (wide() ? 14 : 10);
  const top = (i: number) => (placed()[i]?.line ?? 0) * leading() + words[i].paragraph * paragraphGap();
  const height = () => top(words.length - 1) + leading();

  const put = (next: Verdicts) => {
    verdicts.set(next);
    replace();
  };
  const settle = (changes: number[], verdict: Verdict) => {
    const fresh = changes.filter((i) => verdicts()[i] !== verdict);
    asking.set(undefined);
    if (fresh.length === 0) return;
    past.set([...past(), verdicts()]);
    put({ ...verdicts(), ...Object.fromEntries(fresh.map((i) => [i, verdict])) });
    const next = all.find((i) => i > Math.max(...fresh) && !verdicts()[i]) ?? open()[0];
    if (next !== undefined) current.set(next);
  };
  const undo = () => {
    asking.set(undefined);
    if (finished()) {
      finished.set(false);
      lay();
      replace();
      return;
    }
    const last = past()[past().length - 1];
    if (!last) return;
    const back = all.find((i) => verdicts()[i] && !last[i]);
    past.set(past().slice(0, -1));
    put(last);
    if (back !== undefined) current.set(back);
  };

  // The stroke, in reading order: from where it began to where it is.
  const lineAt = (y: number) => {
    let best = 0;
    let least = Infinity;
    words.forEach((_, i) => {
      const far = Math.abs(top(i) + leading() / 2 - y);
      if (far < least) {
        least = far;
        best = placed()[i].line;
      }
    });
    return best;
  };
  const LONG = 10000;
  const reading = (x: number, y: number) => lineAt(y) * LONG + x;
  /** Where a change begins and ends in reading order, as it stands. */
  const span = (change: number): [number, number] | undefined => {
    const mine = words.flatMap((w, i) => (w.change === change && shown(w) ? [placed()[i]] : []));
    if (mine.length === 0) return undefined;
    const last = mine[mine.length - 1];
    return [mine[0].line * LONG + mine[0].x, last.line * LONG + last.x + last.width];
  };
  const changeAt = (at: number) => all.find((i) => {
    const s = span(i);
    return s !== undefined && at >= s[0] - 8 && at <= s[1] + 8;
  });

  let page = [0, 0];
  let origin = [0, 0];
  let stroking = false;
  /** The press came from a pointer, not from Enter. */
  let pointed = false;
  /** What was asked about before the press, which closes it. */
  let asked: number | undefined;
  let answering = false;
  const pressAnywhere = () => {
    if (!answering) asking.set(undefined);
    answering = false;
  };
  const down = (e: GestureResponderEvent) => {
    pointed = true;
    asked = asking()?.change;
    page = [e.pageX, e.pageY];
    origin = [e.pageX - e.locationX, e.pageY - e.locationY];
    stroking = false;
    typing.set(false);
  };
  const across = (e: GestureResponderEvent) => {
    const dx = Math.abs(e.pageX - page[0]);
    // On a narrow screen up and down belongs to the page.
    const dy = Math.abs(e.pageY - page[1]);
    return !finished() && (wide() ? dx + dy > 3 : dx > 3 && dx > dy);
  };
  const move = (e: GestureResponderEvent) => {
    stroking = true;
    preview.set(undefined);
    const start = reading(page[0] - origin[0], page[1] - origin[1]);
    const end = reading(e.pageX - origin[0], e.pageY - origin[1]);
    const [low, high] = start < end ? [start, end] : [end, start];
    const begun = changeAt(start);
    const changes = open().filter((i) => {
      const s = span(i);
      if (!s) return false;
      // The one it began on needs a short stroke only; others up to their middle.
      if (i === begun) return Math.abs(end - start) > 14;
      const middle = Math.floor(s[0] / LONG) === Math.floor(s[1] / LONG) ? (s[0] + s[1]) / 2 : s[1] - 20;
      return middle > low && middle < high;
    });
    const verdict: Verdict = end > start ? "taken" : "left";
    const now = stroke();
    if (!now || now.verdict !== verdict || now.changes.join() !== changes.join()) stroke.set({ changes, verdict });
  };
  const up = () => {
    const s = stroke();
    stroke.set(undefined);
    if (s && s.changes.length) settle(s.changes, s.verdict);
  };
  const tap = () => {
    const byPointer = pointed;
    pointed = false;
    if (finished() || (byPointer && stroking)) return;
    const at = byPointer ? changeAt(reading(page[0] - origin[0], page[1] - origin[1])) : current();
    if (at === undefined) return;
    const x = byPointer ? page[0] - origin[0] : ((span(at)?.[0] ?? 0) % LONG) + ANSWERS / 2;
    const looking = preview();
    if (looking && !verdicts()[at]) {
      const next = new Set(looking);
      if (!next.delete(at)) next.add(at);
      preview.set(next);
    } else if (verdicts()[at]) {
      // A settled one opens again.
      const { [at]: _, ...rest } = verdicts();
      past.set([...past(), verdicts()]);
      put(rest);
      current.set(at);
      asking.set({ change: at, x });
    } else {
      current.set(at);
      asking.set(asked === at && byPointer ? undefined : { change: at, x });
    }
  };
  /** Where the answers stand: under the change, so that it can be read. */
  const answers = () => {
    const a = asking();
    if (!a) return undefined;
    const lines = words.flatMap((w, i) => (w.change === a.change && shown(w) ? [top(i)] : []));
    return { x: Math.max(0, Math.min(width() - ANSWERS, a.x - ANSWERS / 2)), y: Math.max(...lines) + leading() + 2 };
  };
  const answer = (verdict: Verdict) => {
    const a = asking();
    if (a) settle([a.change], verdict);
    letter?.focus();
  };

  const keys = (e: KeyEvent) => {
    if (e.modifiers.platform || e.modifiers.control || finished()) return;
    typing.set(true);
    if (e.key.startsWith("Arrow")) asking.set(undefined);
    const left = open();
    if (e.key === "ArrowDown") current.set(left.find((i) => i > current()) ?? current());
    else if (e.key === "ArrowUp") current.set([...left].reverse().find((i) => i < current()) ?? current());
    else if ((e.key === "ArrowRight" || e.key === "ArrowLeft") && !verdicts()[current()])
      settle([current()], e.key === "ArrowRight" ? "taken" : "left");
  };

  const count = (n: number) => (n === 1 ? "1 change" : `${n} changes`);
  const length = (taken: ReadonlySet<number>) =>
    words.filter(
      (w) =>
        /\w/.test(w.text) &&
        (w.change < 0 || (taken.has(w.change) ? w.side === "new" : verdicts()[w.change] ? shown(w) : w.side === "old")),
    ).length;
  const status = () => {
    const s = stroke();
    if (s?.changes.length) return `${s.verdict === "taken" ? "Take" : "Leave out"} ${count(s.changes.length)}`;
    const looking = preview();
    if (looking) return `Takes ${count(looking.size)}: ${length(new Set())} words become ${length(looking)}. Press one to leave it open.`;
    if (finished()) return "Finished";
    const left = open();
    const taken = all.filter((i) => verdicts()[i] === "taken").length;
    if (left.length === 0) return `${taken} taken, ${total - taken} left out`;
    if (typing() && !verdicts()[current()]) return `${notes[current()]}. ${count(left.length)} open`;
    return `${left.length} open. Stroke right to take, left to leave out`;
  };
  /** For screen readers: the change the keys are on. */
  const spoken = () => {
    const i = current();
    if (open().length === 0) return status();
    const before = sideOf(i, "old");
    const after = sideOf(i, "new");
    return `Change ${i + 1} of ${total}: ${before ? (after ? `${before} becomes ${after}` : `${before} goes`) : `${after} is added`}. ${notes[i]}.`;
  };

  const main = () => {
    asking.set(undefined);
    const looking = preview();
    if (looking) {
      preview.set(undefined);
      settle([...looking], "taken");
    } else if (open().length) preview.set(new Set(open()));
    else {
      finished.set(true);
      lay();
      replace();
    }
  };
  const mainLabel = () =>
    preview() ? `Take ${preview()!.size}` : open().length === total ? "Take all" : open().length ? "Take the rest" : "Finish";

  let letter: ViewRef | undefined;
  let drawn = 0;
  return (
    <View
      onTouchStart={pressAnywhere}
      onKeyDown={(e) => {
        if ((e.modifiers.platform || e.modifiers.control) && e.key.toLowerCase() === "z") undo();
        if (e.key === "Escape") {
          if (asking()) letter?.focus();
          asking.set(undefined);
          preview.set(undefined);
          stroke.set(undefined);
        }
      }}
      onLayout={() => {
        if (drawn !== 0 && drawn !== width()) {
          lay();
          replace();
        }
        drawn = width();
      }}
      style={{ flex: 1, backgroundColor: c().page }}
    >
      <Canvas
        style={{ position: "absolute", width: 1, height: 1 }}
        draw={(cx) => {
          const all: Record<number, { words: number[]; space: number }> = {};
          for (const px of [16, 17]) {
            cx.font = `${px}px ${FONT}`;
            all[px] = { words: words.map((w) => cx.measureText(w.text).width), space: cx.measureText(" ").width };
          }
          untracked(() => {
            measured.set(all);
            lay();
            replace();
          });
        }}
      />
      <Scroll
        style={{ flex: 1 }}
        contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center", paddingTop: wide() ? 32 : 12, paddingBottom: 16 }}
      >
        <View
          style={{
            width: width() + (wide() ? 80 : 40),
            borderRadius: wide() ? 18 : 0,
            backgroundColor: wide() ? c().card : "transparent",
            paddingLeft: wide() ? 40 : 20,
            paddingRight: wide() ? 40 : 20,
            paddingTop: wide() ? 34 : 8,
            paddingBottom: wide() ? 30 : 8,
          }}
        >
          <View
            testID="letter"
            ref={(view) => {
              letter = view;
            }}
            focusable
            role="group"
            accessibilityLabel="Letter with proposed changes. Up and down go from change to change, right takes it, left leaves it out, Enter asks."
            captureKeys={["left", "right", "up", "down"]}
            onKeyDown={keys}
            onFocus={() => typing.set(true)}
            onBlur={() => typing.set(false)}
            onTouchStart={down}
            onMoveShouldSetResponder={across}
            onResponderMove={move}
            onResponderRelease={up}
            onResponderTerminate={() => stroke.set(undefined)}
            onPress={tap}
            class="outline-none"
            style={{ width: width(), height: height(), cursor: finished() ? "default" : "text", userSelect: "none" }}
          >
            {words.map((word, i) => {
              const at = () => placed()[i];
              const joined = () => {
                const next = words[i + 1];
                return next !== undefined && next.change === word.change && next.side === word.side && placed()[i + 1]?.line === at()?.line;
              };
              /** How far a line under or through it runs. */
              const reach = () => (at()?.width ?? 0) + (joined() ? (broken()?.space ?? 0) : 0);
              const lean = () => (word.change < 0 ? undefined : leaning(word.change));
              const pending = () => word.change >= 0 && !verdicts()[word.change];
              /** Whether these words would be gone. */
              const going = () => pending() && (lean() === "left" ? word.side === "new" : word.side === "old");
              const settled = () => word.change >= 0 && !pending() && !finished();
              const here = () => pending() && (asking() ? asking()?.change === word.change : typing() && current() === word.change);
              return (
                <View
                  style={{
                    position: "absolute",
                    left: 0,
                    top: 0,
                    height: leading(),
                    justifyContent: "center",
                    pointerEvents: "none",
                    translate: [at()?.x ?? 0, top(i)],
                    opacity: at() && shown(word) ? 1 : 0,
                    transitionProperty: "translate, opacity",
                    transitionDuration: reduceMotion() || finished() || typing() ? 0 : shown(word) ? SLIDE : 70,
                    transitionTimingFunction: "cubic-bezier(0.22, 1, 0.36, 1)",
                  }}
                >
                  <If when={word.change >= 0}>
                    <View
                      style={{
                        position: "absolute",
                        left: -2,
                        width: reach() + 4,
                        top: 3,
                        bottom: 3,
                        borderRadius: 4,
                        backgroundColor: lean() === "taken" ? c().take : lean() === "left" ? c().leave : here() ? c().here : "transparent",
                      }}
                    />
                    <View
                      style={{
                        position: "absolute",
                        left: 0,
                        width: reach(),
                        bottom: 4,
                        height: 1,
                        backgroundColor: c().soft,
                        opacity: settled() ? 0.4 : 0,
                      }}
                    />
                  </If>
                  <Text
                    style={{
                      fontSize: size(),
                      lineHeight: 24,
                      color: going() ? c().soft : pending() && word.side === "new" ? c().fresh : c().ink,
                    }}
                  >
                    {word.text}
                  </Text>
                  <If when={word.change >= 0}>
                    <View
                      style={{
                        position: "absolute",
                        left: 0,
                        width: reach(),
                        top: leading() / 2,
                        height: 1,
                        backgroundColor: c().soft,
                        opacity: going() ? 1 : 0,
                      }}
                    />
                  </If>
                </View>
              );
            })}
          </View>
          <If when={answers()}>
            <View
              onTouchStart={() => {
                answering = true;
              }}
              style={{
                position: "absolute",
                left: (wide() ? 40 : 20) + (answers()?.x ?? 0),
                top: (wide() ? 34 : 8) + (answers()?.y ?? 0),
                width: ANSWERS,
                flexDirection: "row",
                gap: 6,
              }}
            >
              <Button
                onPress={() => answer("taken")}
                class={FOCUS}
                activeStyle={{ scale: 0.97 }}
                style={{
                  height: 36,
                  width: 62,
                  alignItems: "center",
                  justifyContent: "center",
                  borderRadius: 10,
                  backgroundColor: c().strong,
                  boxShadow: "0 2px 8px rgba(0,0,0,0.18)",
                }}
              >
                <Text style={{ fontSize: 13.5, lineHeight: 18, fontWeight: 600, color: c().onStrong }}>Take</Text>
              </Button>
              <Button
                onPress={() => answer("left")}
                class={FOCUS}
                activeStyle={{ scale: 0.97 }}
                style={{
                  height: 36,
                  width: 92,
                  alignItems: "center",
                  justifyContent: "center",
                  borderRadius: 10,
                  backgroundColor: c().quiet,
                  boxShadow: "0 2px 8px rgba(0,0,0,0.18)",
                }}
              >
                <Text style={{ fontSize: 13.5, lineHeight: 18, fontWeight: 600, color: c().ink }}>Leave out</Text>
              </Button>
            </View>
          </If>
        </View>
      </Scroll>

      {/* What is left to do, always in reach. */}
      <View style={{ alignItems: "center", borderTopWidth: 1, borderTopColor: c().line, backgroundColor: c().card }}>
        <View
          style={{
            width: width() + (wide() ? 80 : 40),
            minHeight: 72,
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingLeft: wide() ? 40 : 20,
            paddingRight: wide() ? 40 : 20,
          }}
        >
          <Text
            style={{
              flex: 1,
              minWidth: 0,
              fontSize: 13.5,
              lineHeight: 18,
              fontVariant: ["tabular-nums"],
              color: stroke()?.changes.length ? c().ink : c().soft,
              numberOfLines: 3,
            }}
          >
            {status()}
          </Text>
          <Text
            accessibilityLiveRegion="polite"
            style={{ position: "absolute", left: 0, top: 0, width: 320, opacity: 0, pointerEvents: "none" }}
          >
            {typing() ? spoken() : ""}
          </Text>
          <Button
            testID="other"
            disabled={!preview() && past().length === 0 && !finished()}
            onPress={() => (preview() ? preview.set(undefined) : undo())}
            class={FOCUS}
            activeStyle={{ scale: 0.97 }}
            style={{
              height: 42,
              justifyContent: "center",
              paddingLeft: 14,
              paddingRight: 14,
              borderRadius: 11,
              backgroundColor: c().quiet,
            }}
          >
            <Text
              style={{
                fontSize: 14,
                lineHeight: 19,
                fontWeight: 600,
                color: !preview() && past().length === 0 && !finished() ? c().soft : c().ink,
              }}
            >
              {preview() ? "Cancel" : "Undo"}
            </Text>
          </Button>
          <Button
            disabled={finished() || preview()?.size === 0}
            onPress={main}
            class={FOCUS}
            activeStyle={{ scale: 0.97 }}
            style={{
              height: 42,
              justifyContent: "center",
              paddingLeft: 16,
              paddingRight: 16,
              borderRadius: 11,
              backgroundColor: preview() || open().length === 0 ? c().strong : c().quiet,
              opacity: finished() ? 0.45 : 1,
            }}
          >
            <Text
              style={{ fontSize: 14, lineHeight: 19, fontWeight: 600, color: preview() || open().length === 0 ? c().onStrong : c().ink }}
            >
              {mainLabel()}
            </Text>
          </Button>
        </View>
      </View>
    </View>
  );
}

mount(() => <Review letter={LETTER} notes={NOTES} />);
