import { type AnimatedValue, createAnimatedValue, effect, type JSX, mount, reduceMotion, Scroll, setColorScheme, signal, Text, type TextStyle, View, windowSize } from "nsh";
import { Button, Slider } from "nsh/base";
import { desktop, focusRing, Icon, Segmented, sliderFill, sliderLook } from "./palette";

// A value whose digits roll to the next one. Every place of the number (the
// ones, the tens, the separator, the sign, the unit) is a slot that stays: a
// digit's slot is a strip of 0 to 9 on a spring of its own, which turns the
// way the value went, and each slot springs sideways to where the new number
// has it. JS starts the springs; the UI thread runs them. Screen readers get
// the value as one text.
// Inspired by Number flow, digits that roll between values: https://kitesmotion.com/a/number-flow-digits-that-roll-between-values-797515
const PAGE = "#0e1016";
const SURFACE = "#14171d";
const TEXT = "#eceef1";
const MUTED = "#9a9ea5";

type Format = "Currency" | "Percent" | "Plain";

// A format shows an amount: 1284.5 is $1,284.50, +12.8% and 1,285.
const FORMATS: Record<Format, { places: number; per: number; prefix?: string; suffix?: string; plus?: boolean; step: number }> = {
  Currency: { places: 2, per: 1, prefix: "$", step: 1 },
  Percent: { places: 1, per: 100, suffix: "%", plus: true, step: 10 },
  Plain: { places: 0, per: 1, step: 1 },
};

/** A slot: a digit of a place (10 to the `place`), or a fixed character. */
interface Slot {
  key: string;
  char?: string;
  place?: number;
}
// From left to right, the only order they ever have.
const SLOTS: Slot[] = [
  { key: "minus", char: "−" },
  { key: "plus", char: "+" },
  { key: "$", char: "$" },
  { key: "5", place: 5 },
  { key: "4", place: 4 },
  { key: "3", place: 3 },
  { key: "group", char: "," },
  { key: "2", place: 2 },
  { key: "1", place: 1 },
  { key: "0", place: 0 },
  { key: "point", char: "." },
  { key: "-1", place: -1 },
  { key: "-2", place: -2 },
  { key: "%", char: "%" },
];
const LARGEST = 999_999;

// The width of each character, measured once at 100 points.
const RULER = 100;
const CHARS = ["0", ...SLOTS.flatMap((slot) => (slot.char ? [slot.char] : []))];
const widths = signal<Record<string, number>>({});
const ready = () => CHARS.every((char) => widths()[char]);
const face: TextStyle = { fontWeight: "600", fontVariant: ["tabular-nums"] };

function Ruler() {
  return (
    <View accessibilityElementsHidden style={{ position: "absolute", left: 0, top: 0, opacity: 0, pointerEvents: "none", alignItems: "flex-start" }}>
      <Each of={CHARS}>
        {(char) => (
          <Text
            onLayout={({ bounds }) => widths.set({ ...widths(), [char()]: bounds.size.width })}
            style={{ ...face, position: "absolute", fontSize: RULER, color: TEXT }}
          >
            {char()}
          </Text>
        )}
      </Each>
    </View>
  );
}

const speed = signal(50);
const bounce = signal(30);
const spread = signal(50);

/** Which slots a number fills, each digit's value and the number as text. */
function layout(amount: number, format: Format) {
  const f = FORMATS[format];
  const units = Math.round((Math.abs(amount) / f.per) * 10 ** f.places);
  const digits = String(units).padStart(f.places + 1, "0");
  const digit = new Map<string, number>();
  for (let i = 0; i < digits.length; i++) digit.set(String(digits.length - 1 - i - f.places), Number(digits[i]));
  const shown = new Set(digit.keys());
  if (units && amount < 0) shown.add("minus");
  if (units && amount > 0 && f.plus) shown.add("plus");
  if (f.prefix) shown.add(f.prefix);
  if (f.suffix) shown.add(f.suffix);
  if (digit.has("3")) shown.add("group");
  if (f.places) shown.add("point");
  const text = SLOTS.filter((slot) => shown.has(slot.key))
    .map((slot) => slot.char ?? digit.get(slot.key))
    .join("");
  return { shown, digit, text, value: (Math.sign(amount) * units) / 10 ** f.places };
}

