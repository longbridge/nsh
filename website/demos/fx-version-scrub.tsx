// The history of a page, read by dragging along it. All its versions are set
// before anything moves; the finger writes one animated value, and every word
// reads its place and its visibility from it. Words that changed go and come,
// the ones beside them close up, and lines that did not change stay where they
// are.
//
// What to take: `Page` sets all versions of a text on top of each other and
// moves the words between them with one value.
import { colorScheme, createAnimatedValue, mount, reduceMotion, Scroll, signal, Text, View, windowSize } from "nsh";
import { Button } from "nsh/base";

type Version = { by: string; when: string; note: string; name?: string; of?: string; text: string[] };

const PEOPLE: Record<string, string> = { MO: "Mara O.", IK: "Ines K.", JT: "Joel T." };

// Every saved state of the page: its title, then its paragraphs. A paragraph
// that is not there yet is empty.
const HISTORY: Version[] = [
  {
    by: "MO", when: "Mon 09:10", note: "Started the page", name: "First draft",
    text: [
      "The boathouse is open",
      "The boathouse will be opening again this April, on a Saturday. We will be there from nine, with coffee.",
      "The roof is new. It was laid over the winter, and the rain now stays outside.",
      "",
      "If you have time to help, bring gloves. There is work to do.",
    ],
  },
  {
    by: "MO", when: "Mon 09:32", note: "A shorter opening",
    text: [
      "The boathouse is open",
      "The boathouse opens again on a Saturday in April. We will be there from nine, with coffee.",
      "The roof is new. It was laid over the winter, and the rain now stays outside.",
      "",
      "If you have time to help, bring gloves. There is work to do.",
    ],
  },
  {
    by: "IK", when: "Mon 14:05", note: "Who laid the roof",
    text: [
      "The boathouse is open",
      "The boathouse opens again on a Saturday in April. We will be there from nine, with coffee.",
      "The roof is new. Ines and two friends laid it over the winter, and the rain now stays outside.",
      "",
      "If you have time to help, bring gloves. There is work to do.",
    ],
  },
  {
    by: "MO", when: "Tue 10:20", note: "Set the date", name: "Sent to the club",
    text: [
      "The boathouse opens in April",
      "The boathouse opens again on Saturday 12 April. We will be there from nine, with coffee.",
      "The roof is new. Ines and two friends laid it over the winter, and the rain now stays outside.",
      "",
      "If you have time to help, bring gloves. There is work to do.",
    ],
  },
  {
    by: "JT", when: "Tue 16:48", note: "How to book",
    text: [
      "The boathouse opens in April",
      "The boathouse opens again on Saturday 12 April. We will be there from nine, with coffee.",
      "The roof is new. Ines and two friends laid it over the winter, and the rain now stays outside.",
      "Please book a boat before you come. The list is on the door.",
      "If you have time to help, bring gloves. There is work to do.",
    ],
  },
  {
    by: "IK", when: "Wed 08:15", note: "What the work is",
    text: [
      "The boathouse opens in April",
      "The boathouse opens again on Saturday 12 April. We will be there from nine, with coffee.",
      "The roof is new. Ines and two friends laid it over the winter, and the rain now stays outside.",
      "Please book a boat before you come. The list is on the door.",
      "If you can give an hour, bring gloves. The landing stage wants a coat of oil.",
    ],
  },
  {
    by: "JT", when: "Wed 08:40", note: "The club page",
    text: [
      "The boathouse opens in April",
      "The boathouse opens again on Saturday 12 April. We will be there from nine, with coffee.",
      "The roof is new. Ines and two friends laid it over the winter, and the rain now stays outside.",
      "There is one change. Please book a boat before you come. The list is on the door, and on the club page.",
      "If you can give an hour, bring gloves. The landing stage wants a coat of oil.",
    ],
  },
  {
    by: "MO", when: "Wed 11:02", note: "Last words", name: "Ready to print",
    text: [
      "The boathouse opens in April",
      "The boathouse opens again on Saturday 12 April. We will be there from nine, with coffee, and every boat you remember.",
      "The roof is new. Ines and two friends laid it over the winter, and the rain now stays where it belongs.",
      "There is one change. Please book a boat before you come. The list is on the door, and on the club page.",
      "If you can give an hour, bring gloves. The landing stage wants a coat of oil before the season starts.",
    ],
  },
];

