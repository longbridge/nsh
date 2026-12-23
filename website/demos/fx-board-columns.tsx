// A florist's orders for the day, moved from column to column as the work goes on. The
// card leans with the hand, and the others make room at once: `board` always holds the
// order as it would be if the card were let go now. A column over its limit says so.
//
// What to take: `createBoard`, which holds the cards, what is held and undo, and `Card`.
// `App` only says where the places are. `BUNCH` draws the flowers.

import {
  announce,
  type AnimatedValue,
  cleanup,
  computed,
  createAnimatedValue,
  effect,
  keymap,
  mount,
  reduceMotion,
  Scroll,
  Shader,
  setColorScheme,
  signal,
  Text,
  untracked,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

const INK = "#1f2b24";
const MUTED = "#57655c";
const PAGE = "#e8eee7";
const TROUGH = "#dbe4da";
const OVER = "#9a4410";
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2f6b4a]";

interface Order {
  id: string;
  flowers: string;
  who: string;
  time: string;
  /** What the drawing needs: the kind of blossom, its colors, the paper. */
  look: { kind: 0 | 1 | 2; deep: string; light: string; small: string; paper: string };
}

const ORDERS: Order[] = [
  {
    id: "a",
    flowers: "Peonies",
    who: "Ines Moreau",
    time: "9:30",
    look: { kind: 0, deep: "#d2577a", light: "#ffd3da", small: "#f3e9c9", paper: "#cfae86" },
  },
  {
    id: "b",
    flowers: "Tulips",
    who: "Jonas Weber",
    time: "10:00",
    look: { kind: 1, deep: "#e0692f", light: "#ffc27a", small: "#f7e7b4", paper: "#f0ebe0" },
  },
  {
    id: "c",
    flowers: "Daisies and cornflowers",
    who: "Mei Tanaka",
    time: "10:15",
    look: { kind: 2, deep: "#f3f1ea", light: "#ffffff", small: "#4c6fc4", paper: "#cfae86" },
  },
  {
    id: "d",
    flowers: "Dahlias",
    who: "Rosa Okafor",
    time: "11:00",
    look: { kind: 0, deep: "#8d2743", light: "#d9647a", small: "#e9b45c", paper: "#e4d8c6" },
  },
  {
    id: "e",
    flowers: "Cream roses",
    who: "Theo Lindqvist",
    time: "11:30",
    look: { kind: 0, deep: "#d9b98a", light: "#fff6e2", small: "#b9c9a4", paper: "#b98f68" },
  },
  {
    id: "f",
    flowers: "Purple tulips",
    who: "Lucia Ferrante",
    time: "13:00",
    look: { kind: 1, deep: "#6b3f94", light: "#b893d6", small: "#eadcf2", paper: "#efe8f2" },
  },
  {
    id: "g",
    flowers: "Yellow daisies",
    who: "Karim Haddad",
    time: "14:30",
    look: { kind: 2, deep: "#f0b62f", light: "#ffe08a", small: "#fdf6df", paper: "#cfae86" },
  },
  {
    id: "h",
    flowers: "Wedding table, six small bunches",
    who: "Alexandra Papadopoulou",
    time: "15:00",
    look: { kind: 0, deep: "#c99ab8", light: "#f8e6f0", small: "#9fb7d8", paper: "#f0ebe0" },
  },
];

interface Column {
  title: string;
  /** On a phone. */
  short: string;
  /** The most cards it should hold; 0 for any number. */
  limit: number;
  empty: string;
}

const COLUMNS: Column[] = [
  { title: "To make", short: "To make", limit: 0, empty: "Nothing waits" },
  { title: "On the bench", short: "Bench", limit: 3, empty: "The bench is free" },
  { title: "Ready", short: "Ready", limit: 0, empty: "None ready yet" },
];

type Board = string[][];
const START: Board = [["d", "e", "f", "h"], ["b", "c"], ["a", "g"]];

const placeOf = (board: Board, id: string) => {
  const column = board.findIndex((ids) => ids.includes(id));
  return { column, index: board[column].indexOf(id) };
};
const moved = (board: Board, id: string, column: number, index: number): Board => {
  const next = board.map((ids) => ids.filter((other) => other !== id));
  next[column].splice(Math.min(index, next[column].length), 0, id);
  return next;
};
const same = (a: Board, b: Board) => a.every((ids, i) => ids.join() === b[i].join());

