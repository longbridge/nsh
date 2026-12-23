// Inspired by Source map component by Flo: https://www.inspora.design/posts/source-map-component
//
// Booking requests come in as letters; the sheet beside them is filled in from
// the text. Point at a value, or move the focus to it, and a line runs to the
// words it came from; point at the words and it runs the other way. A value
// that was worked out rather than read says so, and is one press or the Return
// key from being accepted. Everything can be typed over.
//
// What to take: `Requests` takes the letters and the labels of the fields.
// `find` gives the boxes of some words in a laid-out text, over all their
// lines.
import {
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  colorScheme,
  createAnimatedValue,
  Easing,
  mount,
  reduceMotion,
  Scroll,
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

const LIGHT = {
  page: "#f3f2ef",
  paper: "#ffffff",
  ink: "#26242a",
  soft: "#69656f",
  line: "#e8e6e1",
  link: "#c9c5bd",
  mark: "#f0eee8",
  accent: "#8f3563",
  tint: "#f4dfe9",
  row: "#faf5f8",
  warn: "#7d5100",
  warnTint: "#f8ecd0",
  strong: "#2b2730",
  onStrong: "#ffffff",
};
const DARK: typeof LIGHT = {
  page: "#161518",
  paper: "#201f23",
  ink: "#eceaef",
  soft: "#a29eaa",
  line: "#323037",
  link: "#514e58",
  mark: "#2e2c33",
  accent: "#ee9cc3",
  tint: "#4d2a3c",
  row: "#29252b",
  warn: "#efc570",
  warnTint: "#3b301a",
  strong: "#eceaef",
  onStrong: "#201f23",
};
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-[#8f3563] dark:focus-visible:outline-[#ee9cc3]";

const SIZE = 15;
const LEADING = 25;
const FONT = "system-ui";
const HEAD = 62;
const ROW = 48;
const FOOT = 64;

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

/** Letters and the sheet read from them. `labels` name the fields, in the order each request has them. */
function Requests(props: { requests: Request[]; labels: string[] }) {
  const { requests, labels } = props;
  const c = () => (colorScheme() === "dark" ? DARK : LIGHT);
  const wide = () => windowSize().width >= 900;
  const letterWidth = () => (wide() ? 440 : windowSize().width - 24);
  const sheetWidth = () => (wide() ? 404 : windowSize().width - 24);
  const pad = () => (wide() ? 28 : 24);

  const current = signal(requests[0]);
  const progress = signal<Record<string, Progress>>(
    Object.fromEntries(requests.map((r) => [r.id, { state: "new", shown: 0, typed: {}, accepted: [] }])),
  );
  const mine = () => progress()[current().id];
  const update = (id: string, change: Partial<Progress>) =>
    progress.set({ ...untracked(progress), [id]: { ...untracked(progress)[id], ...change } });

  const lines = signal<Line[]>([]);
  /** Where the words of every field are, in the board's points, and the lines they were found in. */
  const found = signal<{ lines: Line[]; boxes: Box[][][] }>({ lines: [], boxes: [] });
  const letterHeight = signal(400);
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
  const left = () => labels.map((_, i) => i).filter(open);
  const booked = () => mine().state === "booked";

  /** The boxes of a field's words. */
  const boxes = (i: number): Box[][] => (found().lines === lines() ? (found().boxes[i] ?? []) : []);
  /** Finds them, with the canvas's own measure of the text. */
  const locate = (cx: CanvasRenderingContext2D) => {
    cx.font = `${SIZE}px ${FONT}`;
    const measure = (part: string) => cx.measureText(part).width;
    const { text, fields } = current();
    const place = (words: string) => find(words, text, lines(), measure).map((box) => ({ ...box, x: box.x + pad(), y: box.y + HEAD }));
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

  const boardHeight = () => (wide() ? Math.max(letterHeight(), HEAD + ROW * 8 + FOOT) : letterHeight() + 12 + HEAD + ROW * 8 + FOOT);
  const sheetLeft = () => (wide() ? letterWidth() + 88 : 0);
  const sheetTop = () => (wide() ? 0 : letterHeight() + 12);
  const rowMiddle = (i: number) => sheetTop() + HEAD + ROW * i + ROW / 2;

  /** What reads each letter. */
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  cleanup(() => timers.forEach((timer) => clearTimeout(timer)));
  let turn = 0;
  /** One letter fails the first time, to show what that looks like. */
  let tried = false;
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
      // Leaving, or pointing at something, fills in the rest at once.
      const rest = mineNow !== turn || untracked(hovered) !== undefined || untracked(focused) !== undefined || reduceMotion();
      const done = rest || shown > labels.length;
      update(id, done ? { state: "read", shown: labels.length } : { shown });
      if (mineNow === turn) {
        tracing.set(done || current().fields[shown - 1].from.length === 0 ? undefined : shown - 1);
      }
      if (!done) timers.set(id, setTimeout(next, 90));
    };
    timers.set(id, setTimeout(next, failing ? 700 : 260));
  };
  const show = (request: Request) => {
    turn++;
    hovered.set(undefined);
    tracing.set(undefined);
    current.set(request);
    const { state } = untracked(progress)[request.id];
    if (state === "new") read(request.id);
  };
  const accept = (i: number) => update(current().id, { accepted: [...mine().accepted, i] });
  /** On to the next value to look at. */
  const goOn = () => {
    const next = left()[0];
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
    const count = left().length;
    const empty = labels.filter((_, i) => !value(i)).length;
    return (
      [count ? `${count} to check` : "", empty ? `${empty} not in the letter` : ""].filter(Boolean).join(", ") || "Everything is filled in"
    );
  };

  /** The way from a box of words to its field. */
  const route = (cx: CanvasRenderingContext2D, box: Box, i: number, whole: boolean) => {
    const y = box.y + box.height - 1;
    const end = rowMiddle(i);
    cx.beginPath();
    if (wide()) {
      const edge = letterWidth();
      const to = sheetLeft() - 5;
      if (whole) {
        cx.moveTo(box.x, y);
        cx.lineTo(edge, y);
      } else cx.moveTo(edge + 4, y);
      cx.bezierCurveTo(edge + 44, y, to - 44, end, to, end);
    } else {
      // Stacked: down the margin of both cards.
      cx.moveTo(box.x + box.width, y);
      cx.lineTo(19, y);
      cx.quadraticCurveTo(11, y, 11, y + 8);
      cx.lineTo(11, end - 8);
      cx.quadraticCurveTo(11, end, 18, end);
    }
    cx.stroke();
  };

  return (
    <Scroll
      style={{ flex: 1, backgroundColor: c().page }}
      contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center", paddingTop: 20, paddingBottom: 20 }}
    >
      <View style={{ width: wide() ? sheetLeft() + sheetWidth() : letterWidth() }}>
        <View role="group" accessibilityLabel="Requests" style={{ flexDirection: "row", gap: 4, marginBottom: 12 }}>
          {requests.map((request) => {
            const on = () => current().id === request.id;
            return (
              <Button
                aria-pressed={on()}
                accessibilityLabel={request.sender}
                onPress={() => show(request)}
                class={FOCUS}
                hoverStyle={{ backgroundColor: on() ? c().paper : c().line }}
                activeStyle={{ scale: 0.97 }}
                style={{
                  height: 36,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 7,
                  paddingLeft: 13,
                  paddingRight: 13,
                  borderRadius: 10,
                  backgroundColor: on() ? c().paper : "transparent",
                }}
              >
                <Text style={{ fontSize: 14, lineHeight: 19, fontWeight: on() ? 600 : 500, color: on() ? c().ink : c().soft }}>
                  {request.short}
                </Text>
                <If when={progress()[request.id].state === "booked"}>
                  <Text accessibilityLabel="Booked" style={{ fontSize: 12.5, lineHeight: 17, color: c().accent }}>Booked</Text>
                </If>
              </Button>
            );
          })}
        </View>

        <View style={{ height: boardHeight() }}>
          {/* The letter. */}
          <View
            onLayout={(e) => letterHeight.set(Math.ceil(e.bounds.size.height))}
            style={{
              position: "absolute",
              left: 0,
              top: 0,
              width: letterWidth(),
              minHeight: wide() ? HEAD + ROW * 8 + FOOT : 0,
              borderRadius: 14,
              backgroundColor: c().paper,
            }}
          >
            <View style={{ height: HEAD, paddingLeft: pad(), paddingRight: pad(), paddingTop: 14 }}>
              <Text style={{ fontSize: 14, lineHeight: 19, fontWeight: 600, color: c().ink, numberOfLines: 1 }}>{current().sender}</Text>
              <Text style={{ fontSize: 12.5, lineHeight: 17, color: c().soft }}>{current().received}</Text>
            </View>
            <View style={{ paddingLeft: pad(), paddingRight: pad(), paddingBottom: 22 }}>
              <View style={{ position: "absolute", left: 0, top: -HEAD }}>
                <Each of={marks()}>
                  {(mark) => (
                    <Each of={mark().parts}>
                      {(box) => (
                        <View
                          style={{
                            position: "absolute",
                            left: box().x - 3,
                            top: box().y + 2,
                            width: box().width + 6,
                            height: box().height - 4,
                            borderRadius: 5,
                            backgroundColor: active() === mark().i ? c().tint : mark().twin ? "transparent" : c().mark,
                            transitionProperty: "backgroundColor",
                            transitionDuration: 120,
                          }}
                        />
                      )}
                    </Each>
                  )}
                </Each>
              </View>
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
                style={{ fontSize: SIZE, lineHeight: LEADING, color: c().ink, userSelect: "text" }}
              >
                {current().text}
              </Text>
            </View>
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
                      height: LEADING - 4,
                      borderRadius: 5,
                      cursor: "pointer",
                    }}
                  />
                  <Each of={mark().parts.slice(1)}>
                    {(box) => (
                      <View
                        onMouseEnter={() => point(mark().i, true)}
                        onMouseLeave={() => point(undefined)}
                        style={{ position: "absolute", left: box().x - 3, top: box().y + 2, width: box().width + 6, height: LEADING - 4 }}
                      />
                    )}
                  </Each>
                </If>
              )}
            </Each>
          </View>

          {/* The sheet. */}
          <View
            style={{
              position: "absolute",
              left: sheetLeft(),
              top: sheetTop(),
              width: sheetWidth(),
              height: HEAD + ROW * 8 + FOOT,
              borderRadius: 14,
              backgroundColor: c().paper,
            }}
          >
            <View style={{ height: HEAD, paddingLeft: pad(), paddingRight: 16, paddingTop: 14 }}>
              <Text role="header" style={{ fontSize: 14, lineHeight: 19, fontWeight: 600, color: c().ink }}>
                Booking sheet
              </Text>
              <Text accessibilityLiveRegion="polite" style={{ fontSize: 12.5, lineHeight: 17, color: c().soft, numberOfLines: 1 }}>
                {summary()}
              </Text>
            </View>
            {labels.map((label, i) => (
              <View
                testID={`row-${i}`}
                onMouseEnter={() => point(i)}
                onMouseLeave={() => point(undefined)}
                style={{
                  height: ROW,
                  flexDirection: "row",
                  alignItems: "center",
                  paddingLeft: pad(),
                  paddingRight: 12,
                  borderTopWidth: 1,
                  borderTopColor: c().line,
                  backgroundColor: active() === i ? c().row : "transparent",
                }}
              >
                <Text style={{ width: 66, fontSize: 13, lineHeight: 18, color: active() === i ? c().accent : c().soft }}>{label}</Text>
                <Input
                  ref={(input) => (inputs[i] = input)}
                  accessibilityLabel={open(i) ? `${label}, to check: ${field(i).check}` : label}
                  value={value(i)}
                  readonly={booked()}
                  placeholder={i < mine().shown ? "Not in the letter" : ""}
                  submitBehavior="submit"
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
                    flex: 1,
                    minWidth: 0,
                    height: ROW - 1,
                    fontSize: 15,
                    color: c().ink,
                    placeholderColor: c().soft,
                    caretColor: c().accent,
                    backgroundColor: "transparent",
                  }}
                />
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
                    class={FOCUS}
                    activeStyle={{ scale: 0.97 }}
                    style={{
                      height: 28,
                      marginLeft: 8,
                      justifyContent: "center",
                      paddingLeft: 10,
                      paddingRight: 10,
                      borderRadius: 8,
                      backgroundColor: open(i) ? c().warnTint : c().mark,
                    }}
                  >
                    <Text style={{ fontSize: 12.5, lineHeight: 17, fontWeight: 600, color: open(i) ? c().warn : c().ink }}>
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
                paddingRight: 12,
                borderTopWidth: 1,
                borderTopColor: c().line,
              }}
            >
              <Button
                disabled={mine().state === "reading" || mine().state === "new"}
                onPress={() => {
                  const { state } = mine();
                  if (state === "failed") read(current().id);
                  else if (state === "booked") update(current().id, { state: "read" });
                  else if (left().length) goOn();
                  else update(current().id, { state: "booked" });
                }}
                class={FOCUS}
                activeStyle={{ scale: 0.97 }}
                style={{
                  height: 40,
                  justifyContent: "center",
                  paddingLeft: 18,
                  paddingRight: 18,
                  borderRadius: 11,
                  backgroundColor: booked() || left().length ? c().mark : c().strong,
                  opacity: mine().state === "reading" ? 0.5 : 1,
                }}
              >
                <Text style={{ fontSize: 14, lineHeight: 19, fontWeight: 600, color: booked() || left().length ? c().ink : c().onStrong }}>
                  {mine().state === "failed"
                    ? "Try again"
                    : booked()
                      ? "Undo"
                      : left().length
                        ? left().length === 1
                          ? "Check 1 value"
                          : `Check ${left().length} values`
                        : "Confirm booking"}
                </Text>
              </Button>
            </View>
          </View>

          <Canvas style={{ position: "absolute", width: 1, height: 1, pointerEvents: "none" }} draw={locate} />
          {/* The lines: all of them quietly in the gap, the active one from word to value. */}
          <Canvas
            style={{
              position: "absolute",
              left: 0,
              top: 0,
              width: sheetLeft() + sheetWidth(),
              height: boardHeight(),
              pointerEvents: "none",
            }}
            draw={(cx) => {
              if (!wide()) return;
              cx.lineWidth = 1;
              cx.strokeStyle = c().link;
              labels.forEach((_, i) => {
                if (i >= mine().shown || edited(i) || active() === i) return;
                boxes(i).forEach((parts) => parts.length && route(cx, parts[parts.length - 1], i, false));
              });
            }}
          />
          <Canvas
            style={{
              position: "absolute",
              left: 0,
              top: 0,
              width: sheetLeft() + sheetWidth(),
              height: boardHeight(),
              pointerEvents: "none",
            }}
            draw={(cx) => {
              const i = active();
              if (i === undefined) return;
              const found = boxes(i).filter((parts) => parts.length > 0);
              if (found.length === 0) return;
              // It is uncovered from the end pointed at.
              const across = wide() ? sheetLeft() : boardHeight();
              const covered = run.interpolate({ inputRange: [0, 1], outputRange: [across, 0] });
              cx.beginPath();
              if (wide())
                cx.rect(
                  fromWords() ? run.interpolate({ inputRange: [0, 1], outputRange: [-across, 0] }) : covered,
                  0,
                  across,
                  boardHeight(),
                );
              else
                cx.rect(
                  0,
                  fromWords() ? run.interpolate({ inputRange: [0, 1], outputRange: [-across, 0] }) : covered,
                  letterWidth(),
                  across,
                );
              cx.clip();
              cx.lineWidth = 1.5;
              cx.strokeStyle = c().accent;
              cx.fillStyle = c().accent;
              found.forEach((parts) => {
                parts.slice(0, -1).forEach((box) => {
                  cx.beginPath();
                  cx.moveTo(box.x, box.y + box.height - 1);
                  cx.lineTo(box.x + box.width, box.y + box.height - 1);
                  cx.stroke();
                });
                route(cx, parts[parts.length - 1], i, true);
              });
              cx.beginPath();
              cx.arc(wide() ? sheetLeft() - 3 : 19, rowMiddle(i), 3, 0, Math.PI * 2);
              cx.fill();
            }}
          />
        </View>
      </View>
    </Scroll>
  );
}

mount(() => <Requests requests={REQUESTS} labels={LABELS} />);
