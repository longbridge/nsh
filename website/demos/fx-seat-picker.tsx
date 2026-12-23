// Seats in a small theatre, chosen by what one sees from them. A finger on the
// plan writes two animated values; the view of the stage and the lines of sight
// read them, so both move with it. The words and the marked seats change when
// it comes to other seats, and lifting it takes them.
//
// What to take: VIEW draws the stage as seen from any seat, SIGHT the lines to
// it. `Picker` is the plan with its finger, keys and words.
import { colorScheme, createAnimatedValue, Image, mount, reduceMotion, Shader, signal, Text, View, windowSize } from "nsh";
import { Button } from "nsh/base";

// The house, from the front row back: x is taken, o is free.
type Zone = { name: string; price: number };
const ZONES: Zone[] = [
  { name: "Front", price: 38 },
  { name: "Middle", price: 46 },
  { name: "Back", price: 29 },
];
const HOUSE = [
  { zone: 0, seats: "xooxxxxoox" },
  { zone: 0, seats: "ooxxxxxxxoxo" },
  { zone: 1, seats: "xxoxxxxxoxxo" },
  { zone: 1, seats: "ooxxxxooxxxxoo" },
  { zone: 1, seats: "xooxxoxxxxooox" },
  { zone: 2, seats: "ooooxxxxooxxoo" },
  { zone: 2, seats: "oxxoooxxoooooo" },
  { zone: 2, seats: "oooxoooooooo" },
];
const ROWS = HOUSE.length;
const WIDEST = 14;
const MOST = 6;
// How wide the note over the finger is.
const TAG = 104;
const letter = (row: number) => "ABCDEFGH"[row];
const free = (row: number, seat: number) => HOUSE[row].seats[seat] === "o";

// Seats side by side: where they start, the one meant among them.
type Place = { row: number; first: number; aim: number };

const places = (row: number, party: number) => {
  const { seats } = HOUSE[row];
  return Array.from({ length: seats.length - party + 1 }, (_, first) => first).filter(
    (first) => !seats.slice(first, first + party).includes("x"),
  );
};

// The seats nearest to a point of the row, in seats from its left end, no farther
// than `reach`.
const nearest = (row: number, at: number, party: number, reach = Infinity): Place | null => {
  let best: Place | null = null;
  let least = reach;
  for (const first of places(row, party)) {
    const off = Math.abs(first + (party - 1) / 2 - at);
    if (off < least) {
      least = off;
      best = { row, first, aim: Math.min(first + party - 1, Math.max(first, Math.round(at))) };
    }
  }
  return best;
};

// The middle of the fourth row sees best: the farther from it, the worse.
const best = (party: number): Place | null => {
  let found: Place | null = null;
  let least = Infinity;
  for (let row = 0; row < ROWS; row++) {
    const middle = (HOUSE[row].seats.length - 1) / 2;
    const place = nearest(row, middle, party);
    if (!place) continue;
    const off = Math.abs(place.first + (party - 1) / 2 - middle) + Math.abs(row - 3) * 1.6;
    if (off < least) {
      least = off;
      found = place;
    }
  }
  return found;
};

const sight = (place: Place, party: number) => {
  const metres = Math.round(3.1 + 0.95 * place.row);
  const side = place.first + (party - 1) / 2 - (HOUSE[place.row].seats.length - 1) / 2;
  const from = Math.abs(side) < 2 ? "straight on" : `${Math.abs(side) < 4.5 ? "a little" : "well"} to the ${side < 0 ? "left" : "right"}`;
  return `${metres} m from the stage, ${from}`;
};
const named = (place: Place, party: number) =>
  party === 1
    ? `Row ${letter(place.row)}, seat ${place.first + 1}`
    : `Row ${letter(place.row)}, seats ${place.first + 1} ${party === 2 ? "and" : "to"} ${place.first + party}`;
// For the view: how many seats a row has, and a bit for each that is taken.
const ROWS_TAKEN = HOUSE.map(({ seats }) => [seats.length, [...seats].reduce((bits, s, n) => bits + (s === "x" ? 2 ** n : 0), 0)] as const);
const priceOf = (row: number) => ZONES[HOUSE[row].zone].price;

const THEMES = {
  light: { panel: "#fcfaf9", ink: "#251c26", quiet: "#6a5f6b", soft: "#f0ecee", press: "#e4dee2", free: "#93879a", taken: "#a196a5", accent: "#8c2f58", on: "#ffffff", cone: "rgba(140,47,88,0.10)", stage: "#e6dfe3" },
  dark: { panel: "#19151b", ink: "#f3eef2", quiet: "#aea3af", soft: "#2a242d", press: "#38303c", free: "#8f8396", taken: "#6f6474", accent: "#e88cb4", on: "#2a0f1c", cone: "rgba(232,140,180,0.13)", stage: "#332b37" },
};
type Theme = (typeof THEMES)["light"];

