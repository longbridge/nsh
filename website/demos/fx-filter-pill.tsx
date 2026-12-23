// Recreated from Filter chips that merge into a results pill by Albia: https://kitesmotion.com/a/filter-chips-that-merge-into-a-results-pill-674397

import {
  type AnimatedValue,
  announce,
  computed,
  createAnimatedValue,
  Easing,
  effect,
  LayoutAnimation,
  mount,
  reduceMotion,
  Scroll,
  type ScrollRef,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  untracked,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button, Toggle } from "nsh/base";

// A filter bar whose chips melt into the results pill. The pill counts what is
// left as filters join it and lets them go again.
//
// `FilterBar` holds no filters: it takes the chosen ones, in the order they were
// chosen, and reports a change. Its chips are real toggles, laid over one
// `ShaderEffect` that draws the liquid. The effect's children are the labels, so
// the shader can turn each letter's color where the liquid passes it.

const INK = "#111113";
const PAPER = "#f7f7f3";
const MUTED = "#6f6f76";

/** The bar's measures, in points; the shader has the same. `RADIUS` and `CHIP` are half heights. */
const BAR = 70;
const RADIUS = 19.5;
const CHIP = 18.5;
const CHIP_PAD = 13;
const PILL_PAD = 16;
const GAP = 14;
/** How far the first chosen chip reaches into the round end of the pill. */
const OVERLAP = 4.5;
const FONT = { fontSize: 16, lineHeight: 22, letterSpacing: -0.1 };
const MAX_CHIPS = 8;

