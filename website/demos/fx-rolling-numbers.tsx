// Inspired by Number flow: digits that roll between values by Max Barvian: https://kitesmotion.com/a/number-flow-digits-that-roll-between-values-797515
//
// A shopping bag whose total rolls to its next amount. Every place of the total
// (the ones, the tens, the separator) is a slot that stays: a digit's slot is a
// strip of 0 to 9 on a spring of its own, which turns the way the amount went,
// and a digit that did not change does not move. JS starts the springs; the UI
// thread runs them. Only the total rolls: it is the one number to watch. Screen
// readers get it as one text.
//
// What to take: `Rolling` with `layout` and `Ruler`: give it an amount, a size
// and a width.
import {
  type AnimatedValue,
  Canvas,
  type CanvasRenderingContext2D,
  createAnimatedValue,
  effect,
  mount,
  reduceMotion,
  Scroll,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  View,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

const PAGE = "#0e1016";
const LINE = "#262a32";
const TEXT = "#eceef1";
const MUTED = "#a3a8b0";
const FOCUS = { outlineStyle: "solid", outlineWidth: 2, outlineColor: "#8fc1ff", outlineOffset: 2 } as const;

/** A slot: a digit of a place (10 to the `place`), or a fixed character. */
interface Slot {
  key: string;
  char?: string;
  place?: number;
}
// From left to right, the only order they ever have.
const SLOTS: Slot[] = [
  { key: "$", char: "$" },
  { key: "4", place: 4 },
  { key: "3", place: 3 },
  { key: "group", char: "," },
  { key: "2", place: 2 },
  { key: "1", place: 1 },
  { key: "0", place: 0 },
  { key: "point", char: "." },
  { key: "-1", place: -1 },
  { key: "-2", place: -2 },
];

// The width of each character, measured once at 100 points.
const RULER = 100;
const CHARS = ["0", ...SLOTS.flatMap((slot) => (slot.char ? [slot.char] : []))];
function createWidths() {
  const widths = signal<Record<string, number>>({});
  return { widths, ready: () => CHARS.every((char) => widths()[char]) };
}
type Widths = ReturnType<typeof createWidths>;
const face: TextStyle = { fontWeight: "600", fontVariant: ["tabular-nums"] };

function Ruler(props: Widths) {
  const { widths } = props;
  return (
    <View
      accessibilityElementsHidden
      style={{ position: "absolute", left: 0, top: 0, opacity: 0, pointerEvents: "none", alignItems: "flex-start" }}
    >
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

const money = (amount: number) => `$${amount.toFixed(2).replace(/\B(?=(\d{3})+\.)/g, ",")}`;

/** Which slots an amount fills, each digit's value and the amount in cents. */
function layout(amount: number) {
  const units = Math.round(amount * 100);
  const digits = String(units).padStart(3, "0");
  const digit = new Map<string, number>();
  for (let i = 0; i < digits.length; i++) digit.set(String(digits.length - 3 - i), Number(digits[i]));
  const shown = new Set(["$", "point", ...digit.keys()]);
  if (digit.has("3")) shown.add("group");
  return { shown, digit, text: money(amount), units };
}

/** An amount against the right edge of `width`, so its cents stay where they are; scaled down when it is wider. */
function Rolling(props: Widths & { amount: number; size: number; width: number }) {
  const { size, widths, ready } = props;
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
  let start = 0;

  effect(() => {
    if (!ready()) return;
    const next = layout(props.amount);
    const wide = (slot: Slot) => (widths()[slot.char ?? "0"] * size) / RULER;
    const total = slots.reduce((sum, slot) => sum + (next.shown.has(slot.key) ? wide(slot) : 0), 0);
    const first = last === undefined;
    const still = first || reduceMotion();
    const up = first || next.units >= last!;
    last = next.units;

    const move = (value: AnimatedValue, to: number, slower = 0) => {
      if (still) return value.set(to);
      const k = 520 / (1 + slower * 0.12);
      value.spring(to, { stiffness: k, damping: 2 * Math.sqrt(k) });
    };

    let x = -total;
    slots.forEach((slot) => {
      const shown = next.shown.has(slot.key);
      if (shown && !slot.on) {
        // It comes in at the number's start.
        slot.x.set(start);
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
      move(slot.x, x);
      move(slot.seen, shown ? 1 : 0);
      slot.on = shown;
      if (shown) x += wide(slot);
    });
    start = -total;
    move(fit, Math.min(1, props.width / total));
  });

  return (
    <View style={{ width: props.width, height: line }}>
      {/* What screen readers read: the value as one text, clear over the slots. */}
      <Text
        accessibilityLiveRegion="polite"
        style={{
          position: "absolute",
          left: 0,
          top: 0,
          width: props.width,
          height: line,
          fontSize: size * 0.5,
          lineHeight: line,
          textAlign: "right",
          numberOfLines: 1,
          color: "transparent",
        }}
      >
        {layout(props.amount).text}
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
        <View style={{ position: "absolute", left: props.width, top: 0, width: 0, height: line, scale: fit }}>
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

// ---- The bag ----

type Draw = (cx: CanvasRenderingContext2D, s: number) => void;
/** A shape filled from `top` to `low`, `from` and `to` in fractions of the height. */
const fill = (cx: CanvasRenderingContext2D, s: number, from: number, to: number, top: string, low: string) => {
  const paint = cx.createLinearGradient(0, s * from, 0, s * to);
  paint.addColorStop(0, top);
  paint.addColorStop(1, low);
  cx.fillStyle = paint;
  cx.fill();
};
const mug: Draw = (cx, s) => {
  cx.strokeStyle = "#a9b4b4";
  cx.lineWidth = s * 0.055;
  cx.beginPath();
  cx.arc(s * 0.66, s * 0.5, s * 0.115, -Math.PI / 2, Math.PI / 2);
  cx.stroke();
  cx.beginPath();
  cx.roundRect(s * 0.28, s * 0.3, s * 0.4, s * 0.42, [s * 0.03, s * 0.03, s * 0.12, s * 0.12]);
  fill(cx, s, 0.3, 0.72, "#dfe4e1", "#a9b4b4");
};
const throwRug: Draw = (cx, s) => {
  [0.58, 0.46, 0.34].forEach((y, i) => {
    cx.beginPath();
    cx.roundRect(s * 0.2, s * y, s * 0.6, s * 0.15, s * 0.07);
    fill(cx, s, y, y + 0.15, ["#c59f86", "#d1ae96", "#dfc1ab"][i], ["#a88470", "#b8937c", "#c9a68f"][i]);
  });
};
const tray: Draw = (cx, s) => {
  cx.beginPath();
  cx.ellipse(s * 0.5, s * 0.53, s * 0.33, s * 0.2, 0, 0, Math.PI * 2);
  fill(cx, s, 0.33, 0.73, "#c9a477", "#8f6c48");
  cx.beginPath();
  cx.ellipse(s * 0.5, s * 0.505, s * 0.27, s * 0.145, 0, 0, Math.PI * 2);
  fill(cx, s, 0.36, 0.65, "#a98257", "#bb946a");
};

const ITEMS = [
  { name: "Stoneware mug", note: "Fog, 350 ml", price: 24, draw: mug, back: "#2d3638" },
  { name: "Linen throw", note: "Clay, 130 × 180 cm", price: 86.5, draw: throwRug, back: "#38302e" },
  { name: "Oak serving tray", note: "Oiled, 38 cm", price: 48.75, draw: tray, back: "#33302a" },
];
const MOST = 9;
const FREE_FROM = 150;
const DELIVERY = 12;

/** A line through points, in a box of 20. */
const line = (cx: CanvasRenderingContext2D, points: number[]) => {
  cx.beginPath();
  cx.moveTo(points[0], points[1]);
  for (let i = 2; i < points.length; i += 2) cx.lineTo(points[i], points[i + 1]);
  cx.stroke();
};
const GLYPHS = {
  check: (cx: CanvasRenderingContext2D) => line(cx, [4.5, 10.5, 8.5, 14, 15.5, 6]),
  minus: (cx: CanvasRenderingContext2D) => line(cx, [4, 10, 16, 10]),
  plus: (cx: CanvasRenderingContext2D) => {
    line(cx, [10, 4, 10, 16]);
    line(cx, [4, 10, 16, 10]);
  },
};
function Icon(props: { name: keyof typeof GLYPHS; size: number; tint: string }) {
  return (
    <Canvas
      style={{ pointerEvents: "none", width: props.size, height: props.size }}
      draw={(cx, { width }) => {
        cx.scale(width / 20, width / 20);
        cx.strokeStyle = props.tint;
        cx.lineWidth = 1.6;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        GLYPHS[props.name](cx);
      }}
    />
  );
}

function Step(props: { label: string; icon: "plus" | "minus"; disabled: boolean; onPress: () => void }) {
  return (
    <Button
      accessibilityLabel={props.label}
      disabled={props.disabled}
      onPress={props.onPress}
      style={{
        width: 44,
        height: 44,
        borderRadius: 22,
        alignItems: "center",
        justifyContent: "center",
        opacity: props.disabled ? 0.35 : 1,
      }}
      hoverStyle={{ backgroundColor: "rgba(255,255,255,0.06)" }}
      activeStyle={{ scale: 0.94, backgroundColor: "rgba(255,255,255,0.12)" }}
      focusVisibleStyle={{ ...FOCUS, outlineOffset: 0 }}
    >
      <Icon name={props.icon} size={18} tint={TEXT} />
    </Button>
  );
}

function Line(props: { label: string; value: string }) {
  return (
    <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
      <Text style={{ fontSize: 15, color: MUTED }}>{props.label}</Text>
      <Text style={{ fontSize: 15, color: TEXT, fontVariant: ["tabular-nums"] }}>{props.value}</Text>
    </View>
  );
}

function App() {
  setColorScheme("dark");
  const measured = createWidths();
  const counts = signal([2, 1, 1]);
  const placed = signal(false);
  const count = () => counts().reduce((sum, n) => sum + n, 0);
  const goods = () => ITEMS.reduce((sum, item, i) => sum + item.price * counts()[i], 0);
  const delivery = () => (count() === 0 || goods() >= FREE_FROM ? 0 : DELIVERY);
  const change = (index: number, by: number) => {
    placed.set(false);
    counts.set(counts().map((n, i) => (i === index ? Math.min(MOST, Math.max(0, n + by)) : n)));
  };
  const width = () => Math.min(430, windowSize().width);
  return (
    <Scroll style={{ flex: 1, backgroundColor: PAGE }} contentStyle={{ alignItems: "center", minHeight: windowSize().height }}>
      <Ruler {...measured} />
      <View style={{ width: width(), flexGrow: 1, maxHeight: 900, paddingHorizontal: 24, paddingTop: 44, paddingBottom: 28, gap: 28 }}>
        <View style={{ gap: 4 }}>
          <Text role="header" style={{ fontSize: 32, fontWeight: "700", color: TEXT }}>Your bag</Text>
          <Text style={{ fontSize: 15, color: MUTED }}>{count() === 1 ? "1 item" : `${count()} items`}</Text>
        </View>
        <View style={{ gap: 24 }}>
          <Each of={ITEMS}>
            {(item, index) => (
              <View style={{ flexDirection: "row", alignItems: "center", gap: 16 }}>
                <Canvas
                  accessibilityElementsHidden
                  style={{
                    width: 84,
                    height: 84,
                    borderRadius: 18,
                    overflow: "hidden",
                    backgroundColor: item().back,
                    opacity: counts()[index()] ? 1 : 0.45,
                  }}
                  draw={(cx, size) => item().draw(cx, size.width)}
                />
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={{ fontSize: 16, fontWeight: "600", color: TEXT, numberOfLines: 1 }}>{item().name}</Text>
                  <Text style={{ fontSize: 13, color: MUTED, numberOfLines: 1 }}>{item().note}</Text>
                  <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", marginLeft: -13 }}>
                    <View style={{ flexDirection: "row", alignItems: "center" }}>
                      <Step
                        label={`One ${item().name} less`}
                        icon="minus"
                        disabled={counts()[index()] === 0}
                        onPress={() => change(index(), -1)}
                      />
                      <Text
                        accessibilityLabel={`${item().name}: ${counts()[index()]}`}
                        style={{
                          width: 22,
                          textAlign: "center",
                          fontSize: 16,
                          fontWeight: "600",
                          color: TEXT,
                          fontVariant: ["tabular-nums"],
                        }}
                      >
                        {String(counts()[index()])}
                      </Text>
                      <Step
                        label={`One ${item().name} more`}
                        icon="plus"
                        disabled={counts()[index()] === MOST}
                        onPress={() => change(index(), 1)}
                      />
                    </View>
                    <Text style={{ fontSize: 15, color: counts()[index()] ? TEXT : MUTED, fontVariant: ["tabular-nums"] }}>
                      {counts()[index()] ? money(item().price * counts()[index()]) : "Not included"}
                    </Text>
                  </View>
                </View>
              </View>
            )}
          </Each>
        </View>
        <View style={{ flexGrow: 1 }} />
        <View style={{ gap: 12, borderTopWidth: 1, borderColor: LINE, paddingTop: 20 }}>
          <Line label="Items" value={money(goods())} />
          <Line
            label={count() && delivery() ? `Delivery, free from $${FREE_FROM}` : "Delivery"}
            value={delivery() ? money(delivery()) : count() ? "Free" : "–"}
          />
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", marginTop: 4 }}>
            <Text style={{ fontSize: 17, fontWeight: "600", color: TEXT }}>Total</Text>
            <Rolling {...measured} amount={goods() + delivery()} size={44} width={width() - 48 - 60} />
          </View>
          <Button
            disabled={count() === 0}
            onPress={() => placed.set(!placed())}
            style={{
              height: 54,
              marginTop: 8,
              borderRadius: 27,
              flexDirection: "row",
              gap: 8,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: placed() ? "#2a3a33" : TEXT,
              opacity: count() ? 1 : 0.4,
            }}
            activeStyle={{ scale: 0.97 }}
            focusVisibleStyle={FOCUS}
          >
            <If when={placed()}>
              <Icon name="check" size={20} tint="#a9dcc0" />
            </If>
            <Text style={{ fontSize: 17, fontWeight: "600", color: placed() ? "#a9dcc0" : PAGE }}>
              {placed() ? "Order placed" : "Check out"}
            </Text>
          </Button>
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