const BUNCH = /* wgsl */ `
struct Uniforms { kind: f32, seed: f32, deep: vec4f, light: vec4f, small: vec4f, paper: vec4f }

fn unit() -> f32 { return min(nsh.size.x * 1.12, nsh.size.y); }
fn cover(d: f32) -> f32 { return clamp(0.5 - d * unit() * nsh.scale, 0.0, 1.0); }
fn turn(p: vec2f, a: f32) -> vec2f { return vec2f(p.x * cos(a) + p.y * sin(a), p.y * cos(a) - p.x * sin(a)); }
fn egg(p: vec2f, r: vec2f) -> f32 { return (length(p / r) - 1.0) * min(r.x, r.y); }

fn leaf(under: vec3f, q: vec2f, angle: f32, long: f32, color: vec3f) -> vec3f {
  let p = turn(q - vec2f(0.0, 0.02), angle) + vec2f(0.0, long * 0.62);
  let wide = 0.052 * sqrt(max(0.0, 1.0 - pow(p.y / (long * 0.5), 2.0)));
  let d = abs(p.x) - wide;
  let shade = mix(1.0, 0.86, step(0.0, p.x));
  let out = mix(under, color * shade, cover(max(d, abs(p.y) - long * 0.5)));
  return out;
}

fn bloom(under: vec3f, q: vec2f, r: f32, phase: f32) -> vec3f {
  var color = under;
  // A little shade on what lies behind it.
  color *= 1.0 - 0.20 * smoothstep(r * 1.35, r * 0.7, length(q - vec2f(0.0, r * 0.18)));
  let p = turn(q, phase);
  let a = atan2(p.y, p.x);
  if (uniforms.kind < 0.5) {
    for (var k = 0; k < 4; k++) {
      let f = f32(k);
      let n = 9.0 - f * 1.5;
      let size = r * (1.0 - 0.235 * f);
      let c = p - vec2f(0.03, 0.05) * r * f;
      let edge = size * (0.93 + 0.07 * cos(atan2(c.y, c.x) * floor(n) + f * 2.1));
      let d = length(c) - edge;
      let tone = mix(uniforms.light.rgb, uniforms.deep.rgb, select(0.16 + 0.2 * f, 0.95, k == 3));
      color = mix(color, tone * mix(1.0, 0.86, smoothstep(-0.32 * size, 0.0, d)), cover(d));
    }
  } else if (uniforms.kind < 1.5) {
    let t = turn(q, 0.24 * sin(phase * 1.7));
    let side = egg(vec2f(abs(t.x) - r * 0.36, t.y + r * 0.04), vec2f(r * 0.52, r * 0.98));
    color = mix(color, mix(uniforms.light.rgb, uniforms.deep.rgb, smoothstep(-r, r * 0.6, t.y) * 0.5 + 0.42), cover(side));
    let front = egg(t - vec2f(0.0, r * 0.16), vec2f(r * 0.56, r * 0.90));
    color = mix(color, mix(uniforms.light.rgb, uniforms.deep.rgb, 0.1 + 0.62 * smoothstep(-0.7 * r, r, t.y)), cover(front));
  } else {
    let petal = r * (0.66 + 0.40 * pow(abs(cos(a * 6.0)), 0.7));
    let d = length(p) - petal;
    color = mix(color, mix(uniforms.light.rgb, uniforms.deep.rgb, smoothstep(r, 0.2 * r, length(p))) * mix(0.90, 1.0, pow(abs(cos(a * 6.0)), 0.5)), cover(d));
    let heart = length(p) - r * 0.30;
    color = mix(color, mix(vec3f(0.93, 0.66, 0.16), vec3f(0.62, 0.36, 0.10), smoothstep(-r * 0.3, 0.0, heart)), cover(heart));
  }
  return color;
}

fn shade(uv: vec2f) -> vec4f {
  let q = (uv - vec2f(0.5, 0.5)) * nsh.size / unit() - vec2f(0.0, -0.005);
  let ground = mix(uniforms.light.rgb, vec3f(0.95, 0.965, 0.945), 0.80);
  var color = ground * (1.0 - 0.05 * smoothstep(0.1, 0.6, length(q)));
  let green = vec3f(0.30, 0.47, 0.35);
  let pale = vec3f(0.52, 0.65, 0.52);
  for (var i = 0; i < 7; i++) {
    let f = f32(i) - 3.0;
    color = leaf(color, q, f * 0.42 + 0.1 * sin(uniforms.seed + f), 0.37 + 0.04 * sin(f * 2.3 + uniforms.seed), select(green, pale, i % 2 == 0));
  }
  // The paper behind the blossoms, and small ones between them.
  let half = mix(0.27, 0.05, smoothstep(-0.02, 0.33, q.y));
  let back = max(abs(q.x) - 0.25 + 0.6 * max(q.y + 0.02, 0.0), abs(q.y - 0.06) - 0.11);
  color = mix(color, uniforms.paper.rgb * 0.80, cover(back));
  for (var i = 0; i < 11; i++) {
    let f = f32(i);
    let a = 3.14159 * (1.04 + 0.092 * f * 1.0);
    let at = vec2f(cos(a) * 0.29, sin(a) * 0.255 - 0.045) * (0.90 + 0.14 * sin(f * 2.7 + uniforms.seed));
    color = mix(color, uniforms.small.rgb * 0.97, cover(length(q - at) - 0.019 - 0.006 * sin(f * 4.1)));
  }
  let spots = array<vec3f, 7>(vec3f(-0.17, -0.055, 0.088), vec3f(0.17, -0.065, 0.085), vec3f(0.0, -0.225, 0.088), vec3f(-0.125, -0.175, 0.086), vec3f(0.125, -0.180, 0.090), vec3f(-0.07, -0.045, 0.098), vec3f(0.065, -0.075, 0.103));
  for (var i = 0; i < 7; i++) {
    let s = spots[i];
    let nudge = 0.010 * vec2f(sin(uniforms.seed * 3.0 + f32(i) * 1.9), cos(uniforms.seed * 2.0 + f32(i) * 2.7));
    color = bloom(color, q - s.xy - nudge, s.z * 1.06, uniforms.seed + f32(i) * 1.3);
  }
  // The paper in front, folded over, tied, and open again below.
  let lip = 0.035 - 0.30 * abs(q.x) * step(q.x, 0.0) * 0.45 - 0.16 * q.x * step(0.0, q.x);
  let tie = 0.265;
  let body = select(0.045 + 0.55 * (q.y - tie), mix(0.265, 0.045, pow(clamp(q.y / tie, 0.0, 1.0), 0.85)), q.y < tie);
  let front = max(abs(q.x) - body, max(lip - q.y, q.y - 0.375 - 0.10 * abs(q.x)));
  let fold = q.x - 0.05 + 0.42 * (q.y - 0.05);
  var paper = uniforms.paper.rgb * (1.02 - 0.55 * abs(q.x));
  paper *= 1.0 - 0.13 * smoothstep(0.004, -0.045, fold) * step(q.y, tie);
  paper = mix(paper, uniforms.paper.rgb * 1.07, cover(abs(fold) - 0.0025) * step(q.y, tie));
  color *= 1.0 - 0.16 * smoothstep(0.045, 0.0, front) * step(front, 0.06) * step(q.y, 0.1);
  color = mix(color, min(paper, vec3f(1.0)), cover(front));
  let band = max(abs(q.y - tie) - 0.014, abs(q.x) - body - 0.006);
  color = mix(color, mix(uniforms.deep.rgb, green, step(1.5, uniforms.kind)) * 0.92, cover(band));
  return vec4f(color, 1.0);
}`;

