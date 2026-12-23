// An open case, seen from above. A tap sends a thing to its own place in it, or back; a drag
// carries it there by hand. The case says how full it is, the forecast says what is missing,
// and closing the case folds the lid over everything.
//
// What to take: `createPacking` holds what is packed, `plan` says where all of
// it lies at a window's size, `Thing` moves one thing between the two places it
// can be, `Lid` closes the case.
import {
  type AnimatedValue,
  Canvas,
  type CanvasRenderingContext2D,
  computed,
  createAnimatedValue,
  effect,
  type GestureResponderEvent,
  mount,
  Path2D,
  reduceMotion,
  safeArea,
  Scroll,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  View,
  type ViewRef,
  type ViewStyle,
} from "nsh";
import { Button, Toggle } from "nsh/base";

/** Springs there, or is there at once for people who ask for less motion. */
function springTo(value: AnimatedValue, to: number, config: Parameters<AnimatedValue["spring"]>[1]) {
  if (reduceMotion()) value.set(to);
  else value.spring(to, config);
}

// ---------------------------------------------------------------------------------
// Data

type Cx = CanvasRenderingContext2D;
interface Item {
  id: string;
  name: string;
  /** What it takes of the case, in percent. */
  room: number;
  /** Its place in the case, in the units of `INSIDE`. */
  place: { x: number; y: number; width: number; height: number };
  /** Draws it at the size of its place. */
  draw: (cx: Cx) => void;
}
const INSIDE = { width: 312, height: 228 };

const TRIP = { name: "Lisbon", days: "4 days", forecast: "14 to 19°, rain on Saturday", needs: "coat" };

// ---------------------------------------------------------------------------------
// Drawings: flat and soft, folded as they are packed, the light from the upper left

function box(cx: Cx, x: number, y: number, width: number, height: number, radii: number | number[], fill: Cx["fillStyle"]) {
  cx.fillStyle = fill;
  cx.beginPath();
  cx.roundRect(x, y, width, height, radii);
  cx.fill();
}
function line(cx: Cx, path: string, color: string, width: number) {
  cx.strokeStyle = color;
  cx.lineWidth = width;
  cx.lineCap = "round";
  cx.lineJoin = "round";
  cx.stroke(new Path2D(path));
}
function shape(cx: Cx, path: string, fill: Cx["fillStyle"]) {
  cx.fillStyle = fill;
  cx.fill(new Path2D(path));
}
function dot(cx: Cx, x: number, y: number, r: number, fill: string) {
  cx.fillStyle = fill;
  cx.beginPath();
  cx.arc(x, y, r, 0, Math.PI * 2);
  cx.fill();
}
/** From the lit upper left corner to the lower right. */
function lit(cx: Cx, width: number, height: number, from: string, to: string) {
  const g = cx.createLinearGradient(0, 0, width, height);
  g.addColorStop(0, from);
  g.addColorStop(1, to);
  return g;
}

function shirts(cx: Cx) {
  box(cx, 5, 8, 116, 102, 10, "#c9beab");
  box(cx, 4, 5, 116, 102, 10, "#f6f0e4");
  box(cx, 1, 1, 116, 101, 10, lit(cx, 116, 101, "#d98467", "#c66c50"));
  // The sleeves, folded under.
  line(cx, "M20 3C15 34 15 70 19 100M98 3C103 34 103 70 99 100", "#b55f46", 1.6);
  shape(cx, "M42 1H76L72 9Q59 17 46 9Z", "#9d4d37");
  shape(cx, "M42 0L59 15L46 30L33 7Q35 1 42 0Z", "#e39a7f");
  shape(cx, "M76 0L59 15L72 30L85 7Q83 1 76 0Z", "#e39a7f");
  line(cx, "M59 17V101", "#b55f46", 1.6);
  for (const y of [32, 53, 74, 94]) dot(cx, 64, y, 2.2, "#f6e3d6");
}

