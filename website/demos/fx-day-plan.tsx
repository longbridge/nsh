// The stops of a day in a city, put in order by hand. While a stop is held over a
// place in the list, the plan is already the one it would make there: the others
// have made room, the walks between them, the hours beside them and the route on the
// map are recomputed, and a stop that would find a closed door says so. Letting go
// keeps it, Escape gives it up, Undo takes it back. The route follows the streets of
// a small invented town, and the walks take as long as those streets are.
//
// The list knows only an order and one position per stop; nothing is measured
// while a stop moves.
//
// What to take: `planDay` is the whole calculation, from an order to hours and
// walks. `createOrder` keeps the order with its undo; `StopRow` and `StopList`
// are the drag, by hand or by keys.
import {
  announce,
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  computed,
  createAnimatedValue,
  effect,
  type GestureResponderEvent,
  type KeyEvent,
  mount,
  platform,
  reduceMotion,
  Scroll,
  type ScrollRef,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  View,
  type ViewRef,
  type ViewStyle,
  windowSize,
} from "nsh";
import { Button } from "nsh/base";

// ---------------------------------------------------------------------------
// The town: corners, the streets through them, and the shortest way between two

type Point = readonly [x: number, y: number];
const CORNERS = {
  hotel: [360, 830], market: [640, 822], tiles: [560, 580], berta: [812, 598], tower: [930, 370], garden: [1120, 500], lift: [1204, 618],
  shore0: [-420, 985], shore1: [-160, 940], shore2: [120, 893], shore3: [500, 846], quay1: [800, 796], quay2: [960, 754], quay3: [1096, 704], bay1: [1256, 500], bay2: [1335, 385], bay3: [1500, 292], bay4: [1850, 215], bay5: [2300, 170],
  high1: [428, 702], high2: [690, 556], high3: [935, 588],
  hill0: [-420, 560], hill1: [-150, 520], hill2: [148, 500], hill3: [380, 468], hill4: [556, 428], hill5: [742, 394], hill6: [1082, 338], hill7: [1210, 336],
  top0: [-420, 230], top1: [-100, 252], top2: [205, 262], top3: [532, 246], top4: [764, 206], top5: [968, 196], top6: [1250, 176], top7: [1520, 96], top8: [1900, 20], top9: [2300, -10],
  lane1: [408, 588], lane2: [582, 706], lane3: [716, 692], lane4: [832, 694], lane5: [952, 678], lane6: [908, 480], lane7: [1132, 610], lane8: [152, 700], lane9: [280, 716],
  north1: [180, -20], north2: [160, -320], north3: [486, 0], north4: [460, -320], north5: [742, -20], north6: [770, -320], north7: [1006, -10], north8: [1060, -320], north9: [1290, -40], north10: [1260, -320],
} satisfies Record<string, Point>;
type Corner = keyof typeof CORNERS;

const STREETS: { width: number; along: Corner[] }[] = [
  { width: 7, along: ["hill3", "lane1", "high1"] },
  { width: 8, along: ["hill4", "tiles", "lane2", "market"] },
  { width: 7, along: ["hill5", "high2", "lane3", "quay1"] },
  { width: 9, along: ["tower", "lane6", "high3", "lane5", "quay2"] },
  { width: 7, along: ["hill6", "garden", "lane7", "quay3"] },
  { width: 6, along: ["lane2", "lane3", "lane4", "lane5", "lane7"] },
  { width: 6, along: ["berta", "lane4"] },
  { width: 7, along: ["lane8", "lane9", "high1"] },
  { width: 8, along: ["shore2", "lane8", "hill2", "top2", "north1", "north2"] },
  { width: 8, along: ["hill4", "top3", "north3", "north4"] },
  { width: 7, along: ["hill5", "top4", "north5", "north6"] },
  { width: 9, along: ["tower", "top5", "north7", "north8"] },
  { width: 7, along: ["hill7", "top6", "north9", "north10"] },
  { width: 9, along: ["top0", "top1", "top2", "top3", "top4", "top5", "top6", "top7", "top8", "top9"] },
  { width: 11, along: ["hill0", "hill1", "hill2", "hill3", "hill4", "hill5", "tower", "hill6", "hill7", "bay2"] },
  { width: 13, along: ["hotel", "high1", "tiles", "high2", "berta", "high3", "garden", "bay1"] },
  {
    width: 17,
    along: [
      "shore0",
      "shore1",
      "shore2",
      "hotel",
      "shore3",
      "market",
      "quay1",
      "quay2",
      "quay3",
      "lift",
      "bay1",
      "bay2",
      "bay3",
      "bay4",
      "bay5",
    ],
  },
];

/** A smooth line through the points, `STEPS` short pieces from each to the next. */
const STEPS = 8;
function bend(points: readonly Point[]): Point[] {
  const line: Point[] = [points[0]];
  for (let i = 0; i + 1 < points.length; i++) {
    const [a, b, c, d] = [points[Math.max(i - 1, 0)], points[i], points[i + 1], points[Math.min(i + 2, points.length - 1)]];
    for (let n = 1; n <= STEPS; n++) {
      const t = n / STEPS;
      const on = (k: 0 | 1) =>
        0.5 *
        (2 * b[k] + (c[k] - a[k]) * t + (2 * a[k] - 5 * b[k] + 4 * c[k] - d[k]) * t * t + (3 * b[k] - a[k] - 3 * c[k] + d[k]) * t * t * t);
      line.push([on(0), on(1)]);
    }
  }
  return line;
}
const lengthOf = (line: readonly Point[]) => line.slice(1).reduce((sum, p, i) => sum + Math.hypot(p[0] - line[i][0], p[1] - line[i][1]), 0);

const LINES = STREETS.map((street) => bend(street.along.map((c) => CORNERS[c])));
const NEXT = new Map<Corner, { to: Corner; line: Point[]; length: number }[]>();
STREETS.forEach((street, s) =>
  street.along.slice(1).forEach((to, i) => {
    const from = street.along[i], line = LINES[s].slice(i * STEPS, (i + 1) * STEPS + 1), length = lengthOf(line);
    NEXT.set(from, [...(NEXT.get(from) ?? []), { to, line, length }]);
    NEXT.set(to, [...(NEXT.get(to) ?? []), { to: from, line: [...line].reverse(), length }]);
  }),
);