const LIQUID = /* wgsl */ `
struct Uniforms {
  ink: vec4f, paper: vec4f,
  // The pill's left edge and width, how far its joints are pinched, its middle.
  pill: vec2f, pinch: f32, middle: f32, count: f32,
  // Per chip: its width, the place of its label among the children, its order in
  // the pill (100 outside it). Then the chips from the bottom to the top.
  chips: array<vec4f, 8>, stack: array<vec4f, 8>,
  // Per chip, moving: its left edge and how far the ink has run through it;
  // the waist of the liquid between it and the pill, and where the pointer is;
  // how it swells or gives there; a ripple's age and where it started.
  place0: vec2f, neck0: vec2f, give0: vec2f, wave0: vec2f,
  place1: vec2f, neck1: vec2f, give1: vec2f, wave1: vec2f,
  place2: vec2f, neck2: vec2f, give2: vec2f, wave2: vec2f,
  place3: vec2f, neck3: vec2f, give3: vec2f, wave3: vec2f,
  place4: vec2f, neck4: vec2f, give4: vec2f, wave4: vec2f,
  place5: vec2f, neck5: vec2f, give5: vec2f, wave5: vec2f,
  place6: vec2f, neck6: vec2f, give6: vec2f, wave6: vec2f,
  place7: vec2f, neck7: vec2f, give7: vec2f, wave7: vec2f,
}

const RADIUS: f32 = 19.5;
const CHIP: f32 = 18.5;
const PAD: f32 = 13.0;
const LINE: f32 = 22.0;
const STROKE: f32 = 1.5;
const FLARE: f32 = 39.0;

struct Chip { left: f32, ink: f32, waist: f32, pointer: f32, give: f32, age: f32, origin: f32, width: f32, order: f32, label: vec2f }

fn chip(i: i32) -> Chip {
  var a = vec4f(uniforms.place0, uniforms.neck0);
  var b = vec4f(uniforms.give0, uniforms.wave0);
  switch (i) {
    case 1: { a = vec4f(uniforms.place1, uniforms.neck1); b = vec4f(uniforms.give1, uniforms.wave1); }
    case 2: { a = vec4f(uniforms.place2, uniforms.neck2); b = vec4f(uniforms.give2, uniforms.wave2); }
    case 3: { a = vec4f(uniforms.place3, uniforms.neck3); b = vec4f(uniforms.give3, uniforms.wave3); }
    case 4: { a = vec4f(uniforms.place4, uniforms.neck4); b = vec4f(uniforms.give4, uniforms.wave4); }
    case 5: { a = vec4f(uniforms.place5, uniforms.neck5); b = vec4f(uniforms.give5, uniforms.wave5); }
    case 6: { a = vec4f(uniforms.place6, uniforms.neck6); b = vec4f(uniforms.give6, uniforms.wave6); }
    case 7: { a = vec4f(uniforms.place7, uniforms.neck7); b = vec4f(uniforms.give7, uniforms.wave7); }
    default: {}
  }
  let fixed = uniforms.chips[i];
  return Chip(a.x, a.y, a.z, a.w, b.x, b.z, b.w, fixed.x, fixed.w, fixed.yz);
}

fn capsule(p: vec2f, left: f32, width: f32, r: f32) -> f32 {
  let x = clamp(p.x, left + r, max(left + width - r, left + r));
  return length(p - vec2f(x, 0.0)) - r;
}

fn soft_min(a: f32, b: f32, k: f32) -> f32 {
  let h = max(k - abs(a - b), 0.0) / k;
  return min(a, b) - h * h * k * 0.25;
}

fn cover(d: f32) -> f32 {
  return clamp(0.5 - d * nsh.scale, 0.0, 1.0);
}

// How far a chip's skin stands out at x: under the pointer, and in the ripple a
// press sends along it.
fn skin(c: Chip, x: f32) -> f32 {
  let away = abs(x - c.left - c.pointer);
  let width = select(12.0, 34.0, c.give > 0.0);
  var out = c.give * exp(-pow(away / width, 2.0));
  if (c.age > 0.0 && c.age < 1.0) {
    let run = abs(x - c.left - c.origin);
    let reached = smoothstep(0.0, 16.0, 26.0 + 190.0 * c.age - run);
    out += 0.95 * pow(1.0 - c.age, 1.4) * smoothstep(0.0, 0.1, c.age) * reached * sin(run * 0.31 - c.age * 8.0);
  }
  return out * smoothstep(-10.0, 6.0, x - c.left) * smoothstep(-10.0, 6.0, c.left + c.width - x);
}

// The liquid between two round ends: full at both, waist high in the middle, and
// two separate tips while the waist is below zero.
fn neck(p: vec2f, a: f32, b: f32, waist: f32, end: f32, pinch: f32, out: f32) -> f32 {
  if (b <= a) { return 1000.0; }
  let from_a = p.x - a;
  let from_b = b - p.x;
  let near = min(from_a, from_b);
  let full = select(end, RADIUS, from_a < from_b);
  let t = clamp(1.0 - max(near, 0.0) / FLARE, 0.0, 1.0);
  var height = waist + (full - waist) * pow(t, 1.5);
  // A tip that has let go draws itself round.
  if (waist < 0.0 && height > 0.0) { height = mix(height, sqrt(height * (height + 9.0)), smoothstep(0.0, -3.0, waist) * smoothstep(14.0, 4.0, height)); }
  let slope = 1.5 * (full - waist) * sqrt(t) / FLARE;
  let joint = (p.x - 0.5 * (a + b)) / 5.5;
  height -= pinch * exp(-joint * joint);
  let d = (abs(p.y) - height - out) / sqrt(1.0 + slope * slope);
  return max(d, -near);
}

fn over(under: vec4f, color: vec3f, alpha: f32) -> vec4f {
  let a = alpha + under.a * (1.0 - alpha);
  if (a <= 0.0) { return vec4f(0.0); }
  return vec4f((color * alpha + under.rgb * under.a * (1.0 - alpha)) / a, a);
}

// One chip over what is there: its ink, the paper the ink has not reached, and
// its label in whichever color stands out.
fn paint(under: vec4f, c: Chip, p: vec2f, body: f32, uv: vec2f) -> vec4f {
  // The same ink twice over an edge must not make the edge heavier.
  let edge = cover(body);
  let solid = max(under.a, edge);
  var color = vec4f(mix(under.rgb, uniforms.ink.rgb, edge / max(solid, 0.001)), solid);
  let q = abs(p.y) / CHIP;
  let run = c.ink * (c.width + 6.0);
  // The ink comes in round, stands straight, then runs ahead along the edges.
  let front = c.left + run
    + (-9.0 * q * q) * (1.0 - smoothstep(0.03, 0.14, c.ink))
    + 8.0 * pow(q, 5.0)
    + 14.0 * (sqrt(q * q + 0.012) - 0.11) * smoothstep(0.17, 0.42, c.ink);
  let inked = clamp((front - p.x) * nsh.scale * 0.8 + 0.5, 0.0, 1.0);
  let paper = cover(body + STROKE) * select(1.0 - inked, 0.0, c.ink >= 1.0);
  color = over(color, uniforms.paper.rgb, paper);
  let at = vec2f(p.x - c.left - PAD, p.y + 0.5 * LINE);
  if (at.x > -1.0 && at.x < c.width - 2.0 * PAD + 1.0 && at.y > 0.0 && at.y < LINE) {
    let letter = sample_content((c.label + at) / nsh.size).a;
    color = over(color, mix(uniforms.paper.rgb, uniforms.ink.rgb, paper), letter);
  }
  return color;
}

fn shade(uv: vec2f) -> vec4f {
  let at = uv * nsh.size;
  let p = vec2f(at.x, at.y - uniforms.middle);
  var color = vec4f(0.0);
  if (abs(p.y) > uniforms.middle) { return color; }
  let count = i32(uniforms.count);
  let pill_right = uniforms.pill.x + uniforms.pill.y;

  // Chips that touch nothing, and the liquid of all the others.
  var swell = 0.0;
  for (var i = 0; i < count; i++) {
    let c = chip(i);
    if (c.waist >= -50.0) { swell += skin(c, p.x); }
    let below = chip(i32(uniforms.stack[i].x));
    if (below.waist < -50.0) { color = paint(color, below, p, capsule(p, below.left, below.width, CHIP) - skin(below, p.x), uv); }
  }
  var liquid = capsule(p, uniforms.pill.x, uniforms.pill.y, RADIUS) - swell;
  for (var i = 0; i < count; i++) {
    let c = chip(i);
    let r = mix(CHIP, RADIUS, smoothstep(0.75, 1.0, c.ink));
    let body = capsule(p, c.left, c.width, r);
    if (c.waist < -50.0) { continue; }
    // The end of the pill it hangs on.
    var anchor = pill_right;
    for (var j = 0; j < count; j++) {
      if (j != i && uniforms.chips[j].w < c.order) {
        anchor = max(anchor, chip(j).left + uniforms.chips[j].x);
      }
    }
    let joint = neck(p, anchor - RADIUS, c.left + r, c.waist, r, 2.9 * uniforms.pinch * step(c.order, 99.0), swell);
    let inner = smoothstep(5.0, 14.0, min(p.x - anchor + RADIUS, c.left + r - p.x));
    // Rounded where the thin liquid meets the ends, flat once it has filled.
    liquid = soft_min(min(liquid, body - swell), joint, 2.5 * smoothstep(20.0, 8.0, c.waist) * inner + 0.01);
  }
  color = over(color, uniforms.ink.rgb, cover(liquid));
  for (var k = 0; k < count; k++) {
    let c = chip(i32(uniforms.stack[k].x));
    if (c.waist < -50.0) { continue; }
    let r = mix(CHIP, RADIUS, smoothstep(0.75, 1.0, c.ink));
    color = paint(color, c, p, capsule(p, c.left, c.width, r) - skin(c, p.x), uv);
  }
  return color;
}`;

