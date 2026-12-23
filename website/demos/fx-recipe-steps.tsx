// A recipe to read from across the kitchen. One step at a time in large type, the next one showing below it; a swipe, a
// press or an arrow key goes on. Amounts stand in the text and follow the number of guests, and so does the drawing
// under it: one more onion, a longer piece of butter, a fuller pot. A step's timer moves from the step down into the
// bar, where it runs on whatever step is open, and a press on it leads back to its step.
//
// What to take: `createCooking` holds the guests and the timers; `Steps` is the pager; each drawing is a function of
// its own.
import {
  type AnimatedValue,
  announce,
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  createAnimatedValue,
  effect,
  Image,
  LayoutAnimation,
  type LayoutAnimationConfig,
  mount,
  Path2D,
  reduceMotion,
  safeArea,
  Scroll,
  type ScrollRef,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  View,
  type ViewRef,
  type ViewStyle,
} from "nsh";
import { Button } from "nsh/base";

/** Springs there, or is there at once for people who ask for less motion. */
function springTo(value: AnimatedValue, to: number, config: Parameters<AnimatedValue["spring"]>[1]) {
  if (reduceMotion()) value.set(to);
  else value.spring(to, config);
}

// ---------------------------------------------------------------------------------
// Data

/** An amount for two; `one` and `many` are the words after it. */
interface Amount {
  two: number;
  one: string;
  many: string;
}
interface Step {
  /** Text, with the ids of amounts in braces. */
  text: string;
  /** What lies on the counter for it. */
  drawing: Drawing;
  timer?: { name: string; seconds: number };
}
const AMOUNTS: Record<string, Amount> = {
  lentils: { two: 150, one: "g", many: "g" },
  water: { two: 600, one: "ml", many: "ml" },
  onions: { two: 2, one: "onion", many: "onions" },
  butter: { two: 40, one: "g", many: "g" },
  garlic: { two: 2, one: "clove", many: "cloves" },
  cumin: { two: 1, one: "teaspoon", many: "teaspoons" },
  lemon: { two: 0.5, one: "lemon", many: "lemons" },
  yoghurt: { two: 80, one: "g", many: "g" },
};
const STEPS: Step[] = [
  { drawing: pot, text: "Boil {lentils} of green lentils in {water} of salted water until soft.", timer: { name: "Lentils", seconds: 18 * 60 } },
  { drawing: onions, text: "Peel {onions} and slice into thin rings." },
  { drawing: butter, text: "Melt {butter} of butter over medium heat. Add the onions and let them brown slowly.", timer: { name: "Onions", seconds: 12 * 60 } },
  { drawing: garlic, text: "Push the onions aside. Fry {garlic} of garlic and {cumin} of cumin until you smell them.", timer: { name: "Garlic", seconds: 20 } },
  { drawing: lemon, text: "Drain the lentils and stir them in with the juice of {lemon}." },
  { drawing: bowls, text: "Serve with {yoghurt} of yoghurt and plenty of black pepper." },
];

/** What a cook can weigh or cut: grams by five, the rest by halves. */
function amount(id: string, guests: number) {
  const { two, one, many } = AMOUNTS[id];
  const exact = (two * guests) / 2;
  if (many === "ml" && exact >= 1000) return `${Math.round(exact / 100) / 10} litres`;
  if (exact >= 20) return `${Math.round(exact / 5) * 5} ${many}`;
  const halves = Math.max(1, Math.round(exact * 2));
  const number = halves === 1 ? "½" : `${Math.floor(halves / 2)}${halves % 2 ? "½" : ""}`;
  return `${number} ${halves <= 2 ? one : many}`;
}

/** A step's text as it is read aloud, its amounts filled in. */
const spoken = (step: Step, guests: number) => step.text.split(/[{}]/).map((part, i) => (i % 2 ? amount(part, guests) : part)).join("");

