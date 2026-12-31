// The NSH mark as the assistant, in the brand's own artwork. The mascot of
// the empty state is five layers of `website/design/mark.js` (the arch, two
// eyes, two pupils), the small mark beside a reply is the logo's SVG in two
// (the arch and its bead); at rest each stacks up to the picture on the brand
// page. Only whole layers move, on native values that JS starts.
import { type AnimatedValue, computed, createAnimatedValue, Easing, effect, Image, lifecycle, type Point, reduceMotion, untracked, View, type ViewRef } from "nsh";
import { isDark, motion, terminal } from "../../ui";
import archDark from "./mark/arch-dark.webp";
import archLight from "./mark/arch-light.webp";
import leftDark from "./mark/left-dark.webp";
import leftLight from "./mark/left-light.webp";
import logoArchDark from "./mark/logo-arch-dark.svg";
import logoArchLight from "./mark/logo-arch-light.svg";
import logoBeadDark from "./mark/logo-bead-dark.svg";
import logoBeadLight from "./mark/logo-bead-light.svg";
import progressDark from "./mark/progress-dark.webp";
import progressLight from "./mark/progress-light.webp";
import pupilLeft from "./mark/pupil-left.webp";
import pupilRight from "./mark/pupil-right.webp";
import rightDark from "./mark/right-dark.webp";
import rightLight from "./mark/right-light.webp";

type Look = { x: number; y: number };

/** The mascot's size in points, and the box of the artwork's 128-unit space it shows. */
export const MASCOT = { width: 104, height: 112 };
const BOX = { x: 12, y: 10 };
/** The logo as the mascot is drawn: its side, and where its middle is in the mascot. */
const LOGO = { side: (64 * 34) / 21.4, x: 52, y: 52.4 };
/** Where the arch stands: it leans and squashes from its feet. */
const FEET = "50% 89%";
/** Each eye in the artwork: its ball, the crop of its layers. */
const EYES = {
  left: { x: 53.4, y: 78.5, r: 8.6, ball: [43, 68, 21, 27], pupil: [45, 72, 14, 14] },
  right: { x: 74.2, y: 75.5, r: 9.8, ball: [63, 64, 24, 31], pupil: [65, 69, 16, 14] },
} as const;
/** Where the artwork looks. A pupil goes half a ball's radius for a look of 1 and leaves its ball at 0.64. */
const AHEAD: Look = { x: -0.3, y: 0.1 };
const REACH = 0.56;
/** Towards the message box under it. */
const DOWN: Look = { x: 0, y: REACH };

/** Springs of the body: a landing, and slower moves. */
const LAND = { stiffness: 420, damping: 15 };
const SWAY = { stiffness: 120, damping: 13 };

/** A jump with weight: down first, up and back under gravity, then the landing springs out. */
function hop(lift: AnimatedValue, squash: AnimatedValue, height: number): Promise<unknown> {
  const air = Math.round(150 + Math.sqrt(height) * 62);
  const total = 110 + air;
  void lift.keyframes([{ offset: 0, value: 0 }, { offset: 110 / total, value: 0, easing: Easing.out(Easing.quad) }, { offset: (110 + air / 2) / total, value: -height, easing: Easing.in(Easing.quad) }, { offset: 1, value: 0 }], { duration: total });
  // The landing is part of the same run: a spring takes over where it is lowest and still.
  const all = total + 60;
  return squash
    .keyframes([{ offset: 0, value: 0, easing: Easing.out(Easing.quad) }, { offset: 105 / all, value: -0.05 }, { offset: 170 / all, value: 0.035 }, { offset: (110 + air / 2) / all, value: 0 }, { offset: total / all, value: 0.02, easing: Easing.out(Easing.quad) }, { offset: 1, value: -0.05 }], { duration: all })
    .then(() => squash.spring(0, LAND));
}

