// The receipt after dinner, split where it lies. Drag a line to the person who had it, or press the line and then the
// people (or a person and then their lines); a dish given to several is divided between them. Tax and tip follow the
// shares. What nobody took stays in black with its price, and once nothing is left the paper tears into one strip each.
//
// The money is whole cents throughout (`settle`): every division hands its odd cents out, so the parts and what is not
// taken yet always add up to the total. The drag runs on animated values the finger writes; code only hears of it when
// another person comes under the line.
//
// What to take: `settle` and `divide` for the money, `createBill` for who had what. `createSlip` is the drag of a line
// to a person.
import {
  announce,
  cleanup,
  createAnimatedValue,
  effect,
  keymap,
  mount,
  reduceMotion,
  Scroll,
  Shader,
  signal,
  Text,
  View,
  windowSize,
} from "nsh";
import type { ViewRef } from "nsh";
import { Button } from "nsh/base";

// ---------------------------------------------------------------- the bill

const PEOPLE = [
  { initial: "A", color: "#eab8a2" },
  { initial: "J", color: "#a8ccb8" },
  { initial: "M", color: "#b3bfe8" },
  { initial: "T", color: "#e2cd8c" },
];
const LINES = [
  { name: "Garlic bread", cents: 750 },
  { name: "Burrata, tomatoes", cents: 1400 },
  { name: "Mushroom pasta", cents: 1950 },
  { name: "Sea bass", cents: 2700 },
  { name: "Green salad", cents: 900 },
  { name: "House red, bottle", cents: 3200 },
  { name: "Sparkling water", cents: 600 },
  { name: "Lemon tart", cents: 1050 },
];
const FOOD = LINES.reduce((sum, line) => sum + line.cents, 0);
const TAX = Math.round(FOOD * 0.08875);
const TIP = Math.round(FOOD * 0.18);
const TOTAL = FOOD + TAX + TIP;

/** Who had each line: people by number, in the order they were given it. */
type Taken = number[][];

/**
 * Divides `cents` by `weights` into whole cents that add up to it: the largest remainders get the odd ones, and among
 * equal ones it starts at `first`, so that the odd cents of several dishes do not all go to the same person.
 */
function divide(cents: number, weights: number[], first = 0): number[] {
  const turn = (i: number) => (i - (first % weights.length) + weights.length) % weights.length;
  const all = weights.reduce((a, b) => a + b, 0);
  if (!all) return weights.map(() => 0);
  const parts = weights.map((w) => Math.floor((cents * w) / all));
  const rest = weights.map((w, i) => ({ i, left: (cents * w) % all })).sort((a, b) => b.left - a.left || turn(a.i) - turn(b.i));
  for (let odd = cents - parts.reduce((a, b) => a + b, 0), k = 0; odd > 0; odd--, k++) parts[rest[k].i]++;
  return parts;
}

/** What each person pays, line by line, and what is left on the table. */
function settle(taken: Taken) {
  const shares = LINES.map((line, i) => divide(line.cents, taken[i].map(() => 1), i));
  const people = PEOPLE.map((_, p) => {
    const lines = LINES.flatMap((line, i) => {
      const k = taken[i].indexOf(p);
      return k < 0 ? [] : [{ name: line.name, among: taken[i].length, cents: shares[i][k] }];
    });
    return { person: p, lines, food: lines.reduce((sum, line) => sum + line.cents, 0) };
  });
  const open = LINES.reduce((sum, line, i) => sum + (taken[i].length ? 0 : line.cents), 0);
  // Nobody is the last one here: the tax and tip of the lines that are not taken wait with them.
  const extra = divide(TAX + TIP, [...people.map((p) => p.food), open]);
  return {
    people: people.map((p, i) => ({ ...p, extra: extra[i], total: p.food + extra[i] })),
    left: { lines: taken.filter((t) => !t.length).length, cents: open + extra[PEOPLE.length] },
  };
}

const money = (cents: number) => `$${Math.floor(cents / 100)}.${String(cents % 100).padStart(2, "0")}`;

type Pick = { line: number } | { person: number } | null;