type Style = { size: number; line: number; weight: "400" | "600"; gap: number };
type Word = { text: string; id: number };
/** Where a word is while it is on one line: its place in every version from `from` on. */
type Piece = { text: string; style: Style; from: number; x: number[]; y: number[] };
/** Words that came with a version, side by side. */
type Added = { version: number; x: number; y: number; width: number; style: Style };
type Pages = { pieces: Piece[]; added: Added[]; heights: number[]; changes: { more: number; fewer: number }[] };

const split = (text: string) => (text ? text.split(" ") : []);

// Which words of `a` are still there in `b`: the longest run of them in order.
const kept = (a: string[], b: string[]) => {
  const long = Array.from({ length: a.length + 1 }, () => new Array<number>(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i--)
    for (let j = b.length - 1; j >= 0; j--) long[i][j] = a[i] === b[j] ? long[i + 1][j + 1] + 1 : Math.max(long[i + 1][j], long[i][j + 1]);
  const pairs = new Map<number, number>();
  let [i, j] = [0, 0];
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) pairs.set(j++, i++);
    else if (long[i + 1][j] >= long[i][j + 1]) i++;
    else j++;
  }
  return pairs;
};

// Sets every version at once. A word keeps its identity through the versions, and
// lines break where they do in the next version if they can, so that an edit
// moves the words of its own line and leaves the others alone.
const typeset = (versions: Version[], width: number, styles: Style[], measure: (word: string, style: Style) => number): Pages => {
  const count = versions.length;
  const words: Word[][][] = [];
  let ids = 0;
  const changes = versions.map(() => ({ more: 0, fewer: 0 }));
  versions.forEach((version, v) => {
    words.push(version.text.map((text, p) => {
      const list = split(text);
      const before = v ? words[v - 1][p] : [];
      const same = kept(before.map((w) => w.text), list);
      if (v) {
        changes[v].more += list.length - same.size;
        changes[v].fewer += before.length - same.size;
      }
      return list.map((word, i) => ({ text: word, id: same.has(i) ? before[same.get(i)!].id : ids++ }));
    }));
  });

  // Lines, from the last version back.
  const places: Map<number, { x: number; line: number }>[] = versions.map(() => new Map());
  const lines: number[][] = versions.map(() => []);
  for (let v = count - 1; v >= 0; v--) {
    words[v].forEach((list, p) => {
      const style = styles[p ? 1 : 0];
      const space = measure(" ", style);
      const next = v < count - 1 ? places[v + 1] : null;
      let x = 0;
      let line = 0;
      list.forEach((word, i) => {
        const wide = measure(word.text, style);
        const starts = next?.get(word.id);
        const rather = starts && starts.x === 0 && starts.line > 0 && x > width * 0.8;
        if (i && (x + wide > width || rather)) {
          x = 0;
          line++;
        }
        places[v].set(word.id, { x, line });
        x += wide + space;
      });
      lines[v][p] = list.length ? line + 1 : 0;
    });
  }

  const tops = versions.map((_, v) => {
    let y = 0;
    return lines[v].map((n, p) => {
      const top = y;
      const style = styles[p ? 1 : 0];
      if (n) y += n * style.line + style.gap;
      return top;
    });
  });
  const heights = versions.map((_, v) =>
    lines[v].reduce((sum, n, p) => sum + (n ? n * styles[p ? 1 : 0].line + styles[p ? 1 : 0].gap : 0), 0),
  );

  const pieces: Piece[] = [];
  const added: Added[] = [];
  const open = new Map<number, Piece>();
  for (let v = 0; v < count; v++) {
    words[v].forEach((list, p) => {
      const style = styles[p ? 1 : 0];
      let run: Added | null = null;
      for (const word of list) {
        const { x, line } = places[v].get(word.id)!;
        const y = tops[v][p] + line * style.line;
        const before = v ? places[v - 1].get(word.id) : undefined;
        // On another line it goes and comes; it does not fly across the page.
        const stays = before && (before.line === line || Math.abs(before.x - x) < 1);
        const piece = stays ? open.get(word.id)! : { text: word.text, style, from: v, x: [], y: [] };
        if (!stays) {
          pieces.push(piece);
          open.set(word.id, piece);
        }
        piece.x.push(x);
        piece.y.push(y);
        if (v && !before) {
          const right = x + measure(word.text, style);
          if (run && run.y === y && x - (run.x + run.width) < measure(" ", style) + 1) run.width = right - run.x;
          else added.push((run = { version: v, x, y, width: right - x, style }));
        } else run = null;
      }
    });
  }
  return { pieces, added, heights, changes };
};