const time = (seconds: number) => `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;

// ---------------------------------------------------------------------------------
// State

interface Timer {
  step: number;
  name: string;
  /** Seconds left when it was last started or paused. */
  left: number;
  /** When it was started; none while it is paused. */
  since?: number;
}

function createCooking(steps: Step[]) {
  const guests = signal(2);
  const timers = signal<Timer[]>([]);
  const now = signal(Date.now());
  const left = (t: Timer) => Math.max(0, Math.ceil(t.left - (t.since === undefined ? 0 : (now() - t.since) / 1000)));
  const change = (step: number, to: (t: Timer) => Timer) => timers.set(timers().map((t) => (t.step === step ? to(t) : t)));

  let rung: number[] = [];
  const tick = setInterval(() => {
    if (!timers().some((t) => t.since !== undefined)) return;
    now.set(Date.now());
    for (const t of timers()) {
      if (left(t) > 0 || rung.includes(t.step)) continue;
      rung = [...rung, t.step];
      announce(`${t.name}: time is up`);
    }
  }, 250);
  cleanup(() => clearInterval(tick));

  return {
    steps,
    guests,
    timers,
    left,
    of: (step: number) => timers().find((t) => t.step === step),
    start(step: number) {
      const timer = steps[step].timer!;
      if (!reduceMotion()) LayoutAnimation.configureNext(MOVE);
      now.set(Date.now());
      timers.set([...timers(), { step, name: timer.name, left: timer.seconds, since: Date.now() }]);
    },
    pause(step: number) {
      now.set(Date.now());
      change(step, (t) => ({ ...t, left: left(t), since: t.since === undefined ? Date.now() : undefined }));
    },
    /** Ends it, or takes away one that has rung. */
    stop(step: number) {
      if (!reduceMotion()) LayoutAnimation.configureNext(MOVE);
      rung = rung.filter((r) => r !== step);
      timers.set(timers().filter((t) => t.step !== step));
    },
  };
}
type Cooking = ReturnType<typeof createCooking>;

// ---------------------------------------------------------------------------------
// Look

const INK = "#2a221b";
const GRAY = "#73695d";
const PAGE = "#fbf7ee";
const SAND = "#efe7d8";
const PINE = "#1f5f4b";
const MINT = "#dfeae2";
const RUST = "#a8421c";
const COLUMN = 640;
/** How much of the next step shows below the one that is open. */
const PEEK = 102;
const BAR = 60;

const SPRING = { type: "spring", stiffness: 330, damping: 36.5, mass: 1 } as const;
const MOVE: LayoutAnimationConfig = {
  duration: 320,
  create: { type: "easeOut", property: "opacity", duration: 180 },
  update: SPRING,
  delete: { type: "easeOut", property: "opacity", duration: 100 },
};

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: PINE, outlineOffset: 2 };
const QUICK: ViewStyle = {
  transitionProperty: "colors, opacity, transform",
  transitionDuration: 180,
  transitionTimingFunction: "ease-out",
};
const NOTE: TextStyle = { fontSize: 14.5, lineHeight: 20, color: GRAY, fontVariant: ["tabular-nums"], numberOfLines: 1 };
const LABEL: TextStyle = {
  fontSize: 17,
  lineHeight: 23,
  fontWeight: "600",
  letterSpacing: -0.2,
  fontVariant: ["tabular-nums"],
  numberOfLines: 1,
};

const glyph = (d: string, fill = "none") =>
  `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="${d}" fill="${fill}" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>`)}`;
const ICONS = {
  minus: glyph("M6 12h12"),
  plus: glyph("M6 12h12M12 6v12"),
  next: glyph("M12 5.5v13M6 12.5l6 6 6-6"),
  first: glyph("M12 18.5v-13M6 11.5l6-6 6 6"),
  timer: glyph("M12 20a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM12 9.5V13l2.2 1.5M10 3h4"),
  pause: glyph("M9 6.5v11M15 6.5v11"),
  play: glyph("M8.5 6.5v11l8.5-5.5z", "#000"),
  close: glyph("m7.5 7.5 9 9M16.5 7.5l-9 9"),
};

function Icon(props: { name: keyof typeof ICONS; size: number; color: string }) {
  return <Image src={ICONS[props.name]} fadeDuration={0} style={{ width: props.size, height: props.size, tintColor: props.color }} />;
}

// ---------------------------------------------------------------------------------
// The drawings: what a step needs, as much of it as the guests need

type Node = ReturnType<ReturnType<typeof createAnimatedValue>["interpolate"]>;
type Cx = CanvasRenderingContext2D;
interface Counter {
  /** A number for each count of guests, 1 to 12, moving between them as guests come and go. */
  by: (of: (guests: number) => number) => Node;
  /** From one number to another over the last of the way to this many guests. */
  from: (guests: number, out: number, there: number) => Node;
  /** From one number to another as the step opens. */
  open: (from: number, to: number) => Node;
}
/** Draws into a box of `BOX`, from its middle. The light comes from the upper left. */
type Drawing = (cx: Cx, on: Counter) => void;

const MOST = 12;
const BOX = { width: 340, height: 220 };
const TURN = Math.PI * 2;
const SHADE = "rgba(94, 66, 34, 0.13)";

function oval(cx: Cx, x: number, y: number, rx: number, ry: number, fill: Cx["fillStyle"], turn = 0) {
  cx.fillStyle = fill;
  cx.beginPath();
  cx.ellipse(x, y, rx, ry, turn, 0, TURN);
  cx.fill();
}
function shape(cx: Cx, path: string, fill: Cx["fillStyle"]) {
  cx.fillStyle = fill;
  cx.fill(new Path2D(path));
}
function gradient(cx: Cx, x0: number, y0: number, x1: number, y1: number, ...colors: string[]) {
  const g = cx.createLinearGradient(x0, y0, x1, y1);
  colors.forEach((c, i) => g.addColorStop(i / (colors.length - 1), c));
  return g;
}
/** The same scatter every time. */
function scatter(count: number, seed: number) {
  let n = seed;
  const next = () => (n = (n * 16807) % 2147483647) / 2147483647;
  return Array.from({ length: count }, () => [next(), next(), next()] as const);
}

