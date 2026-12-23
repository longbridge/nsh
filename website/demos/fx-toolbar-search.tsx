// Inspired by AI toolbar that turns into search by Sebastiano Guerriero: https://kitesmotion.com/a/ai-toolbar-that-turns-into-search-593687
//
// Finding a word in an agreement. The bar of tools opens into the search field, and
// the button that was pressed becomes the one for the next match, under the same
// finger, so that pressing on goes from match to match.
//
// What to take: `search` and `pieces`, which find and mark the matches; `BarButton`
// and `Face`, which hold the bar's contents in each mode; and from `App` the bar
// itself with `change`, `find`, `close` and `step`.

import {
  announce,
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  computed,
  type JSX,
  keymap,
  LayoutAnimation,
  mount,
  reduceMotion,
  Scroll,
  setColorScheme,
  signal,
  Text,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button, Input } from "nsh/base";

const INK = "#1d2422";
const MUTED = "#5d6865";
const BAR = "#1b2b28";
const ON_BAR = "#f1f6f4";
const QUIET = "#a9bab5";
const FOUND = "#ffe89a";
const CURRENT = "#ffb84d";
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-[-3px] focus-visible:outline-[#ffb84d]";

// The document.

interface Clause {
  title: string;
  lines: string[];
}

const TITLE = "Tenancy agreement";
const CLAUSES: Clause[] = [
  { title: "The home", lines: ["The home is the second floor flat at 14 Tolk Lane, with its cellar room and one place in the bicycle shed.", "The furniture listed in the inventory belongs to the landlord. The tenant may move it, but not take it out of the home."] },
  { title: "Rent", lines: ["The rent is $1,240 a month. It is due on the first working day of each month.", "Heating and water are paid in advance with the rent, at $110 a month, and settled once a year against the meters.", "If the rent is more than ten days late, the landlord may charge $25 for each reminder."] },
  { title: "Deposit", lines: ["The deposit is two months' rent. The landlord keeps it in a separate account, apart from their own money.", "The landlord returns the deposit within six weeks of the end of the tenancy, less the cost of any damage they have shown in writing."] },
  { title: "Term and notice", lines: ["The tenancy begins on 1 March and has no fixed end.", "The tenant may give notice at any time. The notice period is one month, counted from the end of the month.", "The landlord may give notice only for the reasons the law allows. Their notice period is three months, and six months after five years of tenancy.", "Notice is given in writing. A message sent by email counts once the other side has confirmed it."] },
  { title: "Repairs", lines: ["The landlord keeps the building, the heating, the pipes and the windows in good repair.", "The tenant reports damage as soon as they notice it. Small repairs up to $60 each, and no more than $180 a year, are paid by the tenant.", "If heating or water fails, the landlord sees to it within one working day."] },
  { title: "Pets and guests", lines: ["Small animals are welcome. For a dog the tenant asks the landlord first, who may refuse only with a good reason.", "Guests may stay for up to eight weeks. Letting the home to others, in whole or in part, needs the landlord's consent in writing."] },
  { title: "Access", lines: ["The landlord may enter the home to read the meters, to carry out repairs, or to show it to the next tenant.", "They give at least two days' notice, and come between nine in the morning and seven in the evening."] },
  { title: "Moving out", lines: ["The tenant leaves the home swept clean and returns every key.", "Marks of ordinary use need no repair. Holes in the walls are filled and painted over.", "Both sides walk through the home together and sign a record of its state. The deposit is settled from that record."] },
];

/** Every paragraph in a row, with the clause it belongs to. */
const PARAGRAPHS = CLAUSES.flatMap((clause, at) => [
  { text: `${at + 1}. ${clause.title}`, clause: at, title: true },
  ...clause.lines.map((text) => ({ text, clause: at, title: false })),
]);

interface Match {
  paragraph: number;
  from: number;
}

function search(query: string): Match[] {
  const wanted = query.trim().toLowerCase();
  if (!wanted) return [];
  return PARAGRAPHS.flatMap(({ text }, paragraph) => {
    const found: Match[] = [];
    const low = text.toLowerCase();
    for (let from = low.indexOf(wanted); from >= 0; from = low.indexOf(wanted, from + wanted.length)) found.push({ paragraph, from });
    return found;
  });
}

/** A paragraph cut at its matches. */
function pieces(text: string, matches: Match[], length: number, current: Match | undefined) {
  const cut: { text: string; mark: "none" | "found" | "current" }[] = [];
  let at = 0;
  for (const match of matches) {
    if (match.from > at) cut.push({ text: text.slice(at, match.from), mark: "none" });
    cut.push({ text: text.slice(match.from, match.from + length), mark: match === current ? "current" : "found" });
    at = match.from + length;
  }
  if (at < text.length) cut.push({ text: text.slice(at), mark: "none" });
  return cut;
}

// The bar. Its right end never moves: what was pressed to search becomes the
// button that goes to the next match, under the same finger.

type Mode = "tools" | "find" | "contents";

const HEIGHT = 48;
const TOOLS = 4 * 44 + 12;

/** A line through points, in a box of 20. */
const line = (cx: CanvasRenderingContext2D, points: number[]) => {
  cx.beginPath();
  cx.moveTo(points[0], points[1]);
  for (let i = 2; i < points.length; i += 2) cx.lineTo(points[i], points[i + 1]);
  cx.stroke();
};
const GLYPHS = {
  "arrow-up": (cx: CanvasRenderingContext2D) => {
    line(cx, [10, 16, 10, 4]);
    line(cx, [5, 9, 10, 4, 15, 9]);
  },
  "arrow-down": (cx: CanvasRenderingContext2D) => {
    line(cx, [10, 4, 10, 16]);
    line(cx, [5, 11, 10, 16, 15, 11]);
  },
  close: (cx: CanvasRenderingContext2D) => {
    line(cx, [5.5, 5.5, 14.5, 14.5]);
    line(cx, [14.5, 5.5, 5.5, 14.5]);
  },
  lists: (cx: CanvasRenderingContext2D) => {
    for (const y of [5, 10, 15]) {
      cx.beginPath();
      cx.arc(4.5, y, 1.1, 0, Math.PI * 2);
      cx.fill();
      line(cx, [8, y, 17, y]);
    }
  },
  minus: (cx: CanvasRenderingContext2D) => line(cx, [4, 10, 16, 10]),
  plus: (cx: CanvasRenderingContext2D) => {
    line(cx, [10, 4, 10, 16]);
    line(cx, [4, 10, 16, 10]);
  },
  search: (cx: CanvasRenderingContext2D) => {
    cx.beginPath();
    cx.arc(8.5, 8.5, 5, 0, Math.PI * 2);
    cx.stroke();
    line(cx, [12.3, 12.3, 16.5, 16.5]);
  },
};
type IconName = keyof typeof GLYPHS;
function Icon(props: { name: IconName; size: number; tint: string }) {
  return (
    <Canvas
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.strokeStyle = props.tint;
        cx.fillStyle = props.tint;
        cx.lineWidth = 1.8;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        GLYPHS[props.name](cx);
      }}
    />
  );
}