function createBill() {
  const taken = signal<Taken>(LINES.map(() => []));
  const torn = signal(false);
  const pick = signal<Pick>(null);
  const past = signal<{ taken: Taken; torn: boolean }[]>([]);
  const change = (next: Taken, tear = false) => {
    past.set([...past(), { taken: taken(), torn: torn() }]);
    taken.set(next);
    torn.set(tear);
  };
  const bill = {
    taken, torn, pick, past,
    sum: () => settle(taken()),
    line: () => { const p = pick(); return p && "line" in p ? p.line : -1; },
    person: () => { const p = pick(); return p && "person" in p ? p.person : -1; },
    give(line: number, person: number) {
      if (taken()[line].includes(person)) return false;
      change(taken().map((t, i) => (i === line ? [...t, person] : t)));
      const among = taken()[line].length;
      announce(`${LINES[line].name} to ${PEOPLE[person].initial}${among > 1 ? `, shared by ${among}` : ""}`);
      return true;
    },
    toggle(line: number, person: number) {
      if (bill.give(line, person)) return;
      change(taken().map((t, i) => (i === line ? t.filter((p) => p !== person) : t)));
      announce(`${LINES[line].name} not to ${PEOPLE[person].initial}`);
    },
    everyone: (line: number) => change(taken().map((t, i) => (i === line ? PEOPLE.map((_, p) => p) : t))),
    shareRest() {
      pick.set(null);
      change(taken().map((t) => (t.length ? t : PEOPLE.map((_, p) => p))));
    },
    tear() {
      pick.set(null);
      change(taken(), true);
      announce("Torn into strips");
    },
    undo() {
      const before = past()[past().length - 1];
      if (!before) return;
      past.set(past().slice(0, -1));
      taken.set(before.taken);
      torn.set(before.torn);
      announce("Undone");
    },
  };
  return bill;
}
type Bill = ReturnType<typeof createBill>;

// ---------------------------------------------------------------- look

const ui = {
  page: "#0e1016",
  surface: "#171a21",
  raised: "#232732",
  text: "#f1f2f4",
  paper: "#f3f3ef",
  ink: "#1d1c1a",
  faded: "#67645e",
  rule: "#c9c7c0",
};
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#f1f2f4]";
const PRINT = { fontFamily: "monospace", fontSize: 14, lineHeight: 20, color: ui.ink } as const;
const ROW = 40;

function Mark(props: { person: number; size: number }) {
  return (
    <View
      style={{
        width: props.size,
        height: props.size,
        borderRadius: props.size / 2,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: PEOPLE[props.person].color,
      }}
    >
      <Text style={{ fontSize: Math.round(props.size * 0.46), fontWeight: "600", color: "#1a1814" }}>{PEOPLE[props.person].initial}</Text>
    </View>
  );
}

/** One digit of a counter: a strip of all ten behind a window. */
function Digit(props: { digit: number; size: number }) {
  const height = Math.round(props.size * 1.3);
  const y = createAnimatedValue(-props.digit * height);
  effect(() => {
    const to = -props.digit * height;
    if (reduceMotion()) y.set(to);
    else y.timing(to, { duration: 320, easing: "easeOut" });
  });
  return (
    <View style={{ height, overflow: "hidden" }}>
      <Text
        style={{
          fontSize: props.size,
          lineHeight: height,
          fontWeight: "600",
          fontVariant: ["tabular-nums"],
          color: ui.text,
          translate: [0, y],
        }}
      >
        {"0\n1\n2\n3\n4\n5\n6\n7\n8\n9"}
      </Text>
    </View>
  );
}

/** An amount whose digits roll to the new one, counted from the cents so that a new digit appears in front. */
function Counter(props: { cents: number; size: number }) {
  const digits = () => String(props.cents).padStart(3, "0").split("").reverse().map(Number);
  const sign = () => ({ fontSize: props.size, lineHeight: Math.round(props.size * 1.3), fontWeight: "600", color: ui.text }) as const;
  return (
    <View accessibilityElementsHidden style={{ flexDirection: "row-reverse" }}>
      <Each of={digits()} key={(_, i) => i}>
        {(digit, i) => (
          <View style={{ flexDirection: "row-reverse" }}>
            <If when={i() === 2}>
              <Text style={sign()}>.</Text>
            </If>
            <Digit digit={digit()} size={props.size} />
          </View>
        )}
      </Each>
      <Text style={sign()}>$</Text>
    </View>
  );
}