/** Timers of a mark that is on screen: none runs while the app is in the background. */
function whileSeen(start: (after: (ms: number, run: () => void) => void) => void) {
  effect(() => {
    if (lifecycle() === "background") return;
    const timers = new Set<number>();
    untracked(() =>
      start((ms, run) => {
        const id = setTimeout(() => {
          timers.delete(id);
          run();
        }, ms);
        timers.add(id);
      }),
    );
    return () => timers.forEach(clearTimeout);
  });
}
const between = (from: number, to: number) => from + Math.random() * (to - from);

export type MascotRef = {
  /** Where the pointer is, in the root view's points; `null` once it left. */
  pointer: (at: Point | null) => void;
  /** Where the user writes; `null` once nothing is written. */
  caret: (at: Point | null) => void;
  /** Flies to the small mark whose middle is `to`, `size` points large, and becomes it: `false` when `home` was called before it got there. */
  become: (to: Point, size: number) => Promise<boolean>;
  /** Back in its place at once, as itself, wherever it was on its way to. */
  home: () => void;
};

/** The mascot: it looks at what the user does, and now and then does something itself. */
export function Mascot(props: { ref: (mascot: MascotRef) => void }) {
  if (terminal) return null;
  const eyes = { left: { x: createAnimatedValue(AHEAD.x), y: createAnimatedValue(AHEAD.y), lid: createAnimatedValue(0) }, right: { x: createAnimatedValue(AHEAD.x), y: createAnimatedValue(AHEAD.y), lid: createAnimatedValue(0) } };
  const lift = createAnimatedValue(0);
  const squash = createAnimatedValue(0);
  const lean = createAnimatedValue(0);
  const flight = { x: createAnimatedValue(0), y: createAnimatedValue(0), size: createAnimatedValue(1), one: createAnimatedValue(0) };
  let view: ViewRef | undefined;

  // --- Looking --------------------------------------------------------------

  /** What it looks at when it does nothing else. */
  let home = AHEAD;
  let center: Point | null = null;
  const place = () => void view?.measure().then((m) => (center = m && { x: m.pagePosition.x + 52, y: m.pagePosition.y + 67 }));
  /** The eye on the side it turns to goes first, the other a hair behind. */
  const look = (to: Look) => {
    for (const side of ["left", "right"] as const) {
      const eye = eyes[side];
      if (reduceMotion()) {
        eye.x.set(to.x);
        eye.y.set(to.y);
        continue;
      }
      const spring = (side === "left") === to.x < 0 ? { stiffness: 420, damping: 38 } : { stiffness: 280, damping: 31 };
      eye.x.spring(to.x, spring);
      eye.y.spring(to.y, spring);
    }
  };
  const toward = (at: Point): Look => {
    if (!center) return DOWN;
    const dx = at.x - center.x;
    const dy = at.y - center.y;
    const far = Math.max(150, Math.hypot(dx, dy));
    return { x: (dx / far) * REACH, y: (dy / far) * REACH };
  };

  // --- Blinking and small moves ---------------------------------------------

  /** The lids come down over the eyes and go up: what they cover keeps its shape. */
  const blink = (times = 1) => {
    if (reduceMotion()) return;
    const frames = [0, { offset: 0.4, value: 1 }, { offset: 0.52, value: 1 }, 0];
    void eyes.left.lid.keyframes(frames, { duration: 180, iterations: times });
    void eyes.right.lid.keyframes(frames, { duration: 180, iterations: times, delay: 14 });
  };

  /** Bumped by whatever the user does: an idle move under way gives way to it. */
  let turn = 0;
  let busy = false;
  let flying = false;
  /** Which flight it is on. */
  let trip = 0;
  let inside = false;
  /** When the user last did something here. */
  let touched = 0;
  const wake = () => {
    turn++;
    touched = Date.now();
    if (!busy) lean.spring(0, SWAY);
  };
  type After = (ms: number, run: () => void) => void;
  const idle = {
    around: (after: After) => {
      look({ x: -REACH, y: 0 });
      after(620, () => look({ x: REACH, y: -0.05 }));
      after(1340, () => look(home));
    },
    box: (after: After) => {
      look(DOWN);
      after(980, () => {
        look(home);
        blink();
      });
    },
    lean: (after: After) => {
      const side = Math.random() < 0.5 ? -1 : 1;
      lean.spring(side * 5, SWAY);
      look({ x: side * 0.3, y: -0.35 });
      after(1300, () => {
        lean.spring(0, SWAY);
        look(home);
      });
    },
    stretch: (after: After) => {
      squash.timing(0.055, { duration: 460, easing: Easing.inOut(Easing.quad) });
      look({ x: 0, y: -0.5 });
      after(760, () => {
        if (!busy) squash.spring(0, { stiffness: 260, damping: 14 });
        look(home);
        blink();
      });
    },
  };
  whileSeen((after) => {
    const blinks = () =>
      after(between(2200, 6200), () => {
        if (!flying) blink(Math.random() < 0.25 ? 2 : 1);
        blinks();
      });
    let last = "";
    const moves = () =>
      after(between(2600, 5400), () => {
        moves();
        if (flying || busy || Date.now() - touched < 1800) return;
        // With less motion it only looks around.
        const names = (reduceMotion() ? ["around", "box"] : ["around", "box", "lean", "stretch"]).filter((n) => n !== last) as (keyof typeof idle)[];
        const name = names[Math.floor(Math.random() * names.length)];
        last = name;
        const mine = turn;
        idle[name]((ms, run) => after(ms, () => mine === turn && !flying && run()));
      });
    blinks();
    moves();
  });

  // --- A press --------------------------------------------------------------

  let presses = 0;
  let pressed = 0;
  /** Pressed again and again it gets dizzy. */
  const dizzy = () => {
    const round = (at: (a: number) => number) => Array.from({ length: 13 }, (_, i) => at((i / 12) * Math.PI * 2) * REACH);
    const timing = { duration: 460, iterations: 3, easing: Easing.linear };
    for (const eye of [eyes.left, eyes.right]) {
      void eye.x.keyframes(round(Math.cos).map((value) => ({ value, easing: Easing.linear })), timing);
      void eye.y.keyframes(round(Math.sin).map((value) => ({ value, easing: Easing.linear })), timing);
    }
    return lean.keyframes([0, 6, -6, 5, -4, 2, 0], { duration: 1500 });
  };
  const press = () => {
    wake();
    if (flying || reduceMotion()) return;
    const now = Date.now();
    presses = now - pressed < 700 ? presses + 1 : 1;
    pressed = now;
    if (busy) return;
    busy = true;
    blink();
    void hop(lift, squash, 16)
      .then(async () => {
        if (presses < 4 || flying) return;
        presses = 0;
        look({ x: REACH, y: 0 });
        await dizzy();
        if (flying) return;
        look(home);
        blink(2);
      })
      .then(() => (busy = false));
  };

  untracked(() => props.ref)({
    // Pointer motion: followed in its own frame, with no easing.
    pointer: (at) => {
      if (flying) return;
      if (!at) {
        inside = false;
        home = AHEAD;
        turn++;
        if (!busy) look(home);
        return;
      }
      // The page may have been laid out anew since.
      if (!inside) place();
      inside = true;
      home = toward(at);
      wake();
      if (busy) return;
      for (const eye of [eyes.left, eyes.right]) {
        eye.x.set(home.x);
        eye.y.set(home.y);
      }
    },
    caret: (at) => {
      if (flying) return;
      home = at ? toward(at) : AHEAD;
      wake();
      if (!busy) look(home);
    },
    home: () => {
      trip++;
      if (!flying) return;
      flying = false;
      busy = false;
      for (const [value, rest] of [[flight.x, 0], [flight.y, 0], [flight.size, 1], [flight.one, 0]] as const) {
        value.stop();
        value.set(rest);
      }
      home = AHEAD;
      look(home);
    },
    become: async (to, size) => {
      const mine = ++trip;
      const m = await view?.measure();
      if (!m || mine !== trip) return false;
      flying = true;
      wake();
      squash.timing(0, { duration: 80 });
      lift.timing(0, { duration: 80 });
      lean.timing(0, { duration: 120 });
      look({ x: -0.4, y: 0.4 });
      const timing = { duration: 380, easing: Easing.bezier(0.4, 0, 0.15, 1) };
      // It sinks a little later than it goes across: an arc, not a line.
      void flight.x.timing(to.x - m.pagePosition.x - LOGO.x, timing);
      void flight.one.timing(1, { duration: 380, easing: Easing.linear });
      void flight.size.timing(size / LOGO.side, timing);
      await flight.y.timing(to.y - m.pagePosition.y - LOGO.y, { duration: 380, easing: Easing.bezier(0.5, 0, 0.2, 1) });
      return mine === trip;
    },
  });

  const eye = (side: "left" | "right") => {
    const { x, y, r, ball, pupil } = EYES[side];
    const v = eyes[side];
    const [left, top, width, height] = ball;
    // Shut, the lid's edge is nearly at the ball's bottom.
    const shut = v.lid.interpolate({ inputRange: [0, 1], outputRange: [0, y - top + r * 0.8] });
    const [px, py, pw, ph] = pupil;
    return (
      <View style={{ position: "absolute", left: left - BOX.x, top: top - BOX.y, width, height, translate: [flight.one.interpolate({ inputRange: [0, 0.5, 0.95], outputRange: [0, 0, 64 - x], extrapolate: "clamp" }), 0] }}>
        <View style={{ width, height, overflow: "hidden", translate: [0, shut] }}>
          <View style={{ width, height, translate: [0, shut.mul(-1)] }}>
            <Image src={side === "left" ? (isDark() ? leftDark : leftLight) : isDark() ? rightDark : rightLight} style={{ width, height }} />
            <Image
              src={side === "left" ? pupilLeft : pupilRight}
              style={{
                position: "absolute",
                left: px - left,
                top: py - top,
                width: pw,
                height: ph,
                translate: [v.x.interpolate({ inputRange: [-1, 1], outputRange: [(-1 - AHEAD.x) * 0.5 * r, (1 - AHEAD.x) * 0.5 * r] }), v.y.interpolate({ inputRange: [-1, 1], outputRange: [(-1 - AHEAD.y) * 0.5 * r, (1 - AHEAD.y) * 0.5 * r] })],
              }}
            />
          </View>
        </View>
      </View>
    );
  };
  return (
    <View ref={view} onLayout={place} onPress={press} focusable={false} accessible={false} testID="mascot" style={{ ...MASCOT, cursor: "default" }}>
      <View style={{ ...MASCOT, translate: [flight.x, flight.y], scale: flight.size, transformOrigin: [LOGO.x, LOGO.y] }}>
        <View style={{ ...MASCOT, transformOrigin: FEET, translate: [0, lift], rotate: lean, scale: [squash.interpolate({ inputRange: [-1, 1], outputRange: [1.5, 0.5] }), squash.interpolate({ inputRange: [-1, 1], outputRange: [0, 2] })] }}>
          <Image src={isDark() ? archDark : archLight} style={{ position: "absolute", left: 0, top: 0, ...MASCOT }} />
          <View style={{ position: "absolute", left: 0, top: 0, ...MASCOT, opacity: flight.one.interpolate({ inputRange: [0, 0.6, 0.95], outputRange: [1, 1, 0], extrapolate: "clamp" }) }}>
            {eye("left")}
            {eye("right")}
          </View>
          <Image src={isDark() ? logoBeadDark : logoBeadLight} style={{ position: "absolute", left: LOGO.x - LOGO.side / 2, top: LOGO.y - LOGO.side / 2, width: LOGO.side, height: LOGO.side, opacity: flight.one.interpolate({ inputRange: [0, 0.6, 0.95], outputRange: [0, 0, 1], extrapolate: "clamp" }) }} />
        </View>
      </View>
    </View>
  );
}

