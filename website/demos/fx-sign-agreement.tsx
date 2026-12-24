// Inspired by Digital signature by keshav: https://www.inspora.design/posts/digital-signature
//
// Sign a lease on its own signature line. The pad is where the finger writes,
// and the ink appears on the document's line at the same moment, so nobody
// signs a box away from the paper. The pen can also write a saved signature,
// which is the way to sign with a keyboard.
//
// What to take: `SignaturePad` with `drawInk` and `penPoint` is the pen,
// `createSigning` the state. Sending is simulated: `send` is the only part to
// replace.
import {
  Canvas,
  type CanvasRenderingContext2D,
  cleanup,
  createAnimatedValue,
  effect,
  type GestureResponderEvent,
  mount,
  reduceMotion,
  Scroll,
  setColorScheme,
  signal,
  Text,
  type TextStyle,
  View,
  type ViewRef,
  type ViewStyle,
  windowSize,
} from "nsh";
import { Button, Dialog } from "nsh/base";

// ---------------------------------------------------------------------------
// Signatures

/** A point of the pen, in the pad's own units, and how wide the line is there. */
type Ink = { x: number; y: number; w: number };
type Stroke = Ink[];

/** The pad's units. Every place that shows a signature has these proportions. */
const PAD = { width: 340, height: 150, line: 112 };

/** A stroke as short pieces of a smooth curve, each with its own width. */
function drawInk(cx: CanvasRenderingContext2D, strokes: Stroke[], scale: number, color: string) {
  cx.save();
  cx.scale(scale, scale);
  cx.strokeStyle = cx.fillStyle = color;
  cx.lineCap = "round";
  cx.lineJoin = "round";
  for (const s of strokes) {
    if (s.length < 3) {
      cx.beginPath();
      cx.arc(s[0].x, s[0].y, s[0].w * 0.6, 0, Math.PI * 2);
      cx.fill();
      continue;
    }
    let from = s[0];
    for (let i = 1; i < s.length; i++) {
      const p = s[i], next = s[i + 1];
      const to = next ? { x: (p.x + next.x) / 2, y: (p.y + next.y) / 2 } : p;
      cx.lineWidth = p.w;
      cx.beginPath();
      cx.moveTo(from.x, from.y);
      cx.quadraticCurveTo(p.x, p.y, to.x, to.y);
      cx.stroke();
      from = { ...to, w: p.w };
    }
  }
  cx.restore();
}

/** The next point of a stroke: a fast pen leaves a thinner line. */
function penPoint(last: Ink | undefined, x: number, y: number, ms: number): Ink {
  if (!last) return { x, y, w: 2.8 };
  const speed = Math.hypot(x - last.x, y - last.y) / Math.max(ms, 1);
  const w = 3.5 - 2.1 * Math.min(speed / 1.4, 1);
  return { x, y, w: last.w + (w - last.w) * 0.3 };
}

/** A smooth stroke through a few points, as a hand would write it. */
function written(through: [number, number][]): Stroke {
  const stroke: Stroke = [];
  const at = (i: number) => through[Math.min(Math.max(i, 0), through.length - 1)];
  for (let i = 0; i < through.length - 1; i++) {
    const [a, b, c, d] = [at(i - 1), at(i), at(i + 1), at(i + 2)];
    const steps = Math.max(3, Math.round(Math.hypot(c[0] - b[0], c[1] - b[1]) / 4));
    for (let n = 0; n < steps; n++) {
      const t = n / steps;
      const on = (k: 0 | 1) =>
        0.5 *
        (2 * b[k] + (c[k] - a[k]) * t + (2 * a[k] - 5 * b[k] + 4 * c[k] - d[k]) * t * t + (3 * b[k] - a[k] - 3 * c[k] + d[k]) * t * t * t);
      const x = on(0),
        y = on(1),
        last = stroke[stroke.length - 1];
      // Down strokes press harder.
      const w = last ? 2.1 + 1.3 * Math.max(0, (y - last.y) / Math.max(Math.hypot(x - last.x, y - last.y), 0.01)) : 2;
      stroke.push({ x, y, w: last ? last.w + (w - last.w) * 0.35 : w });
    }
  }
  return stroke;
}