// The stage and its name stand over the first row, whatever the scale.
const TOP = 52;

// The plan in points: rows bend around the stage, zones stand a little apart.
const planOf = (width: number, k: number) => {
  const pitch = Math.min(width / WIDEST, 28);
  const bend = 14 * k;
  let y = TOP + 18 * k;
  const rows = HOUSE.map(({ zone }, i) => {
    if (i > 0) y += (zone === HOUSE[i - 1].zone ? 26 : 45) * k;
    return y;
  });
  const middle = width / 2;
  const half = (WIDEST * pitch) / 2;
  const seat = (row: number, n: number) => {
    const x = middle + (n - (HOUSE[row].seats.length - 1) / 2) * pitch;
    return { x, y: rows[row] - bend * ((x - middle) / half) ** 2 };
  };
  const at = (x: number, y: number) => {
    const flat = y + bend * ((x - middle) / half) ** 2;
    let row = 0;
    for (let i = 1; i < ROWS; i++) if (Math.abs(rows[i] - flat) < Math.abs(rows[row] - flat)) row = i;
    return { row, n: (x - middle) / pitch + (HOUSE[row].seats.length - 1) / 2 };
  };
  return { pitch, bend, rows, middle, half, seat, at, size: Math.min(pitch * 0.72, 19 * k), height: y + 16 * k };
};
type Plan = ReturnType<typeof planOf>;

const seatsOf = (width: number, plan: Plan, theme: Theme) => {
  const s = plan.size;
  const marks = HOUSE.map(({ seats }, row) =>
    [...seats]
      .map((state, n) => {
        const { x, y } = plan.seat(row, n);
        if (state === "o")
          return `<path d="M${x - s / 2} ${y - s / 2 + 3}a3 3 0 0 1 3-3h${s - 6}a3 3 0 0 1 3 3v${s / 2 - 3}a${s / 2} ${s / 2} 0 0 1-${s} 0z" fill="${theme.free}"/>`;
        const r = s * 0.2;
        return `<path d="M${x - r} ${y - r}l${2 * r} ${2 * r}M${x + r} ${y - r}l${-2 * r} ${2 * r}" stroke="${theme.taken}" stroke-width="1.6" stroke-linecap="round"/>`;
      })
      .join(""),
  ).join("");
  const w = plan.half * 0.62;
  const stage = `<path d="M${plan.middle - w} 6Q${plan.middle} 22 ${plan.middle + w} 6V0H${plan.middle - w}z" fill="${theme.stage}"/>`;
  return `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${plan.height}" viewBox="0 0 ${width} ${plan.height}">${stage}${marks}</svg>`)}`;
};

const VIEW = /* wgsl */ `
struct Uniforms {
  // For every row: its place on the plan, how many seats it has, and which of
  // them are taken, a bit each.
  rows: array<vec4f, ${ROWS}>,
  // Where the finger is on the plan, and what is left of the glide to it.
  finger: vec2f,
  glide: vec2f,
  // The plan's middle, half its width, how far its rows bend, a seat's width.
  plan: vec4f,
}

// Metres: the stage opens at z = 0, seats are before it.
const SEAT = 0.62;
const STEP = 0.95;
const RAKE = 0.30;
const FLOOR = 0.95;

fn hash(n: f32) -> f32 { return fract(sin(n * 91.3458) * 47453.5453); }

// How much of a point is inside, from a distance to the edge in metres.
fn inside(d: f32, px: f32) -> f32 { return smoothstep(px, -px, d); }
fn box(p: vec2f, half: vec2f) -> f32 {
  let q = abs(p) - half;
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0);
}

// The seat a finger is over, in metres from the middle and in rows from the front.
fn seat() -> vec2f {
  let at = uniforms.finger + uniforms.glide;
  let dx = at.x - uniforms.plan.x;
  let y = at.y + uniforms.plan.z * pow(dx / uniforms.plan.y, 2.0);
  var row = 0.0;
  for (var i = 0; i < ${ROWS} - 1; i++) {
    row += clamp((y - uniforms.rows[i].x) / (uniforms.rows[i + 1].x - uniforms.rows[i].x), 0.0, 1.0);
  }
  return vec2f(clamp(dx / uniforms.plan.w, -7.0, 7.0) * SEAT, row);
}

// The painted sea at the back of the stage.
fn sea(p: vec2f, px: f32) -> vec3f {
  var c = mix(vec3f(0.56, 0.60, 0.72), vec3f(0.16, 0.22, 0.40), smoothstep(1.8, 5.4, p.y));
  let moon = length(p - vec2f(-1.35, 3.75));
  c = mix(c, vec3f(0.95, 0.88, 0.70), 0.22 * exp(-moon / 0.9));
  c = mix(c, vec3f(0.96, 0.90, 0.74), inside(moon - 0.50, px));
  let water = mix(vec3f(0.13, 0.20, 0.33), vec3f(0.24, 0.33, 0.47), smoothstep(0.9, 1.95, p.y));
  c = mix(c, water, inside(p.y - 1.95, px));
  // Its light on the water, in a few broad strokes.
  for (var i = 0; i < 4; i++) {
    let f = f32(i);
    let stroke = box(p - vec2f(-1.35 + 0.10 * sin(f * 2.4), 1.80 - f * 0.17), vec2f(0.42 - 0.05 * f, 0.022));
    c = mix(c, vec3f(0.86, 0.82, 0.70), inside(stroke - 0.02, px) * 0.75);
  }
  return c;
}