function jumper(cx: Cx) {
  box(cx, 3, 5, 119, 105, 16, "#c4a66c");
  box(cx, 1, 1, 119, 105, 16, lit(cx, 119, 105, "#efdcb2", "#dfc38b"));
  for (const x of [38, 60, 82]) {
    let path = `M${x} 26`;
    for (let y = 26; y < 88; y += 12) path += `q-6 3 0 6q6 3 0 6`;
    line(cx, path, "#cdae74", 2.4);
  }
  line(cx, "M22 14C17 40 17 66 21 90M99 14C104 40 104 66 100 90", "#d0b27a", 2);
  box(cx, 1, 91, 119, 15, [0, 0, 16, 16], "#d8bb82");
  for (let x = 12; x < 116; x += 7) line(cx, `M${x} 94V103`, "#c4a469", 1.6);
  shape(cx, "M36 1H85Q82 21 60.5 21Q39 21 36 1Z", "#c9a96d");
  shape(cx, "M42 1H79Q76 14 60.5 14Q45 14 42 1Z", "#a98a52");
}

function trousers(cx: Cx) {
  box(cx, 3, 4, 74, 131, 9, "#2c3e52");
  box(cx, 1, 1, 74, 131, 9, lit(cx, 74, 131, "#56708a", "#41586f"));
  box(cx, 1, 1, 74, 15, [9, 9, 0, 0], "#3a5067");
  for (const x of [15, 54]) box(cx, x, 0, 5, 18, 2, "#5f7993");
  dot(cx, 38, 8.5, 3, "#d9cfb8");
  line(cx, "M38 17V131", "#37495e", 2);
  line(cx, "M8 24Q20 28 24 17M68 24Q56 28 52 17", "#37495e", 1.8);
  line(cx, "M2 124H74", "#37495e", 1.4);
}

function shoes(cx: Cx) {
  const one = () => {
    shape(cx, "M24 3C39 3 44 17 43 36C42 50 40 58 41 74C42 94 36 104 24 104C12 104 6 94 7 74C8 58 4 50 4 36C4 17 9 3 24 3Z", "#cfc7b9");
    shape(cx, "M23 1C37 1 42 15 41 34C40 48 38 57 39 72C40 91 34 100 23 100C12 100 6 91 7 72C8 57 5 48 4 34C3 15 9 1 23 1Z", lit(cx, 44, 100, "#ffffff", "#ebe5da"));
    line(cx, "M9 23Q23 13 37 23", "#d5ccbd", 1.8);
    shape(cx, "M13 58Q23 51 33 58L32 80Q30 92 23 92Q16 92 14 80Z", "#6a7f86");
    shape(cx, "M15 33Q23 28 31 33L32 62Q23 57 14 62Z", "#e4ddd0");
    for (const y of [36, 43, 50]) line(cx, `M13 ${y}Q23 ${y - 4} 33 ${y}`, "#c66c50", 2.4);
  };
  one();
  cx.save();
  cx.translate(98, 106);
  cx.rotate(Math.PI);
  one();
  cx.restore();
}

function coat(cx: Cx) {
  box(cx, 3, 5, 94, 38, 18, "#b98519");
  const g = cx.createLinearGradient(0, 0, 0, 40);
  g.addColorStop(0, "#f8d06a");
  g.addColorStop(0.55, "#efb93e");
  g.addColorStop(1, "#d79f2a");
  box(cx, 1, 1, 95, 39, 18, g);
  line(cx, "M34 11Q50 8 64 11M36 30Q50 33 62 30", "#d49c2a", 1.8);
  for (const x of [21, 70]) box(cx, x, 0, 7, 41, 2, "#7d5a2c");
  line(cx, "M9 13C4 19 6 30 13 29C17 27 15 19 11 21", "#c38c1f", 1.8);
}