/** Where the `i`th of `n` things stands: as large as they fit, in centred rows that end on the counter. */
function place(i: number, n: number, item: { width: number; height: number; most: number }, room = BOX) {
  let best = { size: 0, columns: 1, rows: 1 };
  for (let columns = 1; columns <= n; columns++) {
    const rows = Math.ceil(n / columns);
    const size = Math.min(item.most, room.width / (columns * item.width), room.height / (rows * item.height));
    if (size > best.size + 0.001) best = { size, columns, rows };
  }
  const { size, columns, rows } = best;
  const row = Math.floor(i / columns);
  const inRow = row === rows - 1 ? n - row * columns : columns;
  return { x: ((i % columns) - (inRow - 1) / 2) * item.width * size, y: room.height / 2 - (rows - row - 0.5) * item.height * size, size };
}
/** One thing for each that is needed; one more makes the others move up. */
function each(
  cx: Cx,
  on: Counter,
  count: (guests: number) => number,
  item: { width: number; height: number; most: number },
  draw: (i: number) => void,
  room = BOX,
) {
  for (let i = 0; i < count(MOST); i++) {
    // One that is not there yet waits, smaller, where it will stand, until the others have made room.
    const at = (guests: number) => place(i, Math.max(i + 1, count(guests)), item, room);
    let first = 1;
    while (count(first) <= i) first++;
    cx.save();
    cx.translate(on.by((g) => at(g).x), on.by((g) => at(g).y));
    const size = on.by((g) => at(g).size);
    cx.scale(size, size);
    if (first > 1) {
      const grown = on.from(first, 0.9, 1);
      cx.scale(grown, grown);
      cx.globalAlpha = on.from(first, 0, 1);
    }
    draw(i);
    cx.restore();
  }
}

const LENTIL = ["#7d7f42", "#8d8d4c", "#6c6f38", "#99965a"];

function pot(cx: Cx, on: Counter) {
  const body = "M-108 -62V62Q-108 94 -76 94H76Q108 94 108 62V-62Z";
  oval(cx, 6, 97, 122, 9, SHADE);
  // Handles, behind the glass.
  cx.strokeStyle = PINE;
  cx.lineWidth = 11;
  cx.lineCap = "round";
  for (const side of [-1, 1]) {
    cx.beginPath();
    cx.moveTo(side * 110, -34);
    cx.bezierCurveTo(side * 146, -36, side * 146, 8, side * 110, 6);
    cx.stroke();
  }
  oval(cx, 0, -62, 108, 15, "#e3e9df");
  shape(cx, body, "#e9eee5");
  cx.save();
  cx.clip(new Path2D(`${body}M-108 -62a108 15 0 0 1 216 0Z`));
  cx.save();
  cx.translate(0, on.by((g) => 66 - g * 9.6));
  cx.fillStyle = "#bfd8d2";
  cx.fillRect(-110, 0, 220, 200);
  oval(cx, 0, 0, 108, 13, "#d3e6e0");
  cx.restore();
  cx.save();
  cx.translate(0, on.by((g) => 80 - g * 5.4));
  cx.fillStyle = "#777a3f";
  cx.fillRect(-110, 0, 220, 200);
  oval(cx, 0, 0, 108, 11, "#83854a");
  for (const [x, y, z] of scatter(230, 7)) oval(cx, x * 220 - 110, y * 84 - 7, 6.4, 4.2, LENTIL[Math.floor(z * 4)], z * 3);
  cx.restore();
  cx.restore();
  // The glass itself: a rim and one long light.
  cx.strokeStyle = "#ffffff";
  cx.lineWidth = 3;
  cx.beginPath();
  cx.ellipse(0, -62, 108, 15, 0, 0, TURN);
  cx.stroke();
  cx.globalAlpha = 0.55;
  cx.lineWidth = 7;
  cx.beginPath();
  cx.moveTo(-90, -32);
  cx.lineTo(-90, 52);
  cx.stroke();
}