fn shade(uv: vec2f) -> vec4f {
  let who = seat();
  let eye = vec3f(who.x, 1.18 + RAKE * who.y, -(3.1 + STEP * who.y));
  let aspect = nsh.size.x / nsh.size.y;
  // Nearer the stage one takes in more of it, as one does by turning the head.
  let wide = mix(1.02, 0.60, clamp(who.y / f32(${ROWS} - 1), 0.0, 1.0));
    let to = vec3f(0.0, mix(3.35, 2.55, smoothstep(0.9, 1.5, aspect)), 0.9) - eye;
  let ahead = normalize(vec3f(to.x, 0.0, to.z));
  let right = vec3f(ahead.z, 0.0, -ahead.x);
  let focus = max(1.0, 1.45 / aspect);
  let s = vec2f((uv.x * 2.0 - 1.0) * aspect, 1.0 - uv.y * 2.0) * wide * focus / 1.45;
  let level = to.y / length(vec2f(to.x, to.z));
  let ray = ahead + right * s.x + vec3f(0.0, level + s.y, 0.0);
  let pixel = 0.75 * 2.0 * wide * focus / (1.45 * nsh.size.y * nsh.scale);

  // The wall around the stage, and the light that spills on it.
  var t = -eye.z / ray.z;
  var p = eye + ray * t;
  var px = pixel * t;
  let spill = exp(-max(box(p.xy - vec2f(0.0, 3.1), vec2f(4.2, 2.2)), 0.0) / 1.5);
  var c = mix(vec3f(0.085, 0.068, 0.098), vec3f(0.215, 0.150, 0.190), spill);
  // Its front edge, under the opening.
  let lip = p.xy;
  let opening = box(p.xy - vec2f(0.0, 3.15), vec2f(4.05, 2.20)) - 0.05;
  let frame = opening - 0.24;
  c = mix(c, vec3f(0.62, 0.48, 0.34) * (0.72 + 0.28 * smoothstep(5.8, 1.0, p.y)), inside(frame, px) * step(FLOOR, p.y));
  c = mix(c, vec3f(0.34, 0.25, 0.20), inside(opening - 0.10, px) * step(FLOOR, p.y));

  if (opening < px * 2.0) {
    // The back of the stage.
    var in_ = vec3f(0.0);
    t = (4.6 - eye.z) / ray.z;
    p = eye + ray * t;
    in_ = sea(p.xy, pixel * t);
    in_ *= mix(0.45, 1.0, smoothstep(5.2, 3.0, abs(p.x)));

    // The floor, its boards running to the back.
    if (ray.y < 0.0) {
      let g = (FLOOR - eye.y) / ray.y;
      let f = eye + ray * g;
      if (f.z > 0.0 && f.z < 4.6) {
        let board = abs(fract(f.x / 0.42) - 0.5) * 0.42;
        let seam = smoothstep(0.012 + pixel * g, 0.0, 0.21 - board) * 0.16 * smoothstep(0.05, 0.012, pixel * g);
        let pool = exp(-dot((f.xz - vec2f(0.0, 1.7)) / vec2f(2.7, 1.5), (f.xz - vec2f(0.0, 1.7)) / vec2f(2.7, 1.5)));
        in_ = mix(vec3f(0.30, 0.20, 0.17), vec3f(0.86, 0.66, 0.45), pool * 0.9) * (0.96 + 0.08 * hash(floor(f.x / 0.42))) * (1.0 - seam);
        // What stands on it keeps a little light from it.
        in_ *= 1.0 - 0.45 * exp(-pow(length((f.xz - vec2f(1.55, 3.0)) / vec2f(0.95, 0.28)), 2.0));
        in_ *= 1.0 - 0.45 * exp(-pow(length((f.xz - vec2f(-1.45, 1.75)) / vec2f(1.05, 0.22)), 2.0));
      }
    }

    // A lighthouse and its rock, cut from board.
    t = (3.0 - eye.z) / ray.z;
    p = eye + ray * t;
    px = pixel * t;
    var q = p.xy - vec2f(1.55, FLOOR);
    let lamp = q - vec2f(0.0, 2.92);
    in_ += vec3f(0.95, 0.72, 0.36) * 0.30 * exp(-length(lamp) / 0.42);
    let half = 0.42 - 0.060 * q.y;
    let tower = max(abs(q.x) - half, abs(q.y - 1.35) - 1.35);
    let round = 0.80 + 0.20 * smoothstep(0.42, -0.30, q.x);
    let band = step(0.5, fract(q.y / 1.08 + 0.08));
    in_ = mix(in_, mix(vec3f(0.93, 0.89, 0.83), vec3f(0.63, 0.23, 0.30), band) * round, inside(tower, px));
    in_ = mix(in_, vec3f(1.0, 0.86, 0.55), inside(box(lamp, vec2f(0.17, 0.17)), px));
    in_ = mix(in_, vec3f(0.24, 0.17, 0.25), inside(box(q - vec2f(0.0, 2.72), vec2f(0.33, 0.035)), px));
    in_ = mix(in_, vec3f(0.24, 0.17, 0.25), inside(max(abs(lamp.x) * 0.75 + lamp.y - 0.37, 0.16 - lamp.y), px));
    let rock = q.y - 0.52 * exp(-pow(abs(q.x) / 0.80, 4.0)) + 0.10 * sin(q.x * 6.0) * exp(-q.x * q.x);
    in_ = mix(in_, vec3f(0.27, 0.25, 0.33) * (0.85 + 0.25 * smoothstep(0.5, -0.5, q.x)), inside(max(max(rock, abs(q.x) - 1.05), -q.y), px));

    // A small boat before it.
    t = (1.75 - eye.z) / ray.z;
    p = eye + ray * t;
    px = pixel * t;
    q = p.xy - vec2f(-1.45, FLOOR);
    let hull = max(max(abs(q.x) - 0.62 - 0.42 * q.y, q.y - 0.40 - 0.10 * q.x * q.x), -q.y);
    in_ = mix(in_, vec3f(0.36, 0.24, 0.20), inside(box(q - vec2f(0.02, 1.15), vec2f(0.026, 0.85)), px));
    let sail = max(max(0.09 - q.x, (q.x - 0.09) * 1.55 + q.y - 1.95), 0.56 - q.y);
    in_ = mix(in_, vec3f(0.94, 0.90, 0.82) * (0.88 + 0.12 * smoothstep(0.9, 0.1, q.x)), inside(sail, px));
    in_ = mix(in_, vec3f(0.28, 0.44, 0.50) * (0.82 + 0.35 * q.y), inside(hull, px));
    in_ = mix(in_, vec3f(0.93, 0.88, 0.80), inside(max(hull, abs(q.y - 0.33 - 0.10 * q.x * q.x) - 0.035), px));

    // The curtain, drawn aside and tied, and its valance.
    t = (0.18 - eye.z) / ray.z;
    p = eye + ray * t;
    px = pixel * t;
    let side = abs(p.x);
    let tie = smoothstep(2.1, 5.3, p.y);
    let edge = mix(3.62, 2.55, tie * tie) + 0.10 * smoothstep(2.1, 1.0, p.y) - 0.16 * exp(-pow((p.y - 2.1) / 0.5, 2.0)) * -1.0;
    let pull = mix(1.0, 0.55, smoothstep(5.3, 2.1, p.y));
    let fold = 0.5 + 0.5 * sin((side - edge) / pull * 13.0);
    let cloth = mix(vec3f(0.27, 0.085, 0.175), vec3f(0.56, 0.20, 0.33), fold * 0.75 + 0.12);
    in_ = mix(in_, in_ * 0.62, smoothstep(edge - 0.28, edge, side) * 0.8);
    in_ = mix(in_, cloth * mix(0.86, 1.06, smoothstep(1.0, 3.0, p.y)), inside(edge - side, px));
    in_ = mix(in_, vec3f(0.80, 0.62, 0.38), inside(max(edge - side, abs(p.y - 2.1 - (side - edge) * 0.25) - 0.045), px));
    let hem = 4.72 - 0.20 * abs(cos(p.x * 1.18));
    let swag = 0.5 + 0.5 * cos(p.x * 1.18 * 6.0);
    in_ = mix(in_, in_ * 0.70, smoothstep(hem - 0.22, hem, p.y));
    in_ = mix(in_, mix(vec3f(0.30, 0.095, 0.19), vec3f(0.52, 0.18, 0.305), swag * 0.6 + 0.2), inside(hem - p.y, px));
    in_ = mix(in_, vec3f(0.80, 0.62, 0.38), inside(abs(p.y - hem - 0.03) - 0.03, px));
    c = mix(c, in_, inside(opening, pixel * (-eye.z / ray.z)));
  }

  c = mix(
    c,
    mix(vec3f(0.16, 0.105, 0.125), vec3f(0.26, 0.17, 0.17), smoothstep(5.0, 0.0, abs(lip.x))),
    smoothstep(FLOOR + px, FLOOR - px, lip.y),
  );
  c = mix(c, vec3f(0.90, 0.70, 0.46), inside(max(abs(lip.y - FLOOR + 0.03) - 0.03, abs(lip.x) - 4.6), px) * 0.85);

  let turned = ray.z / length(ray.xz);
  // The people in the rows ahead: only where a seat is taken.
  for (var i = 0; i < ${ROWS}; i++) {
    let row = f32(i);
    let near = who.y - row;
    if (near < 0.45) { break; }
    t = (-(3.1 + STEP * row) - eye.z) / ray.z;
    p = eye + ray * t;
    px = pixel * t;
    let count = uniforms.rows[i].y;
    let n = floor(p.x / SEAT + count * 0.5);
    let ground = RAKE * row;
    // The backs of the seats.
    let top = ground + 0.74;
    let shown = smoothstep(0.45, 0.95, near);
    let from_middle = p.x - (n + 0.5 - count * 0.5) * SEAT;
    let dark = mix(0.55, 1.0, row / f32(${ROWS} - 1));
    if (n >= 0.0 && n < count) {
      let back = max(box(vec2f(from_middle, p.y - top + 0.40), vec2f(0.22, 0.32)) - 0.06, -10.0);
      c = mix(c, vec3f(0.20, 0.085, 0.14) * mix(1.25, 0.72, dark), inside(back, px) * shown);
      if (floor(uniforms.rows[i].z / exp2(n)) % 2.0 > 0.5) {
        let r = hash(n + row * 17.0);
        // Round from every side.
        let at = vec2f((from_middle - (r - 0.5) * 0.10) * turned, p.y - ground - 1.09 - 0.07 * hash(r * 9.0));
        let head = length(at * vec2f(1.0, 0.90)) - 0.115;
        let body = length(vec2f(max(abs(at.x) - 0.07, 0.0), at.y + 0.35)) - 0.155;
        let d = min(head, body);
        let rim = smoothstep(-0.045, 0.0, d) * smoothstep(-0.05, 0.12, at.y + 0.02);
        c = mix(
          c,
          mix(mix(vec3f(0.105, 0.078, 0.115), vec3f(0.185, 0.130, 0.165), smoothstep(1.0, 5.0, near)), vec3f(0.60, 0.44, 0.36), rim * 0.5),
          inside(d, px) * shown,
        );
      }
    }
    c = mix(c, vec3f(0.075, 0.058, 0.085), smoothstep(ground + 0.16 + px, ground + 0.16 - px, p.y) * shown);
  }
  return vec4f(c + (hash(dot(uv, vec2f(311.7, 183.3))) - 0.5) / 220.0, 1.0);
}
`;

// What a seat sees of the stage, on the plan.
const SIGHT = /* wgsl */ `
struct Uniforms {
  finger: vec2f,
  glide: vec2f,
  // The stage's front on the plan: its middle and half its width.
  stage: vec3f,
  tint: vec4f,
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let from_ = uniforms.finger + uniforms.glide;
  // Between the two lines from the seat to the stage's ends.
  let along = (from_.y - p.y) / max(from_.y - uniforms.stage.y, 1.0);
  let middle = mix(from_.x, uniforms.stage.x, along);
  let half = uniforms.stage.z * along;
  let d = abs(p.x - middle) - half;
  let on = smoothstep(0.6, -0.6, d) * step(0.0, along) * smoothstep(1.0, 0.985, along);
  let line = smoothstep(1.1, 0.2, abs(d)) * step(0.02, along) * step(along, 1.0);
  return vec4f(uniforms.tint.rgb, uniforms.tint.a * (on * mix(0.35, 1.0, clamp(along, 0.0, 1.0)) + line * 1.6));
}
`;

const FOCUS = (theme: Theme) => ({ outlineStyle: "solid", outlineWidth: 2, outlineColor: theme.accent, outlineOffset: 2 }) as const;

/** How many go, the seats they take, whether those are still the suggestion, and whether they are held. */
function createChoice() {
  return { party: signal(2), chosen: signal<Place>(best(2)!), suggested: signal(true), held: signal(false) };
}

function Step(props: { label: string; text: string; off: boolean; theme: Theme; onPress: () => void }) {
  return (
    <Button
      accessibilityLabel={props.label}
      disabled={props.off}
      onPress={props.onPress}
      hitSlop={6}
      style={{
        width: 32,
        height: 32,
        borderRadius: 16,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.theme.soft,
        opacity: props.off ? 0.45 : 1,
        transitionProperty: "transform, colors",
        transitionDuration: 120,
      }}
      hoverStyle={{ backgroundColor: props.theme.press }}
      activeStyle={{ scale: 0.97 }}
      focusVisibleStyle={FOCUS(props.theme)}
    >
      <Text style={{ fontSize: 18, lineHeight: 22, fontWeight: "500", color: props.theme.ink }}>{props.text}</Text>
    </Button>
  );
}

function Picker(props: { width: number; height: number; theme: Theme; choice: ReturnType<typeof createChoice> }) {
  const { width: W, height: H, theme } = props;
  const { party, chosen, suggested, held } = props.choice;
  // The view over the plan, or beside it where there is room.
  const wide = W >= 720;
  const low = wide && H < 560;
  const pad = wide ? 28 : 16;
  const panelWidth = wide ? Math.min(460, W * 0.5) : W;
  const planWidth = panelWidth - pad * 2;
  const head = 58;
  const foot = 128;
  const natural = planOf(planWidth, 1).height;
  const room = wide ? H - head - (low ? 0 : foot) - 48 : H - head - foot - 34 - 128;
  const plan = planOf(planWidth, Math.min(wide && !low ? 1.25 : 1, (room - TOP) / (natural - TOP)));
  const view = wide
    ? { width: W - panelWidth, height: low ? H - foot - 8 : H }
    : { width: W, height: Math.min(300, H - head - foot - 34 - plan.height) };

  // The finger on the plan, and the rest of a glide to where it went down.
  const spot = (place: Place) => plan.seat(place.row, place.first + (party() - 1) / 2);
  const begin = spot(chosen());
  const x = createAnimatedValue(begin.x);
  const y = createAnimatedValue(begin.y);
  const glideX = createAnimatedValue(0);
  const glideY = createAnimatedValue(0);

  // What lifting the finger would choose; nothing where so many are not free.
  const offer = signal<Place | null>(chosen());
  const touching = signal(false);

  const move = (to: { x: number; y: number }) => {
    for (const [value, end] of [[x, to.x], [y, to.y]] as const) {
      if (reduceMotion()) value.set(end);
      else value.spring(end, { stiffness: 320, damping: 36 });
    }
  };
  const take = (place: Place) => {
    offer.set(place);
    chosen.set(place);
    move(spot(place));
  };
  const read = (px: number, py: number) => {
    const { row, n } = plan.at(px, py);
    const place = nearest(row, n, party(), 1.5 + party() / 2);
    const old = offer();
    if (place?.row !== old?.row || place?.first !== old?.first || place?.aim !== old?.aim) offer.set(place);
  };
  const inside = (px: number, py: number) => ({
    x: Math.min(planWidth, Math.max(0, px)),
    y: Math.min(plan.height, Math.max(plan.rows[0] - plan.bend, py)),
  });
  const touch = async (px: number, py: number) => {
    touching.set(true);
    read(px, py);
    const to = inside(px, py);
    const [wasX, wasY, restX, restY] = await Promise.all([x.getValue(), y.getValue(), glideX.getValue(), glideY.getValue()]);
    if (!touching()) return;
    x.set(to.x);
    y.set(to.y);
    if (reduceMotion()) return;
    glideX.set(wasX + restX - to.x);
    glideY.set(wasY + restY - to.y);
    glideX.spring(0, { stiffness: 320, damping: 36 });
    glideY.spring(0, { stiffness: 320, damping: 36 });
  };
  let panning = false;
  const lift = () => {
    if (!touching()) return;
    touching.set(false);
    const place = offer();
    if (place) suggested.set(false);
    take(place ?? chosen());
  };

  const change = (by: number) => {
    const next = Math.min(MOST, Math.max(1, party() + by));
    const { row, aim } = chosen();
    const place = (suggested() ? null : nearest(row, aim, next)) ?? best(next);
    if (!place) return;
    if (place.row !== row) suggested.set(true);
    party.set(next);
    take(place);
  };
  const walk = (key: string) => {
    const { row, first } = chosen();
    const here = places(row, party());
    const i = here.indexOf(first);
    const along = { ArrowLeft: i - 1, ArrowRight: i + 1, Home: 0, End: here.length - 1 }[key];
    if (along !== undefined) {
      if (along < 0 || along >= here.length) return;
      suggested.set(false);
      // Keep to the end of the seats one walks towards.
      const to = here[along];
      return take({ row, first: to, aim: to });
    }
    const by = { ArrowUp: -1, ArrowDown: 1 }[key];
    if (!by) return;
    const from = first - (HOUSE[row].seats.length - 1) / 2;
    for (let r = row + by; r >= 0 && r < ROWS; r += by) {
      const place = nearest(r, from + (HOUSE[r].seats.length - 1) / 2, party());
      if (!place) continue;
      suggested.set(false);
      return take(place);
    }
  };

  const shown = () => offer() ?? chosen();
  const total = () => `€${party() * priceOf(shown().row)}`;
  const title = () => (offer() ? named(shown(), party()) : party() === 1 ? "No free seat here" : `No ${party()} together here`);
  const note = () => {
    if (!offer()) return party() === 1 ? "Slide to a free one" : "Slide on, or choose fewer";
    if (held()) return "Held for you for 10 minutes";
    return `${suggested() && !touching() ? "Suggested: " : ""}${sight(shown(), party())}`;
  };

  const Summary = () => (
    <View style={{ height: foot, justifyContent: "space-between", paddingTop: 14 }}>
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
        <View accessibilityLiveRegion="polite" style={{ flex: 1, gap: 1 }}>
          <Text style={{ fontSize: 17, lineHeight: 23, fontWeight: "600", color: theme.ink }}>{title()}</Text>
          <Text style={{ numberOfLines: 1, fontSize: 14, lineHeight: 20, color: theme.quiet }}>{note()}</Text>
        </View>
        <Text
          style={{
            fontSize: 24,
            lineHeight: 30,
            fontWeight: "600",
            color: theme.ink,
            fontVariant: ["tabular-nums"],
            opacity: offer() ? 1 : 0,
          }}
        >
          {total()}
        </Text>
      </View>
      <Button
        onPress={() => held.set(!held())}
        style={{
          height: 48,
          borderRadius: 14,
          alignItems: "center",
          justifyContent: "center",
          backgroundColor: held() ? theme.soft : theme.accent,
          transitionProperty: "transform, colors",
          transitionDuration: 140,
        }}
        hoverStyle={{ opacity: 0.92 }}
        activeStyle={{ scale: 0.97 }}
        focusVisibleStyle={FOCUS(theme)}
      >
        <Text style={{ fontSize: 16, lineHeight: 22, fontWeight: "600", color: held() ? theme.ink : theme.on }}>
          {held() ? "Change seats" : party() === 1 ? "Hold this seat" : `Hold these ${party()} seats`}
        </Text>
      </Button>
    </View>
  );

  const finger = [x, y] as [typeof x, typeof y];
  const glide = [glideX, glideY] as [typeof x, typeof y];

  return (
    <View style={{ width: W, height: H, backgroundColor: theme.panel }}>
      <Shader
        source={VIEW}
        uniforms={{
          rows: ROWS_TAKEN.map(([count, taken], i): [number, number, number, number] => [plan.rows[i], count, taken, 0]),
          finger,
          glide,
          plan: [plan.middle, plan.half, plan.bend, plan.pitch],
        }}
        role="image"
        accessibilityLabel={`The stage as seen from ${named(shown(), party())}`}
        style={{ position: "absolute", left: 0, top: 0, width: view.width, height: view.height, backgroundColor: "#1c1520" }}
      />
      <If when={low}>
        <View style={{ position: "absolute", left: 24, bottom: 12, width: view.width - 48 }}>
          <Summary />
        </View>
      </If>

      <View
        style={{
          position: "absolute",
          right: 0,
          bottom: 0,
          width: panelWidth,
          height: wide ? H : H - view.height,
          paddingLeft: pad,
          paddingRight: pad,
          paddingTop: wide ? 24 : 14,
          paddingBottom: wide ? 24 : 16,
          justifyContent: "space-between",
        }}
      >
        <View style={{ height: head, flexDirection: "row", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
          <View style={{ flex: 1, gap: 1 }}>
            <Text role="header" style={{ numberOfLines: 1, fontSize: 18, lineHeight: 24, fontWeight: "600", color: theme.ink }}>
              The Keeper's Lamp
            </Text>
            <Text style={{ numberOfLines: 1, fontSize: 13, lineHeight: 18, color: theme.quiet }}>Friday 19:30, main stage</Text>
          </View>
          <View
            role="group"
            accessibilityLabel="Seats together"
            style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingTop: 4 }}
          >
            <Step label="One seat fewer" text="−" off={party() === 1 || held()} theme={theme} onPress={() => change(-1)} />
            <Text
              accessibilityLabel={`${party()} together`}
              style={{
                width: 22,
                textAlign: "center",
                fontSize: 16,
                lineHeight: 22,
                fontWeight: "600",
                color: theme.ink,
                fontVariant: ["tabular-nums"],
              }}
            >{`${party()}`}</Text>
            <Step
              label="One seat more"
              text="+"
              off={held() || !best(party() + 1) || party() === MOST}
              theme={theme}
              onPress={() => change(1)}
            />
          </View>
        </View>

        <View
          role="adjustable"
          accessibilityLabel="Seats"
          accessibilityState={{ disabled: held() }}
          accessibilityValue={{ text: `${title()}, ${total()}, ${note()}` }}
          accessibilityActions={[{ name: "increment" }, { name: "decrement" }]}
          onAccessibilityAction={({ actionName }) => {
            const row = chosen().row;
            const first = chosen().first;
            walk(actionName === "increment" ? "ArrowRight" : "ArrowLeft");
            if (chosen().row === row && chosen().first === first) walk(actionName === "increment" ? "ArrowDown" : "ArrowUp");
          }}
          focusable={!held()}
          onKeyDown={({ key }) => {
            if (!held()) walk(key);
          }}
          pan={{ x, y }}
          panActivation={{ activeOffsetX: 1, activeOffsetY: 1 }}
          onTouchStart={(e) => touch(e.locationX, e.locationY)}
          onTouchMove={(e) => touching() && read(e.locationX, e.locationY)}
          onTouchEnd={() => !panning && lift()}
          onTouchCancel={() => !panning && lift()}
          onPanStart={() => {
            panning = true;
          }}
          onPanEnd={() => {
            panning = false;
            lift();
          }}
          style={{
            width: planWidth,
            height: plan.height,
            borderRadius: 12,
            cursor: "pointer",
            pointerEvents: held() ? "none" : "auto",
            opacity: held() ? 0.55 : 1,
            transitionProperty: "opacity",
            transitionDuration: 160,
          }}
          focusVisibleStyle={{ ...FOCUS(theme), outlineOffset: 4 }}
        >
          <Shader
            source={SIGHT}
            uniforms={{ finger, glide, stage: [plan.middle, 7, plan.half * 0.6], tint: theme.cone }}
            accessibilityElementsHidden
            style={{ position: "absolute", left: 0, top: 0, width: planWidth, height: plan.height, pointerEvents: "none" }}
          />
          <Image
            accessibilityElementsHidden
            src={seatsOf(planWidth, plan, theme)}
            style={{ position: "absolute", left: 0, top: 0, width: planWidth, height: plan.height, pointerEvents: "none" }}
          />
          <Text
            accessibilityElementsHidden
            style={{
              position: "absolute",
              left: plan.middle - 40,
              top: 19,
              width: 80,
              textAlign: "center",
              fontSize: 12,
              lineHeight: 16,
              color: theme.quiet,
              pointerEvents: "none",
            }}
          >
            Stage
          </Text>
          <Each of={ZONES}>
            {(zone, i) => {
              const row = HOUSE.findIndex((r) => r.zone === i());
              return (
                <Text
                  accessibilityElementsHidden
                  style={{
                    position: "absolute",
                    left: plan.middle - 60,
                    top: plan.rows[row] - plan.size / 2 - 19,
                    width: 120,
                    textAlign: "center",
                    fontSize: 12,
                    lineHeight: 16,
                    color: theme.quiet,
                    pointerEvents: "none",
                  }}
                >{`${zone().name} €${zone().price}`}</Text>
              );
            }}
          </Each>
          <Each of={Array.from({ length: party() }, (_, i) => i)}>
            {(i) => {
              const at = () => plan.seat(shown().row, shown().first + i());
              const s = plan.size + 4;
              return (
                <View
                  style={{
                    position: "absolute",
                    left: at().x - s / 2,
                    top: at().y - s / 2,
                    width: s,
                    height: s,
                    borderTopLeftRadius: 4,
                    borderTopRightRadius: 4,
                    borderBottomLeftRadius: s / 2,
                    borderBottomRightRadius: s / 2,
                    backgroundColor: theme.accent,
                    opacity: offer() ? 1 : 0,
                    alignItems: "center",
                    justifyContent: "center",
                    pointerEvents: "none",
                  }}
                >
                  <Text
                    accessibilityElementsHidden
                    allowFontScaling={false}
                    style={{
                      fontSize: Math.round(plan.size * 0.58),
                      lineHeight: Math.round(plan.size * 0.7),
                      fontWeight: "700",
                      color: theme.on,
                    }}
                  >{`${shown().first + i() + 1}`}</Text>
                </View>
              );
            }}
          </Each>
          {/* Over the finger, which hides the seats it is on. */}
          <View
            accessibilityElementsHidden
            style={{
              position: "absolute",
              left: -TAG / 2,
              top: -66,
              width: TAG,
              height: 28,
              borderRadius: 14,
              alignItems: "center",
              justifyContent: "center",
              backgroundColor: theme.ink,
              opacity: touching() ? 1 : 0,
              translate: [
                x.interpolate({
                  inputRange: [TAG / 2, planWidth - TAG / 2],
                  outputRange: [TAG / 2, planWidth - TAG / 2],
                  extrapolate: "clamp",
                }),
                y,
              ],
              pointerEvents: "none",
            }}
          >
            <Text
              allowFontScaling={false}
              style={{ fontSize: 14, lineHeight: 18, fontWeight: "600", color: theme.panel, fontVariant: ["tabular-nums"] }}
            >
              {offer()
                ? `${letter(shown().row)} ${shown().first + 1}${party() > 1 ? `–${shown().first + party()}` : ""}  ${total()}`
                : party() === 1
                  ? "Taken"
                  : `No ${party()} here`}
            </Text>
          </View>
        </View>

        <If when={!low}>
          <Summary />
        </If>
      </View>
    </View>
  );
}

function App() {
  // Made here, not in `Picker`, which is laid out anew with the window.
  const choice = createChoice();
  return (
    <Each of={[windowSize()]} key={(size) => `${size.width}x${size.height}`}>
      {(size) => (
        <Picker choice={choice} width={size().width} height={size().height} theme={THEMES[colorScheme() === "dark" ? "dark" : "light"]} />
      )}
    </Each>
  );
}

mount(App);