const DRY = -60;
const GLIDE = Easing.bezier(0.25, 0.6, 0.2, 1);

type ShaderUniforms = NonNullable<Parameters<typeof ShaderEffect>[0]["uniforms"]>;

interface ChipMotion {
  left: AnimatedValue;
  ink: AnimatedValue;
  waist: AnimatedValue;
  pointer: AnimatedValue;
  give: AnimatedValue;
  age: AnimatedValue;
  origin: AnimatedValue;
}

const createChipMotion = (joined: boolean): ChipMotion => ({
  left: createAnimatedValue(0),
  ink: createAnimatedValue(joined ? 1 : 0),
  waist: createAnimatedValue(joined ? RADIUS : DRY),
  pointer: createAnimatedValue(40),
  give: createAnimatedValue(0),
  age: createAnimatedValue(1),
  origin: createAnimatedValue(40),
});

/** Springs to a place, or stands there at once for those who asked for less motion. */
function spring(value: AnimatedValue, to: number, config: { stiffness: number; damping: number }) {
  if (reduceMotion()) value.set(to);
  else value.spring(to, config);
}

function glide(value: AnimatedValue, to: number, duration: number, delay = 0) {
  if (reduceMotion()) value.set(to);
  else value.timing(to, { duration, delay, easing: GLIDE });
}