function onions(cx: Cx, on: Counter) {
  const slices = [30, 41, 45, 41, 31];
  each(cx, on, (g) => g, { width: 158, height: 104, most: 1.15 }, () => {
    oval(cx, 4, 45, 66, 6, SHADE);
    slices.forEach((r, i) => {
      cx.save();
      cx.translate(on.open((i - 2) * 13, (i - 2) * 25), 45 - r);
      cx.scale(on.open(0.3, 0.52), 1);
      oval(cx, -8, 0, r, r, "#c98a3f");
      oval(cx, 0, 0, r, r, "#e2b269");
      oval(cx, 0, 0, r - 2.5, r - 2.5, "#fbf3e0");
      cx.lineWidth = 2;
      cx.strokeStyle = "#e4cfa4";
      for (let ring = r - 9; ring > 3; ring -= 7.5) {
        cx.beginPath();
        cx.ellipse(0, 0, ring, ring, 0, 0, TURN);
        cx.stroke();
      }
      cx.restore();
    });
  });
}

function butter(cx: Cx, on: Counter) {
  // A packet of 240 g on its side; the piece that is cut off is what the step needs.
  const [left, long, tall, deep, back] = [-158, 276, 74, 30, 34];
  const cut = (g: number) => left + (long * g) / MOST;
  const block = (
    from: number | Node,
    to: number | Node,
    toBack: number | Node,
    fromBack: number | Node,
    colors: { front: Cx["fillStyle"]; top: string; end: string },
  ) => {
    const face = (fill: Cx["fillStyle"], points: [number | Node, number][]) => {
      cx.fillStyle = cx.strokeStyle = fill;
      cx.lineWidth = 3;
      cx.lineJoin = "round";
      cx.beginPath();
      points.forEach(([x, y], i) => (i ? cx.lineTo(x, y) : cx.moveTo(x, y)));
      cx.closePath();
      cx.fill();
      cx.stroke();
    };
    face(colors.top, [[from, -20], [fromBack, -20 - deep], [toBack, -20 - deep], [to, -20]]);
    face(colors.end, [[to, -20], [toBack, -20 - deep], [toBack, tall - 20 - deep], [to, tall - 20]]);
    face(colors.front, [[from, -20], [to, -20], [to, tall - 20], [from, tall - 20]]);
  };
  cx.translate(0, 42);
  oval(cx, 6, 57, 168, 8, SHADE);
  cx.save();
  cx.translate(on.open(0, 12), 0);
  cx.globalAlpha = on.by((g) => (g < MOST ? 1 : 0));
  block(on.by(cut), left + long, left + long + back, on.by((g) => cut(g) + back), { front: "#f4f1e6", top: "#fffdf6", end: "#dcd8c8" });
  // The wrapper: a band of the kitchen's green, and a mark every 20 g.
  cx.save();
  cx.beginPath();
  cx.rect(on.by(cut), -20, 400, tall);
  cx.clip();
  cx.fillStyle = PINE;
  cx.fillRect(left, 22, long, 14);
  for (let mark = 1; mark < MOST; mark++) cx.fillRect(cut(mark) - 0.75, -20, 1.5, 12);
  cx.restore();
  cx.restore();
  cx.save();
  cx.translate(on.open(0, -10), 0);
  block(
    left,
    on.by(cut),
    on.by((g) => cut(g) + back),
    left + back,
    { front: gradient(cx, 0, -20, 0, 54, "#f8dc84", "#f1cb62"), top: "#fdeeb4", end: "#e2b84f" },
  );
  cx.restore();
}

function garlic(cx: Cx, on: Counter) {
  cx.save();
  cx.translate(-64, 0);
  each(
    cx,
    on,
    (g) => g,
    { width: 70, height: 92, most: 1.35 },
    (i) => {
      oval(cx, 3, 37, 25, 4.5, SHADE);
      cx.save();
      if (i % 2) cx.scale(-1, 1);
      shape(
        cx,
        "M4 -42C-2 -24 -28 -8 -27 14C-26 32 -12 38 2 38C18 38 28 28 26 10C24 -10 8 -22 4 -42Z",
        gradient(cx, -20, -20, 24, 34, "#fffaf2", "#f3e6df", "#ddc3c4"),
      );
      cx.strokeStyle = "#d3b1b6";
      cx.lineWidth = 1.8;
      cx.lineCap = "round";
      cx.stroke(new Path2D("M4 -36C8 -18 17 -6 16 12C16 22 12 29 8 32M2 -30C-4 -14 -16 -4 -16 13"));
      cx.restore();
    },
    { width: 200, height: 212 },
  );
  cx.restore();
  // Cumin, a heap that grows wider and higher.
  cx.save();
  cx.translate(106, 92);
  const size = on.by((g) => 0.5 + 0.16 * Math.sqrt(g));
  cx.scale(size, size);
  oval(cx, 3, 3, 70, 11, SHADE);
  shape(cx, "M-64 2C-46 -6 -24 -46 0 -46C24 -46 46 -6 64 2C40 12 -40 12 -64 2Z", "#96652f");
  cx.lineCap = "round";
  cx.lineWidth = 4.2;
  for (const [x, y, z] of scatter(120, 11)) {
    const up = Math.sqrt(y);
    const [px, py] = [(x * 2 - 1) * (10 + 50 * up), -42 + 46 * up];
    cx.strokeStyle = ["#a9763c", "#7d5226", "#b98a4e"][Math.floor(z * 3)];
    cx.beginPath();
    cx.moveTo(px - 4 * Math.cos(z * 9), py - 3 * Math.sin(z * 9));
    cx.lineTo(px + 4 * Math.cos(z * 9), py + 3 * Math.sin(z * 9));
    cx.stroke();
  }
  cx.restore();
}