const SAVED: Stroke[] = [
  written([
    [46, 112],
    [52, 84],
    [64, 44],
    [70, 40],
    [70, 66],
    [71, 104],
    [78, 84],
    [92, 44],
    [98, 42],
    [97, 72],
    [99, 106],
    [106, 106],
    [114, 92],
    [124, 84],
    [129, 88],
    [120, 92],
    [115, 104],
    [122, 109],
    [131, 98],
    [133, 88],
    [133, 104],
    [139, 107],
    [147, 90],
    [152, 86],
    [155, 91],
    [163, 88],
    [161, 103],
    [168, 107],
    [177, 95],
    [187, 85],
    [180, 90],
    [177, 104],
    [185, 108],
    [195, 92],
    [196, 88],
    [197, 105],
    [207, 104],
    [222, 92],
  ]),
  written([
    [220, 46],
    [226, 60],
    [234, 104],
    [238, 108],
    [246, 76],
    [260, 42],
    [262, 40],
    [250, 92],
    [258, 98],
    [266, 90],
    [262, 103],
    [270, 106],
    [280, 92],
    [279, 104],
    [290, 104],
    [312, 92],
  ]),
];
const COUNTERPARTY: Stroke[] = [
  written([
    [62, 58],
    [84, 42],
    [112, 40],
    [98, 48],
    [90, 84],
    [78, 116],
    [58, 122],
    [50, 108],
    [70, 94],
    [104, 88],
    [118, 84],
    [108, 90],
    [104, 104],
    [112, 108],
    [122, 92],
    [124, 104],
    [134, 90],
    [140, 94],
    [138, 106],
    [150, 92],
    [160, 60],
    [164, 44],
    [156, 72],
    [152, 106],
    [164, 92],
    [174, 92],
    [172, 107],
    [184, 98],
    [194, 86],
    [188, 100],
    [196, 107],
    [210, 98],
    [240, 94],
    [276, 88],
  ]),
];

const size = (strokes: Stroke[]) => strokes.reduce((n, s) => n + s.length, 0);

/** The first `count` points of a signature. */
function begun(strokes: Stroke[], count: number): Stroke[] {
  const out: Stroke[] = [];
  for (const s of strokes) {
    if (count <= 0) break;
    out.push(s.slice(0, count));
    count -= s.length;
  }
  return out;
}

/** Why a drawing cannot be a signature yet. */
function problem(strokes: Stroke[]): string | null {
  const points = strokes.flat();
  const xs = points.map((p) => p.x), ys = points.map((p) => p.y);
  const across = Math.max(...xs) - Math.min(...xs) + Math.max(...ys) - Math.min(...ys);
  return across < 60 ? "That is very short. Please write your full signature." : null;
}

// ---------------------------------------------------------------------------
// The agreement

type Status = "waiting" | "sending" | "done";

const UNDO_FOR = 4000;

/** Delivers the signature once the time to undo it is over. Returns how to stop it. */
function send(done: () => void) {
  const timer = setTimeout(done, UNDO_FOR);
  return () => clearTimeout(timer);
}