function BarButton(props: {
  icon: IconName;
  label: string;
  disabled?: boolean;
  onPress: () => void;
  ref?: (it: { focus(): void }) => void;
  children?: JSX.Element;
}) {
  return (
    <Button
      ref={(it) => props.ref?.(it)}
      disabled={props.disabled}
      onPress={props.onPress}
      accessibilityLabel={props.label}
      class={`items-center justify-center rounded-full hover:bg-white/12 active:bg-white/20 ${FOCUS}`}
      style={{ width: 44, height: 40, cursor: props.disabled ? "default" : "pointer" }}
    >
      {props.children ?? <Icon name={props.icon} size={19} tint={props.disabled ? "#71847e" : ON_BAR} />}
    </Button>
  );
}

/** What the bar holds in one of its modes; the other modes are out of reach. */
function Face(props: { on: boolean; children: JSX.Element }) {
  return (
    <View
      style={{
        position: "absolute",
        right: 0,
        bottom: 0,
        visibility: props.on ? "visible" : "hidden",
        opacity: props.on ? 1 : 0,
        transitionProperty: "opacity",
        // What leaves goes at once, so that no two texts lie over each other.
        transitionDuration: props.on && !reduceMotion() ? 110 : 0,
        transitionDelay: props.on && !reduceMotion() ? 40 : 0,
        pointerEvents: props.on ? "auto" : "none",
      }}
    >
      {props.children}
    </View>
  );
}

