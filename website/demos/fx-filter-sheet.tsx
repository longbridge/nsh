// Inspired by Filter sheet with a price ruler by prosku.a: https://kitesmotion.com/a/filter-sheet-with-a-price-ruler-287966
// Inspired by Time range picker with a clock hand by prosku.a: https://kitesmotion.com/a/time-range-picker-with-a-clock-hand-729053
//
// Finding a table for tonight. Price is set on a ruler and the hour on a dial,
// and both carry bars that say how many places each step has, so nobody filters
// down to nothing by surprise. One value can become two: "Up to" turns into
// "Between" and the number, or the dial's handle, splits.
//
// What to take: `createFilters` holds what is asked for, `createSearch` what
// matches it; the controls only show and change them.
import {
  type AnimatedNode,
  type AnimatedValue,
  announce,
  Canvas,
  computed,
  createAnimatedValue,
  effect,
  type GestureResponderEvent,
  Image,
  type JSX,
  type KeyEvent,
  LayoutAnimation,
  mount,
  reduceMotion,
  safeArea,
  Scroll,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  View,
  type ViewStyle,
} from "nsh";
import { Accordion, AccordionHeader, AccordionItem, AccordionPanel, AccordionTrigger, Button, Radio, RadioGroup, Sheet } from "nsh/base";

/** Springs there, or is there at once for people who ask for less motion. */
function springTo(value: AnimatedValue, to: number, config: Parameters<AnimatedValue["spring"]>[1]) {
  if (reduceMotion()) value.set(to);
  else value.spring(to, config);
}

// ---------------------------------------------------------------------------------
// Data

const KITCHENS = ["Seafood", "Grill", "Noodles", "Garden", "Pasta"] as const;
type Kitchen = (typeof KITCHENS)[number];

interface Place {
  name: string;
  kitchen: Kitchen;
  /** Dollars per person. */
  price: number;
  /** Minutes on foot. */
  walk: number;
  /** The largest party it seats. */
  seats: number;
  /** The half hours with a free table, from noon (0) to midnight (24). */
  free: number[];
}

/** The half hours from noon to midnight. */
const SLOTS = 24;
const PRICE = { min: 10, max: 150, step: 5 };

// name | kitchen | price | walk | seats | the first and the last free half hour, and one taken in every
const PLACES: Place[] = `Brinemoor Room|0|85|6|6|10|20|3
Little Grapnel|0|45|4|4|1|19|4
Salt & Thole|0|60|9|8|11|21|5
The Creel Loft|0|110|12|6|12|19|2
Whelk Yard|0|70|7|4|8|18|3
Halyard Nine|0|55|3|8|0|20|4
Ember & Quoin|1|65|5|8|12|22|4
Cinder Lantry|1|50|8|6|10|21|3
Third Clinker|1|95|11|4|13|20|2
Smoulder Hall|1|40|6|8|2|22|5
Drover's Wick|1|75|10|6|12|21|4
Iron Trivet|1|130|14|4|13|19|3
Longest Slurp|2|20|2|4|0|22|6
Paper Ladle|2|30|5|6|1|21|5
Steam & Sieve|2|25|7|4|0|18|4
Seventeen Bowls|2|35|4|8|2|22|5
Nightjar Broth|2|20|9|4|14|24|7
Ricebird Bridge|2|40|6|6|10|20|4
Greenish Hour|3|35|3|6|0|18|5
The Medlar Row|3|55|8|8|9|20|3
Fennelwick|3|45|6|4|10|20|4
Rootmarrow|3|60|12|6|12|20|3
Sorrel & Dock|3|80|13|4|13|19|2
Latchgarden|3|30|5|8|0|16|5
Nonna Perlina|4|35|4|6|10|21|4
Semolaia|4|45|7|6|11|21|4
Forno Zaffiro|4|30|3|8|0|22|6
Sei Cucchiaini|4|50|9|8|10|22|5
Casa Farfallone|4|60|10|4|12|20|3
Mare Piccolino|4|75|11|4|12|19|3`
  .split("\n")
  .map((line) => {
    const [name, ...rest] = line.split("|");
    const [kitchen, price, walk, seats, first, last, taken] = rest.map(Number);
    const free: number[] = [];
    for (let s = first; s <= last; s++) if ((s * 7 + price) % taken !== 0) free.push(s);
    return { name, kitchen: KITCHENS[kitchen], price, walk, seats, free };
  });

const HOUR = (slot: number) => ((11 + Math.floor(slot / 2)) % 12) + 1;
const clock = (slot: number) => `${HOUR(slot)}:${slot % 2 ? "30" : "00"}`;
const half = (slot: number) => (slot >= SLOTS ? "am" : "pm");
const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

// ---------------------------------------------------------------------------------
// State

/** A filter on a scale: any value, one value, or everything between two. */
type Mode = "any" | "one" | "two";

function createFilters() {
  // One price is a ceiling, so it is the upper end; one hour is the middle of three slots.
  const price = { mode: signal<Mode>("one"), low: signal(25), high: signal(60) };
  const time = { mode: signal<Mode>("one"), at: signal(15), from: signal(14), to: signal(16) };
  const guests = signal(2);
  const kitchens = signal<Kitchen[]>([]);
  return {
    price,
    time,
    guests,
    kitchens,
    priceSpan: (): [number, number] => (price.mode() === "any" ? [0, Infinity] : [price.mode() === "two" ? price.low() : 0, price.high()]),
    timeSpan: (): [number, number] =>
      time.mode() === "any" ? [0, SLOTS] : time.mode() === "one" ? [time.at() - 1, time.at() + 1] : [time.from(), time.to()],
    priceText: () =>
      price.mode() === "any" ? "Any" : price.mode() === "one" ? `Up to $${price.high()}` : `$${price.low()} – $${price.high()}`,
    timeText: () => {
      if (time.mode() === "any") return "Any time";
      if (time.mode() === "one") return `Around ${clock(time.at())} ${half(time.at())}`;
      return `${clock(time.from())} – ${clock(time.to())} ${half(time.to())}`;
    },
    kitchenText: () => (kitchens().length === 0 ? "Any" : kitchens().length > 2 ? `${kitchens().length} kitchens` : kitchens().join(", ")),
    changed: () => price.mode() !== "any" || time.mode() !== "any" || guests() !== 2 || kitchens().length > 0,
    reset() {
      price.mode.set("any");
      time.mode.set("any");
      guests.set(2);
      kitchens.set([]);
    },
  };
}
type Filters = ReturnType<typeof createFilters>;