/** The number, centered in `width` and scaled down when it is wider. */
function Rolling(props: { amount: number; format: Format; size: number; width: number; live?: boolean; testID?: string }) {
  const size = props.size;
  const line = Math.round(size * 1.42);
  const slots = SLOTS.map((slot) => ({
    ...slot,
    x: createAnimatedValue(0),
    seen: createAnimatedValue(0),
    // The strip's place: it only grows as digits roll up, and shows modulo 10.
    roll: createAnimatedValue(0),
    at: 0,
    on: false,
  }));
  const fit = createAnimatedValue(1);
  let last: number | undefined;
  let edges = [0, 0];

  effect(() => {
    if (!ready()) return;
    const next = layout(props.amount, props.format);
    const wide = (slot: Slot) => (widths()[slot.char ?? "0"] * size) / RULER;
    const total = slots.reduce((sum, slot) => sum + (next.shown.has(slot.key) ? wide(slot) : 0), 0);
    const first = last === undefined;
    const still = first || reduceMotion();
    const up = first || next.value >= last!;
    last = next.value;

    const stiffness = 60 + speed() * 3.2;
    const move = (value: AnimatedValue, to: number, slower = 0, bouncy = true) => {
      if (still) return value.set(to);
      const k = stiffness / (1 + slower * (spread() / 100) * 0.9);
      value.spring(to, { stiffness: k, damping: 2 * Math.sqrt(k) * (bouncy ? 1 - bounce() * 0.0055 : 1) });
    };

    let x = -total / 2;
    slots.forEach((slot, index) => {
      const shown = next.shown.has(slot.key);
      if (shown && !slot.on) {
        // It comes in from the end of the number it joins.
        const leading = index < SLOTS.findIndex((s) => s.key === "0");
        slot.x.set(leading ? edges[0] - (edges[0] ? wide(slot) * 0.5 : 0) : edges[1]);
        if (slot.place !== undefined) {
          slot.at = 0;
          slot.roll.set(0);
        }
      }
      // The higher the place, the slower it settles.
      const slower = slot.place === undefined ? 0 : slot.place + 2;
      if (slot.place !== undefined) {
        const now = ((slot.at % 10) + 10) % 10;
        const to = next.digit.get(slot.key) ?? 0;
        slot.at += up ? (to - now + 10) % 10 : -((now - to + 10) % 10);
        move(slot.roll, slot.at, slower);
      }
      move(slot.x, x, 0, false);
      move(slot.seen, shown ? 1 : 0, 0, false);
      slot.on = shown;
      if (shown) x += wide(slot);
    });
    edges = [-total / 2, total / 2];
    move(fit, Math.min(1, props.width / total), 0, false);
  });

  return (
    <View style={{ width: props.width, height: line }}>
      {/* What screen readers read: the value as one text, clear over the slots. */}
      <Text
        testID={props.testID}
        accessibilityLiveRegion={props.live ? "polite" : "none"}
        style={{ position: "absolute", left: 0, top: 0, width: props.width, height: line, fontSize: size * 0.5, lineHeight: line, textAlign: "center", numberOfLines: 1, color: "transparent" }}
      >
        {layout(props.amount, props.format).text}
      </Text>
      <View
        accessibilityElementsHidden
        style={{
          width: props.width,
          height: line,
          overflow: "hidden",
          pointerEvents: "none",
          maskImage: "linear-gradient(180deg, transparent 0%, black 17%, black 83%, transparent 100%)",
        }}
      >
        <View style={{ position: "absolute", left: props.width / 2, top: 0, width: 0, height: line, scale: fit }}>
          <Each of={slots}>
            {(item) => {
              const slot = item();
              const strip = slot.place === undefined ? [slot.char!] : ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
              return (
                <View
                  style={{
                    position: "absolute",
                    left: 0,
                    top: 0,
                    width: size * 1.2,
                    opacity: slot.seen,
                    translate: [slot.x, slot.place === undefined ? 0 : slot.roll.mod(10).mul(-line)],
                  }}
                >
                  <Each of={strip}>
                    {(char) => <Text style={{ ...face, fontSize: size, lineHeight: line, height: line, color: TEXT }}>{char()}</Text>}
                  </Each>
                </View>
              );
            }}
          </Each>
        </View>
      </View>
    </View>
  );
}

/** A parameter: its name and value over a slider. */
function Param(props: { label: string; value: number; onChange: (value: number) => void }) {
  return (
    <View style={{ flex: 1, minWidth: 180, gap: 6 }}>
      <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
        <Text style={{ fontSize: 13, color: MUTED }}>{props.label}</Text>
        <Text style={{ fontSize: 13, color: TEXT, fontVariant: ["tabular-nums"] }}>{`${props.value}%`}</Text>
      </View>
      <Slider
        value={props.value}
        onChange={({ value }) => props.onChange(value as number)}
        accessibilityLabel={props.label}
        rangeStyle={sliderFill(0, props.value / 100)}
        {...sliderLook()}
      />
    </View>
  );
}