function createSigning() {
  const status = signal<Status>("waiting");
  const strokes = signal<Stroke[]>([]);
  const signedAt = signal("");
  let stop: (() => void) | undefined;
  let frame = 0;
  const still = () => cancelAnimationFrame(frame);
  cleanup(() => {
    stop?.();
    still();
  });
  return {
    status,
    strokes,
    signedAt,
    begin(p: Ink) {
      still();
      strokes.set([...strokes(), [p]]);
    },
    extend(p: Ink) {
      const all = strokes();
      strokes.set([...all.slice(0, -1), [...all[all.length - 1], p]]);
    },
    undoStroke() {
      still();
      strokes.set(strokes().slice(0, -1));
    },
    clear() {
      still();
      strokes.set([]);
    },
    /** The pen writes the saved signature. Signing does not wait for it. */
    writeSaved() {
      still();
      if (reduceMotion()) return strokes.set(SAVED);
      const start = performance.now(), all = size(SAVED);
      const tick = () => {
        const t = Math.min((performance.now() - start) / 900, 1);
        strokes.set(t < 1 ? begun(SAVED, Math.ceil(all * t * (2 - t))) : SAVED);
        if (t < 1) frame = requestAnimationFrame(tick);
      };
      strokes.set(begun(SAVED, 1));
      frame = requestAnimationFrame(tick);
    },
    sign(saved: boolean) {
      still();
      if (saved) strokes.set(SAVED);
      const now = new Date();
      signedAt.set(`${String(now.getHours()).padStart(2, "0")}:${String(now.getMinutes()).padStart(2, "0")}`);
      status.set("sending");
      stop = send(() => status.set("done"));
    },
    /** Takes the signature back, before it is sent or to begin again. */
    reset() {
      stop?.();
      still();
      strokes.set([]);
      status.set("waiting");
    },
  };
}
type Signing = ReturnType<typeof createSigning>;

// ---------------------------------------------------------------------------
// Look

const PAGE = "#eceef0";
const PAPER = "#ffffff";
const TEXT = "#1c2024";
const MUTED = "#5c646d";
const HAIR = "#e1e4e8";
const BLUE = "#2348b5"; // the pen, and everything it is for
const WASH = "#f3f6fd";
const SERIF = "Georgia, 'Times New Roman', serif";
const COLUMN = 520;
const BAR = 76;
const PANEL = 188; // the signature panel without its pad
/** Settles in about 280 ms without passing its target. */
const SETTLE = { stiffness: 380, damping: 39 };

const FOCUS: ViewStyle = { outlineWidth: 2, outlineColor: BLUE, outlineOffset: 2 };
const NOTE: TextStyle = { fontSize: 13, lineHeight: 18, color: MUTED };
const BODY: TextStyle = { fontFamily: SERIF, fontSize: 14, lineHeight: 21, color: "#33393f" };

function Action(props: {
  label: string;
  kind?: "primary" | "plain";
  disabled?: boolean;
  testID?: string;
  ref?: (r: ViewRef) => void;
  onPress: () => void;
}) {
  const primary = () => props.kind === "primary";
  return (
    <Button
      ref={props.ref}
      testID={props.testID}
      disabled={props.disabled}
      onPress={props.onPress}
      class="active:scale-[0.97] transition duration-150 ease-out"
      focusVisibleStyle={FOCUS}
      style={{
        height: 44,
        borderRadius: 12,
        paddingHorizontal: primary() ? 22 : 14,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: primary() ? (props.disabled ? "#e4e7eb" : BLUE) : "transparent",
      }}
    >
      <Text style={{ fontSize: 15, lineHeight: 20, fontWeight: "600", color: primary() ? (props.disabled ? "#6b737c" : "#ffffff") : BLUE }}>
        {props.label}
      </Text>
    </Button>
  );
}

function Tick() {
  return (
    <Canvas
      style={{ width: 14, height: 14 }}
      draw={(cx) => {
        cx.strokeStyle = "#1d7a4a";
        cx.lineWidth = 2;
        cx.lineCap = cx.lineJoin = "round";
        cx.beginPath();
        cx.moveTo(2.5, 7.5);
        cx.lineTo(5.8, 10.8);
        cx.lineTo(11.5, 3.8);
        cx.stroke();
      }}
    />
  );
}

