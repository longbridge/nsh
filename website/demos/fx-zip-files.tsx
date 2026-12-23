// Inspired by zipping files by keshav: https://www.inspora.design/posts/zipping-files
//
// A delivery packed in a pouch. Every file stands in the opening, and the zip
// is the progress: it runs along the pouch and each file sinks in as it comes
// by. A file that cannot be read stops the zip right where it stands. The zip
// can also be pulled by hand, both ways. The archive itself is simulated, and
// files of the visitor's own never leave the page.
//
// What to take: `createPacking` is the job (files, progress, a file that fails,
// undo) and knows nothing of the drawing. `Pouch` draws it from one animated
// value, the zip's place in points, which the job and the finger move.
import {
  announce,
  createAnimatedValue,
  createMotion,
  cleanup,
  effect,
  mount,
  type ViewStyle,
  platform,
  Picker,
  reduceMotion,
  Scroll,
  setColorScheme,
  Shader,
  signal,
  Text,
  View,
  type ViewRef,
  windowSize,
} from "nsh";
import { Button, Input } from "nsh/base";

// ---- The pouch -------------------------------------------------------------

/** Where the zip lies in the drawing, and how far it stays from both ends. */
const LIP = 128;
const MARGIN = 30;
const HEIGHT = 330;

/** Drawn twice: the inside behind the files, then the front over them. */
const POUCH = /* wgsl */ `
struct Uniforms { pulled: f32, swing: f32, front: f32, full: f32 }

const LIP: f32 = 128.0;
const MARGIN: f32 = 30.0;

fn box(p: vec2f, a: vec2f, b: vec2f, r: f32) -> f32 {
  let d = abs(p - (a + b) * 0.5) - (b - a) * 0.5 + vec2f(r);
  return length(max(d, vec2f(0.0))) + min(max(d.x, d.y), 0.0) - r;
}

fn ink(d: f32) -> f32 { return clamp(0.5 - d * nsh.scale, 0.0, 1.0); }

// Lays a color over what is there, both with straight alpha.
fn over(under: vec4f, color: vec3f, a: f32) -> vec4f {
  let alpha = a + under.a * (1.0 - a);
  return vec4f((color * a + under.rgb * under.a * (1.0 - a)) / max(alpha, 0.0001), alpha);
}

fn cloth(p: vec2f, w: f32) -> vec3f {
  let weave = sin(p.x * 2.1) * sin(p.y * 2.1);
  let across = (p.x - w * 0.5) / (w * 0.5);
  // Fuller once the files are inside.
  let round = 1.0 - (0.10 + 0.08 * uniforms.full) * across * across;
  let down = 1.06 - 0.20 * smoothstep(LIP, 320.0, p.y);
  return vec3f(0.165, 0.335, 0.295) * round * down * (1.0 + 0.030 * weave);
}

fn shade(uv: vec2f) -> vec4f {
  let p = uv * nsh.size;
  let w = nsh.size.x;
  let zip = MARGIN + uniforms.pulled;
  let gap = smoothstep(0.0, 70.0, p.x - zip) * smoothstep(0.0, 46.0, w - MARGIN - p.x);
  let low = LIP + 17.0 * gap;
  let high = LIP - 8.0 * gap;
  let body = box(p, vec2f(6.0, LIP - 18.0), vec2f(w - 6.0, 312.0), 24.0);
  let tooth = abs(fract(p.x / 6.0) - 0.5) * 6.0;
  let other = abs(fract(p.x / 6.0 + 0.5) - 0.5) * 6.0;
  let along = step(MARGIN, p.x) * step(p.x, w - MARGIN);
  let metal = vec3f(0.80, 0.81, 0.78);
  var c = vec4f(0.0);

  if (uniforms.front < 0.5) {
    c = over(c, vec3f(0.07, 0.12, 0.10), 0.26 * smoothstep(18.0, -14.0, box(p, vec2f(18.0, LIP + 30.0), vec2f(w - 18.0, 316.0), 24.0)));
    c = over(c, cloth(p, w) * 0.88, ink(body));
    // The dark inside, below the far edge.
    c = over(c, vec3f(0.055, 0.115, 0.100), ink(body) * ink(high - p.y) * step(0.02, gap));
    c = over(c, vec3f(0.10, 0.215, 0.19), ink(abs(p.y - high + 3.5) - 3.5) * along * ink(body));
    c = over(c, metal * 0.82, ink(max(tooth - 1.4, abs(p.y - high) - 1.8)) * along * step(0.02, gap));
    return c;
  }

  let near = max(body, low - p.y);
  // The near edge throws a soft shade on the files behind it.
  c = over(c, vec3f(0.05, 0.10, 0.09), 0.22 * smoothstep(-7.0, 0.0, p.y - low) * step(p.y, low) * gap);
  c = over(c, cloth(p, w), ink(near));
  c = over(c, vec3f(0.10, 0.215, 0.19), ink(abs(p.y - low - 3.5) - 3.5) * along);
  let shut = 1.0 - step(0.02, gap);
  c = over(c, vec3f(0.10, 0.215, 0.19), ink(abs(p.y - LIP) - 7.0) * along * shut);
  c = over(c, metal, ink(max(tooth - 1.4, abs(p.y - low + 1.2 * shut) - 1.9)) * along);
  c = over(c, metal * 0.90, ink(max(other - 1.4, abs(p.y - LIP - 1.2) - 1.9)) * along * shut);
  // One row of stitches.
  let seam = max(abs(p.y - low - 13.0) - 0.6, abs(fract(p.x / 9.0) - 0.5) * 9.0 - 2.8);
  c = over(c, vec3f(0.42, 0.58, 0.52), 0.75 * ink(seam) * along);

  // The slider, and its strap, which hangs and swings.
  let s = p - vec2f(zip, LIP);
  let t = radians(uniforms.swing);
  let q = s - vec2f(0.0, 5.0);
  let h = vec2f(q.x * cos(t) - q.y * sin(t), q.x * sin(t) + q.y * cos(t));
  let strap = box(h, vec2f(-6.5, 3.0), vec2f(6.5, 50.0), 5.0);
  c = over(
    c,
    vec3f(0.03, 0.08, 0.07),
    0.35
      * smoothstep(7.0, -4.0, min(box(h - vec2f(1.0, 4.0), vec2f(-6.5, 3.0), vec2f(6.5, 50.0), 5.0), box(s - vec2f(0.0, 3.0), vec2f(-14.0, -9.0), vec2f(14.0, 9.0), 6.0))),
  );
  c = over(c, mix(vec3f(0.93, 0.69, 0.27), vec3f(0.84, 0.58, 0.19), smoothstep(-6.0, 6.0, h.x)), ink(strap));
  c = over(c, vec3f(0.98, 0.84, 0.54), 0.8 * ink(max(abs(abs(h.x) - 3.8) - 0.4, abs(h.y - 28.0) - 17.0)));
  let slider = box(s, vec2f(-14.0, -9.0), vec2f(14.0, 9.0), 6.0);
  c = over(c, vec3f(0.42, 0.43, 0.41), ink(slider));
  c = over(c, mix(vec3f(0.94, 0.94, 0.91), vec3f(0.70, 0.71, 0.68), smoothstep(-8.0, 8.0, s.y)), ink(slider + 0.8));
  c = over(c, vec3f(0.42, 0.43, 0.41), ink(box(s, vec2f(-5.0, -2.0), vec2f(5.0, 5.0), 2.5)));
  c = over(c, vec3f(0.93, 0.69, 0.27), ink(box(s, vec2f(-3.5, 0.0), vec2f(3.5, 7.0), 1.5)));
  return c;
}`;