// ---------------------------------------------------------------- dragging a line

const SLIP = 220;
const LIFT = 56;

type Rect = { x: number; y: number; width: number; height: number };

/** The slip of paper under the finger. It leaves from the line's own place, and goes back there or into a person. */
function createSlip(bill: Bill) {
  const line = signal(-1);
  const over = signal(-1);
  const x = createAnimatedValue(0);
  const y = createAnimatedValue(0);
  const scale = createAnimatedValue(1);
  const opacity = createAnimatedValue(0);
  const lift = createAnimatedValue(0);
  const at = signal<Rect>({ x: 0, y: 0, width: 0, height: ROW });
  const rows: (ViewRef | undefined)[] = [];
  const plates: (ViewRef | undefined)[] = [];
  let root: ViewRef | undefined;
  let rowRects: Rect[] = [];
  let plateRects: Rect[] = [];
  let ending: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(ending));

  const measure = async () => {
    const origin = (await root?.measure())?.pagePosition ?? { x: 0, y: 0 };
    const rect = async (ref: ViewRef | undefined): Promise<Rect> => {
      const m = await ref?.measure();
      return m
        ? { x: m.pagePosition.x - origin.x, y: m.pagePosition.y - origin.y, width: m.bounds.size.width, height: m.bounds.size.height }
        : { x: -999, y: -999, width: 0, height: 0 };
    };
    rowRects = await Promise.all(rows.map(rect));
    plateRects = await Promise.all(plates.map(rect));
    return origin;
  };
  const stop = (after: number) => {
    clearTimeout(ending);
    ending = setTimeout(() => line.set(-1), after);
  };
  let origin = { x: 0, y: 0 };
  let finger = { x: 0, y: 0 };
  /** The slip starts on the line, as near to being centered on the finger as the line's ends allow. */
  const place = (i: number) => {
    const row = rowRects[i];
    if (row) at.set({ ...row, x: Math.max(row.x, Math.min(row.x + row.width - SLIP, finger.x - origin.x - SLIP / 2)), width: SLIP });
  };
  return {
    line, over, at, x, y, scale, opacity, lift, rows, plates,
    setRoot: (ref: ViewRef) => (root = ref),
    /** Reads the places, when the layout is new and again as a finger goes down (the page may have scrolled). */
    async prepare(touch?: { pageX: number; pageY: number }) {
      if (touch) finger = { x: touch.pageX, y: touch.pageY };
      origin = await measure();
      if (line() >= 0) place(line());
    },
    start(i: number) {
      clearTimeout(ending);
      place(i);
      bill.pick.set(null);
      over.set(-1);
      line.set(i);
      scale.set(1);
      opacity.set(1);
      // It rises above the finger, which would otherwise hide it, and leaves the person under it in sight.
      lift.set(0);
      lift.timing(-LIFT, { duration: reduceMotion() ? 0 : 140, easing: "easeOut" });
    },
    move(pageX: number, pageY: number) {
      if (line() < 0) return;
      const px = pageX - origin.x;
      const py = pageY - origin.y;
      // Generous: the nearest person counts from a little outside their plate.
      const hit = plateRects.findIndex((r) => px >= r.x - 4 && px < r.x + r.width + 4 && py >= r.y - 20 && py < r.y + r.height + 20);
      if (hit !== over()) over.set(hit);
    },
    end(velocity: { x: number; y: number }) {
      const to = over();
      const i = line();
      over.set(-1);
      if (i < 0) return;
      const quick = reduceMotion();
      lift.timing(0, { duration: quick ? 0 : 200, easing: "easeOut" });
      if (to >= 0 && bill.give(i, to)) {
        const from = at();
        const plate = plateRects[to];
        const go = { duration: quick ? 0 : 240, easing: "easeOut" } as const;
        x.timing(plate.x + plate.width / 2 - from.x - from.width / 2, go);
        y.timing(plate.y + 30 - from.y - from.height / 2, go);
        scale.timing(0.2, go);
        opacity.timing(0, { duration: quick ? 100 : 240, easing: "easeOut" });
        stop(260);
      } else {
        const home = { stiffness: 320, damping: 36 };
        x.spring(0, { ...home, velocity: velocity.x });
        y.spring(0, { ...home, velocity: velocity.y });
        opacity.timing(0, { duration: 160, delay: quick ? 0 : 200 });
        stop(380);
      }
    },
  };
}
type Slip = ReturnType<typeof createSlip>;