type Way = { metres: number; line: Point[] };
const METRES = 1.95; // in a unit of the map
// Ways once found are kept: the streets never change.
const ways = new Map<string, Way>();
/** The shortest way along the streets. */
function walkBetween(from: Corner, to: Corner): Way {
  const known = ways.get(`${from} ${to}`);
  if (known) return known;
  const best = new Map<Corner, { length: number; line: Point[] }>([[from, { length: 0, line: [CORNERS[from]] }]]);
  const open = new Set<Corner>([from]);
  while (open.size) {
    const here = [...open].reduce((a, b) => (best.get(b)!.length < best.get(a)!.length ? b : a));
    if (here === to) break;
    open.delete(here);
    const so = best.get(here)!;
    for (const step of NEXT.get(here) ?? []) {
      const length = so.length + step.length;
      if (length >= (best.get(step.to)?.length ?? Infinity)) continue;
      best.set(step.to, { length, line: [...so.line, ...step.line.slice(1)] });
      open.add(step.to);
    }
  }
  const { length, line } = best.get(to)!;
  const way = { metres: length * METRES, line };
  ways.set(`${from} ${to}`, way);
  ways.set(`${to} ${from}`, { metres: way.metres, line: [...line].reverse() });
  return way;
}

// ---------------------------------------------------------------------------
// The day

type Stop = {
  id: string;
  name: string;
  /** Minutes one stays. */
  stay: number;
  /** Opening hours, in minutes of the day. */
  opens: number;
  shuts: number;
  /** The corner of the town it is at. */
  at: Corner;
};

const at = (h: number, m = 0) => h * 60 + m;
const CITY = "Aldermouth";
const HOTEL = { at: "hotel" as Corner, leave: at(9) };
const STOPS: Stop[] = [
  { id: "market", name: "Fish market", stay: 60, opens: at(7), shuts: at(13), at: "market" },
  { id: "tiles", name: "Museum of Painted Tiles", stay: 90, opens: at(10), shuts: at(17), at: "tiles" },
  { id: "berta", name: "Lunch on a terrace", stay: 60, opens: at(11, 45), shuts: at(14, 30), at: "berta" },
  { id: "tower", name: "Water tower", stay: 25, opens: at(9), shuts: at(15, 30), at: "tower" },
  { id: "garden", name: "Palm garden", stay: 70, opens: at(9), shuts: at(17), at: "garden" },
  { id: "lift", name: "Harbour lift", stay: 40, opens: at(10), shuts: at(19), at: "lift" },
];

type Visit = {
  stop: Stop;
  /** Minutes on foot from the stop before. */
  walk: number;
  arrive: number;
  leave: number;
  /** What is wrong with being there then. */
  trouble?: string;
  /** Not wrong, but worth knowing. */
  wait?: string;
};

const clock = (t: number) => `${Math.floor(t / 60)}:${String(t % 60).padStart(2, "0")}`;
const span = (minutes: number) =>
  minutes < 60 ? `${minutes} min` : `${Math.floor(minutes / 60)} h${minutes % 60 ? ` ${minutes % 60} min` : ""}`;

function planDay(stops: Stop[]): Visit[] {
  let from = HOTEL.at;
  let time = HOTEL.leave;
  return stops.map((stop) => {
    const walk = Math.max(1, Math.round(walkBetween(from, stop.at).metres / 75));
    const arrive = time + walk;
    const start = Math.max(arrive, stop.opens);
    const leave = start + stop.stay;
    from = stop.at;
    time = leave;
    return {
      stop,
      walk,
      arrive,
      leave,
      trouble:
        arrive >= stop.shuts
          ? `Closed, it shuts at ${clock(stop.shuts)}`
          : leave > stop.shuts
            ? `Only ${span(stop.shuts - start)}, it shuts at ${clock(stop.shuts)}`
            : undefined,
      wait: start > arrive ? `Opens ${clock(stop.opens)}, ${span(start - arrive)} to wait` : undefined,
    };
  });
}

const moved = <T,>(list: T[], from: number, to: number) => {
  const next = list.filter((_, i) => i !== from);
  next.splice(to, 0, list[from]);
  return next;
};

// ---------------------------------------------------------------------------
// Look

const PAPER = "#fbfcfb";
const TEXT = "#1f2625";
const MUTED = "#5b6664";
const LINE = "#e2e6e3";
const BLUE = "#2a55b8"; // the route, and what a move changes
const RUST = "#a8480f"; // a closed door

const NOTE: TextStyle = { fontSize: 13.5, lineHeight: 19, color: MUTED };
const HOURS: TextStyle = { fontVariant: ["tabular-nums"], textAlign: "right" };
const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: TEXT, outlineOffset: -2 };
/** Settles in about 250 ms without passing its target. */
const SETTLE = { stiffness: 420, damping: 41 };

// The list: the hotel, then for every stop the walk to it and the stop itself.
const DISC = 26;
const HEAD = 38;
const WALK = 27;
const CARD = 58;
const PITCH = WALK + CARD;
const topOf = (place: number) => HEAD + place * PITCH + WALK;

function Disc(props: { label: string; color: string }) {
  return (
    <View
      style={{
        width: DISC,
        height: DISC,
        borderRadius: DISC / 2,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.color,
      }}
    >
      <Text style={{ fontSize: 13, lineHeight: 18, fontWeight: "700", color: "#ffffff", fontVariant: ["tabular-nums"] }}>
        {props.label}
      </Text>
    </View>
  );
}

function Grip() {
  return (
    <Canvas
      style={{ width: 12, height: 18 }}
      draw={(cx) => {
        cx.fillStyle = "#8b9593";
        for (const x of [3, 9]) {
          for (const y of [3, 9, 15]) {
            cx.beginPath();
            cx.arc(x, y, 1.5, 0, Math.PI * 2);
            cx.fill();
          }
        }
      }}
    />
  );
}

// ---------------------------------------------------------------------------
// The map

type Cx = CanvasRenderingContext2D;
type Size = { width: number; height: number };

/** What has to be in sight: all the stops, with room for their names. */
const VIEW = { x: 795, y: 610, width: 1110, height: 610 };
const fit = ({ width, height }: Size) => {
  const k = Math.min(width / VIEW.width, height / VIEW.height);
  return { k, x: (x: number) => width / 2 + (x - VIEW.x) * k, y: (y: number) => height / 2 + (y - VIEW.y) * k };
};

