// Inspired by Email send that folds into a paper plane by Nils: https://kitesmotion.com/a/email-send-that-folds-into-a-paper-plane-895486
//
// A page for slow letters. Sealing one folds the sheet into a paper plane, its
// colored lining outside, which glides to the person it is for. Undo brings it
// back from wherever it is and unfolds it into the draft.
//
// The page is ordinary views. The letter in the air is one `ShaderEffect` over
// them, which takes no input: its child is the letter's text, and the shader
// folds that sheet along the creases of a real paper dart. `clock`, in seconds,
// runs the film, forwards and backwards.
//
// What to take: `Desk` takes the people, the papers and a first draft. LETTER
// is the fold and the flight, for any sheet of the same proportions.
import {
  Canvas,
  createAnimatedValue,
  createMotion,
  Easing,
  mount,
  reduceMotion,
  Scroll,
  setColorScheme,
  ShaderEffect,
  signal,
  Text,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button, Input } from "nsh/base";

const INK = "#2b2d2c";
const SOFT = "#5d625f";
const DESK = "#dfe2dc";
const FOCUS = "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#2b2d2c]";
const SERIF = "Georgia, 'Times New Roman', serif";

type Person = { name: string; initials: string; place: string; day: string };
type Stationery = { name: string; paper: string; lining: string };

const PEOPLE: Person[] = [
  { name: "June", initials: "J", place: "Lisbon", day: "Thursday" },
  { name: "Anselm", initials: "A", place: "Tromsø", day: "Monday" },
  { name: "Grandma Ode", initials: "GO", place: "Ghent", day: "Wednesday" },
  { name: "Ravi", initials: "R", place: "Pune", day: "Friday" },
];
/** The paper, and the color inside the fold. */
const PAPERS: Stationery[] = [
  { name: "Cream with blue", paper: "#fbf7ec", lining: "#4c6a8f" },
  { name: "White with clay", paper: "#fbfaf7", lining: "#bd6b4e" },
  { name: "Shell with green", paper: "#f8efe8", lining: "#4f7765" },
];
const FIRST =
  "The fig tree survived the winter. I had given up on it in February and was rude to it every morning, and now it has eleven leaves.\n\nThe kitchen is still yellow. You were right about the yellow.\n\nCome in May if you can. I will keep the window side for you, and there will be figs, or at least a tree with opinions.\n\nYours, M.";

const rgb = (hex: string) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);

/** A smooth curve through points of [time, value], sampled for `interpolate`. */
function through(points: [number, number][]) {
  const inputRange: number[] = [];
  const outputRange: number[] = [];
  const slope = (i: number) => {
    if (i === 0 || i === points.length - 1) return 0;
    const before = (points[i][1] - points[i - 1][1]) / (points[i][0] - points[i - 1][0]);
    const after = (points[i + 1][1] - points[i][1]) / (points[i + 1][0] - points[i][0]);
    return before * after <= 0 ? 0 : (2 * before * after) / (before + after);
  };
  for (let i = 0; i < points.length - 1; i++) {
    const [[t0, v0], [t1, v1]] = [points[i], points[i + 1]];
    const [m0, m1] = [slope(i) * (t1 - t0), slope(i + 1) * (t1 - t0)];
    for (let k = 0; k < 6; k++) {
      const u = k / 6;
      inputRange.push(t0 + (t1 - t0) * u);
      outputRange.push(v0 + m0 * u + (3 * (v1 - v0) - 2 * m0 - m1) * u * u + (2 * (v0 - v1) + m0 + m1) * u * u * u);
    }
  }
  const [t, v] = points[points.length - 1];
  return { inputRange: [...inputRange, t], outputRange: [...outputRange, v] };
}

/** A crease folded shut, starting at `t`. */
const folded = (t: number): [number, number][] => [
  [0, 0],
  [t, 0],
  [t + 0.1, 0.35],
  [t + 0.2, 1.25],
  [t + 0.29, 2.3],
  [t + 0.38, 2.9],
  [t + 0.5, Math.PI],
  [END, Math.PI],
];

const END = 2.7;
/** The letter has left the desk: its place is free again. */
const LEFT = 2.2;