function Slipping(props: { slip: Slip }) {
  const s = props.slip;
  return (
    <If when={s.line() >= 0}>
      <View
        style={{
          position: "absolute",
          left: s.at().x,
          top: s.at().y,
          width: s.at().width,
          height: s.at().height,
          translate: [s.x, s.y],
          scale: s.scale,
          opacity: s.opacity,
          pointerEvents: "none",
        }}
      >
        <View
          class="shadow-lg"
          style={{
            flex: 1,
            translate: [0, s.lift],
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingHorizontal: 12,
            borderRadius: 3,
            backgroundColor: "#ffffff",
          }}
        >
          <Text style={{ ...PRINT, flex: 1, numberOfLines: 1 }}>{LINES[Math.max(0, s.line())].name}</Text>
          <Text style={PRINT}>{(LINES[Math.max(0, s.line())].cents / 100).toFixed(2)}</Text>
        </View>
      </View>
    </If>
  );
}

// ---------------------------------------------------------------- the paper

const TEAR = 12;

/** Paper with up to two torn edges. Neighbours tear along the same seam number, so closed they are one sheet. */
const PAPER = /* wgsl */ `
struct Uniforms { paper: vec3f, before: f32, after: f32, across: f32 }

fn hash(n: f32) -> f32 { return fract(sin(n * 127.1) * 43758.5453); }
fn noise(x: f32) -> f32 {
  let i = floor(x);
  let f = x - i;
  return mix(hash(i), hash(i + 1.0), f * f * (3.0 - 2.0 * f));
}
fn seam(x: f32, seed: f32) -> f32 {
  return ${TEAR}.0 * (0.62 * noise(x / 23.0 + seed * 71.0) + 0.26 * noise(x / 6.0 + seed * 37.0) + 0.12 * noise(x / 2.0 + seed * 13.0));
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let along = select(p.x, p.y, uniforms.across > 0.5);
  let through = select(p.y, p.x, uniforms.across > 0.5);
  let size = select(nsh.size.y, nsh.size.x, uniforms.across > 0.5);
  var inside = 100.0;
  if (uniforms.before > 0.0) { inside = min(inside, through - seam(along, uniforms.before)); }
  if (uniforms.after > 0.0) { inside = min(inside, size - ${TEAR}.0 + seam(along, uniforms.after) - through); }
  let soft = 0.5 / nsh.scale;
  let fibre = 0.045 * (1.0 - smoothstep(0.0, 2.5, inside));      // the torn edge is a little lighter, as paper is inside
  return vec4f(uniforms.paper + fibre, smoothstep(-soft, soft, inside));
}`;

// ---------------------------------------------------------------- the receipt