function socks(cx: Cx) {
  box(cx, 2, 4, 41, 59, 18, "#5f7a5c");
  box(cx, 1, 1, 41, 59, 18, lit(cx, 41, 59, "#a3bb9d", "#7f9b7b"));
  line(cx, "M6 38C14 48 30 48 38 38", "#6b8767", 2);
  shape(cx, "M1 19Q1 1 19 1H24Q42 1 42 19V21Q22 30 1 21Z", "#eee6d6");
  line(cx, "M4 13Q22 21 39 13", "#c66c50", 2.6);
}

function wash(cx: Cx) {
  box(cx, 3, 4, 44, 59, 11, "#8a5f66");
  box(cx, 1, 1, 45, 59, 11, lit(cx, 45, 59, "#cfa0a2", "#b5828a"));
  line(cx, "M3 19H44", "#8a5f66", 3);
  line(cx, "M36 19V30", "#f0e3d2", 3.4);
  line(cx, "M12 31V50M21 31V50", "#a7747c", 1.8);
}

function book(cx: Cx) {
  box(cx, 11, 4, 60, 81, 4, "#204a3e");
  box(cx, 10, 3, 58, 79, 3, "#f3ebdb");
  box(cx, 7, 1, 58, 80, [3, 5, 5, 3], lit(cx, 65, 80, "#3f8a73", "#2c6a57"));
  box(cx, 7, 1, 7, 80, [3, 0, 0, 3], "#25594a");
  box(cx, 23, 14, 33, 25, 3, "#f3ebdb");
  line(cx, "M29 23H50M29 30H43", "#3a7a66", 2);
}

const ITEMS: Item[] = [
  { id: "shirts", name: "Shirts", room: 18, place: { x: 84, y: 0, width: 124, height: 111 }, draw: shirts },
  { id: "trousers", name: "Trousers", room: 14, place: { x: 0, y: 0, width: 78, height: 136 }, draw: trousers },
  { id: "jumper", name: "Jumper", room: 22, place: { x: 84, y: 117, width: 124, height: 111 }, draw: jumper },
  { id: "shoes", name: "Shoes", room: 18, place: { x: 214, y: 0, width: 98, height: 108 }, draw: shoes },
  { id: "coat", name: "Rain coat", room: 8, place: { x: 214, y: 114, width: 98, height: 44 }, draw: coat },
  { id: "socks", name: "Socks", room: 5, place: { x: 214, y: 164, width: 44, height: 64 }, draw: socks },
  { id: "wash", name: "Wash bag", room: 9, place: { x: 264, y: 164, width: 48, height: 64 }, draw: wash },
  { id: "book", name: "Book", room: 6, place: { x: 0, y: 142, width: 78, height: 86 }, draw: book },
];

// ---------------------------------------------------------------------------------
// State

function createPacking(items: Item[], start: string[]) {
  const packed = signal(start);
  const closed = signal(false);
  const has = (id: string) => packed().includes(id);
  return {
    items,
    packed,
    closed,
    has,
    put: (id: string, inside: boolean) => has(id) !== inside && packed.set(inside ? [...packed(), id] : packed().filter((p) => p !== id)),
    full: computed(() => items.reduce((sum, item) => sum + (has(item.id) ? item.room : 0), 0)),
  };
}
type Packing = ReturnType<typeof createPacking>;

// ---------------------------------------------------------------------------------
// Look and plan

const INK = "#26303a";
const GRAY = "#6a6a66";
const PAGE = "#f5f0e7";
const SAND = "#e9e0d0";
const SHELL = "#33505c";
const RUST = "#a34a2e";

/** The case's wall, the lid's depth on the page while it stands open, and what lies around them. */
const WALL = 15;
const LEAN = 0.3;
const HEAD = 116;
const GAUGE = 62;
const FOOT = 84;
/** From this width on the things lie beside the case. */
const WIDE = 900;
const SPRING = { stiffness: 260, damping: 30, mass: 1 };
const SAMPLES = Array.from({ length: 21 }, (_, i) => i / 20);

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: SHELL, outlineOffset: 2 };
const QUICK: ViewStyle = {
  transitionProperty: "colors, opacity, transform",
  transitionDuration: 180,
  transitionTimingFunction: "ease-out",
};
const LABEL: TextStyle = {
  fontSize: 16,
  lineHeight: 22,
  fontWeight: "600",
  letterSpacing: -0.2,
  fontVariant: ["tabular-nums"],
  numberOfLines: 1,
};