/** What the filters leave: the places, and how many each step of a scale would have. */
function createSearch(f: Filters, places: Place[]) {
  const fits = (p: Place, but?: "price" | "time" | "kitchen") => {
    const [low, high] = f.priceSpan();
    const [from, to] = f.timeSpan();
    return (
      p.seats >= f.guests() &&
      (but === "kitchen" || f.kitchens().length === 0 || f.kitchens().includes(p.kitchen)) &&
      (but === "price" || (p.price >= low && p.price <= high)) &&
      (but === "time" || p.free.some((s) => s >= from && s <= to))
    );
  };
  const without = (but: "price" | "time" | "kitchen") => places.filter((p) => fits(p, but)).length;
  return {
    found: computed(() => places.filter((p) => fits(p)).sort((a, b) => a.walk - b.walk)),
    /** Of the places that match everything but the price: how many at each price. */
    byPrice: computed(() => {
      const bars = new Array<number>((PRICE.max - PRICE.min) / PRICE.step + 1).fill(0);
      for (const p of places) if (fits(p, "price")) bars[(p.price - PRICE.min) / PRICE.step] += 1;
      return bars;
    }),
    /** Of the places that match everything but the hour: how many have each half hour free. */
    byTime: computed(() => {
      const bars = new Array<number>(SLOTS + 1).fill(0);
      for (const p of places) if (fits(p, "time")) for (const s of p.free) bars[s] += 1;
      return bars;
    }),
    /** With nothing found: the one filter to let go that finds the most. */
    advice: computed(() => {
      const ways = [
        { name: "Any price", found: f.price.mode() === "any" ? 0 : without("price"), apply: () => f.price.mode.set("any") },
        { name: "Any time", found: f.time.mode() === "any" ? 0 : without("time"), apply: () => f.time.mode.set("any") },
        { name: "Any kitchen", found: f.kitchens().length === 0 ? 0 : without("kitchen"), apply: () => f.kitchens.set([]) },
      ].sort((a, b) => b.found - a.found);
      return ways[0].found > 0 ? ways[0] : undefined;
    }),
  };
}
type Search = ReturnType<typeof createSearch>;

// ---------------------------------------------------------------------------------
// Look

const INK = "#231d19";
const GRAY = "#6d645c";
const PAGE = "#f8f4ee";
const LINE = "#ebe4da";
const PALE = "#ddd3c6";
const PLUM = "#7c2b4d";
const BLUSH = "#f5e8ed";
const COLUMN = 480;

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: PLUM, outlineOffset: 2 };
const QUICK: ViewStyle = {
  transitionProperty: "colors, opacity, transform",
  transitionDuration: 180,
  transitionTimingFunction: "ease-out",
};
/** Settles in about 250 ms without passing its target. */
const SETTLE = { stiffness: 420, damping: 41 };

const TITLE: TextStyle = { fontSize: 16, lineHeight: 22, fontWeight: "600", letterSpacing: -0.2, color: INK };
const NOTE: TextStyle = { fontSize: 13.5, lineHeight: 19, color: GRAY };
const FIGURE: TextStyle = { fontSize: 36, lineHeight: 44, fontWeight: "600", letterSpacing: -1.2, fontVariant: ["tabular-nums"] };