// ---- The job ---------------------------------------------------------------

interface Item {
  id: number;
  name: string;
  /** In MB. */
  size: number;
  /** Simulates a file that cannot be read the first time. */
  locked?: boolean;
  /** Stays outside this time; it is back when the pouch opens. */
  out?: boolean;
}

type State = "open" | "held" | "zipping" | "stuck" | "zipped" | "opening";

let ids = 0;
const item = (name: string, size: number, locked = false): Item => ({ id: ids++, name, size, locked });

/**
 * Packs the files one after another. `places` says how far along each file is
 * reached, from 0 to 1, `before` where the zip waits for one it cannot read.
 * Replace the timer by the progress of a real archiver.
 */
function createPacking(
  first: Item[],
  places: () => number[],
  before: (index: number) => number,
  onMove: (done: number, ms: number) => void,
  onEnd: (state: State) => void,
) {
  const files = signal(first);
  const state = signal<State>("open");
  const done = signal(0);
  const removed = signal<{ item: Item; index: number } | undefined>(undefined);
  let timer: ReturnType<typeof setInterval> | undefined;
  cleanup(() => clearInterval(timer));

  const lockedAt = () => files().findIndex((file) => file.locked && !file.out);
  /** How far the zip can go: up to a file that cannot be read. */
  const limit = () => (lockedAt() < 0 ? 1 : before(lockedAt()));
  const end = (next: State) => {
    clearInterval(timer);
    if (next === "open") files.set(files().map((file) => (file.out ? { ...file, out: false } : file)));
    state.set(next);
    onEnd(next);
  };
  const run = (step: (now: number, to: number) => number, tick: number, last: () => number, next: () => State) => {
    clearInterval(timer);
    timer = setInterval(() => {
      const to = last();
      done.set(Math.max(0, Math.min(1, step(done(), to))));
      onMove(done(), tick);
      if (done() === to) end(next());
    }, tick);
  };

  const zip = () => {
    if (!files().length) return;
    removed.set(undefined);
    state.set("zipping");
    const ms = Math.max(2200, Math.min(5200, files().length * 640));
    run((now, to) => Math.min(to, now + (80 / ms) * (0.6 + 0.8 * Math.random())), 80, limit, () => (limit() < 1 ? "stuck" : "zipped"));
  };
  const open = () => {
    state.set("opening");
    run((now) => Math.max(0, now - 0.075), 40, () => 0, () => "open");
  };
  const take = (index: number) => {
    const file = files()[index];
    if (!file) return;
    removed.set({ item: file, index });
    files.set(files().filter((_, i) => i !== index));
  };

  return {
    files, state, done, removed, zip, open, take, limit,
    stuckOn: () => files()[lockedAt()],
    /** The file at the zip. */
    current: () => files().find((file, i) => !file.out && (places()[i] ?? 1) >= done()),
    add(more: Item[]) {
      if (!more.length) return;
      removed.set(undefined);
      files.set([...files(), ...more]);
      if (done() > 0) open();
    },
    undo() {
      const last = removed();
      if (!last) return;
      files.set([...files().slice(0, last.index), last.item, ...files().slice(last.index)]);
      removed.set(undefined);
    },
    retry() {
      files.set(files().map((file) => (file.locked ? { ...file, locked: false } : file)));
      zip();
    },
    leaveOut() {
      const index = lockedAt();
      files.set(files().map((file, i) => (i === index ? { ...file, out: true } : file)));
      zip();
    },
    /** By hand: nothing runs until it lets go. */
    hold() {
      clearInterval(timer);
      removed.set(undefined);
      state.set("held");
    },
    follow(to: number) {
      done.set(Math.max(0, Math.min(limit(), to)));
    },
  };
}