/** The motion of the ink into a chip, and out of it. */
function pour(chip: ChipMotion, joining: boolean, passes: boolean, interrupted: boolean) {
  if (reduceMotion()) {
    chip.ink.set(joining ? 1 : 0);
    chip.waist.set(joining ? RADIUS : DRY);
  } else if (interrupted) {
    chip.ink.timing(joining ? 1 : 0, { duration: 170, easing: "easeOut" });
    chip.waist.timing(joining ? RADIUS : DRY, { duration: 200, easing: "easeOut" });
  } else if (joining) {
    const late = passes ? 80 : 0;
    chip.ink.keyframes(
      [{ offset: 0.1, value: 0.045 }, { offset: 0.38, value: 0.15 }, { offset: 0.57, value: 0.2 }, { offset: 1, value: 1 }],
      { duration: 250, delay: late, easing: "linear" },
    );
    chip.waist.keyframes(
      [...(passes ? [{ offset: 0.1, value: -9 }, { offset: 0.2, value: 1.5 }, { offset: 0.5, value: 4 }] : [{ offset: 0.1, value: -9 }, { offset: 0.33, value: 1.5 }]), { offset: 1, value: RADIUS }],
      { duration: 220, delay: passes ? 80 : 0, easing: "linear" },
    );
  } else {
    chip.ink.keyframes(
      [{ offset: 0.14, value: 0.62 }, { offset: 0.34, value: 0.24 }, { offset: 0.46, value: 0.17 }, { offset: 0.68, value: 0.13 }, { offset: 1, value: 0 }],
      { duration: 220, delay: passes ? 100 : 60, easing: "linear" },
    );
    chip.waist.keyframes(
      [{ offset: 0.25, value: 13 }, { offset: 0.5, value: 3 }, { offset: 0.62, value: -5 }, { offset: 0.92, value: -10 }, { offset: 1, value: DRY }],
      { duration: 190, delay: passes ? 150 : 120, easing: "linear" },
    );
  }
}

/** One digit of the count: a strip of figures that rolls behind a window. */
function Digit(props: { value: number; blank: boolean; left: AnimatedValue }) {
  const roll = createAnimatedValue(-props.value * FONT.lineHeight);
  effect(() => {
    const to = -props.value * FONT.lineHeight;
    untracked(() => glide(roll, to, 260));
  });
  return (
    <View style={{ position: "absolute", left: 0, top: 0, height: FONT.lineHeight, width: 14, overflow: "hidden", translate: [props.left, 0] }}>
      <View style={{ translate: [0, roll] }}>
        <Each of={[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]}>
          {(figure: () => number) => (
            <Text style={{ ...FONT, fontWeight: "700", color: PAPER, opacity: figure() === 0 && props.blank ? 0 : 1 }}>{String(figure())}</Text>
          )}
        </Each>
      </View>
    </View>
  );
}

export interface FilterBarProps {
  /** Every filter, at most eight. */
  options: string[];
  /** The chosen filters, in the order they were chosen. */
  value: string[];
  /** How many results are left. */
  count: number;
  /** The most there can be, which sets how many digits the pill has. */
  total: number;
  onChange: (value: string[]) => void;
  /** Where the pill stands from the left; 20 by default. */
  inset?: number;
}