/** One party's line on the paper. */
function SignatureLine(props: {
  name: string;
  role: string;
  strokes: Stroke[];
  signed?: string;
  onPress?: () => void;
  active?: boolean;
  ref?: (r: ViewRef) => void;
}) {
  const INK = { width: 150, height: 150 * (PAD.height / PAD.width) };
  const empty = () => props.strokes.length === 0;
  return (
    <View
      ref={props.ref}
      onPress={props.onPress}
      role={props.onPress ? "button" : undefined}
      accessibilityLabel={
        props.signed ? `${props.name}, ${props.role}, signed ${props.signed}` : `${props.name}, ${props.role}, not signed yet`
      }
      style={{
        height: 82,
        borderRadius: 10,
        cursor: props.onPress ? "pointer" : undefined,
        backgroundColor: props.active || props.onPress ? WASH : "transparent",
      }}
      focusVisibleStyle={FOCUS}
    >
      <View
        style={{
          position: "absolute",
          left: 12,
          right: 12,
          top: 54,
          height: 1,
          backgroundColor: props.active || props.onPress ? BLUE : "#aeb5bd",
        }}
      />
      <Canvas
        style={{ position: "absolute", left: 6, top: 54 - PAD.line * (INK.width / PAD.width) + 2, ...INK }}
        draw={(cx) => props.strokes.length && drawInk(cx, props.strokes, INK.width / PAD.width, BLUE)}
      />
      <If when={empty() && props.onPress}>
        <Text style={{ position: "absolute", left: 12, top: 27, fontSize: 15, lineHeight: 20, fontWeight: "600", color: BLUE }}>
          Sign here
        </Text>
      </If>
      <View style={{ position: "absolute", left: 12, right: 12, top: 59, flexDirection: "row", justifyContent: "space-between", gap: 12 }}>
        <Text style={{ ...NOTE, flexShrink: 1, numberOfLines: 1 }}>{`${props.name}, ${props.role}`}</Text>
        <If when={props.signed}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
            <Tick />
            <Text style={NOTE}>{props.signed}</Text>
          </View>
        </If>
      </View>
    </View>
  );
}

const TERMS: [string, string][] = [
  ["Studio", "4B, second floor, 38 m²"],
  ["Term", "1 February 2027 to 31 January 2028"],
  ["Rent", "€ 640 a month, due on the first"],
  ["Notice", "Two months, in writing"],
];