const COAST: Point[] = bend([[-500, 1090], [-200, 1062], [120, 1020], [400, 986], [600, 958], [790, 908]]);
const QUAY: Point[] = [[790, 908], [1130, 806]];
const BAY: Point[] = bend([[1130, 806], [1232, 758], [1290, 656], [1318, 540], [1392, 448], [1530, 368], [1840, 296], [2400, 250]]);
const SHORE = [...COAST, ...QUAY, ...BAY];
const WEST_PARK: Point[] = [[186, 530], [372, 500], [386, 588], [398, 680], [290, 690], [180, 672]];
const PALM_PARK: Point[] = [[1104, 362], [1206, 358], [1306, 398], [1240, 474], [1138, 474]];

const inside = (area: readonly Point[], x: number, y: number) => {
  let is = false;
  for (let i = 0, j = area.length - 1; i < area.length; j = i++) {
    const [ax, ay] = area[i], [bx, by] = area[j];
    if (ay > y !== by > y && x < ((bx - ax) * (y - ay)) / (by - ay) + ax) is = !is;
  }
  return is;
};
/** The same numbers each time, so the town is always the same. */
const dice = (seed: number) => () => ((seed = (seed * 16807) % 2147483647) - 1) / 2147483646;

/** The drawing of each place, by its foot. */
const SIGHTS: Record<"hotel" | Stop["id"], Point> = {
  hotel: [306, 806],
  market: [736, 886],
  tiles: [492, 566],
  berta: [806, 570],
  tower: [1016, 458],
  garden: [1206, 454],
  lift: [1277, 642],
};

type House = { x: number; y: number; turn: number; length: number; depth: number; roof: number };
type Tree = { x: number; y: number; r: number };
/** Houses stand in rows along the streets, wherever no street, park, water or sight is; trees in the yards behind. */
function build() {
  const roll = dice(11), houses: House[] = [], yards: Tree[] = [];
  const CELL = 60, near = new Map<string, { x: number; y: number; r: number }[]>();
  const take = (x: number, y: number, r: number) => {
    const key = `${Math.floor(x / CELL)} ${Math.floor(y / CELL)}`, list = near.get(key);
    if (list) list.push({ x, y, r });
    else near.set(key, [{ x, y, r }]);
  };
  const free = (x: number, y: number, r: number) => {
    const cx = Math.floor(x / CELL),
      cy = Math.floor(y / CELL);
    for (let i = cx - 1; i <= cx + 1; i++)
      for (let j = cy - 1; j <= cy + 1; j++)
        for (const o of near.get(`${i} ${j}`) ?? []) if (Math.hypot(o.x - x, o.y - y) < o.r + r) return false;
    return true;
  };
  LINES.forEach((line, s) =>
    line.slice(1).forEach(([bx, by], i) => {
      const [ax, ay] = line[i], n = Math.ceil(Math.hypot(bx - ax, by - ay) / 6);
      for (let k = 0; k < n; k++) take(ax + ((bx - ax) * k) / n, ay + ((by - ay) * k) / n, STREETS[s].width / 2 + 1);
    }),
  );
  for (const [x, y] of Object.values(SIGHTS)) for (const dy of [-46, -20, 0]) take(x, y + dy, 32);
  const land = [...SHORE, [2400, -600], [-500, -600]] as Point[];
  const park = (x: number, y: number, r: number) =>
    [WEST_PARK, PALM_PARK].some((area) =>
      [
        [0, 0],
        [r, 0],
        [-r, 0],
        [0, r],
        [0, -r],
      ].some(([dx, dy]) => inside(area, x + dx, y + dy)),
    );
  LINES.forEach((line, s) => {
    for (const row of [0, 1]) {
      for (const side of [-1, 1]) {
        let skip = 8, left = 0, depth = 0, roof = 0;
        line.slice(1).forEach(([bx, by], i) => {
          const [ax, ay] = line[i], step = Math.hypot(bx - ax, by - ay), ux = (bx - ax) / step, uy = (by - ay) / step;
          for (; skip < step; ) {
            // A few houses share a roof line and a color, then comes a gap.
            const last = left <= 1, length = 14 + roll() * 7;
            if (left-- <= 0) {
              left = 2 + Math.floor(roll() * 4);
              depth = 12 + roll() * 3;
              roof = Math.floor(roll() * ROOFS.length);
            }
            const off = side * (STREETS[s].width / 2 + 4 + depth / 2 + row * 21);
            const x = ax + ux * skip - uy * off, y = ay + uy * skip + ux * off;
            skip += length + (last ? 9 : 0.8);
            const r = depth / 2 + 1;
            const fits =
              [-1, 0, 1].every((e) => free(x + ux * e * (length / 2 - r + 1), y + uy * e * (length / 2 - r + 1), r)) &&
              inside(land, x, y + 24) &&
              inside(land, x + 24, y + 10);
            if (!fits || park(x, y, 13) || roll() < (row ? 0.2 : 0)) {
              left = 0;
              continue;
            }
            for (const e of [-1, 0, 1]) take(x + ux * e * (length / 2 - r), y + uy * e * (length / 2 - r), r - 1.5);
            houses.push({ x, y, turn: Math.atan2(uy, ux), length, depth, roof });
          }
          skip -= step;
        });
      }
    }
  });
  for (let i = 0; i < 900; i++) {
    const t = { x: -300 + roll() * 2300, y: -200 + roll() * 1200, r: 6 + roll() * 4 };
    if (!free(t.x, t.y, t.r + 3) || !inside(land, t.x, t.y + 40) || !inside(land, t.x + 40, t.y + 20) || park(t.x, t.y, 8)) continue;
    take(t.x, t.y, t.r);
    yards.push(t);
  }
  return { houses, yards };
}
const ROOFS = [["#dfc0a4", "#d4b193"], ["#e0c8a9", "#d6bb9a"], ["#d8bfae", "#cdb19f"]];
const { houses: HOUSES, yards: YARDS } = build();
const TREES = [WEST_PARK, PALM_PARK].flatMap((park, n) => {
  const roll = dice(5 + n), trees: Tree[] = [];
  for (let y = 340; y < 700; y += 23) {
    for (let x = 170; x < 1320; x += 25) {
      const t = { x: x + roll() * 15, y: y + roll() * 13, r: 7 + roll() * 4 };
      const clear = Math.hypot(t.x - 1206, t.y - 430) > 48 && Math.hypot(t.x - 292, t.y - 606) > 30;
      if (clear && [-10, 10].every((d) => inside(park, t.x + d, t.y) && inside(park, t.x, t.y + d))) trees.push(t);
    }
  }
  return trees;
});

const INK = "#565a66";
const PLASTER = "#fffaf0";