export function FilterBar(props: FilterBarProps) {
  const options = props.options.slice(0, MAX_CHIPS);
  const chips = options.map((name) => createChipMotion(props.value.includes(name)));
  const pill = { left: createAnimatedValue(0), width: createAnimatedValue(150) };
  const pinch = createAnimatedValue(0);
  const rule = createAnimatedValue(props.value.length ? 1 : 0);
  const places = String(props.total).length;
  const digitLefts = Array.from({ length: places }, () => createAnimatedValue(0));
  const wordLeft = createAnimatedValue(0);

  // What the labels measure, and where they lie among the effect's children.
  const labels = signal<Record<string, { x: number; y: number; width: number }>>({});
  const figures = signal<number[]>([]);
  const word = signal(0);
  const ready = computed(() => word() > 0 && options.every((o) => labels()[o]) && Array.from({ length: 10 }, (_, i) => figures()[i]).every(Boolean));

  /** The chips outside the pill, in the order they stand. */
  const rest = signal(options.filter((o) => !props.value.includes(o)));
  /** The chips from the bottom to the top: the last one touched passes over the others. */
  const stack = signal(options.map((_, i) => i));
  const width = signal(0);
  const extent = signal(0);
  let scroller: ScrollRef | undefined;
  let placed: Record<string, number> = {};
  let order: string[] = [];
  let busyUntil = 0;

  const toggles: (ViewRef | undefined)[] = [];
  let focused = -1;

  /** The whole row: the chosen ones, one that has just been let go, and the rest. */
  const row = computed(() => {
    const free = rest().filter((name) => !props.value.includes(name));
    const freed = options.filter((name) => !props.value.includes(name) && !free.includes(name));
    return [...props.value, ...freed, ...free];
  });

  const layOut = (joining?: string, leaving?: string) => {
    if (!ready() || !width()) return;
    const digits = String(props.count).padStart(places, " ");
    const lefts: number[] = [];
    let numeral = 0;
    for (const digit of digits) {
      lefts.push(numeral);
      if (digit !== " ") numeral += figures()[Number(digit)];
    }
    const wordAt = PILL_PAD + numeral + 5.5;
    const pillWidth = wordAt + word() + PILL_PAD;
    const wide = (name: string) => labels()[name].width + 2 * CHIP_PAD;

    const at: Record<string, number> = {};
    let x = pillWidth - (props.value.length ? OVERLAP : 0);
    for (const name of props.value) {
      at[name] = x;
      x += wide(name);
    }
    for (const name of row().slice(props.value.length)) {
      x += GAP;
      at[name] = x;
      x += wide(name);
    }
    const start = props.inset ?? 20;
    extent.set(Math.max(width(), start + x + 20));

    const now = Date.now();
    const first = !order.length;
    const midway = now < busyUntil;
    if (!first && (joining || leaving)) busyUntil = now + 340;
    // What only makes room waits for the liquid to take hold.
    const wait = joining ? 70 : 0;
    const move = (value: AnimatedValue, to: number, waits = wait, duration = 260) => {
      if (first) value.set(to);
      else if (midway) spring(value, to, { stiffness: 380, damping: 38 });
      else glide(value, to, duration, waits);
    };
    move(pill.left, start);
    move(pill.width, pillWidth);
    lefts.forEach((left, i) => (first ? digitLefts[i].set(left) : glide(digitLefts[i], left, 200)));
    first ? wordLeft.set(wordAt) : glide(wordLeft, wordAt, 200);
    glide(rule, props.value.length ? 1 : 0, 160, joining && props.value.length === 1 ? 120 : 0);

    row().forEach((name, i) => {
      const to = start + at[name];
      const chip = chips[options.indexOf(name)];
      const passes = order.indexOf(name) !== i;
      if (name === leaving && !midway && !reduceMotion()) {
        // It overshoots a little, to get clear of a pill still drawing back.
        const clear = to + (props.value.length ? 14 : 2);
        chip.left.keyframes([{ offset: 0.5, value: clear }, { offset: 1, value: to }], { duration: 380, easing: "easeOut" });
      } else move(chip.left, to, passes ? 0 : wait, passes ? 330 : 260);
      placed[name] = to;
    });
    order = row();

    // On a narrow screen, back to the count: it is what the change is about.
    if (joining || leaving) scroller?.scrollTo({ x: 0, animated: true });
  };

  let last = props.value;
  effect(() => {
    const value = props.value;
    ready();
    width();
    untracked(() => {
      const joined = value.filter((v) => !last.includes(v));
      const left = last.filter((v) => !value.includes(v));
      const midway = Date.now() < busyUntil;
      if (joined.length || left.length) {
        rest.set(row().slice(value.length));
        const moved = [...left, ...joined].map((name) => options.indexOf(name));
        stack.set([...stack().filter((i) => !moved.includes(i)), ...moved]);
      }
      for (const name of joined) pour(chips[options.indexOf(name)], true, order.indexOf(name) > last.length, midway);
      for (const name of left) pour(chips[options.indexOf(name)], false, last.at(-1) !== name, midway);
      last = value;
      layOut(joined[0], left[0]);
    });
  });

  const toggle = (name: string) => {
    const on = props.value.includes(name);
    const keep = row()[focused] === name;
    props.onChange(on ? props.value.filter((v) => v !== name) : [...props.value, name]);
    // The chip moves in the row; the keyboard focus goes with it.
    if (keep) setTimeout(() => toggles[row().indexOf(name)]?.focus(), 0);
  };

  const uniforms = computed(() => {
    const all: ShaderUniforms = {
      ink: INK,
      paper: PAPER,
      pill: [pill.left, pill.width],
      pinch,
      middle: BAR / 2,
      count: ready() ? options.length : 0,
      stack: stack().map((i) => [i, 0, 0, 0]),
      chips: options.map((name) => {
        const label = labels()[name] ?? { x: 0, y: 0, width: 0 };
        const place = props.value.indexOf(name);
        return [label.width + 2 * CHIP_PAD, label.x, label.y, place < 0 ? 100 : place];
      }),
    };
    chips.forEach((chip, i) => {
      all[`place${i}`] = [chip.left, chip.ink];
      all[`neck${i}`] = [chip.waist, chip.pointer];
      all[`give${i}`] = [chip.give, 0];
      all[`wave${i}`] = [chip.age, chip.origin];
    });
    return all;
  });

  const relax = { stiffness: 520, damping: 34 };

  return (
    <View onLayout={(e) => width.set(e.bounds.size.width)} style={{ height: BAR }}>
      <Scroll ref={(r) => (scroller = r)} horizontal scrollbar={false} style={{ height: BAR }}>
        <View style={{ width: extent() || width(), height: BAR, overflow: "hidden", opacity: ready() ? 1 : 0 }}>
          <ShaderEffect
            source={LIQUID}
            uniforms={uniforms()}
            accessibilityElementsHidden
            style={{ position: "absolute", left: 0, top: 0, right: 0, paddingTop: BAR, pointerEvents: "none" }}
          >
            {/* The labels, one under the other: the shader takes them from here. */}
            <Each of={options}>
              {(name: () => string) => (
                <Text
                  onLayout={({ bounds }) => labels.set({ ...labels(), [name()]: { x: bounds.origin.x, y: bounds.origin.y, width: bounds.size.width } })}
                  style={{ ...FONT, fontWeight: "600", color: INK, alignSelf: "flex-start" }}
                >
                  {name()}
                </Text>
              )}
            </Each>
          </ShaderEffect>

          {/* The count. */}
          <View
            accessible
            role="text"
            accessibilityLabel={`${props.count} ${props.count === 1 ? "result" : "results"}`}
            style={{ position: "absolute", left: 0, top: (BAR - FONT.lineHeight) / 2, height: FONT.lineHeight, translate: [pill.left, 0], pointerEvents: "none" }}
          >
            <View style={{ position: "absolute", left: PILL_PAD, top: 0, height: FONT.lineHeight }}>
              <Each of={Array.from({ length: places }, (_, i) => i)}>
                {(place: () => number) => {
                  const power = 10 ** (places - 1 - place());
                  return (
                    <Digit
                      value={Math.floor(props.count / power) % 10}
                      blank={power > 1 && props.count < power}
                      left={digitLefts[place()]}
                    />
                  );
                }}
              </Each>
            </View>
            <View style={{ position: "absolute", left: 0, top: 0, translate: [wordLeft, 0] }}>
              <Text onLayout={({ bounds }) => word.set(bounds.size.width)} style={{ ...FONT, fontWeight: "500", color: "#7d7d85" }}>
                results
              </Text>
            </View>
            <View
              style={{
                position: "absolute",
                left: -8.5,
                top: 0,
                width: 1,
                height: 22,
                backgroundColor: "#48484d",
                opacity: rule,
                translate: [pill.width, 0],
              }}
            />
            <View accessibilityElementsHidden style={{ position: "absolute", opacity: 0, flexDirection: "row" }}>
              <Each of={[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]}>
                {(figure: () => number) => (
                  <Text
                    onLayout={({ bounds }) => {
                      const next = [...figures()];
                      next[figure()] = bounds.size.width;
                      figures.set(next);
                    }}
                    style={{ ...FONT, fontWeight: "700" }}
                  >
                    {String(figure())}
                  </Text>
                )}
              </Each>
            </View>
          </View>

          <View
            role="toolbar"
            accessibilityLabel="Filters"
            onKeyDown={(e) => {
              if (e.key === "ArrowRight") toggles[focused + 1]?.focus();
              else if (e.key === "ArrowLeft") toggles[focused - 1]?.focus();
            }}
          >
            {/* One toggle per place in the row, not per chip: chips change places, the
                views stay, so the keyboard walks the row as it looks. */}
            <Each of={options.map((_, place) => place)}>
              {(place: () => number) => {
                const name = () => row()[place()];
                const chip = () => chips[options.indexOf(name())];
                const wide = () => (labels()[name()]?.width ?? 0) + 2 * CHIP_PAD;
                const on = () => props.value.includes(name());
                let over: ChipMotion | undefined;
                let pointer = 0;
                const follow = (x: number) => {
                  pointer = x;
                  over?.pointer.set(x);
                };
                const leave = () => {
                  if (over) spring(over.give, 0, relax);
                  over = undefined;
                  spring(pinch, 0, { stiffness: 320, damping: 30 });
                };
                return (
                  <View
                    onFocusIn={() => (focused = place())}
                    onFocusOut={() => (focused = -1)}
                    onMouseEnter={(e) => {
                      over = chip();
                      follow(e.position.x);
                      if (on()) spring(pinch, 1, { stiffness: 320, damping: 30 });
                      else spring(over.give, 2.6, { stiffness: 320, damping: 30 });
                    }}
                    onMouseMove={(e) => follow(e.position.x)}
                    onMouseLeave={leave}
                    style={{ position: "absolute", left: 0, top: BAR / 2 - 22, width: wide(), height: 44, translate: [chip().left, 0] }}
                  >
                    <Toggle
                      ref={(r) => (toggles[place()] = r)}
                      testID={`chip-${name()}`}
                      pressed={on()}
                      accessibilityLabel={name()}
                      onPressDown={() => {
                        if (!over) chip().pointer.set(wide() / 2);
                        spring(chip().give, -5, { stiffness: 900, damping: 46 });
                      }}
                      onPressUp={() => spring(chip().give, 0, relax)}
                      onChange={() => {
                        const pressed = chip();
                        if (!reduceMotion()) {
                          pressed.origin.set(over ? pointer : wide() / 2);
                          pressed.age.set(0);
                          pressed.age.timing(1, { duration: 220, easing: "linear" });
                        }
                        leave();
                        toggle(name());
                      }}
                      class="focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
                      style={{ flex: 1, borderRadius: 22, cursor: "pointer" }}
                    />
                  </View>
                );
              }}
            </Each>
          </View>
        </View>
      </Scroll>
    </View>
  );
}