const THEMES = {
  light: { desk: "#eeece7", page: "#ffffff", ink: "#23211d", quiet: "#69655c", line: "#d8d4cb", soft: "#f0eee9", press: "#e4e1d9", accent: "#1f6b52", on: "#ffffff", mark: "#d6eadf" },
  dark: { desk: "#121310", page: "#1b1c19", ink: "#efede6", quiet: "#aaa79c", line: "#3a3b35", soft: "#292a25", press: "#363731", accent: "#7fcfae", on: "#0f2a1f", mark: "#234236" },
};
type Theme = (typeof THEMES)["light"];
const SERIF = "ui-serif, Georgia, serif";
const FOCUS = (theme: Theme) => ({ outlineStyle: "solid", outlineWidth: 2, outlineColor: theme.accent, outlineOffset: 3 }) as const;

/** The versions and the one that shows. */
function createHistory(first: Version[]) {
  return {
    versions: signal(first),
    at: signal(first.length - 1),
    /** The version a restored one came from, to go back to. */
    cameFrom: signal<number | null>(null),
    /** How wide every word is, by its size of type. */
    widths: signal<Record<number, Record<string, number>>>({}),
    /** Set while a restore or its undo sets the page anew: the button there takes the focus back. */
    pressed: false,
  };
}
type History = ReturnType<typeof createHistory>;

const WORDS = [...new Set(HISTORY.flatMap(({ text }) => text.flatMap(split)))];

// Lays every word out once on a line of its own, unseen, to learn its width.
function Measure(props: { style: Style; history: History }) {
  const { widths } = props.history;
  const { size, line, weight } = props.style;
  return (
    <Text
      accessibilityElementsHidden
      allowFontScaling={false}
      onTextLayout={({ lines }) => {
        const found: Record<string, number> = {};
        WORDS.forEach((word, i) => (found[word] = lines[i].bounds.size.width));
        found[" "] = lines[WORDS.length].bounds.size.width - 2 * lines[WORDS.length + 1].bounds.size.width;
        widths.set({ ...widths(), [size]: found });
      }}
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        width: 2000,
        opacity: 0,
        pointerEvents: "none",
        fontFamily: SERIF,
        fontSize: size,
        lineHeight: line,
        fontWeight: weight,
      }}
    >
      {[...WORDS, "n n", "n"].join("\n")}
    </Text>
  );
}