/** The six stops and the hotel, each about 60 units wide on its foot at 0, 0. */
const DRAWINGS: Record<string, (cx: Cx) => void> = {
  hotel: (cx) => {
    box(cx, -20, -52, 40, 52, "#e6c98f");
    box(cx, -23, -56, 46, 6, "#b98a52");
    for (const y of [-44, -31, -18]) for (const x of [-14, -3.5, 7]) box(cx, x, y, 7, 8, INK);
    box(cx, -4, -8, 8, 8, "#8a5a3a");
    box(cx, -0.8, -72, 1.6, 17, INK);
    shape(cx, [[0.8, -72], [14, -68], [0.8, -64]], "#c25b3f");
  },
  market: (cx) => {
    box(cx, -30, -26, 60, 26, PLASTER);
    for (const x of [-25, -8, 9]) box(cx, x, -17, 16, 17, "#8ba6ab");
    for (let i = 0; i < 8; i++) {
      cx.fillStyle = i % 2 ? PLASTER : "#c25b3f";
      cx.beginPath();
      cx.roundRect(-34 + i * 8.5, -31, 8.5, 14, [0, 0, 4, 4]);
      cx.fill();
    }
    shape(cx, [[-34, -31], [-26, -42], [26, -42], [34, -31]], "#a9452d");
    // A fish on the roof.
    cx.fillStyle = "#4d7f8c";
    cx.beginPath();
    cx.ellipse(-2, -51, 13, 6, 0, 0, Math.PI * 2);
    cx.fill();
    shape(cx, [[9, -51], [19, -57], [19, -45]], "#4d7f8c");
  },
  tiles: (cx) => {
    box(cx, -32, -34, 64, 34, PLASTER);
    shape(
      cx,
      [
        [-36, -34],
        [0, -54],
        [36, -34],
      ],
      "#7f9bb8",
    );
    for (let y = 0; y < 3; y++)
      for (let x = 0; x < 6; x++)
        shape(
          cx,
          [
            [-25 + x * 10, -31 + y * 9],
            [-20.5 + x * 10, -26.5 + y * 9],
            [-25 + x * 10, -22 + y * 9],
            [-29.5 + x * 10, -26.5 + y * 9],
          ],
          (x + y) % 2 ? "#3f6ea8" : "#9dbad6",
        );
    box(cx, -7, -17, 14, 17, INK);
    box(cx, -36, -2, 72, 3, "#cdbfa8");
  },
  berta: (cx) => {
    box(cx, 8, -50, 6, 14, "#9a6a52");
    box(cx, -28, -28, 46, 28, "#f0d9a8");
    shape(cx, [[-33, -27], [-22, -46], [12, -46], [23, -27]], "#b9563c");
    box(cx, -22, -19, 10, 10, INK);
    box(cx, -6, -19, 10, 19, "#7b5240");
    // A table under a parasol.
    box(cx, 26.2, -28, 1.6, 28, INK);
    box(cx, 18, -11, 18, 2.4, "#7b5240");
    cx.fillStyle = "#6f9a86";
    cx.beginPath();
    cx.moveTo(12, -26);
    cx.quadraticCurveTo(27, -46, 42, -26);
    cx.fill();
  },
  tower: (cx) => {
    stroke(cx, [[-16, 0], [-10, -36]], INK, 3);
    stroke(cx, [[16, 0], [10, -36]], INK, 3);
    stroke(cx, [[-14, -10], [11, -28]], INK, 1.6);
    stroke(cx, [[14, -10], [-11, -28]], INK, 1.6);
    box(cx, -2, -36, 4, 36, "#8b8f98");
    box(cx, -19, -62, 38, 27, "#c98a5c");
    box(cx, -19, -62, 13, 27, "#d99f73");
    box(cx, -21, -53, 42, 2.4, "#9a6440");
    box(cx, -21, -43, 42, 2.4, "#9a6440");
    shape(cx, [[-23, -61], [0, -79], [23, -61]], INK);
  },
  garden: (cx) => {
    for (const [x, h, lean] of [[-15, 40, -5], [14, 54, 6]]) {
      cx.strokeStyle = "#9c7653";
      cx.lineWidth = 4;
      cx.beginPath();
      cx.moveTo(x, 0);
      cx.quadraticCurveTo(x, -h * 0.6, x + lean, -h);
      cx.stroke();
      for (const a of [-2.9, -2.2, -1.5, -0.9, -0.2]) {
        const dx = Math.cos(a) * 22, dy = Math.sin(a) * 15;
        cx.strokeStyle = a < -1.6 ? "#5f8a55" : "#4d7748";
        cx.lineWidth = 4.5;
        cx.beginPath();
        cx.moveTo(x + lean, -h);
        cx.quadraticCurveTo(x + lean + dx * 0.6, -h + dy - 5, x + lean + dx, -h + dy + 9);
        cx.stroke();
      }
    }
  },
  lift: (cx) => {
    box(cx, -28, -66, 34, 5, INK);
    for (const x of [-5, 13]) box(cx, x, -72, 3, 72, INK);
    for (let y = -62; y < -10; y += 15) {
      stroke(cx, [[-3, y], [14, y + 14]], INK, 1.3);
      stroke(cx, [[14, y], [-3, y + 14]], INK, 1.3);
    }
    box(cx, -8, -77, 27, 6, "#a9452d");
    box(cx, -4, -48, 19, 20, "#c25b3f");
    box(cx, -1, -45, 13, 9, "#f2e3bd");
  },
};
function box(cx: Cx, x: number, y: number, w: number, h: number, color: string) {
  cx.fillStyle = color;
  cx.fillRect(x, y, w, h);
}
function trace(cx: Cx, points: readonly Point[]) {
  cx.beginPath();
  points.forEach(([x, y], i) => (i ? cx.lineTo(x, y) : cx.moveTo(x, y)));
}
function shape(cx: Cx, points: readonly Point[], color: string) {
  trace(cx, points);
  cx.fillStyle = color;
  cx.fill();
}
function stroke(cx: Cx, points: readonly Point[], color: string, width: number) {
  trace(cx, points);
  cx.strokeStyle = color;
  cx.lineWidth = width;
  cx.stroke();
}