/** Where everything lies: the case above the things on a phone, beside them on a wide window. */
function plan(width: number, height: number) {
  const inset = safeArea();
  const wide = width >= WIDE;
  const outside = { width: INSIDE.width + WALL * 2, height: INSIDE.height + WALL * 2 };
  const top = inset.top + 18;
  const cell = { width: wide ? 112 : Math.min(104, (width - 24) / 4), height: wide ? 124 : 92 };
  const room = wide ? height - 120 : height - top - inset.bottom - HEAD - GAUGE - cell.height * 2 - FOOT;
  const size = Math.max(
    0.45,
    Math.min(wide ? 1.55 : 1.08, room / (outside.height * (1 + LEAN)), (wide ? 540 : width - 32) / outside.width),
  );
  const body = { width: outside.width * size, height: outside.height * size };
  const lid = body.height * LEAN;
  const right = width / 2 + 60;
  const block = HEAD + GAUGE + cell.height * 2 + FOOT;
  const start = wide ? (height - block) / 2 : top;
  const side = wide ? cell.width * 4 : Math.min(width - 32, Math.max(body.width, cell.width * 4 - 8));
  const body0 = wide
    ? { x: width / 2 - body.width - 10, y: (height - body.height - lid) / 2 + lid - 8 }
    : { x: (width - body.width) / 2, y: top + HEAD + lid };
  const gauge = wide ? start + HEAD : body0.y + body.height;
  const left = wide ? right : (width - side) / 2;
  const tray = { x: wide ? right : (width - cell.width * 4) / 2, y: gauge + GAUGE };
  return {
    size,
    body,
    base: body0,
    head: { x: left, y: start, width: side },
    gauge: { x: left, y: gauge, width: side },
    cell,
    tray,
    foot: tray.y + cell.height * 2 + 14,
  };
}
type Plan = ReturnType<typeof plan>;

/** The middle and the size of a thing, packed or waiting. */
function spot(p: Plan, item: Item, index: number, inside: boolean) {
  const { x, y, width, height } = item.place;
  if (inside) return { x: p.base.x + (WALL + x + width / 2) * p.size, y: p.base.y + (WALL + y + height / 2) * p.size, size: p.size };
  const space = { width: p.cell.width - 26, height: p.cell.height - 34 };
  return {
    x: p.tray.x + ((index % 4) + 0.5) * p.cell.width,
    y: p.tray.y + Math.floor(index / 4) * p.cell.height + 6 + space.height / 2,
    size: Math.min(space.width / width, space.height / height, 0.9),
  };
}

// ---------------------------------------------------------------------------------
// One thing