function lemon(cx: Cx, on: Counter) {
  each(cx, on, (g) => Math.max(1, Math.round(g / 2)), { width: 124, height: 122, most: 1.4 }, () => {
    oval(cx, 5, 52, 48, 7, SHADE);
    oval(cx, 5, 4, 51, 50, "#dba520");
    oval(cx, 0, 0, 51, 50, "#f4c93a");
    oval(cx, 0, 0, 46, 45, "#fff8e0");
    for (let i = 0; i < 9; i++) {
      cx.save();
      cx.rotate((i / 9) * TURN);
      shape(cx, "M0 -6L11.5 -33Q12.5 -38 7 -39.5Q0 -41 -7 -39.5Q-12.5 -38 -11.5 -33Z", i % 2 ? "#f9dc68" : "#f7d556");
      cx.restore();
    }
  });
}

function bowls(cx: Cx, on: Counter) {
  each(
    cx,
    on,
    (g) => g,
    { width: 156, height: 112, most: 1.1 },
    (n) => {
      oval(cx, 4, 48, 46, 6, SHADE);
      shape(cx, "M-70 -14C-68 26 -40 48 0 48C40 48 68 26 70 -14Z", gradient(cx, -60, 0, 64, 30, "#2f7a62", PINE, "#184c3c"));
      oval(cx, 0, -14, 70, 25, "#3c8a71");
      oval(cx, 0, -12, 63, 20, "#777a3f");
      for (const [x, y, z] of scatter(64, 19 + n)) {
        const r = Math.sqrt(y) * 0.92;
        oval(cx, Math.cos(x * TURN) * 60 * r, -12 + Math.sin(x * TURN) * 18 * r, 4.6, 2.9, LENTIL[Math.floor(z * 4)], z * 3);
      }
      cx.strokeStyle = "#c98a3f";
      cx.lineWidth = 3;
      cx.lineCap = "round";
      cx.stroke(new Path2D("M-46 -12q8 -9 20 -5M-40 -4q12 7 22 1M28 -20q14 1 17 8M22 0q12 1 18 -6"));
      shape(
        cx,
        "M-24 -13C-26 -24 -10 -25 -5 -31C1 -37 9 -31 7 -27C20 -27 28 -19 23 -11C18 -3 -20 -3 -24 -13Z",
        gradient(cx, -14, -32, 14, -4, "#ffffff", "#ece5d8"),
      );
      for (const [x, y] of scatter(9, 5 + n)) oval(cx, x * 34 - 17, y * 12 - 22, 1.2, 1.1, "#4a4038");
    },
  );
}

function Picture(props: { cooking: Cooking; draw: Drawing; current: boolean }) {
  const guests = createAnimatedValue(props.cooking.guests());
  const opened = createAnimatedValue(0);
  effect(() => {
    springTo(guests, props.cooking.guests(), SPRING);
  });
  effect(() => {
    springTo(opened, props.current ? 1 : 0, { stiffness: 120, damping: 22, mass: 1 });
  });
  const all = Array.from({ length: MOST }, (_, i) => i + 1);
  const on: Counter = {
    by: (of) => guests.interpolate({ inputRange: all, outputRange: all.map(of), extrapolate: "clamp" }),
    from: (count, out, there) =>
      guests.interpolate({ inputRange: [count - 0.35, count - 0.05], outputRange: [out, there], extrapolate: "clamp" }),
    open: (from, to) => opened.interpolate({ inputRange: [0, 1], outputRange: [from, to] }),
  };
  return (
    <Canvas
      accessibilityElementsHidden
      style={{ flex: 1, minHeight: 0, marginTop: 16, marginBottom: 10, pointerEvents: "none" }}
      draw={(cx, size) => {
        const scale = Math.min(size.width / BOX.width, size.height / BOX.height);
        // Every drawing stands on the same line, however long the text above it is.
        cx.translate(size.width / 2, size.height - (BOX.height / 2) * scale);
        cx.scale(scale, scale);
        props.draw(cx, on);
      }}
    />
  );
}

// ---------------------------------------------------------------------------------
// The steps