function Line(props: { bill: Bill; slip: Slip; index: number }) {
  const b = props.bill;
  const line = LINES[props.index];
  const takers = () => b.taken()[props.index];
  const picked = () => b.line() === props.index;
  const theirs = () => b.person() >= 0 && takers().includes(b.person());
  const who = () => (takers().length ? `taken by ${takers().map((p) => PEOPLE[p].initial).join(", ")}` : "not taken");
  return (
    <View
      ref={(ref: ViewRef) => (props.slip.rows[props.index] = ref)}
      pan={{ x: props.slip.x, y: props.slip.y }}
      panActivation={{ activeOffsetX: 4, activeOffsetY: 4 }}
      onTouchStart={(e) => props.slip.prepare(e)}
      onTouchMove={(e) => props.slip.move(e.pageX, e.pageY)}
      onPanStart={() => props.slip.start(props.index)}
      onPanEnd={(e) => props.slip.end(e.velocity)}
      style={{ cursor: "grab" }}
    >
      <Button
        accessibilityLabel={`${line.name}, ${money(line.cents)}, ${who()}`}
        accessibilityState={{ pressed: picked() || theirs() }}
        onPress={() => (b.person() >= 0 ? b.toggle(props.index, b.person()) : b.pick.set(picked() ? null : { line: props.index }))}
        class="focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-[#1d1c1a]"
        style={{
          height: ROW,
          flexDirection: "row",
          alignItems: "center",
          paddingHorizontal: 12,
          borderRadius: 3,
          backgroundColor: picked() || theirs() ? "#dddcd4" : "transparent",
        }}
      >
        <Text style={{ ...PRINT, flex: 1, numberOfLines: 1, color: takers().length && !picked() && !theirs() ? ui.faded : ui.ink }}>
          {line.name}
        </Text>
        <View style={{ flexDirection: "row", marginRight: 10 }}>
          <Each of={takers()} key={(p) => p}>
            {(p, i) => (
              <View style={{ marginLeft: i() ? -5 : 0, borderRadius: 12, borderWidth: 1.5, borderColor: ui.paper }}>
                <Mark person={p()} size={20} />
              </View>
            )}
          </Each>
        </View>
        <Text style={{ ...PRINT, width: 44, textAlign: "right", color: takers().length && !picked() && !theirs() ? ui.faded : ui.ink }}>
          {(line.cents / 100).toFixed(2)}
        </Text>
      </Button>
    </View>
  );
}

function Sum(props: { label: string; cents: number; strong?: boolean }) {
  return (
    <View style={{ flexDirection: "row", justifyContent: "space-between", paddingHorizontal: 12 }}>
      <Text style={{ ...PRINT, fontWeight: props.strong ? "700" : "400" }}>{props.label}</Text>
      <Text style={{ ...PRINT, fontWeight: props.strong ? "700" : "400" }}>{(props.cents / 100).toFixed(2)}</Text>
    </View>
  );
}

function Receipt(props: { bill: Bill; slip: Slip }) {
  return (
    <Shader
      source={PAPER}
      paused
      uniforms={{ paper: ui.paper, before: 0, after: 0, across: 0 }}
      style={{ width: "100%", paddingVertical: 16, paddingHorizontal: 8 }}
    >
      <View style={{ alignItems: "center", paddingBottom: 10 }}>
        <Text style={{ ...PRINT, fontSize: 16, fontWeight: "700" }}>LITTLE HARBOUR</Text>
        <Text style={{ ...PRINT, color: ui.faded }}>Table 12, four guests</Text>
      </View>
      <Each of={LINES}>{(_, i) => <Line bill={props.bill} slip={props.slip} index={i()} />}</Each>
      <View style={{ height: 1, marginHorizontal: 12, marginVertical: 8, backgroundColor: ui.rule }} />
      <Sum label="Tax" cents={TAX} />
      <Sum label="Tip 18%" cents={TIP} />
      <Sum label="Total" cents={TOTAL} strong />
    </Shader>
  );
}

// ---------------------------------------------------------------- the people