const FILM: Record<string, [number, number][]> = {
  // Both corners, then both sides, the right hand a little behind the left.
  fold_a: folded(0.12),
  fold_b: folded(0.2),
  fold_c: folded(0.58),
  fold_d: folded(0.66),
  half: [[0, 0], [1.02, 0], [1.2, 0.5], [1.4, 1.22], [1.55, 1.42], [END, 1.42]],
  wing: [[0, 0], [1.2, 0], [1.4, -0.45], [1.62, -1.2], [1.75, -1.26], [END, -1.26]],
  // It settles back like a hand about to throw, then goes.
  pitch: [[0, 0], [1.05, 0], [1.4, 0.32], [1.7, 0.5], [2, 0.86], [2.4, 0.95], [END, 0.8]],
  bank: [[0, 0], [1.1, 0], [1.5, 0.3], [1.78, 0.42], [2.05, -0.38], [2.4, -0.3], [END, 0]],
  heading: [[0, 0], [1.1, 0], [1.5, -0.16], [1.75, -0.34], [2.05, 0.14], [2.3, 0.05], [END, 0]],
  // From the throw on, its nose points where it goes.
  aimed: [[0, 0], [1.72, 0], [2.15, 1], [END, 1]],
  size: [[0, 1], [0.3, 1.02], [1, 1.02], [1.5, 0.74], [1.78, 0.66], [2.1, 0.42], [2.45, 0.16], [END, 0.05]],
  go: [[0, 0], [1.1, 0], [1.6, -0.05], [1.78, -0.05], [2.05, 0.3], [2.4, 0.82], [END, 1]],
  sway: [[0, 0], [1.1, 0], [1.75, -46], [2.1, -30], [2.45, -4], [END, 0]],
  fade: [[0, 1], [2.56, 1], [END, 0]],
  shade: [[0, 0.5], [0.15, 1], [1.1, 0.9], [1.6, 0], [END, 0]],
  lift: [[0, 6], [0.25, 34], [1, 34], [END, 34]],
};