function Page(props: {
  width: number;
  height: number;
  theme: Theme;
  sizes: [Style, Style];
  wide: boolean;
  list: Version[];
  history: History;
}) {
  const { width: W, height: H, theme, sizes, wide, list, history } = props;
  const { versions, at, cameFrom, widths } = history;
  const last = list.length - 1;
  // The timeline under the page, or beside it where the window is low.
  const beside = wide && H < 560;
  const bar = 196;
  const barWidth = beside ? 372 : Math.min(W, 760);
  const pageWidth = beside ? W - barWidth : W;
  const pageHeight = beside ? H : H - bar;
  const roomy = wide && !beside;
  const column = Math.min(620, pageWidth - (roomy ? 160 : 48));
  const wordWidth = (word: string, style: Style) => widths()[style.size][word];
  const pages = typeset(list, column, sizes, wordWidth);
  const tall = Math.max(...pages.heights);

  // The timeline: `x` is where the finger is on it, `t` the version there.
  const track = barWidth - 72;
  const step = track / last;
  const x = createAnimatedValue(at() * step);
  const ends = { extrapolate: "clamp" } as const;
  const t = x.interpolate({ inputRange: [0, track], outputRange: [0, last], ...ends });
  const thumb = x.interpolate({ inputRange: [0, track], outputRange: [0, track], ...ends });

  // A change happens halfway between two stops, and around each of them the page
  // is still: what goes is gone, the rest closes up, what comes comes.
  const moving = (values: number[], from: number) => {
    const input: number[] = [];
    const output: number[] = [];
    values.forEach((value, i) => {
      if (i && Math.abs(value - values[i - 1]) > 0.01) {
        input.push(from + i - 0.65, from + i - 0.35);
        output.push(values[i - 1], value);
      }
    });
    return input.length ? t.interpolate({ inputRange: input, outputRange: output, ...ends }) : values[0];
  };
  const seen = (from: number, to: number) => {
    const input: number[] = [];
    const output: number[] = [];
    if (from > 0) {
      input.push(from - 0.45, from - 0.25);
      output.push(0, 1);
    }
    if (to < last) {
      input.push(to + 0.25, to + 0.45);
      output.push(1, 0);
    }
    return input.length ? t.interpolate({ inputRange: input, outputRange: output, ...ends }) : 1;
  };

  // The marks behind new words show once somebody looks back.
  const looking = signal(at() !== last);

  let aim = at();
  let panning = false;
  /** How far from the thumb's middle the finger holds it. */
  let grip = 0;
  const shown = createAnimatedValue(1);
  const read = (value: number) => {
    aim = Math.min(last, Math.max(0, Math.round(value / step)));
    if (aim !== last) looking.set(true);
    if (aim !== at()) at.set(aim);
  };
  // Far away on the timeline: there at once, not through every version between.
  const jump = (value: number) => {
    x.set(value);
    if (reduceMotion()) return;
    shown.set(0.35);
    shown.timing(1, { duration: 180, easing: "easeOut" });
  };
  const go = (index: number) => {
    const far = Math.abs(index - aim) > 1;
    read(index * step);
    if (far) jump(aim * step);
    else if (reduceMotion()) x.set(aim * step);
    else x.spring(aim * step, { stiffness: 300, damping: 35 });
  };
  const lift = () => {
    if (!panning) go(aim);
  };

  const restore = () => {
    const from = at();
    const { text, name, when } = list[from];
    history.pressed = true;
    cameFrom.set(from);
    at.set(list.length);
    versions.set([...list, { by: "MO", when: "Now", note: "Restored", of: name ?? when, text }]);
  };
  const undo = () => {
    const back = cameFrom()!;
    history.pressed = true;
    cameFrom.set(null);
    at.set(back);
    versions.set(list.slice(0, -1));
  };

  const now = () => list[at()];
  const change = () => {
    const { of } = now();
    if (of) return `Back to “${of}”`;
    const { more, fewer } = pages.changes[at()];
    const parts = [more ? `${more} word${more > 1 ? "s" : ""} added` : "", fewer ? `${fewer} removed` : ""].filter(Boolean);
    return parts.join(", ");
  };
  const restored = () => cameFrom() !== null && at() === last;

  return (
    <View style={{ width: W, height: H }}>
      <Scroll style={{ position: "absolute", left: 0, top: 0, width: pageWidth, height: pageHeight }}>
        <View style={{ width: pageWidth, minHeight: pageHeight, alignItems: "center", paddingTop: roomy ? 40 : 0 }}>
          <View
            style={{
              width: roomy ? column + 112 : pageWidth,
              minHeight: pageHeight - (roomy ? 40 : 0),
              paddingTop: roomy ? 52 : 28,
              paddingLeft: roomy ? 56 : 24,
              paddingBottom: 24,
              backgroundColor: theme.page,
              borderTopLeftRadius: roomy ? 6 : 0,
              borderTopRightRadius: roomy ? 6 : 0,
            }}
          >
            <View
              accessible
              accessibilityLabel={now().text.filter(Boolean).join("\n")}
              style={{ width: column, height: tall, opacity: shown }}
            >
              <View
                style={{
                  position: "absolute",
                  left: 0,
                  top: 0,
                  width: column,
                  height: tall,
                  opacity: looking() ? 1 : 0,
                  transitionProperty: "opacity",
                  transitionDuration: 160,
                }}
              >
                {pages.added.map((mark) => (
                  <View
                    style={{
                      position: "absolute",
                      left: mark.x - 3,
                      top: mark.y + (mark.style.line - mark.style.size * 1.36) / 2,
                      width: mark.width + 6,
                      height: mark.style.size * 1.36,
                      borderRadius: 4,
                      backgroundColor: theme.mark,
                      opacity: seen(mark.version, mark.version),
                    }}
                  />
                ))}
              </View>
              {pages.pieces.map(({ text, style, from, x: left, y: top }) => (
                <Text
                  accessibilityElementsHidden
                  allowFontScaling={false}
                  style={{
                    position: "absolute",
                    left: 0,
                    top: 0,
                    width: Math.ceil(wordWidth(text, style)) + 2,
                    fontFamily: SERIF,
                    fontSize: style.size,
                    lineHeight: style.line,
                    fontWeight: style.weight,
                    color: theme.ink,
                    translate: [moving(left, from), moving(top, from)],
                    opacity: seen(from, from + left.length - 1),
                  }}
                >
                  {text}
                </Text>
              ))}
            </View>
          </View>
        </View>
      </Scroll>

      <View
        style={{
          position: "absolute",
          left: beside ? pageWidth : (W - barWidth) / 2,
          bottom: 0,
          width: barWidth,
          height: beside ? H : bar,
          paddingTop: 16,
          paddingLeft: 20,
          paddingRight: 20,
          backgroundColor: theme.page,
          borderTopLeftRadius: roomy ? 20 : 0,
          borderTopRightRadius: roomy ? 20 : 0,
          boxShadow: "0 -1px 0 rgba(0,0,0,0.08), 0 -10px 30px rgba(0,0,0,0.06)",
        }}
      >
        <View style={{ height: 48, flexDirection: "row", alignItems: "center", gap: 12 }}>
          <View
            accessibilityElementsHidden
            style={{ width: 36, height: 36, borderRadius: 18, alignItems: "center", justifyContent: "center", backgroundColor: theme.soft }}
          >
            <Text allowFontScaling={false} style={{ fontSize: 13, lineHeight: 16, fontWeight: "600", color: theme.ink }}>
              {now().by}
            </Text>
          </View>
          <View accessibilityLiveRegion="polite" style={{ flex: 1, gap: 1 }}>
            <Text style={{ numberOfLines: 1, fontSize: 15, lineHeight: 20, fontWeight: "600", color: theme.ink }}>{now().note}</Text>
            <Text
              style={{ numberOfLines: 1, fontSize: 13, lineHeight: 18, color: theme.quiet }}
            >{`${PEOPLE[now().by]}, ${now().when}`}</Text>
          </View>
          <If when={restored() || at() !== last} else={<Text style={{ fontSize: 13, lineHeight: 18, color: theme.quiet }}>Current</Text>}>
            <Button
              ref={(button) => {
                if (history.pressed) button?.focus();
                history.pressed = false;
              }}
              onPress={() => (restored() ? undo() : restore())}
              style={{
                height: 38,
                borderRadius: 19,
                paddingLeft: 15,
                paddingRight: 15,
                alignItems: "center",
                justifyContent: "center",
                backgroundColor: restored() ? theme.soft : theme.accent,
                transitionProperty: "transform, colors",
                transitionDuration: 120,
              }}
              hoverStyle={{ opacity: 0.9 }}
              activeStyle={{ scale: 0.97 }}
              focusVisibleStyle={FOCUS(theme)}
            >
              <Text style={{ fontSize: 14, lineHeight: 18, fontWeight: "600", color: restored() ? theme.ink : theme.on }}>
                {restored() ? "Undo" : barWidth < 360 ? "Restore" : "Restore this one"}
              </Text>
            </Button>
          </If>
        </View>
        <Text style={{ height: 18, marginTop: 4, marginLeft: 48, fontSize: 13, lineHeight: 18, color: theme.quiet }}>{change()}</Text>

        <View
          role="adjustable"
          accessibilityLabel="Versions of the page"
          accessibilityValue={{
            min: 0,
            max: last,
            now: at(),
            text: `${at() + 1} of ${last + 1}. ${now().name ? `${now().name}. ` : ""}${now().note}, ${PEOPLE[now().by]}, ${now().when}. ${change()}`,
          }}
          accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
          onAccessibilityAction={({ actionName }) => go(aim + (actionName === "increment" ? 1 : -1))}
          focusable
          onKeyDown={({ key }) => {
            const to = { ArrowRight: aim + 1, ArrowUp: aim + 1, ArrowLeft: aim - 1, ArrowDown: aim - 1, Home: 0, End: last }[key];
            if (to !== undefined) go(to);
          }}
          pan={{ x }}
          panActivation={{ activeOffsetX: 1, failOffsetY: 14 }}
          onTouchStart={(e) => {
            const to = Math.min(track, Math.max(0, e.locationX - 16));
            // Near the thumb the finger takes hold of it, elsewhere it comes to the finger.
            const near = Math.abs(to - aim * step) < 24;
            grip = near ? to - aim * step : 0;
            if (near) return;
            read(to);
            jump(to);
          }}
          onTouchMove={(e) => panning && read(e.locationX - 16 - grip)}
          onTouchEnd={lift}
          onTouchCancel={lift}
          onPanStart={() => {
            panning = true;
          }}
          onPanEnd={() => {
            panning = false;
            go(aim);
          }}
          style={{ position: "absolute", left: 20, bottom: 14, width: track + 32, height: 80, borderRadius: 12, cursor: "pointer" }}
          focusVisibleStyle={{ ...FOCUS(theme), outlineOffset: 0 }}
        >
          <View
            style={{
              position: "absolute",
              left: 16,
              top: 38,
              width: track,
              height: 2,
              borderRadius: 1,
              backgroundColor: theme.line,
              pointerEvents: "none",
            }}
          />
          {list.map((version, i) => {
            const s = version.name ? 14 : 8;
            return (
              <View
                accessibilityElementsHidden
                style={{
                  position: "absolute",
                  left: 16 + i * step - 20,
                  top: 6,
                  width: 40,
                  height: 74,
                  alignItems: "center",
                  pointerEvents: "none",
                }}
              >
                <Text allowFontScaling={false} style={{ fontSize: 12, lineHeight: 16, fontWeight: "500", color: theme.quiet }}>
                  {version.by}
                </Text>
                <View
                  style={{
                    position: "absolute",
                    left: 20 - s / 2,
                    top: 33 - s / 2,
                    width: s,
                    height: s,
                    borderRadius: s / 2,
                    backgroundColor: version.name ? theme.page : theme.quiet,
                    borderWidth: version.name ? 2 : 0,
                    borderColor: theme.quiet,
                  }}
                />
              </View>
            );
          })}
          {list.map((version, i) => {
            if (!version.name) return null;
            const side = i === 0 ? "left" : i > last - 2 ? "right" : "center";
            const left = side === "left" ? 6 : side === "right" ? 16 + i * step + 10 - 110 : 16 + i * step - 55;
            return (
              <Text
                accessibilityElementsHidden
                allowFontScaling={false}
                style={{
                  position: "absolute",
                  left,
                  top: 56,
                  width: 110,
                  textAlign: side,
                  fontSize: 12,
                  lineHeight: 16,
                  color: theme.quiet,
                  pointerEvents: "none",
                }}
              >
                {version.name}
              </Text>
            );
          })}
          <View
            style={{
              position: "absolute",
              left: 16 - 12,
              top: 27,
              width: 24,
              height: 24,
              borderRadius: 12,
              borderWidth: 3,
              borderColor: theme.page,
              backgroundColor: theme.accent,
              boxShadow: "0 1px 4px rgba(0,0,0,0.25)",
              translate: [thumb, 0],
              pointerEvents: "none",
            }}
          />
        </View>
      </View>
    </View>
  );
}