// The page around it: places to play, filtered by what all of them must have.

const SPORTS = ["Cycling", "Tennis", "Football", "Swimming", "Climbing", "Yoga"];

interface Venue {
  name: string;
  area: string;
  km: string;
  has: string[];
}

const VENUES: Venue[] = [
  ["Alder Yard", "Northgate", "0.4", "CTY"],
  ["Brackwater Lido", "Old Harbour", "0.7", "CSY"],
  ["The Turning Shed", "Mill Lane", "0.9", "CL"],
  ["Fenwick Courts", "Fenwick", "1.1", "TF"],
  ["Quarry Hall", "Stonebank", "1.2", "CTLY"],
  ["Juniper Park", "Eastfield", "1.4", "CTF"],
  ["Halden Baths and Leisure Centre", "Halden Road", "1.6", "S"],
  ["Meridian Sports Ground", "Southmoor", "1.8", "CTFS"],
  ["Larch Street Gym", "Larch Street", "2.0", "CLY"],
  ["Pier Nine", "Old Harbour", "2.1", "CT"],
  ["Copperfield", "Northgate", "2.3", "TFS"],
  ["Orchard Racquet Club", "Orchard Hill", "2.4", "TY"],
  ["Velo Hall", "Mill Lane", "2.6", "CTL"],
  ["Weir Meadow", "Stonebank", "2.9", "CF"],
  ["Tallow Works", "Fenwick", "3.0", "CTFY"],
  ["Greenlaw", "Southmoor", "3.2", "F"],
  ["Beacon Point", "Beacon Point", "3.3", "CTS"],
  ["Saltmarsh", "Eastfield", "3.5", "CS"],
  ["Ridge House", "Orchard Hill", "3.8", "CTY"],
  ["Harrow Fields", "Harrow", "4.1", "TF"],
  ["Lantern Square", "Halden Road", "4.4", "CT"],
  ["Oakhurst", "Oakhurst", "4.6", "CTFSY"],
  ["Station Arches", "Northgate", "4.9", "CL"],
  ["Riverside Commons", "Harrow", "5.2", "TS"],
].map(([name, area, km, has]) => ({
  name,
  area,
  km,
  has: [..."CTFSLY"].flatMap((letter, i) => (has.includes(letter) ? [SPORTS[i]] : [])),
}));