/** Everything that stays: drawn once for a size. */
function drawTown(cx: Cx, size: Size) {
  const { k, x, y } = fit(size);
  box(cx, 0, 0, size.width, size.height, "#efe6d5");
  cx.save();
  cx.translate(x(0), y(0));
  cx.scale(k, k);
  cx.lineJoin = cx.lineCap = "round";
  // The sea, shallow along the coast, and the sand.
  const sea = [...SHORE, [2400, 2400], [-500, 2400]] as Point[];
  shape(cx, sea, "#b9cfd0");
  cx.save();
  trace(cx, sea);
  cx.clip();
  stroke(cx, SHORE, "#c6d8d6", 84);
  stroke(cx, SHORE, "#d3e0db", 36);
  cx.restore();
  stroke(cx, COAST, "#f7ecd0", 16);
  stroke(cx, BAY, "#e2d5bd", 9);
  for (const [a, b] of [
    [330, 1090],
    [620, 1060],
    [560, 1140],
    [860, 1080],
    [1240, 930],
    [1420, 720],
    [1390, 1010],
    [1560, 560],
    [1600, 880],
    [200, 1150],
    [1010, 1130],
  ]) {
    cx.strokeStyle = "#a6c0c3";
    cx.lineWidth = 2.5;
    cx.beginPath();
    cx.moveTo(a, b);
    cx.quadraticCurveTo(a + 8, b - 7, a + 16, b);
    cx.quadraticCurveTo(a + 24, b - 7, a + 32, b);
    cx.stroke();
  }
  // The quay, the pier with its light, the breakwater.
  stroke(cx, QUAY, "#cdbfa8", 14);
  stroke(cx, [[1010, 846], [1062, 1010]], "#a88f72", 17);
  stroke(cx, [[1010, 846], [1062, 1010]], "#c4aa8a", 12);
  for (let i = 1; i < 14; i++) stroke(cx, [[1004 + i * 3.8, 848 + i * 12], [1015 + i * 3.8, 844.5 + i * 12]], "#a88f72", 1.2);
  stroke(cx, bend([[1312, 610], [1392, 650], [1440, 730], [1430, 820]]), "#bcae98", 15);
  box(cx, 1421, 784, 18, 36, PLASTER);
  box(cx, 1421, 796, 18, 9, "#c25b3f");
  shape(
    cx,
    [
      [1418, 784],
      [1430, 770],
      [1442, 784],
    ],
    INK,
  );
  for (const [a, b, color] of [
    [1150, 880, "#c25b3f"],
    [1225, 838, "#4d7f8c"],
    [905, 940, "#e0b25c"],
    [1300, 770, "#8a8f78"],
    [1190, 985, "#4d7f8c"],
  ] as const) {
    shape(
      cx,
      [
        [a - 15, b],
        [a + 17, b],
        [a + 10, b + 8],
        [a - 10, b + 8],
      ],
      color,
    );
    shape(
      cx,
      [
        [a, b - 3],
        [a, b - 24],
        [a + 12, b - 3],
      ],
      PLASTER,
    );
  }
  // Parks.
  for (const [park, green] of [[WEST_PARK, "#d3dab7"], [PALM_PARK, "#ccd8b4"]] as const) {
    shape(cx, park, green);
    stroke(cx, [...park, park[0]], green, 14);
  }
  stroke(cx, bend([[172, 610], [240, 622], [292, 606], [340, 570], [404, 576]]), "#efe6cf", 5);
  cx.fillStyle = "#b9cfd0";
  cx.beginPath();
  cx.ellipse(292, 606, 24, 14, -0.2, 0, Math.PI * 2);
  cx.fill();
  LINES.forEach((line, i) => stroke(cx, line, "#e0d3bc", STREETS[i].width + 3));
  LINES.forEach((line, i) => stroke(cx, line, "#fdf9ef", STREETS[i].width));
  for (const h of HOUSES) {
    cx.save();
    cx.translate(h.x, h.y);
    cx.rotate(h.turn);
    box(cx, -h.length / 2, -h.depth / 2, h.length, h.depth / 2 + 0.5, ROOFS[h.roof][0]);
    box(cx, -h.length / 2, 0, h.length, h.depth / 2, ROOFS[h.roof][1]);
    cx.restore();
  }
  for (const t of [...YARDS, ...TREES]) {
    for (const [dx, dy, r, color] of [[1.5, 2, t.r, "#a9b892"], [-1, -1, t.r * 0.78, "#b9c7a0"]] as const) {
      cx.fillStyle = color;
      cx.beginPath();
      cx.arc(t.x + dx, t.y + dy, r, 0, Math.PI * 2);
      cx.fill();
    }
  }
  const s = Math.max(1, 0.36 / k); // on a small map the sights are drawn larger
  for (const [id, [a, b]] of Object.entries(SIGHTS)) {
    cx.save();
    cx.translate(a, b);
    cx.scale(s, s);
    DRAWINGS[id](cx);
    cx.restore();
  }
  cx.restore();
}

/** The first part of a line, `share` of its length. */
function part(line: readonly Point[], share: number): Point[] {
  let left = lengthOf(line) * share;
  const out: Point[] = [line[0]];
  for (let i = 1; i < line.length && left > 0; i++) {
    const [ax, ay] = line[i - 1], [bx, by] = line[i], step = Math.hypot(bx - ax, by - ay), t = Math.min(1, left / step);
    out.push([ax + (bx - ax) * t, ay + (by - ay) * t]);
    left -= step;
  }
  return out;
}

/** The legs of the route: a new one runs along its streets, one no longer walked fades. */
function createLegs(visits: () => Visit[]) {
  type Leg = { line: Point[]; shown: number; on: boolean };
  const legs = signal<Leg[]>([]);
  const all = new Map<string, Leg>();
  let frame = 0, last = 0;
  const tick = (now: number) => {
    const by = Math.min(Math.max(now - last, 0), 34) / 260; // a frame can be dated before the change
    last = now;
    let moving = false;
    for (const [key, leg] of all) {
      leg.shown = leg.on ? Math.min(1, leg.shown + by) : leg.shown - by * 1.6;
      if (!leg.on && leg.shown <= 0) all.delete(key);
      else if (!leg.on || leg.shown < 1) moving = true;
    }
    legs.set([...all.values()]);
    frame = moving ? requestAnimationFrame(tick) : 0;
  };
  effect(() => {
    let from = HOTEL.at;
    const wanted = new Set<string>();
    const first = all.size === 0 || reduceMotion();
    for (const { stop } of visits()) {
      const key = [from, stop.at].sort().join(" "); // the same streets, whichever way they are walked
      wanted.add(key);
      const leg = all.get(key);
      if (leg) leg.on = true;
      else all.set(key, { line: walkBetween(from, stop.at).line, shown: first ? 1 : 0, on: true });
      from = stop.at;
    }
    for (const [key, leg] of all) {
      if (wanted.has(key)) continue;
      if (first) all.delete(key);
      else leg.on = false;
    }
    if (first) legs.set([...all.values()]);
    else if (!frame) {
      last = performance.now();
      frame = requestAnimationFrame(tick);
    }
  });
  cleanup(() => cancelAnimationFrame(frame));
  return legs;
}