const LETTER = /* wgsl */ `
struct Uniforms {
  unit: f32, origin: vec2f, goal: vec2f, sheet: vec2f, seen: f32, paper: vec3f, lining: vec3f,
  fold_a: f32, fold_b: f32, fold_c: f32, fold_d: f32, half: f32, wing: f32,
  pitch: f32, bank: f32, heading: f32, size: f32, go: f32, sway: f32, shade: f32, lift: f32, aim: f32, aimed: f32, fade: f32,
}

/** The sheet, 370 wide in units of its own, with its top edge's middle at 0. */
const SIZE = vec2f(370.0, 523.2);
const PIVOT = vec3f(0.0, 300.0, 0.0);
const EYE = vec3f(0.0, 0.0, 1500.0);
/** Half the depth of the plane's keel. */
const KEEL = 34.0;
const LIGHT = vec3f(-0.42, -0.50, 0.757);
const LAMP = vec3f(-0.24, -0.50, 0.83);
/** The creases run from the middle of the top edge at 22.5 and 45 degrees; these point across them. */
const CREASE_B = vec2f(0.92388, -0.38268);
const CREASE_A = vec2f(0.70711, -0.70711);

struct Ray { o: vec3f, d: vec3f }
struct Hit { t: f32, at: vec2f, normal: vec3f, a: f32, front: bool, across: f32, side: f32, ink: f32 }

fn turn(v: vec3f, n: vec2f, c: f32, s: f32) -> vec3f {
  let along = dot(v.xy, n);
  let to = along * c + v.z * s;
  return vec3f(v.xy + (to - along) * n, v.z * c - along * s);
}
/** The ray as the sheet saw it before the part past a crease was lifted by an angle (its cosine and sine). */
fn unfold(r: Ray, n: vec2f, by: f32, cs: vec2f) -> Ray {
  let shift = vec3f(n * by, 0.0);
  return Ray(turn(r.o - shift, n, cs.x, cs.y) + shift, turn(r.d, n, cs.x, cs.y));
}
fn both(a: f32) -> vec2f { return vec2f(cos(a), sin(a)); }

struct Place { creases: vec3f, edge: f32, across: f32 }
/** Where a point lies in the part between two creases, on one side of the wing's crease: how far it is inside each of
  its creases and inside the sheet's own edge, and how far from the middle once all is folded. */
fn locate(p: vec2f, part: i32, wing: bool) -> Place {
  let low = f32(part) * 0.392699;
  var across = p.x;
  if (part == 1) { across = 0.70711 * (p.y - p.x); }
  if (part == 2) { across = 0.70711 * (p.x - p.y); }
  if (part == 3) { across = p.y; }
  return Place(
    vec3f(p.x * cos(low) - p.y * sin(low), p.y * sin(low + 0.392699) - p.x * cos(low + 0.392699), select(KEEL - across, across - KEEL, wing)),
    min(min(SIZE.x * 0.5 - p.x, SIZE.y - p.y), p.y),
    across,
  );
}

/** Where the light that reaches a point crosses the folded sheet: 1 is in full shadow. */
fn shadow(from_point: vec3f, back: mat3x3f, place: vec3f, soft: f32) -> f32 {
  var dark = 0.0;
  let r = Ray((from_point - place) * back + PIVOT, LAMP * back);
  for (var h = 0; h < 2; h++) {
    let flip = vec3f(select(1.0, -1.0, h == 1), 1.0, 1.0);
    let a = select(uniforms.fold_b, uniforms.fold_a, h == 1);
    let b = select(uniforms.fold_d, uniforms.fold_c, h == 1);
    let body = unfold(Ray(r.o * flip, r.d * flip), vec2f(1.0, 0.0), 0.0, both(uniforms.half));
    for (var w = 0; w < 2; w++) {
      var base = body;
      if (w == 1) { base = unfold(body, vec2f(1.0, 0.0), KEEL, both(uniforms.wing)); }
      let over_b = unfold(base, CREASE_B, 0.0, both(b));
      for (var part = 0; part < 4; part++) {
        var q = base;
        if (part == 1) { q = over_b; }
        if (part == 2) { q = unfold(over_b, CREASE_A, 0.0, both(a)); }
        if (part == 3) { q = unfold(base, CREASE_A, 0.0, both(a)); }
        let t = -q.o.z / select(q.d.z, 0.0001, abs(q.d.z) < 0.0001);
        if (t < 2.5) { continue; }
        let p = q.o.xy + q.d.xy * t;
        let blur = 1.0 + soft * t;
        let at = locate(p, part, w == 1);
        // Two parts that meet at a crease add up to one there, so the crease casts nothing of its own.
        let joined = smoothstep(vec3f(-blur), vec3f(blur), at.creases);
        dark += joined.x * joined.y * joined.z * smoothstep(-blur, blur, at.edge) * smoothstep(2.5, 9.0, t);
      }
    }
  }
  return min(dark, 1.0);
}

/** 1 for a sheet lying flat. */
fn light(normal: vec3f) -> f32 { return clamp(1.0 + (dot(normal, LIGHT) - 0.757) * 0.55, 0.76, 1.03); }

fn colored(h: Hit, eye: vec3f, dir: vec3f, turned: mat3x3f, place: vec3f) -> vec3f {
  var tone = light(h.normal);
  // The middle crease is round, not sharp.
  tone = mix(tone, 0.86, 0.6 * smoothstep(0.0, 0.5, uniforms.half) * exp(-pow(h.across / 9.0, 2.0)));
  var color = uniforms.lining;
  if (h.front) {
    let uv = vec2f(h.at.x * h.side + SIZE.x * 0.5, h.at.y) / SIZE;
    let text = sample_content(clamp(uv, vec2f(0.001), vec2f(0.999)) * uniforms.sheet / nsh.size);
    color = uniforms.paper * (1.0 - text.a * (1.0 - text.rgb) * h.ink);
  }
  return color * tone * (1.0 - 0.16 * shadow(eye + dir * h.t, turned, place, 0.075));
}

fn shade(uv: vec2f) -> vec4f {
  if (uniforms.seen < 0.5) { return vec4f(0.0); }
  // Where the letter is: from its place on the desk to the person, along a curve.
  let unit = uniforms.unit * uniforms.size;
  let center = mix(uniforms.origin, uniforms.goal, uniforms.go) + vec2f(uniforms.sway * uniforms.unit, 0.0);
  let q = (uv * nsh.size - center) / unit;
  let px = 1.0 / (unit * nsh.scale);
  let place = vec3f(0.0, 0.0, uniforms.lift);
  if (length(q) > 440.0) { return vec4f(0.0); }

  let cx = cos(uniforms.pitch); let sx = sin(uniforms.pitch);
  let cy = cos(uniforms.bank); let sy = sin(uniforms.bank);
  let cz = cos(uniforms.heading + uniforms.aim * uniforms.aimed); let sz = sin(uniforms.heading + uniforms.aim * uniforms.aimed);
  let turned = mat3x3f(1.0, 0.0, 0.0, 0.0, cx, sx, 0.0, -sx, cx) * mat3x3f(cz, sz, 0.0, -sz, cz, 0.0, 0.0, 0.0, 1.0)
    * mat3x3f(cy, 0.0, -sy, 0.0, 1.0, 0.0, sy, 0.0, cy);

  let dir = (vec3f(q, 0.0) - EYE) / EYE.z;
  let r = Ray((EYE - place) * turned + PIVOT, dir * turned);
  // The two nearest surfaces: the second one shows along the first one's edge.
  var one = Hit(1e9, vec2f(0.0), vec3f(0.0), 0.0, true, 0.0, 1.0, 0.0);
  var two = one;
  for (var h = 0; h < 2; h++) {
    let side = select(1.0, -1.0, h == 1);
    let flip = vec3f(side, 1.0, 1.0);
    let a = select(uniforms.fold_b, uniforms.fold_a, h == 1);
    let b = select(uniforms.fold_d, uniforms.fold_c, h == 1);
    let done = vec2f(0.5 - 0.5 * cos(a), 0.5 - 0.5 * cos(b)) * 0.45;
    let body = unfold(Ray(r.o * flip, r.d * flip), vec2f(1.0, 0.0), 0.0, both(uniforms.half));
    for (var w = 0; w < 2; w++) {
      var base = body;
      if (w == 1) { base = unfold(body, vec2f(1.0, 0.0), KEEL, both(uniforms.wing)); }
      let over_b = unfold(base, CREASE_B, 0.0, both(b));
      for (var part = 0; part < 4; part++) {
        var f = base;
        // Each layer lies a little above the one it was folded onto.
        var level = 0.0;
        if (part == 1) { f = over_b; level = -3.0 * done.y; }
        if (part == 2) { f = unfold(over_b, CREASE_A, 0.0, both(a)); level = mix(-done.x, 0.9, done.y / 0.45); }
        if (part == 3) { f = unfold(base, CREASE_A, 0.0, both(a)); level = -done.x; }
        let t = (level - f.o.z) / select(f.d.z, 0.0001, abs(f.d.z) < 0.0001);
        if (t <= 0.0 || t >= two.t) { continue; }
        let p = f.o.xy + f.d.xy * t;
        let at = locate(p, part, w == 1);
        let d = min(at.edge, min(at.creases.x, min(at.creases.y, at.creases.z)));
        // A little wider than it is, so that two parts meet without a gap.
        let cover = clamp(d * max(abs(f.d.z) / length(f.d), 0.12) / px + 1.4, 0.0, 1.0);
        if (cover <= 0.0) { continue; }
        // The face's direction, folded back out to the room.
        var n = vec3f(0.0, 0.0, 1.0);
        if (part >= 2) { n = turn(n, CREASE_A, cos(a), -sin(a)); }
        if (part == 1 || part == 2) { n = turn(n, CREASE_B, cos(b), -sin(b)); }
        if (w == 1) { n = turn(n, vec2f(1.0, 0.0), cos(uniforms.wing), -sin(uniforms.wing)); }
        n = turned * (turn(n, vec2f(1.0, 0.0), cos(uniforms.half), -sin(uniforms.half)) * flip);
        let front = f.d.z < 0.0;
        // What is printed inside a finished fold is out of sight.
        let ink = 1.0 - smoothstep(0.444, 0.4495, select(done.y, done.x, part >= 2));
        let hit = Hit(t, p, select(-n, n, front), cover, front, at.across, side, ink);
        if (t < one.t) { two = one; one = hit; } else { two = hit; }
      }
    }
  }

  var c = vec4f(0.0);
  if (one.a < 1.0 && uniforms.shade > 0.0) {
    // The shadow on the page.
    let t = EYE.z;
    let page = EYE + dir * t;
    c = vec4f(vec3f(0.0), 0.16 * uniforms.shade * shadow(page, turned, place, 0.10));
  }
  if (one.a < 1.0 && two.a > 0.0) {
    c = vec4f(colored(two, EYE, dir, turned, place) * two.a, two.a) + c * (1.0 - two.a);
  }
  if (one.a > 0.0) {
    c = vec4f(colored(one, EYE, dir, turned, place) * one.a, one.a) + c * (1.0 - one.a);
  }
  return vec4f(c.rgb / max(c.a, 0.0001), c.a * uniforms.fade);
}`;