const having = (sports: string[]) => VENUES.filter((venue) => sports.every((sport) => venue.has.includes(sport)));

function App() {
  setColorScheme("light");
  const chosen = signal<string[]>([]);
  const found = computed(() => having(chosen()));
  const column = () => Math.min(windowSize().width, 840);

  const choose = (next: string[]) => {
    if (!reduceMotion()) LayoutAnimation.configureNext({
      duration: 240,
      create: { type: "easeOut", property: "opacity", delay: 60 },
      update: { type: "bezier", bezier: [0.3, 0, 0.2, 1] },
      delete: { type: "easeOut", property: "opacity", duration: 120 },
    });
    chosen.set(next);
    const count = having(next).length;
    announce(`${count} ${count === 1 ? "result" : "results"}`);
  };

  return (
    <View style={{ flex: 1, backgroundColor: PAPER }}>
      <View style={{ paddingTop: windowSize().height > 620 ? 44 : 18, alignItems: "center" }}>
        <Text role="header" style={{ width: column(), paddingHorizontal: 20, fontSize: 26, lineHeight: 34, fontWeight: "700", letterSpacing: -0.5, color: INK }}>
          Places to play
        </Text>
      </View>
      <FilterBar options={SPORTS} value={chosen()} count={found().length} total={VENUES.length} inset={(windowSize().width - column()) / 2 + 20} onChange={choose} />
      <Scroll style={{ flex: 1 }} contentStyle={{ alignItems: "center", paddingBottom: 40 }}>
        <View style={{ width: column(), paddingHorizontal: 20 }}>
          <Each of={found()} key={(venue: Venue) => venue.name}>
            {(venue: () => Venue) => (
              <View style={{ flexDirection: "row", alignItems: "center", gap: 16, minHeight: 64, borderBottomWidth: 1, borderColor: "#e6e6e0" }}>
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={{ numberOfLines: 1, fontSize: 16, lineHeight: 22, fontWeight: "600", color: INK }}>
                    {venue().name}
                  </Text>
                  <Text style={{ numberOfLines: 1, fontSize: 14, lineHeight: 20, color: MUTED }}>
                    {venue().has.join(", ")}
                  </Text>
                </View>
                <View style={{ alignItems: "flex-end", gap: 2 }}>
                  <Text style={{ fontSize: 14, lineHeight: 22, color: INK }}>{venue().km} km</Text>
                  <Text style={{ fontSize: 14, lineHeight: 20, color: MUTED }}>{venue().area}</Text>
                </View>
              </View>
            )}
          </Each>
          <If when={found().length === 0}>
            <View style={{ alignItems: "center", paddingTop: 56, gap: 6 }}>
              <Text style={{ fontSize: 17, lineHeight: 24, fontWeight: "600", color: INK }}>Nowhere has all of these</Text>
              <Text style={{ fontSize: 15, lineHeight: 22, color: MUTED, textAlign: "center" }}>
                {`No place offers ${chosen().slice(0, -1).join(", ")} and ${chosen().at(-1)} together.`}
              </Text>
              <Button
                onPress={() => choose(chosen().slice(0, -1))}
                class="mt-3 h-10 items-center justify-center rounded-full px-4 hover:bg-black/8 active:bg-black/12 focus-visible:outline-2 focus-visible:outline-blue-600"
                style={{ borderWidth: 1.5, borderColor: INK, cursor: "pointer" }}
              >
                <Text style={{ fontSize: 15, fontWeight: "600", color: INK }}>Remove {chosen().at(-1) ?? ""}</Text>
              </Button>
            </View>
          </If>
        </View>
      </Scroll>
    </View>
  );
}

mount(App);