const glyph = (d: string) =>
  `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="${d}" fill="none" stroke="#000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>`)}`;
const ICONS = {
  filters: glyph("M4 7h9M17 7h3M4 17h3M11 17h9M15 4.8v4.4M9 14.8v4.4"),
  down: glyph("m6.5 9.5 5.5 5.5 5.5-5.5"),
  minus: glyph("M6 12h12"),
  plus: glyph("M6 12h12M12 6v12"),
  Seafood: glyph("M3.5 12c2.5-4 6-5.5 9-5.5 3.2 0 5.6 2.3 8 5.5-2.4 3.2-4.8 5.5-8 5.5-3 0-6.5-1.5-9-5.5zM3.5 12 2 8M3.5 12 2 16M15.5 11v.1M10.5 8.5c1.3 2.3 1.3 4.7 0 7"),
  Grill: glyph("M12 3.5c.5 3 4.5 4.8 4.5 9.5a4.5 4.5 0 0 1-9 0c0-1.8.8-2.8 1.7-3.8.3 1.2.9 1.8 1.6 2.1C10.5 8.5 10.8 5.5 12 3.5zM6 21h12"),
  Noodles: glyph("M3.5 12h17c0 4-2.8 7-6 7.8V21h-5v-1.2c-3.2-.8-6-3.8-6-7.8zM8 12V5M11.5 12V4.5M8 7.5l12-3.5"),
  Garden: glyph("M12 21v-9M12 14C7 14 4.5 11 4.5 6.5 9 6.5 12 9 12 14zM12 11.5c0-4 2.5-6.5 7.5-7 0 5-2.5 7.5-7.5 7.5"),
  Pasta: glyph("M12 21V9M12 9c-2-1-3-2.8-3-5.5 2 .6 3 2 3 4 0-2 1-3.4 3-4C15 6.2 14 8 12 9zM12 14c-3 0-4.7-1.5-5-4.5 2.8 0 4.5 1.5 5 4.5zM12 14c3 0 4.7-1.5 5-4.5-2.8 0-4.5 1.5-5 4.5zM12 19c-3 0-4.7-1.5-5-4.5 2.8 0 4.5 1.5 5 4.5zM12 19c3 0 4.7-1.5 5-4.5-2.8 0-4.5 1.5-5 4.5z"),
};

const TILES: Record<Kitchen, { fill: string; ink: string }> = {
  Seafood: { fill: "#dfe8ec", ink: "#2f5668" },
  Grill: { fill: "#f3dfd3", ink: "#93422a" },
  Noodles: { fill: "#f2e6c9", ink: "#7a5a1c" },
  Garden: { fill: "#e0e8d8", ink: "#48623a" },
  Pasta: { fill: "#eee0e4", ink: "#7c2b4d" },
};

function Icon(props: { name: keyof typeof ICONS; size: number; color: string }) {
  return <Image src={ICONS[props.name]} fadeDuration={0} style={{ width: props.size, height: props.size, tintColor: props.color }} />;
}

/** "Any", one value or two, in the words of the scale it belongs to. */
function ModePicker(props: { label: string; names: Record<Mode, string>; value: Mode; onChange: (mode: Mode) => void }) {
  return (
    <RadioGroup
      accessibilityLabel={props.label}
      style={{ flexDirection: "row", alignSelf: "center", padding: 3, borderRadius: 19, backgroundColor: "#f3ede4" }}
    >
      {(["any", "one", "two"] as const).map((mode) => (
        <Radio
          checked={props.value === mode}
          onChange={() => props.onChange(mode)}
          hitSlop={{ top: 6, bottom: 6 }}
          style={{
            height: 32,
            minWidth: 84,
            paddingHorizontal: 14,
            borderRadius: 16,
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: props.value === mode ? "#ffffff" : "#ffffff00",
            boxShadow: props.value === mode ? "0 1px 3px rgba(60,40,20,0.16)" : "0 1px 3px rgba(60,40,20,0)",
            ...QUICK,
          }}
          focusVisibleStyle={FOCUS}
        >
          <Text style={{ fontSize: 14, lineHeight: 19, fontWeight: "500", color: props.value === mode ? INK : GRAY }}>
            {props.names[mode]}
          </Text>
        </Radio>
      ))}
    </RadioGroup>
  );
}

/** The arrows and the screen reader's actions of an adjustable control. */
const adjustable = (step: (by: number) => void, ends: (end: -1 | 1) => void) => ({
  captureKeys: ["left", "right", "up", "down", "home", "end"] as const,
  onKeyDown: (e: KeyEvent) => {
    const by = { ArrowLeft: -1, ArrowDown: -1, ArrowRight: 1, ArrowUp: 1 }[e.key];
    if (by) step(by);
    else if (e.key === "Home") ends(-1);
    else if (e.key === "End") ends(1);
  },
  accessibilityActions: [{ name: "increment" }, { name: "decrement" }],
  onAccessibilityAction: (e: { actionName: string }) => step(e.actionName === "increment" ? 1 : -1),
});

// ---------------------------------------------------------------------------------
// Price: a ruler that slides under a needle

/** Points between two prices on the ruler. */
const GAP = 14;
const LENGTH = ((PRICE.max - PRICE.min) / PRICE.step) * GAP;
const along = (price: number) => ((price - PRICE.min) / PRICE.step) * GAP;
const hold = (n: number, low: number, high: number) => Math.min(high, Math.max(low, n));

function PriceRuler(props: { filters: Filters; search: Search }) {
  const { mode, low, high } = props.filters.price;
  /** The end the needle holds. */
  const end = signal<"low" | "high">("high");
  const value = () => (end() === "low" ? low() : high());

  // Positions on the ruler, in points from its start: what lies under the needle, and
  // the two ends of what is chosen.
  const needle = createAnimatedValue(along(value()));
  const from = createAnimatedValue(mode() === "two" ? along(low()) : 0);
  const to = createAnimatedValue(mode() === "any" ? LENGTH : along(high()));
  let held = false;

  // Whatever changes the filter, the ruler goes there; the finger comes first.
  effect(() => {
    const at = { needle: along(value()), from: mode() === "two" ? along(low()) : 0, to: mode() === "any" ? LENGTH : along(high()) };
    if (held) return;
    springTo(needle, at.needle, SETTLE);
    springTo(from, at.from, SETTLE);
    springTo(to, at.to, SETTLE);
  });

  const limits = (): [number, number] =>
    mode() !== "two" ? [PRICE.min, PRICE.max] : end() === "low" ? [PRICE.min, high() - PRICE.step] : [low() + PRICE.step, PRICE.max];
  const choose = (price: number) => {
    if (mode() === "any") mode.set("one");
    const [least, most] = limits();
    const next = hold(Math.round(price / PRICE.step) * PRICE.step, least, most);
    if (next !== value()) (end() === "low" ? low : high).set(next);
  };

  // The drag: the ruler moves with the finger from the first point.
  let start = 0, origin = 0, last = { x: 0, t: 0 }, speed = 0;
  const follow = (at: number) => {
    const [a, b] = limits().map(along);
    // Past an end it gives a little, as a scroll view does.
    const inside = hold(at, a, b);
    const over = at - inside;
    const shown = inside + Math.sign(over) * 28 * (1 - Math.exp(-Math.abs(over) / 90));
    choose(PRICE.min + (at / GAP) * PRICE.step);
    needle.set(shown);
    (end() === "low" ? from : to).set(inside);
  };
  const grab = (e: GestureResponderEvent) => {
    held = true;
    start = e.pageX;
    origin = along(value());
    last = { x: e.pageX, t: e.timestamp };
    speed = 0;
    // Caught while it was still settling, it stays where it was caught.
    void needle.stop().then((r) => held && (origin = r.value));
  };
  const drag = (e: GestureResponderEvent) => {
    const dt = e.timestamp - last.t;
    if (dt > 0) speed = speed * 0.4 + ((last.x - e.pageX) / dt) * 0.6;
    last = { x: e.pageX, t: e.timestamp };
    follow(origin + start - e.pageX);
  };
  const release = (e: GestureResponderEvent) => {
    if (!held) return;
    held = false;
    const resting = e.timestamp - last.t > 60;
    if (e.pageX === start && speed === 0) return go(value());
    choose(PRICE.min + ((origin + start - last.x + (resting ? 0 : speed * 130)) / GAP) * PRICE.step);
    go(value(), resting ? 0 : speed * 1000);
  };
  const go = (price: number, velocity = 0) => {
    springTo(needle, along(price), { ...SETTLE, velocity });
    springTo(end() === "low" ? from : to, mode() === "any" ? LENGTH : along(price), { ...SETTLE, velocity });
  };

  const most = () => Math.max(1, ...props.search.byPrice());
  const Bars = (p: { color: string }) => (
    <View style={{ position: "absolute", left: 0, bottom: 0, height: 56 }}>
      <Each of={props.search.byPrice()}>
        {(n, i) => (
          <View
            style={{
              position: "absolute",
              left: i() * GAP - 3,
              bottom: 0,
              width: 6,
              height: n() === 0 ? 3 : 6 + (n() / most()) * 40,
              borderRadius: 3,
              backgroundColor: p.color,
            }}
          />
        )}
      </Each>
    </View>
  );
  const slide = needle.mul(-1);

  return (
    <View style={{ gap: 12 }}>
      <ModePicker label="Price" names={{ any: "Any", one: "Up to", two: "Between" }} value={mode()} onChange={(m) => {
        // The ceiling stays; the floor comes out of it.
        if (m === "two") low.set(Math.max(PRICE.min, Math.min(low(), high() - 2 * PRICE.step)));
        if (m === "two" && high() - low() < PRICE.step) high.set(low() + PRICE.step);
        end.set("high");
        mode.set(m);
      }} />

      <View style={{ height: 48, alignItems: "center", justifyContent: "center" }}>
        <Figure shown={mode() === "any"} x={0}>
          <Text style={{ ...FIGURE, color: INK }}>Any price</Text>
        </Figure>
        <Figure shown={mode() === "two"} x={mode() === "two" ? -72 : 0}>
          <Button
            accessibilityLabel={`From $${low()}`}
            selected={end() === "low"}
            disabled={mode() !== "two"}
            onPress={() => end.set("low")}
            style={{ paddingHorizontal: 8, borderRadius: 12 }}
            focusVisibleStyle={FOCUS}
          >
            <Text style={{ ...FIGURE, color: end() === "low" ? INK : "#776c63", ...QUICK }}>${low()}</Text>
          </Button>
        </Figure>
        <View
          style={{
            position: "absolute",
            width: 14,
            height: 2,
            borderRadius: 1,
            backgroundColor: PALE,
            opacity: mode() === "two" ? 1 : 0,
            ...QUICK,
          }}
        />
        <Figure shown={mode() !== "any"} x={mode() === "two" ? 72 : 0}>
          <Button
            accessibilityLabel={`Up to $${high()}`}
            selected={end() === "high"}
            disabled={mode() !== "two"}
            onPress={() => end.set("high")}
            style={{ paddingHorizontal: 8, borderRadius: 12 }}
            focusVisibleStyle={FOCUS}
          >
            <Text style={{ ...FIGURE, color: end() === "high" ? INK : "#776c63", ...QUICK }}>${high()}</Text>
          </Button>
        </Figure>
      </View>

      <View
        accessible
        focusable
        role="adjustable"
        accessibilityLabel={end() === "low" && mode() === "two" ? "Lowest price" : "Highest price"}
        accessibilityValue={{ min: PRICE.min, max: PRICE.max, now: value(), text: `$${value()}` }}
        {...adjustable((by) => choose(value() + by * PRICE.step), (e) => choose(e < 0 ? limits()[0] : limits()[1]))}
        onStartShouldSetResponder={() => true}
        onResponderGrant={(e) => (grab(e), true)}
        onResponderMove={drag}
        onResponderRelease={release}
        onResponderTerminate={release}
        style={{ height: 92, borderRadius: 14, overflow: "hidden", cursor: "ew-resize" }}
        focusVisibleStyle={FOCUS}
      >
        <View style={{ position: "absolute", left: "50%", top: 4, height: 84, pointerEvents: "none" }}>
          <View style={{ position: "absolute", left: 0, top: 0, height: 56, translate: [slide, 0] }}>
            <Bars color={PALE} />
          </View>
          {/* What is chosen: the same bars, seen through a window from one end to the other. */}
          <Window needle={needle} from={from} to={to}>
            <Bars color={PLUM} />
          </Window>
          <View style={{ position: "absolute", left: 0, top: 66, height: 20, translate: [slide, 0] }}>
            {[10, 30, 50, 70, 90, 110, 130, 150].map((p) => (
              <Text
                style={{
                  position: "absolute",
                  left: along(p) - 20,
                  width: 40,
                  textAlign: "center",
                  fontSize: 12,
                  lineHeight: 16,
                  color: GRAY,
                  fontVariant: ["tabular-nums"],
                }}
              >
                ${p}
              </Text>
            ))}
          </View>
        </View>
        {/* The needle, in two pieces, so that the bar it points at stays in sight. */}
        <Needle top={0} height={12} shown={mode() !== "any"} />
        <Needle top={62} height={5} shown={mode() !== "any"} />
        <View
          style={{
            position: "absolute",
            left: 0,
            top: 0,
            bottom: 0,
            width: 36,
            pointerEvents: "none",
            backgroundImage: "linear-gradient(90deg, #ffffff, #ffffff00)",
          }}
        />
        <View
          style={{
            position: "absolute",
            right: 0,
            top: 0,
            bottom: 0,
            width: 36,
            pointerEvents: "none",
            backgroundImage: "linear-gradient(270deg, #ffffff, #ffffff00)",
          }}
        />
      </View>
    </View>
  );
}

function Needle(props: { top: number; height: number; shown: boolean }) {
  return (
    <View
      style={{
        position: "absolute",
        left: "50%",
        marginLeft: -1,
        top: props.top,
        width: 2,
        height: props.height,
        borderRadius: 1,
        backgroundColor: INK,
        opacity: props.shown ? 1 : 0,
        pointerEvents: "none",
        ...QUICK,
      }}
    />
  );
}

/** Shows its children, laid out along the ruler, only from one point of it to another. */
function Window(props: { needle: AnimatedNode; from: AnimatedNode; to: AnimatedNode; children: JSX.Element }) {
  // A little past the two ends, so that the bars there show whole.
  const over = 5;
  const wide = LENGTH + 40;
  // One window ends at `to`; the one inside it starts at `from`; the content stays put.
  return (
    <View
      style={{
        position: "absolute",
        left: -wide,
        top: 0,
        width: wide,
        height: 56,
        overflow: "hidden",
        translate: [props.to.sub(props.needle).add(over), 0],
      }}
    >
      <View
        style={{
          position: "absolute",
          left: wide - 2 * over,
          top: 0,
          width: wide,
          height: 56,
          overflow: "hidden",
          translate: [props.from.sub(props.to), 0],
        }}
      >
        <View style={{ position: "absolute", left: over, top: 0, height: 56, translate: [props.from.mul(-1), 0] }}>{props.children}</View>
      </View>
    </View>
  );
}

function Figure(props: { shown: boolean; x: number; children: JSX.Element }) {
  return (
    <View
      accessibilityElementsHidden={!props.shown}
      style={{
        position: "absolute",
        opacity: props.shown ? 1 : 0,
        translate: [props.x, 0],
        pointerEvents: props.shown ? "auto" : "none",
        transitionProperty: "opacity, transform",
        transitionDuration: 220,
        transitionTimingFunction: "cubic-bezier(0.2, 0.8, 0.2, 1)",
      }}
    >
      {props.children}
    </View>
  );
}

// ---------------------------------------------------------------------------------
// Time: a dial from noon round to midnight

const DIAL = 268;
const RING = 84;
const TURN = Math.PI * 2;
const angle = (slot: number) => (slot / SLOTS) * TURN - Math.PI / 2;

function TimeDial(props: { filters: Filters; search: Search }) {
  const { mode, at, from, to } = props.filters.time;
  const ends = (): [number, number] => (mode() === "one" ? [at(), at()] : [from(), to()]);

  // In half hours: the handles, and the ends of the arc. Around one hour the arc
  // reaches a half hour past the handle each way; between two it ends at the handles.
  const first = createAnimatedValue(ends()[0]);
  const second = createAnimatedValue(ends()[1]);
  const [spanFrom, spanTo] = props.filters.timeSpan();
  const arcFrom = createAnimatedValue(spanFrom);
  const arcTo = createAnimatedValue(spanTo);
  let held: "first" | "second" | "both" | undefined;

  const settle = () => {
    const [a, b] = props.filters.timeSpan();
    springTo(arcFrom, a, SETTLE);
    springTo(arcTo, b, SETTLE);
    if (mode() === "any") return;
    springTo(first, ends()[0], SETTLE);
    springTo(second, ends()[1], SETTLE);
  };
  effect(() => {
    mode(), at(), from(), to();
    if (!held) settle();
  });

  const setFrom = (slot: number) => from.set(hold(Math.round(slot), 0, to() - 1));
  const setTo = (slot: number) => to.set(hold(Math.round(slot), from() + 1, SLOTS));
  const setAt = (slot: number) => at.set(hold(Math.round(slot), 0, SLOTS));

  // The drag. The finger turns the handle by as much as it turns itself, so nothing
  // jumps when it takes hold beside the middle.
  let turned = 0, last = 0, width = 0;
  const slotAt = (e: GestureResponderEvent) => {
    const a = Math.atan2(e.locationX - DIAL / 2, DIAL / 2 - e.locationY) / TURN;
    return (a < 0 ? a + 1 : a) * SLOTS;
  };
  const apart = (a: number, b: number) => Math.abs(((((a - b) % SLOTS) + SLOTS * 1.5) % SLOTS) - SLOTS / 2);
  const grab = (e: GestureResponderEvent) => {
    const slot = slotAt(e);
    last = slot;
    if (Math.hypot(e.locationX - DIAL / 2, e.locationY - DIAL / 2) < 44) return void (held = undefined);
    if (mode() !== "two") {
      held = "both";
      width = 0;
      if (mode() === "any" || apart(slot, at()) > 1.6) {
        turned = Math.round(slot);
        setAt(turned);
        mode.set("one");
        settle();
      } else turned = at();
      return;
    }
    const near = { first: apart(slot, from()), second: apart(slot, to()) };
    const inside = slot > from() && slot < to() && Math.min(near.first, near.second) > 1.2;
    held = inside ? "both" : near.first < near.second || (near.first === near.second && slot < from()) ? "first" : "second";
    width = to() - from();
    turned = held === "second" ? to() : from();
  };
  const drag = (e: GestureResponderEvent) => {
    if (!held) return;
    const slot = slotAt(e);
    turned += ((((slot - last) % SLOTS) + SLOTS * 1.5) % SLOTS) - SLOTS / 2;
    last = slot;
    if (mode() === "one") {
      const t = hold(turned, 0, SLOTS);
      setAt(t);
      first.set(t);
      second.set(t);
      arcFrom.set(t - 1);
      arcTo.set(t + 1);
    } else if (held === "both") {
      const t = hold(turned, 0, SLOTS - width);
      from.set(Math.round(t));
      to.set(Math.round(t) + width);
      first.set(t);
      arcFrom.set(t);
      second.set(t + width);
      arcTo.set(t + width);
    } else if (held === "first") {
      const t = hold(turned, 0, to() - 1);
      setFrom(t);
      first.set(t);
      arcFrom.set(t);
    } else {
      const t = hold(turned, from() + 1, SLOTS);
      setTo(t);
      second.set(t);
      arcTo.set(t);
    }
  };
  const release = () => {
    if (!held) return;
    held = undefined;
    settle();
  };

  const chosen = (slot: number) => slot >= props.filters.timeSpan()[0] && slot <= props.filters.timeSpan()[1];
  return (
    <View style={{ gap: 10, alignItems: "center" }}>
      <ModePicker label="Time" names={{ any: "Any", one: "Around", two: "Between" }} value={mode()} onChange={(m) => {
        // The arc stays where it is: the handle parts into its two ends, or they meet.
        if (m === "two") {
          from.set(hold(at() - 1, 0, SLOTS - 2));
          to.set(hold(at() + 1, 2, SLOTS));
        } else if (m === "one" && mode() === "two") setAt((from() + to()) / 2);
        mode.set(m);
      }} />
      <View
        style={{ width: DIAL, height: DIAL }}
        onStartShouldSetResponder={() => true}
        onResponderGrant={(e) => (grab(e), true)}
        onResponderMove={drag}
        onResponderRelease={release}
        onResponderTerminate={release}
      >
        <Canvas
          accessibilityElementsHidden
          style={{ position: "absolute", left: 0, top: 0, width: DIAL, height: DIAL, pointerEvents: "none" }}
          draw={(cx) => {
            const c = DIAL / 2;
            const bars = props.search.byTime();
            const most = Math.max(1, ...bars);
            cx.lineCap = "round";
            cx.lineWidth = 4;
            // Midnight stands where noon does, so its bar is noon's place: left out.
            for (let s = 0; s < SLOTS; s++) {
              const a = angle(s), r = RING + 24, n = bars[s] === 0 ? 0 : 2 + (bars[s] / most) * 12;
              cx.strokeStyle = chosen(s) || (s === 0 && chosen(SLOTS)) ? PLUM : PALE;
              cx.beginPath();
              cx.moveTo(c + Math.cos(a) * r, c + Math.sin(a) * r);
              cx.lineTo(c + Math.cos(a) * (r + n), c + Math.sin(a) * (r + n));
              cx.stroke();
            }
            cx.lineWidth = 12;
            cx.strokeStyle = "#f0e9df";
            cx.beginPath();
            cx.arc(c, c, RING, 0, TURN);
            cx.stroke();
            // Nothing chosen is nothing to stress: the whole ring is light.
            cx.strokeStyle = mode() === "any" ? "#d9b9c6" : PLUM;
            cx.beginPath();
            cx.arc(c, c, RING, arcFrom.mul(TURN / SLOTS).sub(Math.PI / 2), arcTo.mul(TURN / SLOTS).sub(Math.PI / 2));
            cx.stroke();
          }}
        />
        {[12, 3, 6, 9].map((h, i) => (
          <Text
            style={{
              position: "absolute",
              left: DIAL / 2 + Math.sin((i * TURN) / 4) * 62 - 14,
              top: DIAL / 2 - Math.cos((i * TURN) / 4) * 62 - 8,
              width: 28,
              textAlign: "center",
              fontSize: 12,
              lineHeight: 16,
              color: GRAY,
              pointerEvents: "none",
              opacity: i % 2 === 1 && mode() === "two" ? 0 : 1,
              ...QUICK,
            }}
          >
            {h}
          </Text>
        ))}
        <Handle
          turn={second}
          shown={mode() !== "any"}
          label={mode() === "two" ? "Until" : "Around"}
          slot={ends()[1]}
          onStep={(by) => (mode() === "two" ? setTo(to() + by) : setAt(at() + by))}
        />
        <Handle turn={first} shown={mode() === "two"} label="From" slot={from()} onStep={(by) => setFrom(from() + by)} />
        <View
          style={{
            position: "absolute",
            top: 0,
            left: 0,
            right: 0,
            bottom: 0,
            alignItems: "center",
            justifyContent: "center",
            pointerEvents: "none",
          }}
        >
          <Text
            style={{
              ...FIGURE,
              fontSize: mode() === "two" ? 21 : mode() === "any" ? 22 : 34,
              lineHeight: 38,
              letterSpacing: mode() === "one" ? -1 : -0.5,
              color: INK,
            }}
          >
            {mode() === "any" ? "Any time" : mode() === "one" ? clock(at()) : `${clock(from())} – ${clock(to())}`}
          </Text>
          <If when={mode() !== "any"}>
            <Text style={{ ...NOTE, marginTop: -4 }}>{half(ends()[1])}</Text>
          </If>
        </View>
      </View>
    </View>
  );
}

function Handle(props: { turn: AnimatedNode; shown: boolean; label: string; slot: number; onStep: (by: number) => void }) {
  return (
    <View
      accessibilityElementsHidden={!props.shown}
      style={{
        position: "absolute",
        top: 0,
        left: 0,
        right: 0,
        bottom: 0,
        alignItems: "center",
        pointerEvents: "none",
        opacity: props.shown ? 1 : 0,
        transitionProperty: "opacity",
        transitionDuration: 160,
        rotate: props.turn.interpolate({ inputRange: [0, SLOTS], outputRange: ["0deg", "360deg"], extrapolate: "extend" }),
      }}
    >
      <View
        accessible
        focusable={props.shown}
        role="adjustable"
        accessibilityLabel={props.label}
        accessibilityValue={{ min: 0, max: SLOTS, now: props.slot, text: `${clock(props.slot)} ${half(props.slot)}` }}
        {...adjustable(
          (by) => props.onStep(by),
          (end) => props.onStep(end * SLOTS),
        )}
        style={{
          marginTop: DIAL / 2 - RING - 16,
          width: 32,
          height: 32,
          borderRadius: 16,
          backgroundColor: "#ffffff",
          boxShadow: "0 1px 5px rgba(60,30,20,0.28)",
          alignItems: "center",
          justifyContent: "center",
        }}
        focusVisibleStyle={FOCUS}
      >
        <View style={{ width: 10, height: 10, borderRadius: 5, backgroundColor: PLUM }} />
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------------
// The sheet

type Section = "price" | "time" | "kitchen";

function FilterRow(props: { id: Section; open: boolean; label: string; value: string; active: boolean; children: JSX.Element }) {
  return (
    <AccordionItem value={props.id} style={{ borderBottomWidth: 1, borderColor: LINE }}>
      <AccordionHeader>
        <AccordionTrigger
          style={{ height: 60, flexDirection: "row", alignItems: "center", gap: 8, borderRadius: 12 }}
          activeStyle={{ opacity: 0.6 }}
          focusVisibleStyle={{ ...FOCUS, outlineOffset: -4 }}
        >
          <Text style={{ ...TITLE, flex: 1 }}>{props.label}</Text>
          <Text
            style={{
              ...NOTE,
              fontSize: 15,
              lineHeight: 20,
              color: props.active ? PLUM : GRAY,
              fontWeight: props.active ? "500" : "400",
              fontVariant: ["tabular-nums"],
            }}
          >
            {props.value}
          </Text>
          <View style={{ rotate: props.open ? "180deg" : "0deg", ...QUICK }}>
            <Icon name="down" size={20} color={GRAY} />
          </View>
        </AccordionTrigger>
      </AccordionHeader>
      <AccordionPanel reveal accessibilityLabel={props.label}>
        <View style={{ paddingTop: 4, paddingBottom: 20 }}>{props.children}</View>
      </AccordionPanel>
    </AccordionItem>
  );
}

function RoundButton(props: { icon: "minus" | "plus"; label: string; disabled: boolean; onPress: () => void }) {
  return (
    <Button
      accessibilityLabel={props.label}
      disabled={props.disabled}
      hitSlop={5}
      onPress={() => props.onPress()}
      style={{
        width: 36,
        height: 36,
        borderRadius: 18,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: "#f3ede4",
        ...QUICK,
      }}
      activeStyle={{ scale: 0.95, backgroundColor: "#e9e0d3" }}
      disabledStyle={{ opacity: 0.4 }}
      focusVisibleStyle={FOCUS}
    >
      <Icon name={props.icon} size={20} color={INK} />
    </Button>
  );
}

function FilterSheet(props: {
  open: boolean;
  section: Section | undefined;
  filters: Filters;
  search: Search;
  onSection: (s: Section | undefined) => void;
  onClose: () => void;
}) {
  const f = props.filters;
  const found = () => props.search.found().length;
  return (
    <Sheet
      open={props.open}
      onOpenChange={() => props.onClose()}
      closeOnSwipe
      accessibilityLabel="Filters"
      backdropStyle={{ backgroundColor: "rgba(45,30,20,0.34)" }}
      popupStyle={{ alignItems: "center", maxHeight: "94%" }}
    >
      <View
        style={{
          width: "100%",
          maxWidth: COLUMN,
          flexShrink: 1,
          borderTopLeftRadius: 28,
          borderTopRightRadius: 28,
          backgroundColor: "#ffffff",
        }}
      >
        <View style={{ width: 36, height: 4, borderRadius: 2, marginTop: 10, alignSelf: "center", backgroundColor: PALE }} />
        <View style={{ flexDirection: "row", alignItems: "center", paddingHorizontal: 20, paddingTop: 10, paddingBottom: 4 }}>
          <Text role="header" style={{ flex: 1, fontSize: 22, lineHeight: 30, fontWeight: "600", letterSpacing: -0.5, color: INK }}>
            Filters
          </Text>
          <Button
            disabled={!f.changed()}
            onPress={() => (f.reset(), announce("Filters reset"))}
            hitSlop={8}
            style={{ paddingHorizontal: 10, height: 34, borderRadius: 17, marginRight: -10, justifyContent: "center", ...QUICK }}
            activeStyle={{ backgroundColor: "#f3ede4" }}
            disabledStyle={{ opacity: 0 }}
            focusVisibleStyle={FOCUS}
          >
            <Text style={{ fontSize: 15, fontWeight: "500", color: PLUM }}>Reset</Text>
          </Button>
        </View>

        <Scroll style={{ flexShrink: 1 }} scrollbar={false} contentStyle={{ paddingHorizontal: 20 }}>
          <Accordion value={props.section ? [props.section] : []} onChange={(e) => props.onSection(e.value.at(-1) as Section | undefined)}>
            <FilterRow
              id="price"
              label="Price per person"
              value={f.priceText()}
              active={f.price.mode() !== "any"}
              open={props.section === "price"}
            >
              <PriceRuler filters={f} search={props.search} />
            </FilterRow>
            <FilterRow id="time" label="Time" value={f.timeText()} active={f.time.mode() !== "any"} open={props.section === "time"}>
              <TimeDial filters={f} search={props.search} />
            </FilterRow>
            <FilterRow
              id="kitchen"
              label="Kitchen"
              value={f.kitchenText()}
              active={f.kitchens().length > 0}
              open={props.section === "kitchen"}
            >
              <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
                {KITCHENS.map((k) => (
                  <Button
                    selected={f.kitchens().includes(k)}
                    onPress={() => f.kitchens.set(f.kitchens().includes(k) ? f.kitchens().filter((x) => x !== k) : [...f.kitchens(), k])}
                    hitSlop={{ top: 4, bottom: 4 }}
                    style={{
                      height: 40,
                      paddingLeft: 11,
                      paddingRight: 15,
                      borderRadius: 20,
                      borderWidth: 1,
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 6,
                      borderColor: f.kitchens().includes(k) ? PLUM : LINE,
                      backgroundColor: f.kitchens().includes(k) ? BLUSH : "#ffffff",
                      ...QUICK,
                    }}
                    activeStyle={{ scale: 0.97 }}
                    focusVisibleStyle={FOCUS}
                  >
                    <Icon name={k} size={18} color={f.kitchens().includes(k) ? PLUM : GRAY} />
                    <Text style={{ fontSize: 14.5, fontWeight: "500", color: f.kitchens().includes(k) ? PLUM : INK }}>{k}</Text>
                  </Button>
                ))}
              </View>
            </FilterRow>
          </Accordion>
          <View style={{ height: 64, flexDirection: "row", alignItems: "center" }}>
            <Text style={{ ...TITLE, flex: 1 }}>Guests</Text>
            <RoundButton icon="minus" label="One guest fewer" disabled={f.guests() === 1} onPress={() => f.guests.set(f.guests() - 1)} />
            <Text
              accessibilityLabel={plural(f.guests(), "guest")}
              style={{ width: 44, textAlign: "center", fontSize: 17, fontWeight: "600", color: INK, fontVariant: ["tabular-nums"] }}
            >
              {f.guests()}
            </Text>
            <RoundButton icon="plus" label="One guest more" disabled={f.guests() === 8} onPress={() => f.guests.set(f.guests() + 1)} />
          </View>
        </Scroll>

        <View
          style={{ paddingHorizontal: 20, paddingTop: 12, paddingBottom: safeArea().bottom + 20, borderTopWidth: 1, borderColor: LINE }}
        >
          <Button
            onPress={() => {
              const advice = props.search.advice();
              if (found() > 0) props.onClose();
              else if (advice) advice.apply();
              else f.reset();
            }}
            style={{
              height: 54,
              borderRadius: 27,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: found() > 0 ? PLUM : BLUSH,
              ...QUICK,
            }}
            activeStyle={{ scale: 0.97 }}
            focusVisibleStyle={FOCUS}
          >
            <Text
              accessibilityLiveRegion="polite"
              style={{
                fontSize: 16.5,
                lineHeight: 22,
                fontWeight: "600",
                letterSpacing: -0.2,
                color: found() > 0 ? "#ffffff" : PLUM,
                fontVariant: ["tabular-nums"],
              }}
            >
              {found() > 0 ? `Show ${plural(found(), "place")}` : nothing(props.search)}
            </Text>
          </Button>
        </View>
      </View>
    </Sheet>
  );
}

/** What helps when nothing matches. */
const nothing = (search: Search) => {
  const advice = search.advice();
  return advice ? `No match. ${advice.name}: ${plural(advice.found, "place")}` : "No match. Reset the filters";
};

// ---------------------------------------------------------------------------------
// The list

function FilterChip(props: { label: string; active: boolean; onPress: () => void; icon?: boolean }) {
  return (
    <Button
      hasPopup
      accessibilityLabel={`Filter: ${props.label}`}
      onPress={() => props.onPress()}
      hitSlop={{ top: 5, bottom: 5 }}
      style={{
        height: 36,
        paddingHorizontal: 14,
        borderRadius: 18,
        borderWidth: 1,
        flexDirection: "row",
        alignItems: "center",
        gap: 6,
        borderColor: props.active ? "#e6cbd6" : "#e2d9cc",
        backgroundColor: props.active ? BLUSH : "#ffffff",
        ...QUICK,
      }}
      activeStyle={{ scale: 0.97 }}
      focusVisibleStyle={FOCUS}
    >
      <If when={props.icon}>
        <Icon name="filters" size={18} color={INK} />
      </If>
      <Text style={{ fontSize: 14, lineHeight: 19, fontWeight: "500", color: props.active ? PLUM : INK, fontVariant: ["tabular-nums"] }}>
        {props.label}
      </Text>
    </Button>
  );
}

function PlaceRow(props: { place: Place; span: [number, number] }) {
  const tile = TILES[props.place.kitchen];
  const free = () => props.place.free.filter((s) => s >= props.span[0] && s <= props.span[1]);
  const slots = () => {
    const shown = free().slice(0, 3).map(clock).join(", ");
    return `${shown} ${half(free()[0])}${free().length > 3 ? `, ${free().length - 3} more` : ""}`;
  };
  return (
    <View
      accessible
      style={{ flexDirection: "row", alignItems: "center", gap: 14, paddingVertical: 13, borderBottomWidth: 1, borderColor: LINE }}
    >
      <View style={{ width: 50, height: 50, borderRadius: 15, alignItems: "center", justifyContent: "center", backgroundColor: tile.fill }}>
        <Icon name={props.place.kitchen} size={26} color={tile.ink} />
      </View>
      <View style={{ flex: 1, gap: 2 }}>
        <Text style={{ ...TITLE, numberOfLines: 1 }}>{props.place.name}</Text>
        <Text style={{ ...NOTE, numberOfLines: 1 }}>
          {props.place.kitchen} · {props.place.walk} min walk
        </Text>
        <Text style={{ ...NOTE, numberOfLines: 1, color: PLUM, fontWeight: "500", fontVariant: ["tabular-nums"] }}>{slots()}</Text>
      </View>
      <View style={{ alignItems: "flex-end" }}>
        <Text style={{ ...TITLE, fontVariant: ["tabular-nums"] }}>${props.place.price}</Text>
        <Text style={{ ...NOTE, fontSize: 12.5 }}>per person</Text>
      </View>
    </View>
  );
}

function Tables(props: { places: Place[] }) {
  const filters = createFilters();
  const search = createSearch(filters, props.places);
  const open = signal(false);
  const section = signal<Section | undefined>("price");
  const show = (s?: Section) => {
    if (s) section.set(s);
    open.set(true);
  };
  return (
    <View style={{ flex: 1, backgroundColor: PAGE }}>
      <Scroll
        style={{ flex: 1 }}
        scrollbar={false}
        contentStyle={{ alignItems: "center", paddingTop: safeArea().top + 28, paddingBottom: safeArea().bottom + 28 }}
      >
        <View style={{ width: "100%", maxWidth: COLUMN }}>
          <View style={{ paddingHorizontal: 20 }}>
            <Text style={NOTE}>Friday, Nov 6 · Harbour Quarter</Text>
            <Text role="header" style={{ marginTop: 2, fontSize: 30, lineHeight: 38, fontWeight: "600", letterSpacing: -0.9, color: INK }}>
              Tables tonight
            </Text>
          </View>
          <Scroll
            horizontal
            scrollbar={false}
            style={{ marginTop: 14 }}
            contentStyle={{ flexDirection: "row", gap: 8, paddingHorizontal: 20, paddingVertical: 6 }}
          >
            <FilterChip icon label="Filters" active={false} onPress={() => show()} />
            <FilterChip
              label={filters.price.mode() === "any" ? "Price" : filters.priceText()}
              active={filters.price.mode() !== "any"}
              onPress={() => show("price")}
            />
            <FilterChip
              label={filters.time.mode() === "any" ? "Time" : filters.timeText()}
              active={filters.time.mode() !== "any"}
              onPress={() => show("time")}
            />
            <FilterChip
              label={filters.kitchens().length === 0 ? "Kitchen" : filters.kitchenText()}
              active={filters.kitchens().length > 0}
              onPress={() => show("kitchen")}
            />
          </Scroll>
          <View style={{ paddingHorizontal: 20, marginTop: 10 }}>
            <Text style={{ ...NOTE, marginBottom: 2 }}>
              {plural(search.found().length, "place")} for {plural(filters.guests(), "guest")}
            </Text>
            <Each of={search.found()} key={(p: Place) => p.name}>
              {(p) => <PlaceRow place={p()} span={filters.timeSpan()} />}
            </Each>
            <If when={search.found().length === 0}>
              <View style={{ alignItems: "center", gap: 14, paddingVertical: 72 }}>
                <Text style={TITLE}>No table matches all of this</Text>
                <Button
                  onPress={() => {
                    LayoutAnimation.easeInEaseOut();
                    (search.advice()?.apply ?? filters.reset)();
                  }}
                  style={{ height: 44, paddingHorizontal: 20, borderRadius: 22, justifyContent: "center", backgroundColor: PLUM, ...QUICK }}
                  activeStyle={{ scale: 0.97 }}
                  focusVisibleStyle={FOCUS}
                >
                  <Text style={{ fontSize: 15, fontWeight: "600", color: "#ffffff" }}>
                    {search.advice() ? `${search.advice()!.name}: ${plural(search.advice()!.found, "place")}` : "Reset the filters"}
                  </Text>
                </Button>
              </View>
            </If>
          </View>
        </View>
      </Scroll>
      <FilterSheet
        open={open()}
        section={section()}
        filters={filters}
        search={search}
        onSection={section.set}
        onClose={() => open.set(false)}
      />
    </View>
  );
}

setColorScheme("light");
mount(() => <Tables places={PLACES} />);