// ---- Small parts -----------------------------------------------------------

const INK = "#1b2421";
const MUTED = "#56615d";
const GREEN = "#24473f";
const RED = "#a63a1e";
const FOCUS = { outlineWidth: 2, outlineColor: "#1f66d6", outlineOffset: 2 } as const;

const KINDS: Record<string, string> = {
  pdf: "#a8482f",
  jpg: "#2f6f9c",
  png: "#2f6f9c",
  heic: "#2f6f9c",
  xlsx: "#2f7a4d",
  mov: "#6b4fa0",
  dwg: "#8a6414",
};
const kind = (name: string) => (name.includes(".") ? name.split(".").pop()!.toLowerCase() : "file");
const stem = (name: string) => name.replace(/\.[^.]+$/, "");
const megabytes = (size: number) => (size < 0.1 ? "under 0.1 MB" : `${size.toFixed(1)} MB`);
const total = (files: Item[]) => files.reduce((sum, file) => sum + file.size, 0);
const counted = (n: number) => `${n} ${n === 1 ? "file" : "files"}`;

function Action(props: { label: string; onPress: () => void; main?: boolean; disabled?: boolean; ref?: (view: ViewRef) => void }) {
  return (
    <Button
      ref={props.ref}
      onPress={props.onPress}
      disabled={props.disabled}
      hoverStyle={{ backgroundColor: props.main ? "#2f594f" : "#dfe4e0" }}
      activeStyle={{ scale: 0.97 }}
      focusVisibleStyle={FOCUS}
      style={{
        height: platform.desktop ? 36 : 44,
        paddingHorizontal: 16,
        borderRadius: 9,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: props.main ? (props.disabled ? "#dde1de" : GREEN) : "#e7ebe8",
        transitionProperty: "colors, transform",
        transitionDuration: 150,
      }}
    >
      <Text style={{ fontSize: 14, lineHeight: 20, fontWeight: "500", color: props.disabled ? MUTED : props.main ? "#ffffff" : INK }}>
        {props.label}
      </Text>
    </Button>
  );
}