function Thing(props: {
  packing: Packing;
  item: Item;
  index: number;
  plan: Plan;
  onTop: boolean;
  onTouch: () => void;
  onHold: (id: string | undefined) => void;
}) {
  const { packing, item, index } = props;
  const { width, height } = item.place;
  /** Its middle, and its size next to the one it has in the case. */
  const here = () => {
    const to = spot(props.plan, item, index, packing.has(item.id));
    return { ...to, size: to.size / props.plan.size };
  };
  const at = here();
  const x = createAnimatedValue(at.x);
  const y = createAnimatedValue(at.y);
  const size = createAnimatedValue(at.size);
  const held = signal(false);
  /** The hand's speed, in points per second. */
  let speed = { x: 0, y: 0 };
  let shown = props.plan;

  effect(() => {
    const to = here();
    if (held()) return;
    if (shown !== props.plan) {
      // The window changed: everything lies elsewhere, nothing travels.
      shown = props.plan;
      x.set(to.x);
      y.set(to.y);
      size.set(to.size);
      return;
    }
    x.stop();
    y.stop();
    size.stop();
    springTo(x, to.x, { ...SPRING, velocity: speed.x });
    springTo(y, to.y, { ...SPRING, velocity: speed.y });
    springTo(size, to.size, SPRING);
    speed = { x: 0, y: 0 };
  });

  let from = { x: 0, y: 0, pageX: 0, pageY: 0 };
  let last = { x: 0, y: 0, t: 0 };
  let moved = false;
  const grab = async (e: GestureResponderEvent) => {
    const { pageX, pageY } = e.nativeEvent;
    moved = false;
    last = { x: pageX, y: pageY, t: Date.now() };
    props.onTouch();
    held.set(true);
    from = { x: here().x, y: here().y, pageX, pageY };
    // Both now: a stop sent after a quick release would hold back the way into the case.
    const [nowX, nowY] = await Promise.all([x.stop(), y.stop()]);
    from = { ...from, x: nowX.value, y: nowY.value };
  };
  const drag = (e: GestureResponderEvent) => {
    const { pageX, pageY } = e.nativeEvent;
    const now = Date.now();
    if (now > last.t) {
      const keep = (old: number, d: number) => old * 0.4 + (d / (now - last.t)) * 1000 * 0.6;
      speed = { x: keep(speed.x, pageX - last.x), y: keep(speed.y, pageY - last.y) };
      last = { x: pageX, y: pageY, t: now };
    }
    if (!moved && Math.hypot(pageX - from.pageX, pageY - from.pageY) > 5) {
      moved = true;
      props.onHold(item.id);
      // In the hand it is as large as it will lie in the case.
      size.stop();
      springTo(size, 1, SPRING);
    }
    x.set(from.x + pageX - from.pageX);
    y.set(from.y + pageY - from.pageY);
  };
  const release = (cancelled: boolean) => {
    if (Date.now() - last.t > 80) speed = { x: 0, y: 0 };
    const { base, body } = props.plan;
    const over = last.x > base.x && last.x < base.x + body.width && last.y > base.y - 20 && last.y < base.y + body.height + 10;
    if (!cancelled) packing.put(item.id, moved ? over : !packing.has(item.id));
    props.onHold(undefined);
    held.set(false);
  };
  return (
    <View
      accessibilityElementsHidden
      onStartShouldSetResponder={() => !packing.closed()}
      onResponderGrant={(e) => (grab(e), true)}
      onResponderMove={drag}
      onResponderRelease={() => release(false)}
      onResponderTerminate={() => release(true)}
      style={{
        position: "absolute",
        left: (-width / 2) * props.plan.size,
        top: (-height / 2) * props.plan.size,
        width: width * props.plan.size,
        height: height * props.plan.size,
        zIndex: props.onTop ? 3 : 2,
        cursor: packing.closed() ? "default" : "grab",
        opacity: packing.closed() && !packing.has(item.id) ? 0.5 : 1,
        transitionProperty: "opacity",
        transitionDuration: 200,
        transform: [{ translateX: x }, { translateY: y }, { scale: size }],
      }}
    >
      <Canvas
        style={{ flex: 1, pointerEvents: "none" }}
        draw={(cx) => {
          cx.scale(props.plan.size, props.plan.size);
          item.draw(cx);
        }}
      />
    </View>
  );
}

// ---------------------------------------------------------------------------------
// The case

/** The shell and the lining of one half. */
function Half(props: { width: number; height: number; size: number; pocket?: boolean }) {
  return (
    <Canvas
      style={{ width: props.width, height: props.height, pointerEvents: "none" }}
      draw={(cx) => {
        cx.scale(props.size, props.size);
        const [w, h] = [INSIDE.width + WALL * 2, INSIDE.height + WALL * 2];
        box(cx, 0, 0, w, h, 30, lit(cx, w, h, "#4a6b78", "#294550"));
        box(cx, 7, 7, w - 14, h - 14, 24, "#22393f");
        box(cx, 9, 9, w - 18, h - 18, 22, "#eadfcb");
        // The wall throws its shade on the lining.
        const shade = cx.createLinearGradient(0, 9, 0, 40);
        shade.addColorStop(0, "rgba(84, 62, 36, 0.24)");
        shade.addColorStop(1, "rgba(84, 62, 36, 0)");
        box(cx, 9, 9, w - 18, h - 18, 22, shade);
        if (!props.pocket) return;
        box(cx, 30, 70, w - 60, h - 106, 16, "#dccdb2");
        line(cx, `M38 76H${w - 38}`, "#b59b72", 5);
      }}
    />
  );
}