function Plate(props: { bill: Bill; slip: Slip; person: number; wide: boolean }) {
  const b = props.bill;
  const me = () => b.sum().people[props.person];
  const has = () => b.line() >= 0 && b.taken()[b.line()].includes(props.person);
  const lit = () => props.slip.over() === props.person || b.person() === props.person || has();
  return (
    <View ref={(ref: ViewRef) => (props.slip.plates[props.person] = ref)} style={props.wide ? {} : { flex: 1 }}>
      <Button
        accessibilityLabel={`${PEOPLE[props.person].initial}, ${money(me().total)}, ${me().lines.length} ${me().lines.length === 1 ? "line" : "lines"}`}
        accessibilityState={{ pressed: lit() }}
        onPress={() =>
          b.line() >= 0 ? b.toggle(b.line(), props.person) : b.pick.set(b.person() === props.person ? null : { person: props.person })
        }
        class={`items-center rounded-2xl transition duration-150 active:scale-[0.97] ${FOCUS} ${props.wide ? "flex-row gap-4 px-4 h-19" : "gap-1.5 pt-3 pb-2.5"}`}
        style={{
          backgroundColor: lit() ? ui.raised : ui.surface,
          borderWidth: 1.5,
          borderColor: lit() ? PEOPLE[props.person].color : "transparent",
        }}
      >
        <Mark person={props.person} size={44} />
        <Counter cents={me().total} size={props.wide ? 20 : 16} />
      </Button>
    </View>
  );
}