function Lease(props: { signing: Signing; writing: boolean; onSign: () => void; line: (r: ViewRef) => void }) {
  const s = props.signing;
  return (
    <View
      style={{
        backgroundColor: PAPER,
        borderRadius: 14,
        paddingHorizontal: 22,
        paddingTop: 24,
        paddingBottom: 14,
        boxShadow: "0 1px 2px rgba(20,28,38,0.07), 0 8px 24px rgba(20,28,38,0.06)",
      }}
    >
      <Text role="header" style={{ fontFamily: SERIF, fontSize: 23, lineHeight: 30, fontWeight: "700", color: TEXT }}>
        Studio lease renewal
      </Text>
      <Text style={{ ...NOTE, marginTop: 3 }}>Shared workshop building</Text>
      <View style={{ marginTop: 16, marginBottom: 14 }}>
        <Each of={TERMS}>
          {(term) => (
            <View style={{ flexDirection: "row", gap: 12, paddingVertical: 8, borderTopWidth: 1, borderColor: HAIR }}>
              <Text style={{ ...NOTE, width: 56, lineHeight: 20 }}>{term()[0]}</Text>
              <Text style={{ fontSize: 14, lineHeight: 20, color: TEXT, flex: 1 }}>{term()[1]}</Text>
            </View>
          )}
        </Each>
      </View>
      <Text style={BODY}>
        The studio is let as it stands. The tenant keeps it in good order, may work there at any hour, and returns it empty and clean. All
        other terms of the 2026 lease stay in force.
      </Text>
      <View style={{ marginTop: 14, gap: 4, marginHorizontal: -12 }}>
        <SignatureLine name="Jonas Oberlin" role="landlord" strokes={COUNTERPARTY} signed="Yesterday" />
        <SignatureLine
          ref={props.line}
          name="Mara Voss"
          role="tenant"
          strokes={s.strokes()}
          signed={s.status() === "waiting" ? undefined : s.signedAt()}
          active={props.writing}
          onPress={s.status() === "waiting" ? props.onSign : undefined}
        />
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------
// The pad

function SignaturePad(props: { signing: Signing; width: number; onClose: () => void; onSigned: () => void }) {
  const s = props.signing;
  const width = () => props.width - 32;
  const scale = () => width() / PAD.width;
  const height = () => PAD.height * scale();
  const complaint = signal<string | null>(null);
  const saved = signal(false);
  const empty = () => s.strokes().length === 0;
  // The buttons beside "Sign" change with the pad, so the keyboard focus is handed on.
  let useSaved: ViewRef | undefined, sign: ViewRef | undefined;
  const focusSaved = () => requestAnimationFrame(() => useSaved?.focus()); // once it is back

  let last: Ink | undefined, time = 0;
  const point = (e: GestureResponderEvent) => {
    // Off the pad the pen stays at its edge, and the stroke goes on.
    const x = Math.min(Math.max(e.locationX / scale(), 3), PAD.width - 3), y = Math.min(Math.max(e.locationY / scale(), 3), PAD.height - 3);
    last = penPoint(last, x, y, e.timestamp - time);
    time = e.timestamp;
    return last;
  };
  const change = (act: () => void) => {
    complaint.set(null);
    saved.set(false);
    act();
  };
  const finish = () => {
    const why = saved() ? null : problem(s.strokes());
    complaint.set(why);
    if (why) return;
    s.sign(saved());
    props.onSigned();
  };

  return (
    <View
      onKeyDown={(e) => {
        if (e.key === "z" && (e.modifiers.platform || e.modifiers.control) && !empty()) change(s.undoStroke);
      }}
      style={{ padding: 16, paddingTop: 10 }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", marginRight: -14, marginBottom: 6 }}>
        <Text role="header" style={{ fontSize: 17, lineHeight: 24, fontWeight: "600", color: TEXT }}>Your signature</Text>
        <Action label="Cancel" onPress={props.onClose} />
      </View>
      <View
        testID="pad"
        accessibilityLabel="Signature pad. Write here, or use your saved signature."
        onStartShouldSetResponder={() => true}
        onResponderTerminationRequest={() => false}
        onResponderGrant={(e) => {
          last = undefined;
          change(() => s.begin(point(e)));
          return true;
        }}
        onResponderMove={(e) => s.extend(point(e))}
        style={{
          width: width(),
          height: height(),
          borderRadius: 12,
          backgroundColor: WASH,
          borderWidth: 1,
          borderColor: complaint() ? "#b3372b" : "#d6def3",
          cursor: "crosshair",
          overflow: "hidden",
          userSelect: "none",
        }}
      >
        <View
          style={{
            position: "absolute",
            left: 20,
            right: 20,
            top: PAD.line * scale(),
            height: 1,
            backgroundColor: "#a9b8e2",
            pointerEvents: "none",
          }}
        />
        <If when={empty()}>
          <Text
            style={{
              position: "absolute",
              left: 20,
              top: PAD.line * scale() - 28,
              fontSize: 15,
              lineHeight: 20,
              color: MUTED,
              pointerEvents: "none",
            }}
          >
            Write with your finger or mouse
          </Text>
        </If>
        <Canvas
          style={{ position: "absolute", left: 0, top: 0, width: width(), height: height(), pointerEvents: "none" }}
          draw={(cx) => drawInk(cx, s.strokes(), scale(), BLUE)}
        />
      </View>
      <Text accessibilityLiveRegion="polite" style={{ ...NOTE, marginTop: 8, color: complaint() ? "#a32e23" : MUTED }}>
        {complaint() ?? "Signing means you agree to the lease above."}
      </Text>
      <View style={{ flexDirection: "row", alignItems: "center", marginTop: 10, marginLeft: -14 }}>
        <If
          when={empty()}
          else={
            <>
              <Action label="Undo" onPress={() => {
                change(s.undoStroke);
                if (empty()) focusSaved();
              }} />
              <Action label="Clear" onPress={() => {
                change(s.clear);
                focusSaved();
              }} />
            </>
          }
        >
          <Action
            label="Use saved signature"
            ref={(r) => (useSaved = r)}
            onPress={() => {
              change(s.writeSaved);
              saved.set(true);
              sign?.focus();
            }}
          />
        </If>
        <View style={{ flex: 1 }} />
        <Action label="Sign" kind="primary" testID="finish" ref={(r) => (sign = r)} disabled={empty()} onPress={finish} />
      </View>
    </View>
  );
}

// ---------------------------------------------------------------------------

const STATUS: Record<Status, { title: string; note: string; action: string }> = {
  waiting: { title: "Waiting for you", note: "Sign by 15 January", action: "Sign" },
  sending: { title: "Signed", note: "Sending it to Jonas Oberlin", action: "Undo" },
  done: { title: "Everyone has signed", note: "A copy is in your mail", action: "Start over" },
};

function App() {
  setColorScheme("light");
  const signing = createSigning();
  const writing = signal(false);
  const width = () => Math.min(windowSize().width, COLUMN);
  const panel = () => PANEL + (width() - 32) * (PAD.height / PAD.width);

  // While the pad is open the paper moves up, until its line is clear of the pad.
  const lift = createAnimatedValue(0);
  let line: ViewRef | undefined, button: ViewRef | undefined;
  const open = async () => {
    if (signing.status() !== "waiting") return;
    signing.clear();
    writing.set(true);
    line?.reveal({ animated: false });
    const at = await line?.measure();
    if (!at || !writing()) return;
    const by = Math.min(0, windowSize().height - panel() - 20 - (at.pagePosition.y + 82));
    if (reduceMotion()) lift.set(by);
    else lift.spring(by, SETTLE);
  };
  effect(() => {
    if (writing()) return;
    if (reduceMotion()) lift.set(0);
    else lift.spring(0, SETTLE);
  });
  const state = () => STATUS[signing.status()];

  return (
    <View style={{ flex: 1, height: windowSize().height, backgroundColor: PAGE, overflow: "hidden" }}>
      <View style={{ flex: 1, transform: [{ translateY: lift }] }}>
        <Scroll style={{ flex: 1 }}>
          <View style={{ minHeight: windowSize().height - BAR - 1, justifyContent: "center", alignItems: "center", padding: 12 }}>
            <View style={{ width: width() - 24 }}>
              <Lease signing={signing} writing={writing()} onSign={open} line={(r) => (line = r)} />
            </View>
          </View>
        </Scroll>
      </View>
      <View style={{ backgroundColor: PAPER, borderTopWidth: 1, borderColor: HAIR, alignItems: "center" }}>
        <View
          style={{
            width: width(),
            height: BAR,
            paddingHorizontal: 20,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
          }}
        >
          <View accessibilityLiveRegion="polite" style={{ flexShrink: 1 }}>
            <Text style={{ fontSize: 15, lineHeight: 21, fontWeight: "600", color: TEXT }}>{state().title}</Text>
            <Text style={{ ...NOTE, numberOfLines: 1 }}>{state().note}</Text>
          </View>
          <Action
            ref={(r) => (button = r)}
            testID="action"
            label={state().action}
            kind={signing.status() === "waiting" ? "primary" : "plain"}
            onPress={() => (signing.status() === "waiting" ? open() : signing.reset())}
          />
        </View>
      </View>
      <Dialog
        open={writing()}
        accessibilityLabel="Your signature"
        onOpenChange={(e) => {
          if (e.open) return;
          signing.clear();
          writing.set(false);
        }}
        backdropStyle={{ backgroundColor: "rgba(28,32,36,0)" }}
        style={{
          position: "absolute",
          bottom: 0,
          left: (windowSize().width - width()) / 2,
          width: width(),
          backgroundColor: PAPER,
          borderTopLeftRadius: 20,
          borderTopRightRadius: 20,
          boxShadow: "0 -1px 0 rgba(20,28,38,0.06), 0 -10px 40px rgba(20,28,38,0.14)",
        }}
      >
        <SignaturePad
          signing={signing}
          width={width()}
          onClose={() => {
            signing.clear();
            writing.set(false);
            button?.focus();
          }}
          onSigned={() => {
            writing.set(false);
            button?.focus();
          }}
        />
      </Dialog>
    </View>
  );
}

mount(App);