interface CardMotion {
  x: AnimatedValue;
  y: AnimatedValue;
  /** Follows `x` a little late; how far behind it is makes the tilt. */
  late: AnimatedValue;
  /** 1 while it is in the hand. */
  raised: AnimatedValue;
}

const GAP = 10;
const HEAD = 46;

interface Geometry {
  /** A card's size. */
  size: () => { width: number; height: number };
  /** From one column to the next. */
  pitch: () => number;
  slot: (column: number, index: number) => { x: number; y: number };
}

/** The cards in their columns, the one that is held, and what can be undone. */
function createBoard(orders: Order[], columns: Column[], start: Board, { size, pitch, slot }: Geometry) {
  const board = signal<Board>(start);
  const held = signal<{ id: string; by: "hand" | "keys" } | null>(null);
  /** A card put back by Escape while the hand still pulls: it stays where it is until the hand lets go. */
  const loose = signal("");
  /** The last card moved lies over the others until it has landed. */
  const top = signal("");
  const past = signal<Board[]>([]);
  const note = signal("");
  let before: Board = start;
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));

  const over = (column: number) => columns[column].limit > 0 && board()[column].length > columns[column].limit;


  const motions = new Map<string, CardMotion>();
  const cards = new Map<string, ViewRef>();
  for (const { id } of orders) {
    const { column, index } = placeOf(start, id);
    const at = slot(column, index);
    motions.set(id, {
      x: createAnimatedValue(at.x),
      y: createAnimatedValue(at.y),
      late: createAnimatedValue(at.x),
      raised: createAnimatedValue(0),
    });
  }

  const name = (id: string) => orders.find((o) => o.id === id)!.flowers;
  const place = (id: string) => {
    const { column, index } = placeOf(board(), id);
    return `${columns[column].title}, ${index + 1} of ${board()[column].length}${over(column) ? `, over its limit of ${columns[column].limit}` : ""}`;
  };

  const tell = (text: string) => {
    note.set(text);
    clearTimeout(timer);
    timer = setTimeout(() => note.set(""), 6000);
  };
  const drop = () => {
    const now = held();
    if (!now) return;
    held.set(null);
    announce(`${name(now.id)}: ${place(now.id)}`);
    if (same(board(), before)) return;
    past.set([...past(), before].slice(-20));
    const { column } = placeOf(board(), now.id);
    if (over(column)) tell(`${name(now.id)} moved. The bench holds ${columns[column].limit}`);
    else tell(placeOf(before, now.id).column === column ? `${name(now.id)} moved` : `${name(now.id)} moved to ${columns[column].title}`);
  };
  const cancel = () => {
    const now = held();
    if (!now) return;
    if (now.by === "hand") loose.set(now.id);
    held.set(null);
    board.set(before);
    announce("Put back");
  };
  const undo = () => {
    if (held() || !past().length) return;
    board.set(past()[past().length - 1]);
    past.set(past().slice(0, -1));
    tell("Undone");
    announce("Undone");
  };
  const lift = (id: string, by: "hand" | "keys") => {
    before = board();
    top.set(id);
    held.set({ id, by });
    if (by === "keys") announce(`${name(id)} picked up. ${place(id)}`);
  };

  /** The place nearest to a card whose corner is at `x`, `y`. */
  const carry = (id: string, x: number, y: number) => {
    const column = Math.min(2, Math.max(0, Math.floor((x + size().width / 2) / pitch())));
    const others = board()[column].filter((other) => other !== id).length;
    const index = Math.min(others, Math.max(0, Math.round((y - HEAD) / (size().height + GAP))));
    const now = placeOf(board(), id);
    if (now.column === column && now.index === index) return;
    const was = now.column;
    board.set(moved(board(), id, column, index));
    if (was !== column && over(column)) announce(`${columns[column].title} is over its limit of ${columns[column].limit}`);
  };

  const keys = (id: string, key: string) => {
    const { column, index } = placeOf(board(), id);
    const step: Record<string, [number, number]> = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
    const by = step[key];
    if (!by) return;
    if (held()?.id === id) {
      const to = Math.min(2, Math.max(0, column + by[0]));
      const most = board()[to].length - (to === column ? 1 : 0);
      const next = moved(board(), id, to, Math.min(most, Math.max(0, index + by[1])));
      if (same(next, board())) return;
      board.set(next);
      announce(place(id));
      return;
    }
    // Without a card in the hand the arrows go from card to card.
    let to = column + by[0];
    while (by[0] && board()[to] && !board()[to].length) to += by[0];
    const other = board()[to]?.[by[0] ? Math.min(index, board()[to].length - 1) : index + by[1]];
    if (other) cards.get(other)?.focus();
  };
  const unbind = [keymap.bind("mod+z", undo), keymap.bind("escape", cancel)];
  cleanup(() => unbind.forEach((off) => off()));

  return { columns, slot, size, board, held, loose, top, past, note, motions, cards, over, place, lift, carry, drop, cancel, undo, keys };
}
type BoardState = ReturnType<typeof createBoard>;