function CityMap(props: { visits: Visit[]; held?: string }) {
  const legs = createLegs(() => props.visits);
  const draw = (cx: Cx, size: Size) => {
    const { k, x: X, y: Y } = fit(size);
    const lines = legs().map((leg) => {
      const t = 1 - (1 - leg.shown) ** 3;
      return { points: (leg.on ? part(leg.line, t) : leg.line).map(([x, y]): Point => [X(x), Y(y)]), alpha: leg.on ? 1 : leg.shown };
    });
    cx.lineJoin = cx.lineCap = "round";
    const thick = Math.max(2.5, 5 * k);
    for (const [color, width] of [["#ffffff", thick + 3], [BLUE, thick]] as const) {
      for (const line of lines) {
        cx.globalAlpha = line.alpha;
        stroke(cx, line.points, color, width);
      }
    }
    cx.globalAlpha = 1;
    const pin = ([x, y]: Point, label: string, color: string, r: number) => {
      for (const [radius, fill] of [[r + 2, "#ffffff"], [r, color]] as const) {
        cx.fillStyle = fill;
        cx.beginPath();
        cx.arc(X(x), Y(y), radius, 0, Math.PI * 2);
        cx.fill();
      }
      cx.fillStyle = "#ffffff";
      cx.font = "700 11px system-ui, sans-serif";
      cx.textAlign = "center";
      cx.textBaseline = "middle";
      cx.fillText(label, X(x), Y(y) + 0.5);
    };
    pin(CORNERS[HOTEL.at], "", TEXT, 5);
    props.visits.forEach((v, i) => {
      const held = v.stop.id === props.held;
      pin(CORNERS[v.stop.at], String(i + 1), v.trouble ? RUST : held ? BLUE : TEXT, held ? 12 : 9.5);
    });
    if (k < 0.6) return; // no room for the names: the numbers are those of the list
    cx.font = "600 12px system-ui, sans-serif";
    cx.textBaseline = "top";
    cx.textAlign = "center";
    for (const p of [{ at: HOTEL.at, name: "Hotel" }, ...STOPS]) {
      const [x, y] = CORNERS[p.at], w = cx.measureText(p.name).width + 12;
      cx.fillStyle = "rgba(255,253,247,0.94)";
      cx.beginPath();
      cx.roundRect(X(x) - w / 2, Y(y) + 15, w, 20, 6);
      cx.fill();
      cx.fillStyle = TEXT;
      cx.fillText(p.name, X(x), Y(y) + 18);
    }
  };
  return (
    <View style={{ flex: 1 }}>
      <Canvas accessible={false} style={{ position: "absolute", left: 0, right: 0, top: 0, bottom: 0 }} draw={drawTown} />
      <Canvas accessibilityLabel={`Map of the route: ${props.visits.map((v) => v.stop.name).join(", ")}`} style={{ flex: 1 }} draw={draw} />
    </View>
  );
}

// ---------------------------------------------------------------------------
// The list

type Hold = { stop: Stop; from: number; to: number; by: "hand" | "keys" };

function createOrder() {
  const order = signal(STOPS);
  const history = signal<Stop[][]>([]);
  const hold = signal<Hold | null>(null);
  /** The order as it would be if the held stop were let go now. */
  const shown = computed(() => {
    const h = hold();
    return h ? moved(order(), h.from, h.to) : order();
  });
  return {
    order,
    history,
    hold,
    shown,
    /** The views of the stops, for the focus. */
    rows: new Map<string, ViewRef>(),
    plan: computed(() => planDay(shown())),
    before: computed(() => planDay(order())),
    lift: (stop: Stop, by: Hold["by"]) => {
      const from = order().indexOf(stop);
      hold.set({ stop, from, to: from, by });
    },
    over: (to: number) => {
      const h = hold(), place = Math.min(Math.max(to, 0), order().length - 1);
      if (h && h.to !== place) hold.set({ ...h, to: place });
      return place;
    },
    drop: () => {
      const h = hold();
      if (h && h.to !== h.from) {
        history.set([...history(), order()]);
        order.set(shown());
      }
      hold.set(null);
    },
    cancel: () => hold.set(null),
    undo: () => {
      const all = history();
      if (hold() || !all.length) return;
      order.set(all[all.length - 1]);
      history.set(all.slice(0, -1));
    },
  };
}
type Order = ReturnType<typeof createOrder>;