const SIZES = [15, 17, 20];

function App() {
  setColorScheme("light");
  const mode = signal<Mode>("tools");
  const query = signal("");
  const at = signal(0);
  const size = signal(1);
  /** The last match, shown for a moment after the search is closed. */
  const kept = signal<Match | null>(null);
  const tops = signal<number[]>([]);
  const tall = signal(1);
  const refs: (ViewRef | undefined)[] = [];
  /** How far the page is scrolled, and how far it was when the search began. */
  let scrolled = 0;
  let from = 0;
  let field: { focus(): void } | undefined;
  let contentsButton: { focus(): void } | undefined;
  let firstClause: { focus(): void } | undefined;
  let findButton: { focus(): void } | undefined;
  let forget: ReturnType<typeof setTimeout> | undefined;
  let telling: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => {
    clearTimeout(forget);
    clearTimeout(telling);
  });

  const matches = computed(() => (mode() === "find" ? search(query()) : []));
  const current = computed(() => matches()[at()]);
  const none = () => query().trim() !== "" && matches().length === 0;

  const room = () => Math.min(windowSize().width, 720);
  const wide = () => Math.min(room() - 24, 400);
  const width = () => (mode() === "tools" ? TOOLS : mode() === "find" ? wide() : 248);
  const height = () => (mode() === "contents" ? CLAUSES.length * 40 + 16 : HEIGHT);

  const show = (paragraph: number, vertical: "center" | "start", animated: boolean) =>
    refs[paragraph]?.reveal({ vertical, animated: animated && !reduceMotion() });

  /** By the keyboard the bar changes at once; by a press it is seen to change. */
  const change = (next: Mode, animated: boolean) => {
    if (mode() === next) return;
    if (animated && !reduceMotion())
      LayoutAnimation.configureNext({ duration: 170, update: { type: "bezier", bezier: [0.2, 0.7, 0.2, 1] } });
    clearTimeout(forget);
    kept.set(mode() === "find" && next === "tools" ? (current() ?? null) : null);
    if (kept()) forget = setTimeout(() => kept.set(null), 1600);
    mode.set(next);
  };
  const find = (animated: boolean) => {
    if (mode() !== "find") from = scrolled;
    change("find", animated);
    // In the same turn, so that not even the first letter typed is lost.
    field?.focus();
  };
  const close = (animated: boolean) => {
    const last = mode();
    change("tools", animated);
    if (last !== "tools") (last === "find" ? findButton : contentsButton)?.focus();
  };
  const type = (text: string) => {
    query.set(text);
    // The first match below the place the search began at, else the first of all.
    at.set(Math.max(0, matches().findIndex((match) => (tops()[match.paragraph] ?? 0) >= from)));
    if (current()) show(current().paragraph, "center", false);
    // Read out once the typing rests, not at every letter.
    clearTimeout(telling);
    telling = setTimeout(() => query().trim() && announce(none() ? "No match" : `${matches().length} found`), 600);
  };
  const step = (by: number) => {
    const all = matches().length;
    if (!all) return;
    at.set((at() + by + all) % all);
    show(current().paragraph, "center", true);
    announce(`${at() + 1} of ${all}`);
  };

  const bound = [
    keymap.bind("mod+f", () => find(false)),
    keymap.bind("mod+g", () => step(1), { repeat: true }),
    keymap.bind("mod+shift+g", () => step(-1), { repeat: true }),
    // These two also while the field is being typed in.
    keymap.bind("escape", () => close(false), { when: "always" }),
    keymap.bind("shift+enter", () => mode() === "find" && step(-1), { when: "always" }),
  ];
  cleanup(() => bound.forEach((unbind) => unbind()));
  const body = () => SIZES[size()];

  return (
    <View
      style={{ flex: 1, alignItems: "center", backgroundColor: "#ffffff" }}
    >
      <View style={{ flex: 1, width: room() }}>
        <Scroll
          style={{ flex: 1 }}
          scrollbar={false}
          onScroll={(e) => (scrolled = e.offset.y)}
          contentStyle={{ paddingHorizontal: 24, paddingTop: 48, paddingBottom: 120 }}
        >
          <View onLayout={(e) => tall.set(e.bounds.size.height)}>
            <Text role="header" style={{ fontSize: 30, lineHeight: 38, fontWeight: "700", letterSpacing: -0.6, color: INK }}>{TITLE}</Text>
            <Text style={{ marginTop: 4, fontSize: 15, lineHeight: 22, color: MUTED }}>14 Tolk Lane, second floor. Signed 12 February</Text>
            <Each of={PARAGRAPHS.map((_, i) => i)}>
              {(i: () => number) => {
                const paragraph = PARAGRAPHS[i()];
                const cut = computed(() => {
                  const last = kept();
                  if (last)
                    return last.paragraph === i()
                      ? pieces(paragraph.text, [last], query().trim().length, last)
                      : pieces(paragraph.text, [], 0, undefined);
                  return pieces(
                    paragraph.text,
                    matches().filter((m) => m.paragraph === i()),
                    query().trim().length,
                    current(),
                  );
                });
                return (
                  <View
                    ref={(it) => (refs[i()] = it)}
                    onLayout={(e) => {
                      const next = [...tops()];
                      next[i()] = e.bounds.origin.y + e.bounds.size.height / 2;
                      tops.set(next);
                    }}
                    style={{ paddingTop: paragraph.title ? 30 : 8 }}
                  >
                    <Text
                      role={paragraph.title ? "header" : undefined}
                      style={{
                        fontSize: body() + (paragraph.title ? 2 : 0),
                        lineHeight: Math.round(body() * 1.55),
                        fontWeight: paragraph.title ? "600" : "400",
                        color: INK,
                      }}
                    >
                      <Each of={cut()}>
                        {(piece: () => { text: string; mark: string }) => (
                          <Text
                            style={{
                              backgroundColor: piece().mark === "current" ? CURRENT : piece().mark === "found" ? FOUND : "transparent",
                            }}
                          >
                            {piece().text}
                          </Text>
                        )}
                      </Each>
                    </Text>
                  </View>
                );
              }}
            </Each>
          </View>
        </Scroll>

        {/* With the contents open, a press beside them closes them. */}
        <If when={mode() === "contents"}>
          <View onPress={() => close(true)} accessible={false} style={{ position: "absolute", top: 0, right: 0, bottom: 0, left: 0 }} />
        </If>

        {/* Where in the document the matches are. */}
        <View accessibilityElementsHidden style={{ position: "absolute", right: 4, top: 12, bottom: 12, width: 8, pointerEvents: "none" }}>
          <Each of={[...new Set(matches().map((match) => match.paragraph))]}>
            {(paragraph: () => number) => {
              const here = () => current()?.paragraph === paragraph();
              return (
                <View
                  style={{
                    position: "absolute",
                    right: 0,
                    top: `${((tops()[paragraph()] ?? 0) / tall()) * 100}%`,
                    width: here() ? 8 : 5,
                    height: 3,
                    borderRadius: 1.5,
                    backgroundColor: here() ? "#b86400" : "#c9b26a",
                  }}
                />
              );
            }}
          </Each>
        </View>

        <View
          role="toolbar"
          accessibilityLabel="Reading tools"
          style={{
            position: "absolute",
            right: 12,
            bottom: 16,
            width: width(),
            height: height(),
            borderRadius: 24,
            backgroundColor: BAR,
            overflow: "hidden",
            boxShadow: "0 1px 2px rgba(16,32,28,0.2), 0 10px 28px rgba(16,32,28,0.22)",
          }}
        >
          <Face on={mode() === "tools"}>
            <View style={{ width: TOOLS, height: HEIGHT, paddingHorizontal: 6, flexDirection: "row", alignItems: "center" }}>
              <BarButton
                ref={(it) => (contentsButton = it)}
                icon="lists"
                label="Contents"
                onPress={() => {
                  change("contents", true);
                  firstClause?.focus();
                }}
              />
              <BarButton icon="minus" label="Smaller text" disabled={size() === 0} onPress={() => size.set(size() - 1)}>
                <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "600", color: size() === 0 ? "#71847e" : ON_BAR }}>A</Text>
              </BarButton>
              <BarButton icon="plus" label="Larger text" disabled={size() === SIZES.length - 1} onPress={() => size.set(size() + 1)}>
                <Text style={{ fontSize: 20, lineHeight: 26, fontWeight: "600", color: size() === SIZES.length - 1 ? "#71847e" : ON_BAR }}>
                  A
                </Text>
              </BarButton>
              <BarButton ref={(it) => (findButton = it)} icon="search" label="Find" onPress={() => find(true)} />
            </View>
          </Face>
          <Face on={mode() === "find"}>
            <View style={{ width: wide(), height: HEIGHT, paddingHorizontal: 6, flexDirection: "row", alignItems: "center" }}>
              <BarButton icon="close" label="Close search" onPress={() => close(true)} />
              <Input
                ref={(it) => (field = it)}
                value={query()}
                onChange={({ value }) => type(value)}
                onSubmit={() => step(1)}
                submitBehavior="submit"
                returnKeyType="search"
                autoCapitalize="none"
                autoCorrect={false}
                selectTextOnFocus
                placeholder="Find in the agreement"
                accessibilityLabel="Find in the agreement"
                style={{ flex: 1, height: 40, fontSize: 16, color: ON_BAR, placeholderColor: QUIET, caretColor: CURRENT }}
              />
              <Text
                style={{
                  paddingHorizontal: 8,
                  fontSize: 14,
                  lineHeight: 20,
                  fontVariant: ["tabular-nums"],
                  color: none() ? "#ffb3a1" : QUIET,
                }}
              >
                {none() ? "No match" : matches().length ? `${at() + 1} of ${matches().length}` : ""}
              </Text>
              <BarButton icon="arrow-up" label="Previous match" disabled={!matches().length} onPress={() => step(-1)} />
              <BarButton icon="arrow-down" label="Next match" disabled={!matches().length} onPress={() => step(1)} />
            </View>
          </Face>
          <Face on={mode() === "contents"}>
            <View style={{ width: 248, padding: 8 }}>
              <Each of={CLAUSES.map((clause, i) => ({ clause, i }))}>
                {(it: () => { clause: Clause; i: number }) => (
                  <Button
                    ref={(button) => it().i === 0 && (firstClause = button)}
                    onPress={() => {
                      show(PARAGRAPHS.findIndex((p) => p.clause === it().i && p.title), "start", true);
                      close(true);
                    }}
                    class={`flex-row items-center rounded-2xl px-3 hover:bg-white/12 active:bg-white/20 ${FOCUS}`}
                    style={{ height: 40, gap: 10, cursor: "pointer" }}
                  >
                    <Text style={{ width: 14, fontSize: 14, lineHeight: 20, fontVariant: ["tabular-nums"], color: QUIET }}>
                      {String(it().i + 1)}
                    </Text>
                    <Text style={{ fontSize: 15, lineHeight: 21, color: ON_BAR }}>{it().clause.title}</Text>
                  </Button>
                )}
              </Each>
            </View>
          </Face>
        </View>
      </View>
    </View>
  );
}

mount(App);