function Glyph(props: { name: "plane" | "undo"; tint: string }) {
  return (
    <Canvas
      style={{ width: 16, height: 16, pointerEvents: "none" }}
      draw={(cx) => {
        cx.strokeStyle = props.tint;
        cx.lineWidth = 1.4;
        cx.lineCap = "round";
        cx.lineJoin = "round";
        cx.beginPath();
        if (props.name === "plane") {
          cx.moveTo(8, 1.6);
          cx.lineTo(14, 13.6);
          cx.lineTo(8, 11);
          cx.lineTo(2, 13.6);
          cx.closePath();
          cx.moveTo(8, 1.6);
          cx.lineTo(8, 11);
        } else {
          cx.moveTo(5.4, 2.8);
          cx.lineTo(2.2, 6);
          cx.lineTo(5.4, 9.2);
          cx.moveTo(2.2, 6);
          cx.lineTo(10, 6);
          cx.bezierCurveTo(14.8, 6, 14.8, 13, 10, 13);
          cx.lineTo(7.4, 13);
        }
        cx.stroke();
      }}
    />
  );
}

function PillButton(props: {
  label: string;
  icon?: "plane" | "undo";
  strong?: boolean;
  disabled?: boolean;
  testID?: string;
  onPress: () => void;
}) {
  return (
    <Button
      testID={props.testID}
      disabled={props.disabled}
      onPress={props.onPress}
      class={FOCUS}
      hoverStyle={{ backgroundColor: props.strong ? "#3b3e3c" : "#c4cac1" }}
      activeStyle={{ scale: 0.97 }}
      style={{
        height: 44,
        borderRadius: 22,
        flexDirection: "row",
        alignItems: "center",
        gap: 9,
        paddingLeft: 18,
        paddingRight: 20,
        backgroundColor: props.strong ? INK : "#cfd4cc",
        opacity: props.disabled ? 0.45 : 1,
      }}
    >
      {props.icon ? <Glyph name={props.icon} tint={props.strong ? "#ffffff" : INK} /> : null}
      <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "600", color: props.strong ? "#ffffff" : INK }}>{props.label}</Text>
    </Button>
  );
}