function Status(props: { bill: Bill }) {
  const b = props.bill;
  const left = () => b.sum().left;
  const strips = () => b.sum().people.filter((p) => p.lines.length).length;
  const step = (): { text: string; label: string; run: () => void; main?: boolean } => {
    if (b.line() >= 0) return { text: `${LINES[b.line()].name}: who had it?`, label: "Everyone", run: () => b.everyone(b.line()) };
    if (b.person() >= 0) return { text: `Press what ${PEOPLE[b.person()].initial} had.`, label: "Done", run: () => b.pick.set(null) };
    if (left().lines === 0)
      return { text: "Nothing is left over.", label: strips() > 1 ? `Tear into ${strips()}` : "Tear it off", run: b.tear, main: true };
    if (left().lines === LINES.length) return { text: "Drag a line to who had it.", label: "Split evenly", run: b.shareRest };
    return {
      text: `${left().lines} ${left().lines === 1 ? "line" : "lines"} left, ${money(left().cents)}`,
      label: "Split the rest",
      run: b.shareRest,
    };
  };
  return (
    <View style={{ height: 44, flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
      <Text
        accessibilityLiveRegion="polite"
        style={{ flex: 1, numberOfLines: 1, fontSize: 15, lineHeight: 20, fontVariant: ["tabular-nums"], color: ui.text }}
      >
        {step().text}
      </Text>
      <Button
        onPress={() => step().run()}
        class={`h-11 justify-center rounded-full px-4 transition duration-150 active:scale-[0.97] ${FOCUS} ${step().main ? "bg-[#f1f2f4] hover:bg-white" : "bg-[#232732] hover:bg-[#2e3340]"}`}
      >
        <Text style={{ fontSize: 15, fontWeight: "600", color: step().main ? "#14161c" : ui.text }}>{step().label}</Text>
      </Button>
    </View>
  );
}

// ---------------------------------------------------------------- the strips

function Strips(props: { bill: Bill; wide: boolean }) {
  const strips = props.bill.sum().people.filter((p) => p.lines.length);
  const open = createAnimatedValue(reduceMotion() ? 1 : 0);
  if (!reduceMotion()) {
    const opening = setTimeout(() => open.spring(1, { stiffness: 130, damping: 22 }), 140);
    cleanup(() => clearTimeout(opening));
  }
  const gap = 20;
  return (
    <View
      style={{
        flexDirection: props.wide ? "row" : "column",
        alignItems: "stretch",
        paddingVertical: props.wide ? 0 : ((strips.length - 1) * gap) / 2,
        width: "100%",
        maxWidth: props.wide ? undefined : 380,
      }}
    >
      <Each of={strips}>
        {(strip, i) => {
          const from = (i() - (strips.length - 1) / 2) * gap;
          const move = open.interpolate({ inputRange: [0, 1], outputRange: [0, from] });
          const lean = open.interpolate({ inputRange: [0, 1], outputRange: ["0deg", `${[-0.5, 0.6, -0.4, 0.5][i() % 4]}deg`] });
          const first = i() === 0;
          const last = i() === strips.length - 1;
          return (
            <Shader
              source={PAPER}
              paused
              uniforms={{ paper: ui.paper, before: first ? 0 : i(), after: last ? 0 : i() + 1, across: props.wide ? 1 : 0 }}
              style={{
                flex: props.wide ? 1 : undefined, translate: props.wide ? [move, 0] : [0, move], rotate: lean, gap: 2,
                marginLeft: props.wide && !first ? -TEAR : 0, marginTop: props.wide || first ? 0 : -TEAR,
                paddingLeft: 18 + (props.wide && !first ? TEAR : 0), paddingRight: 18 + (props.wide && !last ? TEAR : 0),
                paddingTop: 12 + (props.wide ? 8 : first ? 0 : TEAR), paddingBottom: 12 + (props.wide ? 8 : last ? 0 : TEAR),
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 10, paddingBottom: 6 }}>
                <Mark person={strip().person} size={28} />
                <Text style={{ ...PRINT, flex: 1, textAlign: "right", fontSize: 18, lineHeight: 28, fontWeight: "700" }}>
                  {money(strip().total)}
                </Text>
              </View>
              <Each of={strip().lines}>
                {(line) => (
                  <View style={{ flexDirection: "row", gap: 8 }}>
                    <Text style={{ ...PRINT, flex: 1, numberOfLines: 1 }}>
                      {line().among > 1 ? `1/${line().among} ${line().name}` : line().name}
                    </Text>
                    <Text style={PRINT}>{(line().cents / 100).toFixed(2)}</Text>
                  </View>
                )}
              </Each>
              <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
                <Text style={{ ...PRINT, color: ui.faded }}>Tax and tip</Text>
                <Text style={{ ...PRINT, color: ui.faded }}>{(strip().extra / 100).toFixed(2)}</Text>
              </View>
            </Shader>
          );
        }}
      </Each>
    </View>
  );
}

// ---------------------------------------------------------------- the screen

function App() {
  const bill = createBill();
  const slip = createSlip(bill);
  const wide = () => windowSize().width >= 820;
  keymap.bind("mod+z", bill.undo, { scope: "app" });
  effect(() => {
    if (bill.pick()) cleanup(keymap.bind("escape", () => bill.pick.set(null), { scope: "app" }));
  });
  const people = () => <Each of={PEOPLE}>{(_, i) => <Plate bill={bill} slip={slip} person={i()} wide={wide()} />}</Each>;
  return (
    <Scroll style={{ flex: 1, backgroundColor: ui.page }} contentStyle={{ flexGrow: 1 }}>
      <View
        ref={slip.setRoot}
        onLayout={() => slip.prepare()}
        style={{
          flexGrow: 1,
          alignItems: "center",
          justifyContent: wide() ? "center" : "flex-start",
          paddingHorizontal: 16,
          paddingVertical: 12,
        }}
      >
        <View style={{ width: "100%", maxWidth: bill.torn() && wide() ? 1120 : wide() ? 760 : 400, gap: 8 }}>
          <View style={{ height: 44, flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <Text role="header" style={{ fontSize: 20, fontWeight: "600", color: ui.text }}>
              {bill.torn() ? "One strip each" : "Split the bill"}
            </Text>
            <Button
              disabled={!bill.past().length}
              onPress={bill.undo}
              class={`h-11 justify-center rounded-full px-4 -mr-4 transition duration-150 hover:bg-white/6 active:scale-[0.97] disabled:opacity-40 ${FOCUS}`}
            >
              <Text style={{ fontSize: 15, fontWeight: "500", color: ui.text }}>Undo</Text>
            </Button>
          </View>
          <If
            when={bill.torn()}
            else={
              <View style={{ flexDirection: wide() ? "row" : "column", gap: wide() ? 32 : 8 }}>
                <View style={wide() ? { flex: 1 } : {}}>
                  <Receipt bill={bill} slip={slip} />
                </View>
                <View style={wide() ? { width: 320, gap: 12 } : { gap: 8 }}>
                  <Status bill={bill} />
                  <View style={{ flexDirection: wide() ? "column" : "row", gap: 8 }}>{people()}</View>
                </View>
              </View>
            }
          >
            <Strips bill={bill} wide={wide()} />
          </If>
        </View>
        <Slipping slip={slip} />
      </View>
    </Scroll>
  );
}

mount(App);
