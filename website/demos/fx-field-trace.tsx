// Inspired by Source map component by Flo: https://www.inspora.design/posts/source-map-component
//
// Booking requests come in as typed letters; the printed form beside them is
// filled in from the text: each value is carried on a slip from its words to its
// line. Point at a value, or move the focus to it, and a pencil runs from the
// line to the words it came from; point at the words and it runs the other way.
// A value that was worked out rather than read has a question mark in the
// margin, and is one press or the Return key from being accepted. Everything
// can be typed over.
//
// What to take: `Requests` takes the letters and the labels of the fields.
// `find` gives the boxes of some words in a laid-out text, over all their
// lines.
import {
  type AnimatedValue,
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  createAnimatedValue,
  Easing,
  mount,
  platform,
  reduceMotion,
  Scroll,
  setColorScheme,
  signal,
  Text,
  untracked,
  View,
  windowSize,
} from "nsh";
import { Button, Input } from "nsh/base";

type Field = {
  value: string;
  /** The words it came from, as written; empty when the letter does not say. */
  from: string[];
  /** Why someone should look at it. */
  check?: string;
};
type Request = { id: string; sender: string; short: string; received: string; text: string; fields: Field[] };

const LABELS = ["Name", "Date", "Time", "Guests", "Room", "Food", "Budget", "Phone"];
const MISSING: Field = { value: "", from: [] };

const REQUESTS: Request[] = [
  {
    id: "mira",
    sender: "Mira Olander",
    short: "Mira",
    received: "Tue 3 February",
    text: "Hi there,\n\nWe would love to have our summer lunch at your place on the second Saturday in June, from about noon until five. There will be around 60 of us, plus 8 children.\n\nCould we have the garden room? Most of us eat everything, but four are vegan and one is allergic to nuts.\n\nWe can spend up to €3,200, drinks included.\n\nThanks so much,\nMira Olander",
    fields: [
      { value: "Mira Olander", from: ["Mira Olander"] },
      { value: "Sat 13 June 2026", from: ["the second Saturday in June"], check: "Worked out from the calendar for 2026" },
      { value: "12:00 to 17:00", from: ["about noon until five"] },
      { value: "68", from: ["around 60", "8 children"], check: "60 and 8 added up" },
      { value: "Garden room", from: ["the garden room"] },
      { value: "4 vegan, 1 nut allergy", from: ["four are vegan", "one is allergic to nuts"] },
      { value: "€3,200", from: ["up to €3,200"] },
      MISSING,
    ],
  },
  {
    id: "konstantin",
    sender: "Konstantin-Alexander von Hohenbrunn-Weidelstein",
    short: "Konstantin",
    received: "Mon 2 February",
    text: "Hello,\n\nI am writing for our rowing club. Our anniversary dinner is on 14 November and we expect 110 people, from seven in the evening.\n\nA standing buffet would suit us best. Last year we paid €45 a head and would like to stay there.\n\nPlease call me on 555 0188, mornings are good.\n\nKonstantin-Alexander von Hohenbrunn-Weidelstein",
    fields: [
      { value: "Konstantin-Alexander von Hohenbrunn-Weidelstein", from: ["Konstantin-Alexander von Hohenbrunn-Weidelstein"] },
      { value: "Sat 14 November 2026", from: ["14 November"] },
      { value: "From 19:00", from: ["seven in the evening"] },
      { value: "110", from: ["110 people"] },
      MISSING,
      { value: "Standing buffet", from: ["standing buffet"] },
      { value: "€4,950", from: ["110 people", "€45 a head"], check: "€45 times 110 guests" },
      { value: "555 0188", from: ["555 0188"] },
    ],
  },
  {
    id: "sol",
    sender: "Sol",
    short: "Sol",
    received: "Sun 1 February",
    text: "hey is the 3rd free? 20 of us, sol",
    fields: [
      { value: "Sol", from: ["sol"] },
      { value: "Tue 3 March 2026", from: ["the 3rd"], check: "No month given, this is the next one" },
      MISSING,
      { value: "20", from: ["20 of us"] },
      MISSING,
      MISSING,
      MISSING,
      MISSING,
    ],
  },
];

/** What has happened to one request. */
type Progress = {
  state: "new" | "reading" | "failed" | "read" | "booked";
  /** How many fields are filled in so far. */
  shown: number;
  typed: Record<number, string>;
  accepted: number[];
};