const CARD = 80;
/** How long before the zip reaches a file it starts to sink, in points. */
const SINK = 56;

/** One file, standing in the pouch. `sink` runs from 0 to 1 as the zip comes by. */
function Sheet(props: { file: Item; x: number; tilt: number; sink: ViewStyle; bad: boolean; onTake?: () => void; more?: number }) {
  const motion = createMotion({ enter: "fadeIn", duration: 180 });
  return (
    <View
      style={{
        position: "absolute",
        left: 0,
        top: 22,
        translate: [props.x, 0],
        transitionProperty: "transform",
        transitionDuration: reduceMotion() ? 0 : 260,
        transitionTimingFunction: "cubic-bezier(0.2, 0.8, 0.2, 1)",
      }}
    >
      <View style={motion.style}>
        <View style={props.sink}>
          <View
            style={{
              opacity: props.file.out && !props.more ? 0 : 1,
              transitionProperty: "opacity",
              transitionDuration: 180,
              width: CARD,
              height: 140,
              borderRadius: 7,
              backgroundColor: "#ffffff",
              padding: 9,
              gap: 3,
              rotate: `${props.tilt}deg`,
              boxShadow: props.bad ? `0 0 0 2px ${RED}` : "0 0 0 1px #1b24211a, 0 3px 8px -2px #1b242133",
            }}
          >
            <If
              when={!props.more}
              else={
                <View style={{ gap: 3, paddingTop: 18 }}>
                  <Text style={{ fontSize: 18, lineHeight: 24, fontWeight: "600", color: INK }}>{`+${props.more}`}</Text>
                  <Text style={{ fontSize: 12, lineHeight: 15, color: MUTED }}>more files</Text>
                </View>
              }
            >
              <View style={{ height: 18, flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                <Text
                  style={{
                    fontSize: 11,
                    lineHeight: 14,
                    fontWeight: "700",
                    color: KINDS[kind(props.file.name)] ?? MUTED,
                    numberOfLines: 1,
                  }}
                >
                  {kind(props.file.name).toUpperCase()}
                </Text>
                <If when={props.onTake}>
                  <Button
                    onPress={() => props.onTake?.()}
                    accessibilityLabel={`Take out ${props.file.name}`}
                    hitSlop={platform.desktop ? 4 : 10}
                    hoverStyle={{ backgroundColor: "#e7ebe8" }}
                    focusVisibleStyle={FOCUS}
                    style={{ width: 18, height: 18, borderRadius: 9, alignItems: "center", justifyContent: "center" }}
                  >
                    <Text style={{ fontSize: 14, lineHeight: 16, color: MUTED }}>×</Text>
                  </Button>
                </If>
              </View>
              <Text style={{ fontSize: 12, lineHeight: 15, fontWeight: "500", color: INK, numberOfLines: 3 }}>{stem(props.file.name)}</Text>
              <Text style={{ fontSize: 11, lineHeight: 14, color: MUTED, numberOfLines: 1 }}>{megabytes(props.file.size)}</Text>
            </If>
          </View>
        </View>
      </View>
    </View>
  );
}

// ---- The pouch with its files ----------------------------------------------

function Pouch(props: { files: Item[]; width: number; name: string; onName: (name: string) => void }) {
  const travel = () => props.width - MARGIN * 2;
  const pulled = createAnimatedValue(0);
  const swing = createAnimatedValue(0);
  const lean = (to: number) => !reduceMotion() && swing.spring(to, { stiffness: 190, damping: 17 });

  // Where the files stand. What does not fit stands behind one last sheet.
  const narrow = () => props.width < 480;
  const start = () => (narrow() ? 54 : 74);
  const room = () => Math.max(1, Math.floor((props.width - start() - 22) / (CARD + 6)));
  const count = () => Math.min(packing.files().length, room());
  const pitch = () => Math.min(CARD + 14, (props.width - start() - 22) / Math.max(1, count()));
  const x = (index: number) => start() + index * pitch();
  const reached = (index: number) => Math.max(0.01, (x(index) - 10 - MARGIN) / travel());
  const hidden = () => packing.files().length - count();

  const packing = createPacking(
    props.files,
    () => Array.from({ length: count() }, (_, i) => reached(i)),
    (index) => Math.max(0, reached(Math.min(index, count() - 1)) - SINK / travel()),
    (done, ms) => pulled.timing(done * travel(), { duration: reduceMotion() ? 0 : ms + 10, easing: "linear" }),
    (state) => {
      lean(0);
      const stuck = packing.stuckOn();
      announce(
        state === "zipped" ? `${props.name}.zip is ready` : state === "stuck" ? `${stuck?.name} cannot be read` : "The pouch is open",
      );
    },
  );
  const { files, state, done } = packing;
  effect(() => {
    // A new width moves the zip with it.
    const to = travel();
    if (state() === "open" || state() === "zipped") pulled.set((state() === "zipped" ? 1 : 0) * to);
  });

  const zip = () => {
    lean(14);
    packing.zip();
  };
  const open = () => {
    lean(-22);
    packing.open();
  };
  const leaveOut = () => {
    mainButton?.focus();
    lean(14);
    packing.leaveOut();
  };

  // By hand. It stops at a file that cannot be read, as the job does.
  // The finger has a value of its own, so the zip can stop where the finger does not.
  const finger = createAnimatedValue(0);
  let from = 0;
  let touch = 0;
  let last = 0;
  const drag = (by: number) => {
    packing.follow((from + by) / travel());
    pulled.set(done() * travel());
  };
  const release = (speed: number) => {
    const right = done() >= packing.limit() || (Math.abs(speed) > 250 ? speed > 0 : done() > 0.5);
    if (right && files().length) zip();
    else open();
  };

  const add = (more: { name: string; size: number }[]) => packing.add(more.map((file) => item(file.name, file.size / 1e6)));
  const browse = async () => add(await Picker.pickFiles({ multiple: true }));
  const over = signal(false);

  const status = () => {
    const all = files();
    switch (state()) {
      case "zipping": return `Packing ${packing.current()?.name ?? ""}`;
      case "stuck": return `${packing.stuckOn()?.name ?? "A file"} can't be read`;
      case "zipped": {
        const packed = all.filter((file) => !file.out);
        const left = all.length - packed.length;
        return `${counted(packed.length)}, ${megabytes(total(packed))} packed into ${megabytes(total(packed) * 0.64)}${left ? `. ${left} left out` : ""}`;
      }
      case "held":
        return done() >= packing.limit() && packing.stuckOn()
          ? `${packing.stuckOn()!.name} can't be read`
          : done() > 0.5
            ? "Let go to zip"
            : "Let go to open";
      default:
        return packing.removed()
          ? `${packing.removed()!.item.name} taken out`
          : all.length
            ? `${counted(all.length)}, ${megabytes(total(all))}`
            : "Drop files on the pouch, or add them";
    }
  };
  /** One button, whatever it does now, so it keeps the keyboard focus. */
  const main = () => {
    switch (state()) {
      case "zipping": return { label: "Stop", onPress: open, main: false };
      case "zipped": return { label: "Unzip", onPress: open, main: false };
      case "stuck": return { label: "Try again", onPress: packing.retry, main: true };
      default: return { label: "Zip", onPress: zip, main: true };
    }
  };
  // The keyboard focus goes on to the next thing to do when its button goes away.
  let undoButton: ViewRef | undefined;
  let mainButton: ViewRef | undefined;
  let focusing: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(focusing));
  const take = (index: number) => {
    if (!packing.removed()) undoButton = undefined;
    packing.take(index);
    focusing = setTimeout(() => packing.removed() && undoButton?.focus(), 0);
  };
  const undo = () => {
    mainButton?.focus();
    packing.undo();
  };
  const sink = (index: number): ViewStyle => {
    const at = reached(index) * travel();
    return { translate: [0, pulled.interpolate({ inputRange: [Math.max(0, at - SINK), at], outputRange: [0, 122] })] };
  };

  return (
    <View style={{ width: props.width, gap: 18 }}>
      <View
        onFileDragEnter={() => over.set(true)}
        onFileDragLeave={() => over.set(false)}
        onFileDrop={(e) => {
          over.set(false);
          add(e.files ?? []);
        }}
        style={{
          height: HEIGHT,
          borderRadius: 24,
          backgroundColor: over() ? "#dce5e0" : "#dce5e000",
          transitionProperty: "colors",
          transitionDuration: 150,
        }}
      >
        <Shader
          source={POUCH}
          uniforms={{ pulled, swing, front: 0, full: 0 }}
          style={{ position: "absolute", left: 0, top: 0, width: props.width, height: HEIGHT }}
        />
        <Each of={files().slice(0, count())} key={(file) => file.id}>
          {(file, i) => (
            <Sheet
              file={file()}
              x={x(i())}
              tilt={[-1.6, 1.2, -0.6, 1.8, -1.2, 0.8][file().id % 6]!}
              sink={sink(i())}
              bad={state() === "stuck" && file().id === packing.stuckOn()?.id}
              more={hidden() > 0 && i() === count() - 1 ? hidden() + 1 : undefined}
              onTake={state() === "open" ? () => take(i()) : undefined}
            />
          )}
        </Each>
        <View style={{ position: "absolute", left: 0, top: 0, pointerEvents: "none" }}>
          <Shader
            source={POUCH}
            uniforms={{ pulled, swing, front: 1, full: pulled.interpolate({ inputRange: [0, travel()], outputRange: [0, 1] }) }}
            style={{ width: props.width, height: HEIGHT }}
          />
        </View>

        <View
          style={{
            position: "absolute",
            left: 28,
            bottom: 42,
            width: Math.min(270, props.width - 56),
            paddingHorizontal: 14,
            paddingVertical: 9,
            borderRadius: 5,
            backgroundColor: "#f6f4ec",
          }}
        >
          <Text style={{ fontSize: 11, lineHeight: 14, color: MUTED }}>Archive name</Text>
          <View style={{ flexDirection: "row", alignItems: "center" }}>
            <Input
              accessibilityLabel="Archive name"
              value={props.name}
              onChange={({ value }) => props.onName(value)}
              maxLength={60}
              style={{ flex: 1, height: 26, fontSize: 16, fontWeight: "600", color: INK }}
            />
            <Text style={{ fontSize: 16, lineHeight: 22, color: MUTED }}>.zip</Text>
          </View>
        </View>

        <View
          accessibilityElementsHidden
          pan={{ x: finger }}
          onTouchStart={(e) => (touch = last = e.pageX)}
          onPanStart={() => {
            from = done() * travel();
            packing.hold();
            lean(0);
            drag(last - touch);
          }}
          onTouchMove={(e) => {
            last = e.pageX;
            if (state() === "held") drag(last - touch);
          }}
          onPanEnd={(e) => {
            drag(e.translation.x);
            release(e.velocity.x);
          }}
          style={{
            position: "absolute",
            left: MARGIN - 24,
            top: LIP - 18,
            width: 48,
            height: 78,
            cursor: state() === "held" ? "grabbing" : "grab",
            translate: [pulled.interpolate({ inputRange: [0, travel()], outputRange: [0, travel()] }), 0],
          }}
        />
      </View>

      <View style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 10 }}>
        <View style={{ flexGrow: 1, flexShrink: 1, flexBasis: narrow() ? "100%" : 220 }}>
          <Text style={{ fontSize: 14, lineHeight: 20, color: state() === "stuck" ? RED : INK, numberOfLines: 2 }}>{status()}</Text>
        </View>
        <View style={{ flexDirection: "row", gap: 8 }}>
          <If when={state() === "open" && packing.removed()}><Action ref={(view) => (undoButton = view)} label="Undo" onPress={undo} /></If>
          <If when={state() === "open"}><Action label="Add files" onPress={browse} /></If>
          <If when={state() === "stuck"}><Action label="Leave it out" onPress={leaveOut} /></If>
          <Action ref={(view) => (mainButton = view)} {...main()} disabled={!files().length} />
        </View>
      </View>
    </View>
  );
}

// ---- The app ---------------------------------------------------------------

const FILES = [
  item("Floor plans, final.pdf", 8.4),
  item("Kitchen elevation.dwg", 3.1),
  item("Courtyard at noon.jpg", 6.7),
  item("Site survey.heic", 11.2, true),
  item("Costs.xlsx", 0.4),
];

function App() {
  setColorScheme("light");
  const name = signal("Orchard house");
  const width = () => Math.min(600, windowSize().width - 32);
  return (
    <Scroll style={{ flex: 1, backgroundColor: "#eff2f0" }}>
      <View style={{ minHeight: windowSize().height, alignItems: "center", justifyContent: "center", paddingVertical: 28 }}>
        <View style={{ width: width(), gap: 22 }}>
          <View style={{ gap: 3 }}>
            <Text role="header" accessibilityLevel={1} style={{ fontSize: 24, lineHeight: 30, fontWeight: "600", color: INK }}>
              Drawings for Alder Studio
            </Text>
            <Text style={{ fontSize: 14, lineHeight: 20, color: MUTED }}>Zip the files to send them as one.</Text>
          </View>
          <Pouch files={FILES} width={width()} name={name()} onName={(next) => name.set(next)} />
        </View>
      </View>
    </Scroll>
  );
}

mount(App);