/** A step's own timer, to be read from the other side of the kitchen. */
function Running(props: { cooking: Cooking; index: number; onRef: (pause: ViewRef) => void; onClear: () => void }) {
  const { cooking, index } = props;
  const left = () => (cooking.of(index) ? cooking.left(cooking.of(index)!) : 0);
  const paused = () => cooking.of(index)?.since === undefined;
  const button: ViewStyle = {
    height: 48,
    paddingHorizontal: 20,
    borderRadius: 24,
    justifyContent: "center",
    backgroundColor: SAND,
    ...QUICK,
  };
  return (
    <View style={{ flex: 1, flexDirection: "row", alignItems: "center", gap: 8 }}>
      <Text
        accessibilityElementsHidden
        style={{
          flex: 1,
          fontSize: 58,
          lineHeight: 60,
          fontWeight: "600",
          letterSpacing: -2,
          color: left() === 0 ? RUST : PINE,
          fontVariant: ["tabular-nums"],
        }}
      >
        {left() === 0 ? "Ready" : time(left())}
      </Text>
      <If when={left() > 0}>
        <Button
          ref={(r: ViewRef) => props.onRef(r)}
          onPress={() => cooking.pause(index)}
          style={button}
          activeStyle={{ scale: 0.96 }}
          focusVisibleStyle={FOCUS}
        >
          <Text style={{ ...LABEL, color: INK }}>{paused() ? "Go on" : "Pause"}</Text>
        </Button>
      </If>
      <If when={left() === 0 || paused()}>
        <Button
          onPress={() => {
            cooking.stop(index);
            props.onClear();
          }}
          style={button} activeStyle={{ scale: 0.96 }} focusVisibleStyle={FOCUS}>
          <Text style={{ ...LABEL, color: INK }}>Clear</Text>
        </Button>
      </If>
    </View>
  );
}

function StepPage(props: {
  cooking: Cooking;
  index: number;
  height: number;
  type: number;
  scrolled: ReturnType<typeof createAnimatedValue>;
  current: boolean;
  onOpen: () => void;
}) {
  const { cooking, index } = props;
  const step = cooking.steps[index];
  const running = () => cooking.of(index);
  // Starting and clearing swap the buttons: the focus goes on to the one that comes.
  let start: ViewRef | undefined;
  let pause: ViewRef | undefined;
  let focusing: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(focusing));
  // The step that is open is dark, its neighbours are not yet; the finger moves between the two.
  const color = () =>
    props.scrolled.interpolate({
      inputRange: [(index - 1) * props.height, index * props.height, (index + 1) * props.height],
      outputRange: [GRAY, INK, GRAY],
      extrapolate: "clamp",
    });
  return (
    <View style={{ height: props.height, paddingTop: 22 }}>
      <Text style={NOTE}>
        Step {index + 1} of {cooking.steps.length}
      </Text>
      <Text
        role="header"
        style={{
          marginTop: 8,
          fontSize: props.type,
          lineHeight: Math.round(props.type * 1.24),
          fontWeight: "500",
          letterSpacing: -props.type * 0.022,
          color: color(),
        }}
      >
        {step.text
          .split(/[{}]/)
          .map((part, i) => (i % 2 ? <Text style={{ fontWeight: "700" }}>{amount(part, cooking.guests())}</Text> : part))}
      </Text>
      <If when={step.timer !== undefined}>
        <View style={{ marginTop: 26, height: 60, flexDirection: "row", alignItems: "center" }}>
          <If when={!running()}>
            <View sharedElement={`timer-${index}`} sharedTransition={SPRING} style={{ borderRadius: BAR / 2 }}>
              <Button
                ref={(r: ViewRef) => (start = r)}
                disabled={!props.current}
                onPress={() => {
                  cooking.start(index);
                  focusing = setTimeout(() => pause?.focus(), 0);
                }}
                style={{
                  height: 60,
                  paddingLeft: 20,
                  paddingRight: 26,
                  borderRadius: 30,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 10,
                  backgroundColor: PINE,
                }}
                activeStyle={{ opacity: 0.8 }}
                focusVisibleStyle={FOCUS}
              >
                <Icon name="timer" size={24} color="#ffffff" />
                <Text style={{ ...LABEL, fontSize: 19, color: "#ffffff" }}>
                  Start {step.timer!.seconds < 60 ? `${step.timer!.seconds} seconds` : `${step.timer!.seconds / 60} minutes`}
                </Text>
              </Button>
            </View>
          </If>
          <If when={running() !== undefined}>
            <Running
              cooking={cooking}
              index={index}
              onRef={(r) => (pause = r)}
              onClear={() => (focusing = setTimeout(() => start?.focus(), 0))}
            />
          </If>
        </View>
      </If>
      <Picture cooking={cooking} draw={step.drawing} current={props.current} />
      {/* A press on the step that peeks in opens it; the keyboard and screen readers have Next step. */}
      <If when={!props.current}>
        <View
          accessibilityElementsHidden
          focusable={false}
          onPress={() => props.onOpen()}
          style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0, cursor: "pointer" }}
        />
      </If>
    </View>
  );
}