function StopRow(props: { list: Order; stop: Stop; scrolled: () => number; edge: (pageY: number) => void; show: (top: number) => void }) {
  const list = props.list, stop = props.stop;
  const place = () => list.shown().indexOf(stop);
  const visit = () => list.plan()[place()];
  const held = () => list.hold()?.stop === stop;
  const changed = () => list.hold() !== null && list.before()[list.order().indexOf(stop)].arrive !== visit().arrive;

  const y = createAnimatedValue(topOf(list.order().indexOf(stop)));
  const lifted = createAnimatedValue(0);
  const front = signal(false); // above the others until it has settled
  let dragging = false;

  // Wherever the order puts it, it goes; in the hand it is where the hand is.
  effect(() => {
    const to = topOf(place());
    if (dragging) return;
    if (reduceMotion() || list.hold()?.by === "keys") y.set(to);
    else y.spring(to, SETTLE);
  });
  effect(() => {
    const on = held();
    if (on) front.set(true);
    const done = reduceMotion() ? lifted.timing(on ? 1 : 0, { duration: 1 }) : lifted.spring(on ? 1 : 0, SETTLE);
    void done.then((r) => r.finished && !on && front.set(false));
  });

  let row: ViewRef | undefined;
  let grab = { page: 0, top: 0, scroll: 0 }, last = { y: 0, t: 0 }, speed = 0;
  const follow = (page: number) => {
    const top = grab.top + page - grab.page + props.scrolled() - grab.scroll;
    y.set(top);
    list.over(Math.round((top - topOf(0)) / PITCH));
  };
  const start = (e: GestureResponderEvent) => {
    if (list.hold()) return false;
    dragging = true;
    grab = { page: e.pageY, top: topOf(place()), scroll: props.scrolled() };
    last = { y: e.pageY, t: e.timestamp };
    speed = 0;
    list.lift(stop, "hand");
    row?.focus();
    // Caught while it was still moving, it stays where it was caught.
    void y.stop().then((r) => dragging && last.y === grab.page && (grab.top = r.value));
    return true;
  };
  const move = (e: GestureResponderEvent) => {
    if (!dragging) return;
    const ms = e.timestamp - last.t;
    if (ms > 0) speed = speed * 0.4 + ((e.pageY - last.y) / ms) * 600;
    last = { y: e.pageY, t: e.timestamp };
    follow(e.pageY);
    props.edge(e.pageY);
  };
  const end = (keep: boolean) => {
    if (!dragging) return;
    dragging = false;
    props.edge(-1);
    const velocity = performance.now() - last.t > 80 ? 0 : speed;
    if (keep) list.drop();
    else list.cancel();
    if (reduceMotion()) y.set(topOf(place()));
    else y.spring(topOf(place()), { ...SETTLE, velocity });
    requestAnimationFrame(() => row?.focus()); // the row may have moved in the tree
  };
  // The list scrolls under a held stop.
  effect(() => {
    props.scrolled();
    if (dragging) follow(last.y);
  });

  const say = () => {
    const v = visit();
    announce(`${stop.name}, stop ${place() + 1} of ${STOPS.length}, arrive ${clock(v.arrive)}. ${v.trouble ?? ""}`);
  };
  const step = (by: number) => {
    props.show(topOf(list.over(place() + by)));
    say();
  };
  const settle = (keep: boolean) => {
    if (keep) list.drop();
    else list.cancel();
    requestAnimationFrame(() => row?.focus());
  };
  const onKeyDown = (e: KeyEvent) => {
    if (dragging) {
      if (e.key === "Escape") end(false);
      return;
    }
    if (e.key === " " || e.key === "Enter") {
      if (e.repeat) return;
      if (held()) settle(true);
      else {
        list.lift(stop, "keys");
        announce(`${stop.name} picked up. Arrow keys move it, Space puts it down, Escape gives up.`);
      }
    } else if (held() && e.key === "ArrowUp") step(-1);
    else if (held() && e.key === "ArrowDown") step(1);
    else if (held() && e.key === "Escape") settle(false);
  };
  const carry = {
    onResponderGrant: start,
    onResponderMove: move,
    onResponderRelease: () => end(true),
    onResponderTerminate: () => end(false),
    onResponderTerminationRequest: () => false,
  };
  const about = () => visit().trouble ?? visit().wait ?? `${span(stop.stay)}, open until ${clock(stop.shuts)}`;

  return (
    <View
      ref={(view: ViewRef) => list.rows.set(stop.id, (row = view))}
      testID={stop.id}
      role="button"
      focusable
      accessibilityLabel={`${place() + 1}. ${stop.name}, ${clock(visit().arrive)} to ${clock(visit().leave)}. ${about()}. Press Space to move`}
      accessibilityState={{ selected: held() }}
      accessibilityActions={[{ name: "earlier", label: "Move earlier" }, { name: "later", label: "Move later" }]}
      onAccessibilityAction={(e) => {
        list.lift(stop, "keys");
        step(e.actionName === "earlier" ? -1 : 1);
        settle(true);
      }}
      captureKeys={held() ? ["space", "enter", "up", "down", "escape"] : ["space", "enter"]}
      onKeyDown={onKeyDown}
      onBlur={() => held() && !dragging && list.cancel()}
      onStartShouldSetResponder={() => platform.desktop}
      {...carry}
      focusVisibleStyle={FOCUS}
      style={{
        position: "absolute",
        left: 0,
        right: 0,
        top: 0,
        height: CARD,
        zIndex: front() ? 2 : 1,
        borderRadius: 12,
        cursor: held() ? "grabbing" : "grab",
        userSelect: "none",
        transform: [{ translateY: y }, { scale: lifted.interpolate({ inputRange: [0, 1], outputRange: [1, 1.015] }) }],
      }}
    >
      {/* Passing over a walk it covers the words, not the line beside them. */}
      <View style={{ position: "absolute", left: 10 + DISC + 6, right: 0, top: 2, bottom: 2, backgroundColor: PAPER }} />
      <View
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          top: 0,
          bottom: 0,
          borderRadius: 12,
          backgroundColor: "#ffffff",
          boxShadow: "0 1px 3px rgba(24,36,34,0.14), 0 10px 26px rgba(24,36,34,0.16)",
          opacity: lifted,
        }}
      />
      <View style={{ flex: 1, flexDirection: "row", alignItems: "center", gap: 12, paddingLeft: 10 }}>
        <Disc label={String(place() + 1)} color={visit().trouble ? RUST : held() ? BLUE : TEXT} />
        <View style={{ flex: 1 }}>
          <Text style={{ fontSize: 16, lineHeight: 22, fontWeight: "600", color: TEXT, numberOfLines: 1 }}>{stop.name}</Text>
          <Text style={{ ...NOTE, numberOfLines: 1, color: visit().trouble ? RUST : MUTED, fontWeight: visit().trouble ? "600" : "400" }}>
            {about()}
          </Text>
        </View>
        <View>
          <Text style={{ ...HOURS, fontSize: 16, lineHeight: 22, fontWeight: "600", color: changed() ? BLUE : TEXT }}>
            {clock(visit().arrive)}
          </Text>
          <Text style={{ ...NOTE, ...HOURS }}>{`to ${clock(visit().leave)}`}</Text>
        </View>
        <View
          testID={`grip-${stop.id}`}
          onStartShouldSetResponder={() => true}
          {...carry}
          style={{ width: 40, height: CARD, marginLeft: -6, alignItems: "center", justifyContent: "center" }}
        >
          <Grip />
        </View>
      </View>
    </View>
  );
}

/** The walk to a place in the list: it stays there while the stops around it change. */
function Walk(props: { list: Order; place: number }) {
  const minutes = () => props.list.plan()[props.place].walk;
  const changed = () => props.list.hold() !== null && props.list.before()[props.place].walk !== minutes();
  return (
    <View
      style={{
        position: "absolute",
        left: 0,
        right: 0,
        top: HEAD + props.place * PITCH - 13,
        height: WALK + 26,
        flexDirection: "row",
        alignItems: "center",
        gap: 12,
        paddingLeft: 10,
        pointerEvents: "none",
      }}
    >
      <View style={{ width: DISC, height: "100%", alignItems: "center" }}>
        <View style={{ width: 2, height: "100%", backgroundColor: LINE }} />
      </View>
      <Text style={{ ...NOTE, color: changed() ? BLUE : MUTED }}>{`${minutes()} min walk`}</Text>
    </View>
  );
}