function Round(props: { label: string; onPress: () => void; wide?: boolean; children: JSX.Element }) {
  return (
    <Button
      accessibilityLabel={props.label}
      onPress={props.onPress}
      style={{
        height: 48,
        width: props.wide ? undefined : 48,
        paddingHorizontal: props.wide ? 22 : 0,
        borderRadius: 24,
        flexDirection: "row",
        gap: 8,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: "#232833",
        transitionProperty: "transform, colors",
        transitionDuration: 140,
      }}
      hoverStyle={{ backgroundColor: "#2c3240" }}
      activeStyle={{ scale: 0.94, backgroundColor: "#343b4b" }}
      focusVisibleStyle={focusRing()}
    >
      {props.children}
    </Button>
  );
}

const TILES: { label: string; format: Format; from: number; to: number }[] = [
  { label: "Steps today", format: "Plain", from: 800, to: 24_000 },
  { label: "Against last week", format: "Percent", from: -6_000, to: 14_000 },
  { label: "Left this month", format: "Currency", from: -400, to: 2_400 },
];
const between = (from: number, to: number) => from + Math.random() * (to - from);

function App() {
  setColorScheme("dark");
  const format = signal<Format>("Currency");
  const amount = signal(1284.5);
  const tiles = [signal(9_482), signal(1_240), signal(812.4)];
  const step = (way: number) => amount.set(Math.max(-LARGEST, Math.min(LARGEST, amount() + way * FORMATS[format()].step)));
  const shuffle = () => {
    // Any size, from a few to hundreds of thousands, and now and then below zero.
    const size = 10 ** between(0.8, 5.9);
    amount.set(Math.round(size * (Math.random() < 0.3 ? -1 : 1) * 100) / 100);
    TILES.forEach((tile, i) => tiles[i].set(between(tile.from, tile.to)));
  };
  const room = () => Math.min(760, windowSize().width - 32);
  const tile = () => (room() - 24) / 3;
  return (
    <Scroll style={{ flex: 1, backgroundColor: PAGE }} contentStyle={{ padding: 16, alignItems: "center", minHeight: windowSize().height, justifyContent: "center" }}>
      <Ruler />
      <View style={{ width: room(), gap: 12 }}>
        <View style={{ borderRadius: 24, backgroundColor: SURFACE, alignItems: "center", paddingTop: 20, paddingBottom: 28, gap: desktop ? 30 : 38 }}>
          <View style={{ width: desktop ? undefined : 280 }}>
            <Segmented options={["Currency", "Percent", "Plain"] as const} value={format()} onChange={(v) => format.set(v)} />
          </View>
          <Rolling testID="number" live amount={amount()} format={format()} size={room() >= 600 ? 104 : 68} width={room() - 40} />
          <View style={{ flexDirection: "row", gap: 12 }}>
            <Round label="Decrease" onPress={() => step(-1)}>
              <Icon name="minus" size={20} tint={TEXT} />
            </Round>
            <Round label="Shuffle" wide onPress={shuffle}>
              <Text style={{ fontSize: 15, fontWeight: "600", color: TEXT }}>Shuffle</Text>
            </Round>
            <Round label="Increase" onPress={() => step(1)}>
              <Icon name="plus" size={20} tint={TEXT} />
            </Round>
          </View>
        </View>
        <View style={{ flexDirection: "row", gap: 12 }}>
          <Each of={TILES}>
            {(item, index) => (
              <View style={{ width: tile(), borderRadius: 20, backgroundColor: SURFACE, paddingVertical: 14, alignItems: "center", gap: 4 }}>
                <Rolling amount={tiles[index()]()} format={item().format} size={26} width={tile() - 20} />
                <Text style={{ fontSize: 12, color: MUTED, numberOfLines: 1 }}>{item().label}</Text>
              </View>
            )}
          </Each>
        </View>
        <View style={{ flexDirection: "row", flexWrap: "wrap", columnGap: 28, rowGap: 12, borderRadius: 24, backgroundColor: SURFACE, padding: 20 }}>
          <Param label="Speed" value={speed()} onChange={(v) => speed.set(v)} />
          <Param label="Bounce" value={bounce()} onChange={(v) => bounce.set(v)} />
          <Param label="Stagger" value={spread()} onChange={(v) => spread.set(v)} />
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