const DESK = "#cfcdc4";
const INK = "#2b2925";
const PRINT = "#5f5a50";
const RULE = "#b9b2a2";
/** The one color of everything that is marked by hand. */
const PENCIL = "#2a57a5";
const FAINT = "rgba(42,87,165,0.42)";
const WASH = "rgba(42,87,165,0.13)";
const LETTER = "#fbf8f0";
const FORM = "#f6f3ea";
const SHADOW = "0 1px 1px rgba(0,0,0,0.14), 0 10px 24px rgba(0,0,0,0.16)";
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-[#2a57a5]";

const FONT = "'American Typewriter', Courier, 'Courier New', monospace";
const SIZE = 16;
const LEADING = 27;
/** The tabs of the letters, the date at the top of one, and the parts of the form. */
const TAB = 34;
const DATE = 70;
const HEAD = 82;
const ROW = 46;
const FOOT = 76;
/** Where a value starts on its line, and how far above the bottom of its row the line is. */
const VALUE = 114;
const BASE = 8;

/** How long a value is on its way, in milliseconds; the next one waits for it. */
const CARRY = 400;

type Box = { x: number; y: number; width: number; height: number };
type Line = { text: string; x: number; y: number; width: number; height: number };

/** Where `words` are in the laid-out letter: a box for each line they touch. */
function find(words: string, whole: string, lines: Line[], measure: (text: string) => number): Box[] {
  const start = whole.lastIndexOf(words);
  const end = start + words.length;
  const boxes: Box[] = [];
  let at = 0;
  for (const line of lines) {
    const text = line.text.trimEnd();
    const begin = text ? whole.indexOf(text, at) : at;
    const stop = begin + text.length;
    const a = Math.max(start, begin);
    const b = Math.min(end, stop);
    if (a < b) {
      const x = line.x + measure(whole.slice(begin, a));
      boxes.push({ x, y: line.y, width: measure(whole.slice(begin, b)) - (x - line.x), height: line.height });
    }
    at = stop;
  }
  return boxes;
}

/** How far a hand is off a straight line at `v`, in points: the same place is always as uneven. */
const shake = (v: number) => 0.3 * Math.sin(v * 0.041) + 0.2 * Math.sin(v * 0.127 + 2);

/** A pencil's stroke through some points, close enough together to be uneven between them. */
function pencil(cx: CanvasRenderingContext2D, points: [number, number][]) {
  cx.beginPath();
  points.forEach(([x, y], n) => {
    const at = [x + shake(y), y + shake(x)] as const;
    if (n) cx.lineTo(...at);
    else cx.moveTo(...at);
  });
  cx.stroke();
}
/** The points of a straight line. */
function straight(x0: number, y0: number, x1: number, y1: number): [number, number][] {
  const steps = Math.max(1, Math.ceil(Math.hypot(x1 - x0, y1 - y0) / 5));
  return Array.from({ length: steps + 1 }, (_, n) => [x0 + ((x1 - x0) * n) / steps, y0 + ((y1 - y0) * n) / steps]);
}
/** The points of a curve that leaves and arrives level. */
function curve(x0: number, y0: number, x1: number, y1: number): [number, number][] {
  return Array.from({ length: 33 }, (_, n) => {
    const t = n / 32;
    return [x0 + (x1 - x0) * t, y0 + (y1 - y0) * t * t * (3 - 2 * t)];
  });
}
/** The points of a quarter of a circle; `down` when it starts downwards. */
function corner(x0: number, y0: number, x1: number, y1: number, down = false): [number, number][] {
  return Array.from({ length: 7 }, (_, n) => {
    const a = (n / 6) * (Math.PI / 2);
    const [slow, fast] = [1 - Math.cos(a), Math.sin(a)];
    return [x0 + (x1 - x0) * (down ? slow : fast), y0 + (y1 - y0) * (down ? fast : slow)];
  });
}

/** Letters and the form read from them. `labels` name the fields, in the order each request has them. */
function Requests(props: { requests: Request[]; labels: string[] }) {
  const { requests, labels } = props;
  const wide = () => windowSize().width >= 980;
  const letterWidth = () => (wide() ? 520 : windowSize().width - 24);
  const formWidth = () => (wide() ? 396 : windowSize().width - 24);
  /** The margins of the letter: the wide one is for the pencil. */
  const left = () => (wide() ? 58 : 34);
  const right = () => (wide() ? 34 : 18);

  const current = signal(requests[0]);
  const progress = signal<Record<string, Progress>>(
    Object.fromEntries(requests.map((r) => [r.id, { state: "new", shown: 0, typed: {}, accepted: [] }])),
  );
  const mine = () => progress()[current().id];
  const update = (id: string, change: Partial<Progress>) =>
    progress.set({ ...untracked(progress), [id]: { ...untracked(progress)[id], ...change } });

  const lines = signal<Line[]>([]);
  /** Where the words of every field are, on the desk, and the lines they were found in. */
  const found = signal<{ lines: Line[]; boxes: Box[][][] }>({ lines: [], boxes: [] });
  const letterHeight = signal(400);
  /** The way of each value from its words to its line: 1 is there. */
  const carried: AnimatedValue[] = labels.map(() => createAnimatedValue(1));
  const inputs: { focus(): void }[] = [];

  /** The field pointed at, and the one with the focus. */
  const hovered = signal<number | undefined>(undefined);
  const focused = signal<number | undefined>(undefined);
  const tracing = signal<number | undefined>(undefined);
  /** Whether the line starts at the words or at the value. */
  const fromWords = signal(false);
  const run = createAnimatedValue(1);

  const active = () => {
    const at = hovered() ?? focused() ?? tracing();
    return at !== undefined && at < mine().shown ? at : undefined;
  };
  /** A first line runs; moving on to a neighbour switches at once. */
  const point = (at: number | undefined, words = false) => {
    // Pointing at something does not wait for the reading.
    const now = untracked(mine);
    if (at !== undefined && now.state === "reading" && now.shown > 0) finish(untracked(current).id);
    if (at !== undefined && untracked(active) === undefined && !reduceMotion()) {
      fromWords.set(words);
      run.set(0);
      run.timing(1, { duration: 180, easing: Easing.out(Easing.cubic) });
    }
    hovered.set(at);
  };

  const field = (i: number) => current().fields[i];
  const value = (i: number) => mine().typed[i] ?? (i < mine().shown ? field(i).value : "");
  const edited = (i: number) => mine().typed[i] !== undefined && mine().typed[i] !== field(i).value;
  const open = (i: number) => mine().state === "read" && field(i).check !== undefined && !edited(i) && !mine().accepted.includes(i);
  const unsure = () => labels.map((_, i) => i).filter(open);
  const booked = () => mine().state === "booked";

  /** Whether the button at the foot is the lesser one. */
  const quiet = () => mine().state === "reading" || booked() || unsure().length > 0;

  /** The boxes of a field's words. */
  const boxes = (i: number): Box[][] => (found().lines === lines() ? (found().boxes[i] ?? []) : []);
  /** Finds them, with the canvas's own measure of the text. */
  const locate = (cx: CanvasRenderingContext2D) => {
    cx.font = `${SIZE}px ${FONT}`;
    const measure = (part: string) => cx.measureText(part).width;
    const { text, fields } = current();
    const place = (words: string) =>
      find(words, text, lines(), measure).map((box) => ({ ...box, x: box.x + letterLeft() + left(), y: box.y + TAB + DATE }));
    const next = { lines: lines(), boxes: fields.map((f) => f.from.map(place)) };
    untracked(() => found.set(next));
  };
  const marks = () =>
    labels.flatMap((_, i) =>
      i < mine().shown
        ? boxes(i).map((parts, n) => ({
            i,
            parts,
            words: field(i).from[n],
            twin: current()
              .fields.slice(0, i)
              .some((other) => other.from.includes(field(i).from[n])),
          }))
        : [],
    );

  const letterLeft = () => (wide() ? formWidth() + 44 : 0);
  const formHeight = () => HEAD + ROW * labels.length + FOOT;
  const formTop = () => (wide() ? TAB + 26 : TAB + letterHeight() + 14);
  const deskHeight = () => Math.max(TAB + letterHeight(), formTop() + formHeight());
  /** The ruled line of a field. */
  const ruled = (i: number) => formTop() + HEAD + ROW * (i + 1) - BASE;

  /** What reads each letter. */
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  cleanup(() => timers.forEach((timer) => clearTimeout(timer)));
  let turn = 0;
  /** One letter fails the first time, to show what that looks like. */
  let tried = false;
  /** Everything is in its place. */
  const finish = (id: string) => {
    clearTimeout(timers.get(id));
    update(id, { state: "read", shown: labels.length });
    if (id !== untracked(current).id) return;
    tracing.set(undefined);
    for (const way of carried) way.set(1);
  };
  const read = (id: string) => {
    const mineNow = ++turn;
    update(id, { state: "reading", shown: 0 });
    const failing = id === "sol" && !tried;
    let shown = 0;
    const next = () => {
      const now = untracked(progress)[id];
      if (now.state !== "reading") return;
      if (failing) {
        tried = true;
        update(id, { state: "failed" });
        return;
      }
      shown++;
      // Leaving fills in the rest at once.
      if (mineNow !== turn || reduceMotion() || shown > labels.length) return finish(id);
      update(id, { shown });
      const carries = carry(shown - 1);
      tracing.set(carries ? shown - 1 : undefined);
      timers.set(id, setTimeout(next, carries ? CARRY + 20 : 90));
    };
    timers.set(id, setTimeout(next, failing ? 700 : 260));
  };
  /** Carries a value from its words to its line; false when it has none. */
  const carry = (i: number) => {
    if (!untracked(() => boxes(i))[0]?.length) return false;
    carried[i].set(0);
    carried[i].timing(1, { duration: CARRY, easing: Easing.linear });
    return true;
  };
  const show = (request: Request) => {
    turn++;
    for (const way of carried) way.set(1);
    hovered.set(undefined);
    tracing.set(undefined);
    current.set(request);
    const { state } = untracked(progress)[request.id];
    if (state === "new") read(request.id);
  };
  const accept = (i: number) => update(current().id, { accepted: [...mine().accepted, i] });
  /** On to the next value to look at. */
  const goOn = () => {
    const next = unsure()[0];
    if (next !== undefined) inputs[next]?.focus();
  };

  read(requests[0].id);

  const summary = () => {
    const { state } = mine();
    if (state === "booked") return "Booked. The confirmation is on its way.";
    if (state === "failed") return "This letter could not be read.";
    if (state === "reading" || state === "new") return "Reading the letter";
    const at = active();
    if (at !== undefined && field(at).check && !edited(at)) return field(at).check!;
    if (at !== undefined && edited(at)) return field(at).value ? `The letter gave ${field(at).value}` : "Typed in by you";
    if (at !== undefined && field(at).from.length === 0) return "The letter does not say";
    const count = unsure().length;
    const empty = labels.filter((_, i) => !value(i)).length;
    return (
      [count ? `${count} to check` : "", empty ? `${empty} not in the letter` : ""].filter(Boolean).join(", ") || "Everything is filled in"
    );
  };

  /** The pencil's way from a box of words to the line of its field. It leaves the words
   * downwards and runs between the lines of the letter, so as not to underline others. */
  const route = (cx: CanvasRenderingContext2D, box: Box, i: number) => {
    const y = box.y + box.height - 3;
    const low = y + 5;
    const end = ruled(i);
    const margin = letterLeft() + left() - 8;
    const inner = Math.max(box.x - 14, margin);
    const start = [...straight(box.x + 6, y, box.x, y), ...curve(box.x, y, inner, low), ...straight(inner, low, margin, low)];
    if (wide()) pencil(cx, [...start, ...curve(margin, low, formWidth() - 18, end)]);
    else {
      // Stacked: down the margin of both papers.
      pencil(cx, [
        ...start,
        ...straight(margin, low, 16, low),
        ...corner(16, low, 8, low + 8),
        ...straight(8, low + 8, 8, end - 8),
        ...corner(8, end - 8, 16, end, true),
        ...straight(16, end, VALUE, end),
      ]);
    }
  };

  return (
    <Scroll
      style={{ flex: 1, backgroundColor: DESK }}
      contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center", paddingTop: 20, paddingBottom: 28 }}
    >
      <View style={{ width: wide() ? letterLeft() + letterWidth() : letterWidth(), height: deskHeight() }}>
        {/* The letters lie on each other; their tabs stick out at the top. */}
        <View
          role="group"
          accessibilityLabel="Requests"
          style={{ position: "absolute", left: letterLeft() + (wide() ? 20 : 8), top: 0, height: TAB + 8, flexDirection: "row", gap: 5 }}
        >
          {requests.map((request) => {
            const on = () => current().id === request.id;
            return (
              <Button
                aria-pressed={on()}
                accessibilityLabel={request.sender}
                onPress={() => show(request)}
                class="focus-visible:outline-2 focus-visible:outline-offset-[-3px] focus-visible:outline-[#2a57a5]"
                hoverStyle={{ backgroundColor: on() ? LETTER : "#ece7da" }}
                style={{
                  height: TAB + 8,
                  flexDirection: "row",
                  gap: 7,
                  paddingTop: 8,
                  paddingLeft: 14,
                  paddingRight: 14,
                  borderTopLeftRadius: 5,
                  borderTopRightRadius: 5,
                  backgroundColor: on() ? LETTER : "#e0dbcd",
                }}
              >
                <Text style={{ fontFamily: FONT, fontSize: 14, lineHeight: 19, color: on() ? INK : PRINT }}>{request.short}</Text>
                <If when={progress()[request.id].state === "booked"}>
                  <Text accessibilityLabel="Booked" style={{ fontSize: 14, lineHeight: 19, color: PENCIL }}>✓</Text>
                </If>
              </Button>
            );
          })}
        </View>

        {/* The letter. */}
        <View
          onLayout={(e) => letterHeight.set(Math.ceil(e.bounds.size.height))}
          style={{
            position: "absolute",
            left: letterLeft(),
            top: TAB,
            width: letterWidth(),
            minHeight: wide() ? formHeight() + 26 : 0,
            borderRadius: 2,
            backgroundColor: LETTER,
            boxShadow: SHADOW,
          }}
        >
          {/* Where it was folded for its envelope. */}
          {["33.3%", "66.6%"].map((top) => (
            <View
              style={{
                position: "absolute",
                left: 0,
                right: 0,
                top: top as `${number}%`,
                height: 14,
                backgroundImage:
                  "linear-gradient(180deg, rgba(90,80,50,0) 0%, rgba(90,80,50,0.035) 48%, rgba(255,255,255,0.4) 52%, rgba(255,255,255,0) 100%)",
              }}
            />
          ))}
          <View style={{ height: DATE, paddingLeft: left(), paddingRight: right(), paddingTop: 26 }}>
            <Text style={{ fontFamily: FONT, fontSize: 14, lineHeight: 20, textAlign: "right", color: PRINT }}>{current().received}</Text>
          </View>
          <View style={{ paddingLeft: left(), paddingRight: right(), paddingBottom: 30 }}>
            <Text
              onTextLayout={(e) =>
                lines.set(
                  e.lines.map((l) => ({
                    text: l.text,
                    x: l.bounds.origin.x,
                    y: l.bounds.origin.y,
                    width: l.bounds.size.width,
                    height: l.bounds.size.height,
                  })),
                )
              }
              style={{ fontFamily: FONT, fontSize: SIZE, lineHeight: LEADING, color: INK, userSelect: "text" }}
            >
              {current().text}
            </Text>
          </View>
        </View>

        {/* The form. */}
        <View
          style={{
            position: "absolute",
            left: 0,
            top: formTop(),
            width: formWidth(),
            height: formHeight(),
            borderRadius: 2,
            backgroundColor: FORM,
            boxShadow: SHADOW,
          }}
        >
          <View style={{ height: HEAD, marginLeft: 34, marginRight: 18, paddingTop: 20 }}>
            <Text role="header" style={{ fontSize: 17, lineHeight: 22, fontWeight: 700, color: INK }}>
              Booking form
            </Text>
            <Text accessibilityLiveRegion="polite" style={{ marginTop: 2, fontSize: 13, lineHeight: 18, color: PRINT, numberOfLines: 1 }}>
              {summary()}
            </Text>
            <View
              style={{
                position: "absolute",
                left: 0,
                right: 0,
                bottom: 8,
                height: 4,
                borderTopWidth: 2,
                borderBottomWidth: 1,
                borderColor: PRINT,
              }}
            />
          </View>
          {labels.map((label, i) => (
            <View
              testID={`row-${i}`}
              onMouseEnter={() => point(i)}
              onMouseLeave={() => point(undefined)}
              style={{ height: ROW, flexDirection: "row", alignItems: "flex-end", paddingLeft: 34, paddingRight: 18, paddingBottom: BASE }}
            >
              <View style={{ position: "absolute", left: VALUE, right: 18, bottom: BASE - 1, height: 1, backgroundColor: RULE }} />
              <Text style={{ width: VALUE - 34, paddingBottom: 3, fontSize: 13, lineHeight: 18, color: active() === i ? PENCIL : PRINT }}>
                {label}
              </Text>
              <View
                style={{
                  flex: 1,
                  minWidth: 0,
                  opacity: carried[i].interpolate({ inputRange: [0, 0.94, 0.96, 1], outputRange: [0, 0, 1, 1] }),
                }}
              >
                <Input
                  ref={(input) => (inputs[i] = input)}
                  accessibilityLabel={open(i) ? `${label}, to check: ${field(i).check}` : label}
                  value={value(i)}
                  readonly={booked()}
                  placeholder={i < mine().shown ? "Not in the letter" : ""}
                  submitBehavior="submit"
                  autoCorrect={false}
                  onChange={({ value: text }) => update(current().id, { typed: { ...mine().typed, [i]: text } })}
                  onSubmit={() => {
                    if (open(i)) accept(i);
                    goOn();
                  }}
                  onFocus={() => {
                    point(i);
                    hovered.set(undefined);
                    focused.set(i);
                  }}
                  onBlur={() => {
                    if (focused() === i) focused.set(undefined);
                  }}
                  style={{
                    height: 30,
                    fontFamily: FONT,
                    fontSize: 15,
                    color: focused() === i ? INK : "transparent",
                    placeholderColor: PRINT,
                    caretColor: PENCIL,
                    backgroundColor: "transparent",
                  }}
                />
                {/* An input cuts a long value off; until it is edited, this shows it with an ellipsis. */}
                <If when={focused() !== i}>
                  <Text
                    accessibilityElementsHidden
                    style={{
                      position: "absolute",
                      left: 0,
                      right: 0,
                      top: 0,
                      pointerEvents: "none",
                      fontFamily: FONT,
                      fontSize: 15,
                      lineHeight: 30,
                      color: INK,
                      numberOfLines: 1,
                    }}
                  >
                    {value(i)}
                  </Text>
                </If>
              </View>
              <If when={open(i) || (edited(i) && !booked() && field(i).value !== "")}>
                <Button
                  accessibilityLabel={open(i) ? `Accept ${label}` : `Restore ${label}`}
                  onPress={() => {
                    if (open(i)) accept(i);
                    else {
                      const { [i]: _, ...typed } = mine().typed;
                      update(current().id, { typed });
                    }
                    inputs[i]?.focus();
                  }}
                  hitSlop={platform.desktop ? 0 : 9}
                  class={FOCUS}
                  hoverStyle={{ backgroundColor: WASH }}
                  activeStyle={{ scale: 0.97 }}
                  style={{
                    height: 26,
                    marginLeft: 8,
                    marginBottom: 5,
                    justifyContent: "center",
                    paddingLeft: 9,
                    paddingRight: 9,
                    borderRadius: 5,
                    borderWidth: 1,
                    borderColor: open(i) ? PENCIL : RULE,
                  }}
                >
                  <Text style={{ fontSize: 13, lineHeight: 17, fontWeight: 600, color: open(i) ? PENCIL : INK }}>
                    {open(i) ? "Accept" : "Restore"}
                  </Text>
                </Button>
              </If>
            </View>
          ))}
          <View
            style={{
              height: FOOT,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "flex-end",
              paddingRight: 18,
              paddingLeft: 34,
            }}
          >
            <If when={booked()}>
              <View
                accessibilityElementsHidden
                style={{
                  marginRight: "auto",
                  paddingLeft: 10,
                  paddingRight: 10,
                  borderWidth: 2,
                  borderColor: PENCIL,
                  borderRadius: 4,
                  transform: [{ rotate: "-5deg" }],
                }}
              >
                <Text style={{ fontFamily: FONT, fontSize: 18, lineHeight: 30, fontWeight: 700, letterSpacing: 2, color: PENCIL }}>
                  BOOKED
                </Text>
              </View>
            </If>
            <Button
              disabled={mine().state === "reading" || mine().state === "new"}
              onPress={() => {
                const { state } = mine();
                if (state === "failed") read(current().id);
                else if (state === "booked") update(current().id, { state: "read" });
                else if (unsure().length) goOn();
                else update(current().id, { state: "booked" });
              }}
              class={FOCUS}
              hoverStyle={{ backgroundColor: quiet() ? "#e9e4d6" : "#47433b" }}
              activeStyle={{ scale: 0.97 }}
              style={{
                height: 40,
                justifyContent: "center",
                paddingLeft: 18,
                paddingRight: 18,
                borderRadius: 6,
                borderWidth: 1,
                borderColor: mine().state === "reading" ? RULE : INK,
                backgroundColor: quiet() ? FORM : INK,
              }}
            >
              <Text
                style={{
                  fontSize: 14,
                  lineHeight: 19,
                  fontWeight: 600,
                  color: mine().state === "reading" ? PRINT : quiet() ? INK : LETTER,
                }}
              >
                {mine().state === "failed"
                  ? "Try again"
                  : booked()
                    ? "Undo"
                    : unsure().length
                      ? unsure().length === 1
                        ? "Check 1 value"
                        : `Check ${unsure().length} values`
                      : "Confirm booking"}
              </Text>
            </Button>
          </View>
        </View>

        <Canvas style={{ position: "absolute", width: 1, height: 1, pointerEvents: "none" }} draw={locate} />
        {/* What stays marked: the words that were used, and what to check, in both margins. */}
        <Canvas
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            width: letterLeft() + letterWidth(),
            height: deskHeight(),
            pointerEvents: "none",
          }}
          draw={(cx) => {
            cx.lineCap = "round";
            cx.lineJoin = "round";
            marks().forEach(({ i, parts, twin }) =>
              parts.forEach((box) => {
                if (active() === i) {
                  cx.fillStyle = WASH;
                  cx.fillRect(box.x - 2, box.y + 3, box.width + 4, box.height - 5);
                }
                if (twin) return;
                cx.lineWidth = 1;
                cx.strokeStyle = FAINT;
                pencil(cx, straight(box.x, box.y + box.height - 3, box.x + box.width, box.y + box.height - 3));
              }),
            );
            cx.lineWidth = 1.7;
            cx.strokeStyle = PENCIL;
            cx.fillStyle = PENCIL;
            const ask = (x: number, y: number) => {
              cx.beginPath();
              cx.moveTo(x - 3.6, y - 4);
              cx.bezierCurveTo(x - 3.4, y - 9, x + 4.2, y - 8.6, x + 3.6, y - 3.6);
              cx.bezierCurveTo(x + 3.2, y - 0.6, x, y - 0.4, x - 0.1, y + 3);
              cx.stroke();
              cx.beginPath();
              cx.arc(x - 0.2, y + 6.8, 1.15, 0, Math.PI * 2);
              cx.fill();
            };
            labels.forEach((_, i) => {
              if (open(i)) ask(18, ruled(i) - 12);
              else if (mine().accepted.includes(i) && !edited(i)) {
                cx.beginPath();
                cx.moveTo(13, ruled(i) - 12);
                cx.lineTo(16.5, ruled(i) - 8);
                cx.lineTo(23.5, ruled(i) - 18);
                cx.stroke();
              }
            });
            // Beside the letter, a stroke along every line with words to check.
            marks().forEach(({ i, parts }) => {
              if (!open(i)) return;
              parts.forEach((box) => {
                const x = letterLeft() + left() - (wide() ? 16 : 11);
                cx.beginPath();
                cx.moveTo(x + 0.6, box.y + 5);
                cx.quadraticCurveTo(x - 0.8, box.y + box.height / 2, x, box.y + box.height - 3);
                cx.stroke();
              });
            });
          }}
        />
        {/* The pencil, from the words pointed at to the value, or back. */}
        <Canvas
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            width: letterLeft() + letterWidth(),
            height: deskHeight(),
            pointerEvents: "none",
          }}
          draw={(cx) => {
            const i = hovered() ?? focused();
            if (i === undefined || active() !== i) return;
            cx.lineCap = "round";
            cx.strokeStyle = PENCIL;
            const used = boxes(i).filter((parts) => parts.length > 0);
            /** Firm under the value and its words; the way between them is thin. */
            const under = (x: number, y: number, width: number) => {
              cx.lineWidth = 2;
              pencil(cx, straight(x, y, x + width, y));
            };
            const value = () => under(VALUE, ruled(i), formWidth() - 18 - VALUE);
            if (used.length === 0) return value();
            // It is uncovered from the end pointed at.
            const width = letterLeft() + letterWidth();
            const across = wide() ? width : deskHeight();
            const covered = run.interpolate({ inputRange: [0, 1], outputRange: [across, 0] });
            const shown = run.interpolate({ inputRange: [0, 1], outputRange: [-across, 0] });
            cx.beginPath();
            if (wide()) cx.rect(fromWords() ? covered : shown, 0, across, deskHeight());
            else cx.rect(0, fromWords() ? shown : covered, width, across);
            cx.clip();
            value();
            used.forEach((parts) => {
              parts.forEach((box) => under(box.x, box.y + box.height - 3, box.width));
              cx.lineWidth = 1;
              route(cx, parts[parts.length - 1], i);
            });
          }}
        />

        {/* The words answer to the pointer and the keyboard. */}
        <Each of={marks()}>
          {(mark) => (
            <If when={!mark().twin && mark().parts.length > 0}>
              <Button
                accessibilityLabel={`${mark().words}, used for ${labels[mark().i]}`}
                onMouseEnter={() => point(mark().i, true)}
                onMouseLeave={() => point(undefined)}
                onFocusIn={() => point(mark().i, true)}
                onFocusOut={() => point(undefined)}
                onPress={() => inputs[mark().i]?.focus()}
                class={FOCUS}
                style={{
                  position: "absolute",
                  left: (mark().parts[0]?.x ?? 0) - 3,
                  top: (mark().parts[0]?.y ?? 0) + 2,
                  width: (mark().parts[0]?.width ?? 0) + 6,
                  height: LEADING - 3,
                  borderRadius: 3,
                  cursor: "pointer",
                }}
              />
              <Each of={mark().parts.slice(1)}>
                {(box) => (
                  <View
                    onMouseEnter={() => point(mark().i, true)}
                    onMouseLeave={() => point(undefined)}
                    style={{ position: "absolute", left: box().x - 3, top: box().y + 2, width: box().width + 6, height: LEADING - 3 }}
                  />
                )}
              </Each>
            </If>
          )}
        </Each>

        {/* The slips that carry the values over: up from the words, across, down on the line. */}
        {labels.map((_, i) => {
          const from = () => boxes(i)[0]?.[0];
          const way = carried[i];
          const across = way.interpolate({ inputRange: [0, 0.14, 0.86, 1], outputRange: [0, 0, 1, 1], easing: Easing.inOut(Easing.cubic) });
          const height = way.interpolate({ inputRange: [0, 0.2, 0.72, 0.97, 1], outputRange: [0, 1, 1, 0, 0] });
          return (
            <If when={mine().state === "reading" && i === mine().shown - 1 && from() !== undefined}>
              <View
                accessibilityElementsHidden
                style={{
                  position: "absolute",
                  left: 0,
                  top: 0,
                  height: 26,
                  pointerEvents: "none",
                  opacity: way.interpolate({ inputRange: [0, 0.08, 0.97, 1], outputRange: [0, 1, 1, 0] }),
                  transform: [
                    { translateX: across.interpolate({ inputRange: [0, 1], outputRange: [(from()?.x ?? 0) - 6, VALUE - 6] }) },
                    { translateY: across.interpolate({ inputRange: [0, 1], outputRange: [from()?.y ?? 0, ruled(i) - 28] }) },
                    { translateY: height.interpolate({ inputRange: [0, 1], outputRange: [0, -3] }) },
                  ],
                }}
              >
                <View
                  style={{
                    position: "absolute",
                    left: 0,
                    right: 0,
                    top: 0,
                    bottom: 0,
                    borderRadius: 2,
                    boxShadow: "0 5px 9px rgba(0,0,0,0.2)",
                    opacity: height,
                  }}
                />
                <View
                  style={{
                    maxWidth: formWidth() - VALUE - 6,
                    height: 26,
                    paddingLeft: 6,
                    paddingRight: 6,
                    borderRadius: 2,
                    backgroundColor: LETTER,
                  }}
                >
                  <Text style={{ fontFamily: FONT, fontSize: 15, lineHeight: 26, color: INK, numberOfLines: 1 }}>{field(i).value}</Text>
                </View>
              </View>
            </If>
          );
        })}
      </View>
    </Scroll>
  );
}

setColorScheme("light");
mount(() => <Requests requests={REQUESTS} labels={LABELS} />);