function StopList(props: { list: Order }) {
  const offset = signal(0);
  let scroll: ScrollRef | undefined, frame: ViewRef | undefined;
  let bounds = { top: 0, height: 0 };
  const content = HEAD + STOPS.length * PITCH + 16;

  // Near an edge the list scrolls on by itself, faster the nearer.
  let speed = 0, running = 0;
  const tick = () => {
    const to = Math.min(Math.max(offset() + speed, 0), Math.max(content - bounds.height, 0));
    if (to !== offset()) scroll?.scrollTo({ y: to, animated: false });
    running = speed ? requestAnimationFrame(tick) : 0;
  };
  const edge = (pageY: number) => {
    const above = bounds.top + 44 - pageY, below = pageY - (bounds.top + bounds.height - 44);
    speed = pageY < 0 ? 0 : above > 0 ? -Math.min(above, 44) / 5 : below > 0 ? Math.min(below, 44) / 5 : 0;
    if (speed && !running) running = requestAnimationFrame(tick);
  };
  cleanup(() => cancelAnimationFrame(running));

  // A stop moved by keys stays in sight, with the walks around it.
  const show = (top: number) => {
    const to = Math.min(Math.max(offset(), top + CARD + WALK - bounds.height), Math.max(top - PITCH, 0));
    if (to !== offset()) scroll?.scrollTo({ y: to, animated: false });
  };

  return (
    <View
      ref={frame}
      onLayout={async () => {
        const m = await frame?.measure();
        if (m) bounds = { top: m.pagePosition.y, height: m.bounds.size.height };
      }}
      style={{ flex: 1 }}
    >
      <Scroll ref={scroll} onScroll={(e) => offset.set(e.offset.y)} style={{ flex: 1 }}>
        <View role="list" accessibilityLabel="Stops of the day" style={{ height: content, marginHorizontal: 8 }}>
          <Each of={STOPS}>{(_, i) => <Walk list={props.list} place={i()} />}</Each>
          <View style={{ height: DISC + 4, flexDirection: "row", alignItems: "center", gap: 12, paddingLeft: 10, paddingRight: 46 }}>
            <View style={{ width: DISC, alignItems: "center" }}>
              <View style={{ width: 12, height: 12, borderRadius: 6, backgroundColor: TEXT, borderWidth: 2, borderColor: PAPER }} />
            </View>
            <Text style={{ fontSize: 15, lineHeight: 21, color: TEXT, flex: 1 }}>Leave the hotel</Text>
            <Text style={{ ...HOURS, fontSize: 16, lineHeight: 22, fontWeight: "600", color: TEXT }}>{clock(HOTEL.leave)}</Text>
          </View>
          <Each of={props.list.order()}>
            {(stop) => <StopRow list={props.list} stop={stop()} scrolled={offset} edge={edge} show={show} />}
          </Each>
        </View>
      </Scroll>
    </View>
  );
}

// ---------------------------------------------------------------------------

function Heading(props: { list: Order }) {
  const plan = () => props.list.plan();
  const closed = () => plan().filter((v) => v.trouble).length;
  const walked = () => plan().reduce((n, v) => n + v.walk, 0);
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "flex-end",
        justifyContent: "space-between",
        gap: 12,
        paddingHorizontal: 18,
        paddingTop: 20,
        paddingBottom: 14,
      }}
    >
      <View style={{ flexShrink: 1 }}>
        <Text
          role="header"
          style={{ fontSize: 24, lineHeight: 31, fontWeight: "700", letterSpacing: -0.4, color: TEXT }}
        >{`Saturday in ${CITY}`}</Text>
        <Text
          style={{ ...NOTE, fontVariant: ["tabular-nums"] }}
        >{`${walked()} min on foot, done at ${clock(plan()[plan().length - 1].leave)}`}</Text>
        <Text style={{ ...NOTE, height: 19, color: RUST, fontWeight: "600" }}>
          {closed() ? `${closed()} ${closed() === 1 ? "stop does" : "stops do"} not fit the opening hours` : ""}
        </Text>
      </View>
      <Button
        testID="undo"
        disabled={!props.list.history().length}
        onPress={() => {
          props.list.undo();
          // With nothing left to undo the button goes, and the focus moves to the list.
          if (!props.list.history().length) props.list.rows.get(props.list.order()[0].id)?.focus();
        }}
        class="active:scale-[0.97] transition duration-150 ease-out"
        focusVisibleStyle={{ ...FOCUS, outlineOffset: 2 }}
        style={{
          height: 40,
          marginBottom: 14,
          paddingHorizontal: 14,
          borderRadius: 11,
          justifyContent: "center",
          backgroundColor: "#e9edea",
          opacity: props.list.history().length ? 1 : 0,
        }}
      >
        <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "600", color: TEXT }}>Undo</Text>
      </Button>
    </View>
  );
}

function App() {
  setColorScheme("light");
  const list = createOrder();
  const wide = () => windowSize().width >= 820;
  const map = () => <CityMap visits={list.plan()} held={list.hold()?.stop.id} />;
  return (
    <View
      onKeyDown={(e) => {
        if (e.key === "z" && (e.modifiers.platform || e.modifiers.control)) list.undo();
      }}
      style={{ height: windowSize().height, backgroundColor: PAPER, flexDirection: "row", justifyContent: "center" }}
    >
      <View
        style={{ width: wide() ? 440 : Math.min(windowSize().width, 520), paddingHorizontal: wide() ? 14 : 0, paddingTop: wide() ? 16 : 0 }}
      >
        <Heading list={list} />
        <If when={!wide()}>
          <View
            style={{
              height: Math.min(150, windowSize().height * 0.2),
              marginHorizontal: 18,
              marginBottom: 12,
              borderRadius: 14,
              overflow: "hidden",
            }}
          >
            {map()}
          </View>
        </If>
        <StopList list={list} />
      </View>
      <If when={wide()}>
        <View style={{ flex: 1, margin: 16, marginLeft: 0, borderRadius: 18, overflow: "hidden" }}>{map()}</View>
      </If>
    </View>
  );
}

mount(App);