/** An order, which is pulled to another place, or taken there by the keys. */
function Card(props: { order: Order; state: BoardState; upright: boolean }) {
  const { board, held, loose, top, motions, cards, size, slot, place, lift, carry, drop, cancel, keys } = props.state;
  const id = props.order.id;
  const motion = motions.get(id)!;
  const mine = () => held()?.id === id;
  let origin = { x: 0, y: 0 };
  let page = { x: 0, y: 0 };
  let speed = { x: 0, y: 0 };
  let width = size().width;
  effect(() => {
    const { column, index } = placeOf(board(), id);
    const to = slot(column, index);
    const hand = mine() && held()?.by === "hand";
    const quick = held()?.by === "keys" || width !== size().width;
    width = size().width;
    loose();
    untracked(() => {
      if (hand) return;
      if (quick || reduceMotion()) {
        motion.x.set(to.x);
        motion.late.set(to.x);
        motion.y.set(to.y);
      } else {
        motion.x.spring(to.x, { stiffness: 420, damping: 41, velocity: speed.x });
        motion.y.spring(to.y, { stiffness: 420, damping: 41, velocity: speed.y });
      }
      speed = { x: 0, y: 0 };
    });
  });
  effect(() => {
    const up = mine() ? 1 : 0;
    untracked(() => (reduceMotion() ? motion.raised.set(up) : motion.raised.timing(up, { duration: up ? 120 : 180, easing: "easeOut" })));
  });
  const lean = motion.x
    .sub(motion.late)
    .mul(motion.raised)
    .interpolate({ inputRange: [-70, 70], outputRange: reduceMotion() ? ["0deg", "0deg"] : ["-7deg", "7deg"] });

  // Only once this pull is over: the card must not take up what is left of it.
  let freeing: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(freeing));
  const free = () => loose() === id && (freeing = setTimeout(() => loose.set(""), 60));

  return (
    <View
      ref={(view) => view && cards.set(id, view)}
      role="button"
      focusable
      accessibilityLabel={`${props.order.flowers} for ${props.order.who}, ${props.order.time}. ${place(id)}`}
      accessibilityHint="Space picks it up, the arrows move it, Space puts it down"
      accessibilityState={{ selected: mine() }}
      captureKeys={["Space", "Enter", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"]}
      onKeyDown={(e) => {
        if (e.key === " " || e.key === "Enter") {
          if (e.repeat) return;
          if (mine()) drop();
          else if (!held()) lift(id, "keys");
        } else keys(id, e.key);
      }}
      onBlur={() => mine() && held()?.by === "keys" && drop()}
      pan={(held() && !mine()) || loose() === id ? undefined : { x: motion.x, y: motion.y }}
      onTouchStart={(e) => (page = { x: e.pageX, y: e.pageY })}
      onPanStart={(e) => {
        origin = { x: (e.value?.x ?? 0) - e.translation.x, y: (e.value?.y ?? 0) - e.translation.y };
        motion.late.set(origin.x);
        lift(id, "hand");
      }}
      onTouchMove={(e) => {
        if (!mine()) return;
        const x = origin.x + e.pageX - page.x;
        motion.late.spring(x, { stiffness: 130, damping: 20 });
        carry(id, x, origin.y + e.pageY - page.y);
      }}
      onTouchEnd={free}
      onTouchCancel={free}
      onPanEnd={(e) => {
        if (!mine()) return;
        speed = { x: e.velocity.x, y: e.velocity.y };
        if (e.cancelled) cancel();
        else drop();
      }}
      class={`rounded-[14px] ${FOCUS}`}
      style={{
        position: "absolute",
        left: 0,
        top: 0,
        ...size(),
        zIndex: mine() ? 3 : top() === id ? 2 : 1,
        cursor: mine() ? "grabbing" : "grab",
        userSelect: "none",
        translate: [motion.x, motion.y],
        rotate: lean,
        scale: motion.raised.interpolate({ inputRange: [0, 1], outputRange: [1, 1.03] }),
      }}
    >
      <View
        style={{ position: "absolute", top: 0, right: 0, bottom: 0, left: 0, borderRadius: 14, boxShadow: "0 1px 2px rgba(24,44,32,0.14)" }}
      />
      <View
        style={{
          position: "absolute",
          top: 0,
          right: 0,
          bottom: 0,
          left: 0,
          borderRadius: 14,
          boxShadow: "0 4px 8px rgba(24,44,32,0.14), 0 18px 34px rgba(24,44,32,0.24)",
          opacity: motion.raised,
        }}
      />
      <View
        style={{
          flex: 1,
          flexDirection: props.upright ? "column" : "row",
          borderRadius: 14,
          overflow: "hidden",
          backgroundColor: "#ffffff",
        }}
      >
        <Shader
          source={BUNCH}
          uniforms={{ ...props.order.look, seed: ORDERS.indexOf(props.order) * 0.9 }}
          style={props.upright ? { height: 84 } : { width: 92 }}
        />
        <View
          style={
            props.upright
              ? { flex: 1, paddingHorizontal: 9, paddingTop: 7 }
              : { flex: 1, paddingLeft: 14, paddingRight: 12, justifyContent: "center" }
          }
        >
          <Text
            style={{
              numberOfLines: props.upright ? 1 : 2,
              fontSize: props.upright ? 14 : 16,
              lineHeight: props.upright ? 19 : 21,
              fontWeight: "600",
              color: INK,
            }}
          >
            {props.order.flowers}
          </Text>
          <View style={{ flexDirection: props.upright ? "column" : "row", gap: props.upright ? 0 : 10, marginTop: props.upright ? 0 : 3 }}>
            <Text
              style={{
                flex: props.upright ? undefined : 1,
                numberOfLines: 1,
                fontSize: props.upright ? 12 : 14,
                lineHeight: props.upright ? 17 : 20,
                color: MUTED,
              }}
            >
              {props.order.who}
            </Text>
            <Text
              style={{ fontSize: props.upright ? 12 : 14, lineHeight: props.upright ? 17 : 20, fontVariant: ["tabular-nums"], color: INK }}
            >
              {props.order.time}
            </Text>
          </View>
        </View>
      </View>
    </View>
  );
}

function App() {
  setColorScheme("light");
  // Where things are. On a phone the cards are upright and three abreast.
  const small = () => windowSize().width < 940;
  const room = () => Math.min(windowSize().width - (small() ? 16 : 64), 1020);
  const between = () => (small() ? 6 : 16);
  const inset = () => (small() ? 5 : 10);
  const wide = () => (room() - 2 * between()) / 3;
  const card = () => ({ width: wide() - 2 * inset(), height: small() ? 150 : 100 });
  const slot = (column: number, index: number) => ({ x: column * (wide() + between()) + inset(), y: HEAD + index * (card().height + GAP) });
  const state = createBoard(ORDERS, COLUMNS, START, { size: card, pitch: () => wide() + between(), slot });
  const { board, held, past, note, over, undo } = state;
  const longest = () => Math.max(...board().map((ids) => ids.length));
  const tall = () =>
    Math.max(
      HEAD + Math.max(longest(), small() ? 4 : 5) * (card().height + GAP) + (over(1) ? 30 : 4),
      small() ? windowSize().height - 190 : 0,
    );

  const ready = computed(() => board()[2].length);
  const shade = () => {
    const now = held();
    if (!now) return null;
    const { column, index } = placeOf(board(), now.id);
    return slot(column, index);
  };

  return (
    <View style={{ flex: 1, backgroundColor: PAGE }}>
      <Scroll style={{ flex: 1 }} contentStyle={{ alignItems: "center", paddingTop: small() ? 20 : 40, paddingBottom: 88 }}>
        <View style={{ width: room() }}>
          <View style={{ paddingHorizontal: small() ? 6 : 4, marginBottom: small() ? 14 : 22 }}>
            <Text
              role="header"
              style={{ fontSize: small() ? 24 : 28, lineHeight: small() ? 31 : 36, fontWeight: "700", letterSpacing: -0.5, color: INK }}
            >
              Orders for Saturday
            </Text>
            <Text style={{ fontSize: 15, lineHeight: 22, color: MUTED }}>
              {ready() === ORDERS.length ? "All ready" : `${ready()} of ${ORDERS.length} ready`}
            </Text>
          </View>
          <View style={{ height: tall() }}>
            <Each of={COLUMNS.map((column, i) => ({ ...column, i }))}>
              {(column: () => Column & { i: number }) => {
                const count = () => board()[column().i].length;
                return (
                  <View
                    style={{
                      position: "absolute",
                      left: column().i * (wide() + between()),
                      top: 0,
                      bottom: 0,
                      width: wide(),
                      borderRadius: small() ? 18 : 22,
                      backgroundColor: over(column().i) ? "#f3ddc9" : TROUGH,
                      transitionProperty: "background-color",
                      transitionDuration: reduceMotion() ? 0 : 160,
                    }}
                  >
                    <View
                      style={{ height: HEAD, paddingHorizontal: small() ? 10 : 16, flexDirection: "row", alignItems: "center", gap: 6 }}
                    >
                      <Text
                        role="header"
                        style={{
                          flex: 1,
                          numberOfLines: 1,
                          fontSize: small() ? 13 : 16,
                          lineHeight: 22,
                          fontWeight: "600",
                          color: over(column().i) ? "#7d360b" : INK,
                        }}
                      >
                        {small() ? column().short : column().title}
                      </Text>
                      <Text
                        style={{
                          fontSize: small() ? 13 : 15,
                          lineHeight: 22,
                          fontWeight: over(column().i) ? "700" : "400",
                          fontVariant: ["tabular-nums"],
                          color: over(column().i) ? OVER : MUTED,
                        }}
                      >
                        {column().limit ? `${count()}${small() ? "/" : " of "}${column().limit}` : String(count())}
                      </Text>
                    </View>
                    <If when={count() === 0}>
                      <Text
                        style={{
                          paddingTop: 34,
                          paddingHorizontal: 8,
                          textAlign: "center",
                          fontSize: small() ? 13 : 15,
                          lineHeight: 21,
                          color: MUTED,
                        }}
                      >
                        {column().empty}
                      </Text>
                    </If>
                    <If when={over(column().i)}>
                      <Text
                        style={{
                          position: "absolute",
                          left: small() ? 10 : 16,
                          right: 8,
                          top: HEAD + count() * (card().height + GAP) + 2,
                          fontSize: small() ? 12 : 14,
                          lineHeight: small() ? 17 : 20,
                          color: "#7d360b",
                        }}
                      >
                        {`${count() - column().limit} more than the bench holds`}
                      </Text>
                    </If>
                  </View>
                );
              }}
            </Each>
            <If when={shade() !== null}>
              <View
                style={{
                  position: "absolute",
                  left: 0,
                  top: 0,
                  ...card(),
                  borderRadius: 14,
                  backgroundColor: "rgba(31,60,42,0.10)",
                  translate: [shade()?.x ?? 0, shade()?.y ?? 0],
                }}
              />
            </If>
            <Each of={ORDERS} key={(order: Order) => order.id}>
              {(order: () => Order) => <Card order={order()} state={state} upright={small()} />}
            </Each>
          </View>
        </View>
      </Scroll>
      <View style={{ position: "absolute", left: 12, right: 12, bottom: 18, alignItems: "center", pointerEvents: "box-none" }}>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            height: 46,
            paddingLeft: 18,
            paddingRight: past().length && note() !== "Undone" ? 5 : 18,
            gap: 12,
            borderRadius: 23,
            backgroundColor: "#22332a",
            opacity: note() && !held() ? 1 : 0,
            translate: [0, note() && !held() ? 0 : 8],
            pointerEvents: note() && !held() ? "auto" : "none",
            transitionProperty: "opacity, transform",
            transitionDuration: reduceMotion() ? 0 : 160,
          }}
        >
          <Text style={{ flexShrink: 1, numberOfLines: 1, fontSize: 15, lineHeight: 21, color: "#f2f7f3" }}>{note() || " "}</Text>
          <If when={past().length > 0 && note() !== "Undone"}>
            <Button
              onPress={undo}
              disabled={!note()}
              class="h-9 items-center justify-center rounded-full bg-white/12 px-4 hover:bg-white/20 active:bg-white/30 focus-visible:outline-2 focus-visible:outline-[#cfe8d6]"
              style={{ cursor: "pointer" }}
            >
              <Text style={{ fontSize: 15, lineHeight: 21, fontWeight: "600", color: "#ffffff" }}>Undo</Text>
            </Button>
          </If>
        </View>
      </View>
    </View>
  );
}

mount(App);