function Steps(props: {
  cooking: Cooking;
  at: number;
  onAt: (step: number) => void;
  onGo: (step: number) => void;
  onRef: (ref: ScrollRef) => void;
  width: number;
  onPage: (height: number) => void;
}) {
  const viewport = signal(600);
  const page = () => Math.max(240, viewport() - PEEK);
  const scrolled = createAnimatedValue(0);
  /** Where the finger took hold. */
  let from = 0;
  let last = { y: 0, t: 0 };
  /** Points per millisecond, over the last moves. */
  let speed = 0;
  /** As large as the longest step allows. */
  const type = () => Math.round(Math.min(44, Math.max(26, Math.min(props.width / 9.4, page() / 13.5))));
  return (
    <View
      style={{ flex: 1 }}
      onLayout={(e) => {
        viewport.set(e.bounds.size.height);
        props.onPage(page());
      }}
    >
      <Scroll
        ref={props.onRef}
        style={{ flex: 1 }}
        scrollbar={false}
        scrollValue={scrolled}
        snapToInterval={page()}
        disableIntervalMomentum
        decelerationRate="fast"
        fadingEdgeLength={{ start: 24, end: 14 }}
        onScrollDragStart={(e) => (from = Math.round(e.offset.y / page()))}
        // A quick swipe turns the page by itself; a slow short one is meant as well.
        onScrollDragEnd={(e) => {
          const moved = e.offset.y - from * page();
          if (Math.abs(moved) > 48 && Math.abs(speed) < 0.45) props.onGo(from + Math.sign(moved));
        }}
        onScroll={(e) => {
          const now = Date.now();
          if (now > last.t) speed = speed * 0.4 + ((e.offset.y - last.y) / (now - last.t)) * 0.6;
          last = { y: e.offset.y, t: now };
          props.onAt(Math.min(props.cooking.steps.length - 1, Math.max(0, Math.round(e.offset.y / page()))));
        }}
        contentStyle={{ paddingBottom: PEEK, paddingHorizontal: 24, alignItems: "center" }}
      >
        <View style={{ width: "100%", maxWidth: COLUMN }}>
          {props.cooking.steps.map((_, i) => (
            <StepPage
              cooking={props.cooking}
              index={i}
              height={page()}
              type={type()}
              scrolled={scrolled}
              current={props.at === i}
              onOpen={() => props.onGo(i)}
            />
          ))}
        </View>
      </Scroll>
    </View>
  );
}

// ---------------------------------------------------------------------------------
// The bar

/** `tight` leaves out the button when three or more share the bar; the step has it too. */
function TimerPill(props: { cooking: Cooking; timer: Timer; tight: boolean; onOpen: () => void }) {
  const { cooking } = props;
  const timer = () => cooking.of(props.timer.step) ?? props.timer;
  const ready = () => cooking.left(timer()) === 0;
  const ink = () => (ready() ? RUST : PINE);
  return (
    <View
      sharedElement={`timer-${props.timer.step}`}
      sharedTransition={SPRING}
      style={{
        flex: 1,
        maxWidth: 260,
        height: BAR,
        borderRadius: BAR / 2,
        flexDirection: "row",
        alignItems: "center",
        backgroundColor: ready() ? "#f8e4d8" : MINT,
        overflow: "hidden",
        ...QUICK,
      }}
    >
      <Button
        accessibilityLabel={`${timer().name}, ${ready() ? "ready" : `${time(cooking.left(timer()))} left`}. Go to its step`}
        onPress={() => props.onOpen()}
        style={{ flex: 1, height: BAR, paddingLeft: props.tight ? 16 : 18, justifyContent: "center", borderRadius: BAR / 2 }}
        activeStyle={{ opacity: 0.6 }}
        focusVisibleStyle={{ ...FOCUS, outlineOffset: -3 }}
      >
        <Text style={{ ...NOTE, fontSize: 13, lineHeight: 17, color: ink() }}>{timer().name}</Text>
        <Text style={{ ...LABEL, lineHeight: 21, color: ink() }}>{ready() ? "Ready" : time(cooking.left(timer()))}</Text>
      </Button>
      <If when={!props.tight}>
        <Button
          accessibilityLabel={
            ready() ? `Clear ${timer().name}` : timer().since === undefined ? `Go on with ${timer().name}` : `Pause ${timer().name}`
          }
          onPress={() => (ready() ? cooking.stop(timer().step) : cooking.pause(timer().step))}
          style={{ width: 48, height: BAR, alignItems: "center", justifyContent: "center", borderRadius: 24 }}
          activeStyle={{ opacity: 0.5 }}
          focusVisibleStyle={{ ...FOCUS, outlineOffset: -4 }}
        >
          <Icon name={ready() ? "close" : timer().since === undefined ? "play" : "pause"} size={22} color={ink()} />
        </Button>
      </If>
    </View>
  );
}