/** What the desk says once the letter is gone. */
function Away(props: { name: string; place: string; day: string; onAnother: () => void }) {
  const shown = createMotion({ enter: "fadeIn", duration: 220 });
  return (
    <View
      style={{
        ...shown.style,
        position: "absolute",
        left: 0,
        right: 0,
        top: 0,
        bottom: 0,
        alignItems: "center",
        justifyContent: "center",
        gap: 10,
      }}
    >
      <Text
        accessibilityLiveRegion="polite"
        style={{ fontFamily: SERIF, fontSize: 25, lineHeight: 34, textAlign: "center", color: INK }}
      >{`On its way to ${props.name}`}</Text>
      <Text
        style={{ fontSize: 15, lineHeight: 22, textAlign: "center", color: SOFT }}
      >{`It lands in ${props.place} on ${props.day}.`}</Text>
      <View style={{ marginTop: 14 }}>
        <PillButton testID="another" label="New letter" onPress={props.onAnother} />
      </View>
    </View>
  );
}

const TEXT = { fontFamily: SERIF, fontSize: 16, lineHeight: 26, color: INK } as const;

/** What is written on a sheet. The desk and the letter in the air set it alike, so nothing moves when one becomes the other. */
function Greeting(props: { name: string }) {
  return (
    <Text
      style={{ ...TEXT, height: 58, paddingTop: 32, paddingLeft: 32, paddingRight: 32, numberOfLines: 1 }}
    >{`Dear ${props.name},`}</Text>
  );
}