function Lid(props: { packing: Packing; plan: Plan }) {
  const shut = createAnimatedValue(0);
  effect(() => {
    const to = props.packing.closed() ? 1 : 0;
    shut.stop();
    springTo(shut, to, { stiffness: 90, damping: 19, mass: 1 });
  });
  // Seen from above, a lid that turns on its hinge is as deep as the cosine of its angle.
  const open = Math.acos(LEAN);
  const depth = (t: number) => Math.cos(open + t * (Math.PI - open));
  const by = (of: (t: number) => number) => shut.interpolate({ inputRange: SAMPLES, outputRange: SAMPLES.map(of), extrapolate: "clamp" });
  const inner = by((t) => Math.max(0, depth(t)));
  const outer = by((t) => Math.max(0, -depth(t)));
  // It comes nearer to the eye as it passes upright.
  const near = by((t) => 1 + 0.06 * Math.sin(open + t * (Math.PI - open)) - 0.06 * Math.sin(open) * (1 - t));
  const size = () => props.plan.size;
  const body = () => props.plan.body;
  const place = (): ViewStyle => ({
    position: "absolute",
    left: props.plan.base.x,
    width: body().width,
    height: body().height,
    pointerEvents: "none",
  });
  return (
    <>
      <View
        style={{
          ...place(),
          top: props.plan.base.y - body().height + 5 * size(),
          zIndex: 0,
          transformOrigin: "50% 100%",
          transform: [{ scaleX: near }, { scaleY: inner }],
        }}
      >
        <Half width={body().width} height={body().height} size={size()} pocket />
      </View>
      <View
        style={{
          ...place(),
          top: props.plan.base.y,
          zIndex: 5,
          transformOrigin: "50% 0%",
          transform: [{ scaleX: near }, { scaleY: outer }],
        }}
      >
        <Canvas
          style={{ position: "absolute", width: body().width, height: body().height }}
          draw={(cx) => {
            cx.scale(size(), size());
            const [w, h] = [INSIDE.width + WALL * 2, INSIDE.height + WALL * 2];
            box(cx, 0, 0, w, h, 30, lit(cx, w, h, "#5a7d8a", "#2f4d59"));
            for (let y = 36; y < h - 20; y += 31) {
              line(cx, `M26 ${y}H${w - 26}`, "#2b4751", 4);
              line(cx, `M26 ${y + 3.5}H${w - 26}`, "#6b8d99", 1.5);
            }
          }}
        />
        <View style={{ flex: 1, alignItems: "center", justifyContent: "center" }}>
          <View
            style={{
              paddingHorizontal: 22 * size(),
              paddingVertical: 13 * size(),
              borderRadius: 14 * size(),
              backgroundColor: "#f6efe0",
              alignItems: "center",
            }}
          >
            <Text
              accessibilityElementsHidden
              style={{ fontSize: 27 * size(), lineHeight: 32 * size(), fontWeight: "700", letterSpacing: -0.6 * size(), color: INK }}
            >
              {TRIP.name}
            </Text>
            <Text accessibilityElementsHidden style={{ fontSize: 14 * size(), lineHeight: 18 * size(), color: GRAY }}>
              {TRIP.days}
            </Text>
          </View>
        </View>
      </View>
    </>
  );
}