function Cook(props: { steps: Step[] }) {
  const cooking = createCooking(props.steps);
  const at = signal(0);
  const width = signal(390);
  let page = 500;
  let scroll: ScrollRef | undefined;
  const go = (step: number) => {
    const to = Math.min(props.steps.length - 1, Math.max(0, step));
    scroll?.scrollTo({ y: to * page, animated: !reduceMotion() });
    if (to !== at()) announce(`Step ${to + 1} of ${props.steps.length}. ${spoken(props.steps[to], cooking.guests())}`);
  };
  const last = () => at() === props.steps.length - 1;
  const onKey = (key: string) => {
    if (key === "ArrowDown" || key === "PageDown") go(at() + 1);
    if (key === "ArrowUp" || key === "PageUp") go(at() - 1);
  };
  return (
    <View
      onLayout={(e) => width.set(e.bounds.size.width)}
      captureKeys={["down", "up", "pagedown", "pageup"]}
      onKeyDown={(e) => onKey(e.key)}
      style={{ flex: 1, backgroundColor: PAGE, paddingTop: safeArea().top + 18, paddingBottom: safeArea().bottom + 20 }}
    >
      <View style={{ alignItems: "center", paddingHorizontal: 24 }}>
        <View style={{ width: "100%", maxWidth: COLUMN, height: 52, flexDirection: "row", alignItems: "center" }}>
          <Text style={{ ...LABEL, flex: 1, color: INK }}>Lentils and onions</Text>
          <Button
            accessibilityLabel="One guest fewer"
            disabled={cooking.guests() === 1}
            onPress={() => cooking.guests.set(cooking.guests() - 1)}
            hitSlop={4}
            style={{
              width: 40,
              height: 40,
              borderRadius: 20,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: SAND,
              ...QUICK,
            }}
            activeStyle={{ scale: 0.94 }}
            disabledStyle={{ opacity: 0.4 }}
            focusVisibleStyle={FOCUS}
          >
            <Icon name="minus" size={20} color={INK} />
          </Button>
          <Text accessibilityLiveRegion="polite" style={{ ...LABEL, width: 76, fontSize: 16, textAlign: "center", color: INK }}>
            {cooking.guests() === 1 ? "for 1" : `for ${cooking.guests()}`}
          </Text>
          <Button
            accessibilityLabel="One guest more"
            disabled={cooking.guests() === 12}
            onPress={() => cooking.guests.set(cooking.guests() + 1)}
            hitSlop={4}
            style={{
              width: 40,
              height: 40,
              borderRadius: 20,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: SAND,
              ...QUICK,
            }}
            activeStyle={{ scale: 0.94 }}
            disabledStyle={{ opacity: 0.4 }}
            focusVisibleStyle={FOCUS}
          >
            <Icon name="plus" size={20} color={INK} />
          </Button>
        </View>
      </View>

      <Steps
        cooking={cooking}
        at={at()}
        width={Math.min(width(), COLUMN + 48) - 48}
        onRef={(r) => (scroll = r)}
        onPage={(h) => (page = h)}
        onAt={(step) => at() !== step && at.set(step)}
        onGo={go}
      />

      <View style={{ alignItems: "center", paddingHorizontal: 16, paddingTop: 10 }}>
        <View style={{ width: "100%", maxWidth: COLUMN + 16, height: BAR, flexDirection: "row", gap: 8 }}>
          <Each of={cooking.timers()} key={(t: Timer) => t.step}>
            {(t) => <TimerPill cooking={cooking} timer={t()} tight={cooking.timers().length > 2} onOpen={() => go(t().step)} />}
          </Each>
          <Button
            accessibilityLabel={last() ? "Back to the first step" : "Next step"}
            onPress={() => go(last() ? 0 : at() + 1)}
            style={{
              marginLeft: "auto",
              flexGrow: cooking.timers().length ? 0 : 1,
              width: BAR,
              height: BAR,
              borderRadius: BAR / 2,
              flexDirection: "row",
              gap: 8,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: SAND,
            }}
            activeStyle={{ opacity: 0.7 }}
            focusVisibleStyle={FOCUS}
          >
            <Icon name={last() ? "first" : "next"} size={24} color={INK} />
            <If when={cooking.timers().length === 0}>
              <Text style={{ ...LABEL, color: INK }}>{last() ? "From the start" : "Next step"}</Text>
            </If>
          </Button>
        </View>
      </View>
    </View>
  );
}

setColorScheme("light");
mount(() => <Cook steps={STEPS} />);