/** What the assistant does in a reply. */
export type Mood = "idle" | "thinking" | "writing" | "error";

/** The logo beside the newest reply: its bead looks about, reads along, and hangs low after an error. */
export function Mark(props: { size: number; mood: Mood; /** The mascot is still on its way here. */ hidden?: boolean; /** Its middle, in the root view's points, each time it is laid out. */ onPlace?: (at: Point) => void }) {
  if (terminal) return null;
  const x = createAnimatedValue(0);
  const y = createAnimatedValue(0);
  const lift = createAnimatedValue(0);
  const squash = createAnimatedValue(0);
  const lean = createAnimatedValue(0);
  let view: ViewRef | undefined;
  /** In the logo's 64 units. */
  const look = (to: Look, spring: { stiffness: number; damping: number } = motion.settle) => {
    if (reduceMotion()) {
      x.set(to.x);
      y.set(to.y);
      return;
    }
    x.spring(to.x, spring);
    y.spring(to.y, spring);
  };

  // By its value: a reply that streams asks for the same mood with every word,
  // and starting over each time would leave the loop no chance to begin.
  const now = computed(() => props.mood);
  let was: Mood = "idle";
  effect(() => {
    const mood = now();
    const before = was;
    was = mood;
    const quiet = reduceMotion();
    lean.spring(mood === "error" && !quiet ? -7 : 0, SWAY);
    if (mood === "thinking" || mood === "writing") {
      const thinking = mood === "thinking";
      if (quiet) return look({ x: -5.5, y: thinking ? -3 : 2 });
      y.spring(thinking ? -3 : 2, motion.settle);
      // From where it is to the start of the loop, then native for good.
      void x.timing(-5.5, { duration: 220, easing: Easing.out(Easing.quad) }).then(({ finished }) => {
        if (!finished || was !== mood) return;
        void x.keyframes(thinking ? [-5.5, { offset: 0.16, value: -5.5 }, { offset: 0.5, value: 5.5 }, { offset: 0.66, value: 5.5 }, -5.5] : [{ offset: 0, value: -5.5, easing: Easing.inOut(Easing.sin) }, { offset: 0.78, value: 5.5 }, { offset: 1, value: -5.5 }], { duration: thinking ? 2400 : 1150, iterations: "infinite" });
      });
    } else if (mood === "error") look({ x: 0, y: 8 }, { stiffness: 260, damping: 15 });
    else {
      look({ x: 0, y: 0 });
      if (before !== "idle" && !quiet) void hop(lift, squash, 6);
    }
  });
  // At rest a glance now and then.
  whileSeen((after) => {
    const glance = () =>
      after(between(4200, 9000), () => {
        glance();
        if (props.mood !== "idle") return;
        look({ x: Math.random() < 0.5 ? -5 : 5, y: Math.random() * 4 - 2 });
        after(between(600, 1100), () => props.mood === "idle" && look({ x: 0, y: 0 }));
      });
    glance();
  });

  const k = props.size / 64;
  const side = { width: props.size, height: props.size };
  const place = () => props.onPlace && void view?.measure().then((m) => m && props.onPlace?.({ x: m.pagePosition.x + props.size / 2, y: m.pagePosition.y + props.size / 2 }));
  return (
    <View ref={view} onLayout={place} accessible={false} testID="mark" style={{ ...side, opacity: props.hidden ? 0 : 1 }}>
      <View style={{ ...side, transformOrigin: "50% 97%", translate: [0, lift], rotate: lean, scale: [squash.interpolate({ inputRange: [-1, 1], outputRange: [1.5, 0.5] }), squash.interpolate({ inputRange: [-1, 1], outputRange: [0, 2] })] }}>
        <Image src={isDark() ? logoArchDark : logoArchLight} style={{ position: "absolute", left: 0, top: 0, ...side }} />
        <Image src={isDark() ? logoBeadDark : logoBeadLight} style={{ position: "absolute", left: 0, top: 0, ...side, translate: [x.mul(k), y.mul(k)] }} />
      </View>
    </View>
  );
}

/** The brand's picture of something under way, where an app is not there yet. */
export function Progress() {
  if (terminal) return null;
  return <Image src={isDark() ? progressDark : progressLight} accessible={false} style={{ ...MASCOT }} />;
}