function Case(props: { packing: Packing; plan: Plan; held: string | undefined }) {
  const size = () => props.plan.size;
  const body = () => props.plan.body;
  const base = () => props.plan.base;
  const item = () => props.packing.items.find((i) => i.id === props.held);
  return (
    <>
      <View
        style={{
          position: "absolute",
          left: base().x + body().width * 0.38,
          top: base().y + body().height - 6 * size(),
          width: body().width * 0.24,
          height: 20 * size(),
          borderRadius: 10 * size(),
          borderWidth: 6 * size(),
          borderColor: "#7d5a2c",
          zIndex: 0,
        }}
      />
      <View
        style={{
          position: "absolute",
          left: base().x,
          top: base().y,
          width: body().width,
          height: body().height,
          borderRadius: 30 * size(),
          zIndex: 1,
          pointerEvents: "none",
          boxShadow: "0 14px 26px rgba(74, 56, 32, 0.20)",
        }}
      >
        <Half width={body().width} height={body().height} size={size()} />
        <Each of={props.packing.items} key={(i: Item) => i.id}>
          {(i) => (
            <View
              style={{
                position: "absolute",
                left: (WALL + i().place.x) * size(),
                top: (WALL + i().place.y) * size(),
                width: i().place.width * size(),
                height: i().place.height * size(),
                borderRadius: 12 * size(),
                backgroundColor: "#d3c2a4",
                opacity: item()?.id === i().id ? 1 : 0,
                ...QUICK,
              }}
            />
          )}
        </Each>
      </View>
      <Lid packing={props.packing} plan={props.plan} />
    </>
  );
}

// ---------------------------------------------------------------------------------
// The page