function Document(props: { width: number; height: number; theme: Theme; history: History }) {
  const { versions, widths } = props.history;
  const wide = props.width >= 720;
  const sizes: [Style, Style] = wide && props.height >= 560
    ? [{ size: 34, line: 42, weight: "600", gap: 22 }, { size: 19, line: 31, weight: "400", gap: 18 }]
    : [{ size: 26, line: 32, weight: "600", gap: 14 }, { size: 17, line: 26, weight: "400", gap: 13 }];
  const ready = () => sizes.every(({ size }) => widths()[size]);
  return (
    <View style={{ width: props.width, height: props.height, overflow: "hidden", backgroundColor: props.theme.desk }}>
      <If when={ready()} else={sizes.map((style) => <Measure style={style} history={props.history} />)}>
        <Each of={[versions()]} key={(list) => list.length}>
          {(list) => <Page {...props} sizes={sizes} wide={wide} list={list()} />}
        </Each>
      </If>
    </View>
  );
}

function App() {
  // Made here, not in `Document`, which is laid out anew with the window and with a new version.
  const history = createHistory(HISTORY);
  return (
    <Each of={[windowSize()]} key={(size) => `${size.width}x${size.height}`}>
      {(size) => (
        <Document
          history={history}
          width={size().width}
          height={size().height}
          theme={THEMES[colorScheme() === "dark" ? "dark" : "light"]}
        />
      )}
    </Each>
  );
}

mount(App);