/** The desk: a letter to one of `people`, on one of `papers`. */
function Desk(props: { people: Person[]; papers: Stationery[]; draft: string }) {
  const { people, papers } = props;
  const sheet = () => {
    const width = Math.max(240, Math.min(430, windowSize().width - 32, (windowSize().height - 232) / 1.414));
    return { width, height: width * 1.414 };
  };
  const person = signal(0);
  const stationery = signal(0);
  const text = signal(props.draft);
  /** The letter lies on the desk, is in the air, or has left. */
  const stage = signal<"desk" | "air" | "away">("desk");
  const flight = signal<{ to: number; origin: [number, number]; goal: [number, number] } | undefined>(undefined);
  const clock = createAnimatedValue(0);
  const bump = createAnimatedValue(1);
  const film = Object.fromEntries(Object.entries(FILM).map(([name, points]) => [name, clock.interpolate(through(points))]));
  /** Counts the plays: one that was turned around must not finish the letter. */
  let play = 0;
  let sealed = 0;
  let desk!: ViewRef;
  const faces: ViewRef[] = [];

  const seal = async () => {
    if (stage() !== "desk" || !text().trim()) return;
    sealed = Date.now();
    if (reduceMotion()) {
      flight.set(undefined);
      stage.set("away");
      return;
    }
    const to = person();
    const [from, face] = await Promise.all([desk.measure(), faces[to].measure()]);
    if (!from || !face || stage() !== "desk") return;
    const mine = ++play;
    clock.set(0);
    flight.set({
      to,
      // The middle the sheet turns about.
      origin: [from.pagePosition.x + from.bounds.size.width / 2, from.pagePosition.y + (from.bounds.size.width * 300) / 370],
      goal: [face.pagePosition.x + face.bounds.size.width / 2, face.pagePosition.y + face.bounds.size.height / 2],
    });
    stage.set("air");
    if (!(await clock.timing(LEFT, { duration: LEFT * 1000, easing: Easing.linear })).finished || mine !== play) return;
    stage.set("away");
    if (!(await clock.timing(END, { duration: (END - LEFT) * 1000, easing: Easing.linear })).finished || mine !== play) return;
    bump.set(1.07);
    bump.spring(1, { stiffness: 320, damping: 22 });
  };

  /** Brings the letter back from wherever it is. */
  const undo = async () => {
    // The second half of a double click is not a change of mind.
    if (Date.now() - sealed < 350) return;
    const mine = ++play;
    if (!flight()) {
      stage.set("desk");
      return;
    }
    stage.set("air");
    const from = await clock.getValue();
    const back = await clock.timing(0, { duration: 250 + from * 260, easing: Easing.out(Easing.quad) });
    if (!back.finished || mine !== play) return;
    stage.set("desk");
    flight.set(undefined);
  };

  const another = () => {
    play++;
    flight.set(undefined);
    text.set("");
    stage.set("desk");
  };

  const chosen = () => papers[stationery()];
  /** The direction to the person, from straight up. */
  const aim = () => {
    const at = flight();
    return at ? Math.atan2(at.goal[0] - at.origin[0], at.origin[1] - at.goal[1]) : 0;
  };
  const flying = () => flight() !== undefined && stage() !== "desk";

  return (
    // The letter in the air lies over the whole window, so it stays outside of what scrolls.
    <View style={{ flex: 1, backgroundColor: DESK }}>
      <Scroll style={{ flex: 1 }} contentStyle={{ flexGrow: 1, alignItems: "center", justifyContent: "center", paddingVertical: 8 }}>
        <View role="radiogroup" accessibilityLabel="Who the letter is for" style={{ flexDirection: "row", gap: 6, height: 92 }}>
          <Each of={people}>
            {(who, index) => (
              <Button
                role="radio"
                aria-checked={person() === index()}
                accessibilityLabel={`${who().name}, ${who().place}`}
                disabled={stage() !== "desk"}
                onPress={() => person.set(index())}
                class={FOCUS}
                style={{ width: 78, height: 84, borderRadius: 14, alignItems: "center", paddingTop: 6, gap: 6 }}
              >
                <View
                  ref={(view: ViewRef) => (faces[index()] = view)}
                  style={{
                    width: 46,
                    height: 46,
                    borderRadius: 23,
                    alignItems: "center",
                    justifyContent: "center",
                    backgroundColor: person() === index() ? chosen().lining : "#cbd0c8",
                    transform: [{ scale: person() === index() ? bump : 1 }],
                    transitionProperty: "backgroundColor",
                    transitionDuration: 160,
                  }}
                >
                  <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "600", color: person() === index() ? "#ffffff" : INK }}>
                    {who().initials}
                  </Text>
                </View>
                <Text
                  style={{
                    fontSize: 12.5,
                    lineHeight: 16,
                    numberOfLines: 1,
                    fontWeight: person() === index() ? "600" : "400",
                    color: person() === index() ? INK : SOFT,
                  }}
                >
                  {who().name.replace("Grandma ", "")}
                </Text>
              </Button>
            )}
          </Each>
        </View>

        <View style={{ width: sheet().width, height: sheet().height, marginTop: 14 }}>
          <View
            ref={desk}
            accessibilityElementsHidden={stage() !== "desk"}
            importantForAccessibility={stage() === "desk" ? "auto" : "no-hide-descendants"}
            style={{
              width: sheet().width,
              height: sheet().height,
              opacity: stage() === "desk" ? 1 : 0,
              pointerEvents: stage() === "desk" ? "auto" : "none",
              backgroundColor: chosen().paper,
              boxShadow: "0 1px 2px rgba(50,56,50,0.10), 3px 10px 22px rgba(50,56,50,0.13)",
            }}
          >
            <Greeting name={people[person()].name} />
            <Input
              multiline
              readonly={stage() !== "desk"}
              accessibilityLabel={`Your letter to ${people[person()].name}`}
              placeholder="What happened since the last one?"
              maxLength={460}
              value={text()}
              onChange={({ value }) => text.set(value)}
              style={{
                ...TEXT,
                flex: 1,
                placeholderColor: SOFT,
                caretColor: chosen().lining,
                paddingTop: 12,
                paddingBottom: 24,
                paddingLeft: 32,
                paddingRight: 32,
              }}
            />
          </View>
          <If when={stage() === "away"}>
            <Away {...PEOPLE[person()]} onAnother={another} />
          </If>
        </View>

        <View
          style={{
            width: sheet().width,
            height: 44,
            marginTop: 20,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
          }}
        >
          <If when={stage() === "desk"}>
            <View role="radiogroup" accessibilityLabel="Paper" style={{ flexDirection: "row", gap: 2, marginLeft: -6 }}>
              <Each of={papers}>
                {(sort, index) => (
                  <Button
                    role="radio"
                    aria-checked={stationery() === index()}
                    accessibilityLabel={sort().name}
                    onPress={() => stationery.set(index())}
                    class={FOCUS}
                    activeStyle={{ scale: 0.97 }}
                    style={{ width: 44, height: 44, borderRadius: 12, alignItems: "center", justifyContent: "center" }}
                  >
                    <View
                      style={{
                        width: 32,
                        height: 32,
                        borderRadius: 9,
                        borderWidth: 2,
                        borderColor: stationery() === index() ? INK : "transparent",
                        alignItems: "center",
                        justifyContent: "center",
                      }}
                    >
                      <Canvas
                        style={{ width: 22, height: 22, borderRadius: 4, overflow: "hidden", pointerEvents: "none" }}
                        draw={(cx) => {
                          cx.fillStyle = sort().paper;
                          cx.fillRect(0, 0, 22, 22);
                          cx.fillStyle = sort().lining;
                          cx.beginPath();
                          cx.moveTo(22, 0);
                          cx.lineTo(22, 22);
                          cx.lineTo(0, 22);
                          cx.fill();
                        }}
                      />
                    </View>
                  </Button>
                )}
              </Each>
            </View>
          </If>
          <View style={{ flex: 1 }} />
          {/* One button in one place: what sent the letter also brings it back, and keeps the focus. */}
          <PillButton
            testID="send"
            label={stage() === "desk" ? "Send" : "Undo"}
            icon={stage() === "desk" ? "plane" : "undo"}
            strong={stage() === "desk"}
            disabled={stage() === "desk" && !text().trim()}
            onPress={() => (stage() === "desk" ? seal() : undo())}
          />
        </View>
      </Scroll>

      <ShaderEffect
        source={LETTER}
        uniforms={{
          ...film,
          seen: flying() ? 1 : 0,
          unit: sheet().width / 370,
          origin: flight()?.origin ?? [0, 0],
          goal: flight()?.goal ?? [0, 0],
          aim: aim(),
          sheet: [sheet().width, sheet().height],
          paper: rgb(chosen().paper),
          lining: rgb(chosen().lining),
        }}
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, pointerEvents: "none" }}
      >
        <View style={{ position: "absolute", left: 0, top: 0, width: sheet().width, height: sheet().height, overflow: "hidden" }}>
          <Greeting name={people[person()].name} />
          <Text style={{ ...TEXT, paddingTop: 12, paddingLeft: 32, paddingRight: 32 }}>{text()}</Text>
        </View>
      </ShaderEffect>
    </View>
  );
}

function App() {
  setColorScheme("light");
  return <Desk people={PEOPLE} papers={PAPERS} draft={FIRST} />;
}

mount(App);