function Pack(props: { items: Item[]; start: string[] }) {
  const packing = createPacking(props.items, props.start);
  const window = signal({ width: 390, height: 844 });
  const p = computed(() => plan(window().width, window().height));
  const top = signal("");
  const held = signal<string | undefined>(undefined);
  const needed = props.items.find((i) => i.id === TRIP.needs)!;
  const toggles = new Map<string, ViewRef>();
  const send = (id: string, inside: boolean) => {
    top.set(id);
    packing.put(id, inside);
  };
  const box = (r: { x: number; y: number; width: number }): ViewStyle => ({ position: "absolute", left: r.x, top: r.y, width: r.width });
  return (
    <Scroll style={{ flex: 1, backgroundColor: PAGE }} contentStyle={{ flexGrow: 1 }}>
      <View
        onLayout={(e) => window.set(e.bounds.size)}
        style={{ flexGrow: 1, minHeight: window().width >= WIDE ? 560 : 640, backgroundColor: PAGE, overflow: "hidden" }}
      >
        <View style={box(p().head)}>
          <Text role="header" style={{ fontSize: 30, lineHeight: 36, fontWeight: "700", letterSpacing: -0.8, color: INK }}>
            {TRIP.name}, {TRIP.days}
          </Text>
          <Text style={{ marginTop: 2, fontSize: 15.5, lineHeight: 21, color: GRAY }}>{TRIP.forecast}</Text>
          <View style={{ marginTop: 8, height: 36, flexDirection: "row", alignItems: "center" }}>
            <If when={!packing.has(needed.id) && !packing.closed()}>
              <Button
                onPress={() => {
                  send(needed.id, true);
                  // The hint goes: the keyboard's focus moves on to the thing itself.
                  setTimeout(() => toggles.get(needed.id)?.focus(), 0);
                }}
                hitSlop={4}
                style={{
                  height: 36,
                  paddingHorizontal: 15,
                  borderRadius: 18,
                  justifyContent: "center",
                  backgroundColor: "#f7dfa4",
                  ...QUICK,
                }}
                activeStyle={{ scale: 0.97 }}
                focusVisibleStyle={FOCUS}
              >
                <Text style={{ ...LABEL, fontSize: 15, color: "#5b4210" }}>It will rain: pack the {needed.name.toLowerCase()}</Text>
              </Button>
            </If>
            <If when={packing.has(needed.id) || packing.closed()}>
              <Text accessibilityLiveRegion="polite" style={{ ...LABEL, fontSize: 15, color: packing.has(needed.id) ? SHELL : RUST }}>
                {packing.has(needed.id) ? `The ${needed.name.toLowerCase()} is in` : `No ${needed.name.toLowerCase()}, and it will rain`}
              </Text>
            </If>
          </View>
        </View>

        <Case packing={packing} plan={p()} held={held()} />

        <View style={{ ...box(p().gauge), height: GAUGE, justifyContent: "flex-end", paddingBottom: 12, zIndex: 1, pointerEvents: "none" }}>
          <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
            <Text style={{ ...LABEL, color: INK }}>
              {packing.packed().length} of {props.items.length} packed
            </Text>
            <Text style={{ ...LABEL, fontWeight: "500", color: GRAY }}>
              {packing.full() === 0 ? "Empty" : packing.full() === 100 ? "Full" : `${packing.full()}% full`}
            </Text>
          </View>
        </View>

        <View
          style={{
            position: "absolute",
            left: p().tray.x,
            top: p().tray.y,
            width: p().cell.width * 4,
            flexDirection: "row",
            flexWrap: "wrap",
            zIndex: 1,
          }}
        >
          <Each of={props.items} key={(i: Item) => i.id}>
            {(item) => (
              <Toggle
                ref={(view: ViewRef) => toggles.set(item().id, view)}
                pressed={packing.has(item().id)}
                disabled={packing.closed()}
                onChange={() => send(item().id, !packing.has(item().id))}
                accessibilityLabel={`${item().name}, ${packing.has(item().id) ? "packed" : "not packed"}`}
                style={{
                  width: p().cell.width,
                  height: p().cell.height,
                  borderRadius: 16,
                  justifyContent: "flex-end",
                  alignItems: "center",
                  paddingBottom: 6,
                }}
                focusVisibleStyle={{ ...FOCUS, outlineOffset: -3 }}
              >
                <View
                  style={{
                    flex: 1,
                    justifyContent: "center",
                    opacity: packing.has(item().id) ? 1 : 0,
                    ...QUICK,
                    transitionDelay: packing.has(item().id) ? 120 : 0,
                  }}
                >
                  <Canvas style={{ width: 24, height: 24 }} draw={(cx) => line(cx, "M5.5 12.5L10 17L18.5 7.5", "#a89d89", 2.4)} />
                </View>
                <Text
                  style={{
                    fontSize: 13.5,
                    lineHeight: 18,
                    fontWeight: "500",
                    color: packing.has(item().id) ? GRAY : INK,
                    numberOfLines: 1,
                    ...QUICK,
                  }}
                >
                  {item().name}
                </Text>
              </Toggle>
            )}
          </Each>
        </View>

        <Each of={props.items} key={(i: Item) => i.id}>
          {(item, index) => (
            <Thing
              packing={packing}
              item={item()}
              index={index()}
              plan={p()}
              onTop={top() === item().id}
              onTouch={() => top.set(item().id)}
              onHold={(id) => held.set(id)}
            />
          )}
        </Each>

        <View style={{ ...box({ ...p().head, y: p().foot }), zIndex: 1 }}>
          <Button
            disabled={packing.packed().length === 0}
            onPress={() => packing.closed.set(!packing.closed())}
            style={{
              height: 54,
              borderRadius: 27,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: packing.closed() ? SAND : SHELL,
              ...QUICK,
            }}
            activeStyle={{ scale: 0.98 }}
            disabledStyle={{ opacity: 0.4 }}
            focusVisibleStyle={FOCUS}
          >
            <Text style={{ ...LABEL, fontSize: 17, color: packing.closed() ? INK : "#ffffff" }}>
              {packing.closed() ? "Open it again" : "Close the case"}
            </Text>
          </Button>
        </View>
      </View>
    </Scroll>
  );
}

setColorScheme("light");
mount(() => <Pack items={ITEMS} start={["shirts", "trousers"]} />);
