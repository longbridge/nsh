// `nsh:animated`: nsh's animations on ts-lite (nsh-js's `animated.rs`):
// animated values and the nodes derived from them (`AnimatedNode`,
// `AnimatedValue`), `Animated`'s drivers and composites, keyframes,
// motions (`createMotion`, `motions`), `Easing` and `LayoutAnimation`.
//
// Everything runs in the core's animation graph; this module only
// describes it. Operations cross as arrays (`[ANIMATION_*, node, ...]`, the
// codes of nsh-js's `nsh/animated`), read and decoded by the host
// (`native:nsh-animated`, src/animation.rs) with the core's decoders. A node
// crosses as its fields, `{ "__av": id }`, which is how the props and
// styles it is bound to name it. The promise of a started animation (or a
// value read) settles when the core reports its end (`setFinishedListener`).
//
// Nodes and composites hold a `HeldValue`: the core releases theirs once
// they are collected. A derived node keeps the nodes it reads, a composite
// the values it animates, a view those bound to it (`prop`, runtime/dom.ts).
import { HeldValue } from "native:nsh";
import {
  configureLayout,
  derive,
  motionStart,
  reduceMotion as reduceMotionNow,
  sampleDriver,
  sampleEasing,
  send,
  setFinishedListener,
  staggerDelay,
  tables as tablesJson,
} from "native:nsh-animated";
import type {
  AnimatedModule,
  CompositeAnimation,
  DecayConfig,
  EasingCurve,
  EasingCurveName,
  EasingModule,
  EasingSteps,
  Extrapolation,
  KeyframeTiming,
  KeyframeValue,
  KeyframesConfig,
  LayoutAnimationConfig,
  LayoutAnimationModule,
  LayoutAnimationProperties,
  LayoutAnimationProperty,
  LayoutAnimationPresets,
  LayoutAnimationType,
  LayoutAnimationTypes,
  Motion,
  MotionName,
  MotionOptions,
  MotionPlayOptions,
  MotionPreset,
  MotionSpec,
  MotionTransform,
  SpringConfig,
  StepPosition,
  TimingConfig,
} from "nsh:decl.d.ts";
import { presets } from "nsh:motions";

// The codes of the operations (`nsh_core::js::protocol`'s `ANIMATION_*`).
const VALUE = 0;
const INTERPOLATE = 1;
const MATH = 2;
const SET = 3;
const START = 4;
const STOP = 5;
const DIFF_CLAMP = 7;
const START_COMPOSITE = 8;
const STOP_ANIMATION = 9;
const RESET_COMPOSITE = 10;
const SET_OFFSET = 12;
const FLATTEN_OFFSET = 13;
const EXTRACT_OFFSET = 14;
const READ = 15;

/** How a timing animation (or an interpolation segment) progresses: a name, a cubic
 * Bézier `[x1, y1, x2, y2]`, a curve from `Easing` or `Easing.steps(…)`. */
export type Easing =
  | "linear"
  | "ease"
  | "easeIn"
  | "easeOut"
  | "easeInOut"
  | [number, number, number, number]
  | EasingCurve
  | EasingSteps;

/** The core's tables: the curves of `Easing`, the layout animations'
 * presets and names, the motion presets and a motion's channels. (Read when
 * something needs them: many apps use none.) */
let tablesRead: any = null;
function tables(): any {
  if (tablesRead === null) tablesRead = JSON.parse(tablesJson());
  return tablesRead;
}

/** What an animation may hold of arrays, those in it counted together (as
 * nsh-js reads them): one shared many times over is as many. */
const MAX_ITEMS = 1 << 20;
/** How deep a value may be nested. */
const MAX_NESTING = 256;

/** Counts the items of the arrays in `v`, which may have `left`: those left
 * then. */
function counted(v: any, left: number, depth: number): number {
  if (typeof v !== "object" || v === null || v instanceof AnimatedNode) return left;
  if (depth > MAX_NESTING) throw new TypeError("nsh: an animation is nested too deeply");
  let rest = left;
  if (Array.isArray(v)) {
    const n: number = v.length;
    rest -= n;
    if (rest < 0) throw new RangeError(`nsh: arrays of more than ${MAX_ITEMS} items in all cannot be read (one says it has ${n})`);
    for (let i = 0; i < n; i++) rest = counted(v[i], rest, depth + 1);
    return rest;
  }
  for (const k in v) rest = counted(v[k], rest, depth + 1);
  return rest;
}

/** [`json`] of what the app gave. */
function givenJson(v: any): string {
  counted(v, MAX_ITEMS, 0);
  return json(v);
}

/** `JSON.stringify` of a config. */
function json(v: unknown): string {
  const s: any = JSON.stringify(v);
  return typeof s === "string" ? s : "null";
}

// Even ids: the core gives Rust components' nodes, animations and
// composites odd ones.
let nextNode = 2;
let nextAnimation = 2;
let nextComposite = 2;

function newNode(): number {
  const id = nextNode;
  nextNode += 2;
  return id;
}

function newAnimation(): number {
  const id = nextAnimation;
  nextAnimation += 2;
  return id;
}

/** What the next node object takes instead of a new id: a derived node the
 * host made (or found made by the same operation), or one Rust made. */
let given: { id: number; held: HeldValue } | null = null;

/** A node of the native animation graph: evaluated on the UI thread. */
export class AnimatedNode {
  /** Its id in the graph: what props, styles and operations name it by. */
  readonly __av: number;
  // (Private: a node crosses to Rust, and to JSON, as its id alone.)
  /** Releases the core's node with the last object of it. */
  readonly #held: HeldValue;
  /** The nodes it reads, which live as long as it does. */
  readonly #inputs: AnimatedNode[] | undefined;
  /** The `diffClamp`s made of it. */
  #clamps: { min: number | AnimatedNode; max: number | AnimatedNode; snap: boolean; node: AnimatedNode }[] | null = null;

  constructor(inputs?: AnimatedNode[]) {
    const from = given;
    given = null;
    this.__av = from !== null ? from.id : newNode();
    this.#held = from !== null ? from.held : new HeldValue("node", this.__av);
    this.#inputs = inputs;
  }

  /** Maps this node through piecewise ranges: numbers, colors or angles
   * (`"45deg"`, `"1rad"`). Outside the input range it clamps by default;
   * `easing` shapes each segment. */
  interpolate(config: {
    inputRange: number[];
    outputRange: number[] | string[];
    extrapolate?: Extrapolation;
    extrapolateLeft?: Extrapolation;
    extrapolateRight?: Extrapolation;
    easing?: Easing;
  }): AnimatedNode {
    const both: Extrapolation = config.extrapolate === undefined ? "clamp" : config.extrapolate;
    const left: Extrapolation = config.extrapolateLeft === undefined ? both : config.extrapolateLeft;
    const right: Extrapolation = config.extrapolateRight === undefined ? both : config.extrapolateRight;
    const easing: Easing = config.easing === undefined ? "linear" : config.easing;
    return derived([INTERPOLATE, 0, this.__av, config.inputRange, config.outputRange, left, right, easing], [this]);
  }

  /** Follows this node's changes, kept within `min..max`; `snap` settles
   * at the nearer bound when the scroll view it follows comes to rest. */
  diffClamp(min: number | AnimatedNode, max: number | AnimatedNode, options?: { snap?: boolean }): AnimatedNode {
    const snap = options !== undefined && options.snap === true;
    // (Made once: a node of its own would start where it is asked for.)
    const clamps = this.#clamps ?? [];
    for (const c of clamps) {
      if (c.min === min && c.max === max && c.snap === snap) return c.node;
    }
    const inputs: AnimatedNode[] = [this];
    if (min instanceof AnimatedNode) inputs.push(min);
    if (max instanceof AnimatedNode) inputs.push(max);
    const node = derived([DIFF_CLAMP, 0, this.__av, min, max, snap], inputs);
    clamps.push({ min, max, snap, node });
    this.#clamps = clamps;
    return node;
  }

  add(b: AnimatedNode | number): AnimatedNode {
    return math("add", this, b);
  }
  sub(b: AnimatedNode | number): AnimatedNode {
    return math("sub", this, b);
  }
  mul(b: AnimatedNode | number): AnimatedNode {
    return math("mul", this, b);
  }
  div(b: AnimatedNode | number): AnimatedNode {
    return math("div", this, b);
  }
  /** Modulo, never negative for a positive `b` (e.g. angles in 0..360). */
  mod(b: AnimatedNode | number): AnimatedNode {
    return math("mod", this, b);
  }
}

/** The node derived by operation `op` (its node, index 1, filled in) from
 * `inputs`: the one the host made, or found made by the same operation. */
function derived(op: unknown[], inputs: AnimatedNode[]): AnimatedNode {
  op[1] = newNode();
  const id = derive(op);
  given = { id: id, held: new HeldValue("node", id) };
  return new AnimatedNode(inputs);
}

/** `a op b`: a node of two operands (nodes or numbers). */
function math(op: string, a: AnimatedNode, b: AnimatedNode | number): AnimatedNode {
  return derived([MATH, 0, op, a, b], b instanceof AnimatedNode ? [a, b] : [a]);
}

/** What a started animation or a value read settles. */
class End {
  resolve: (v: any) => void;
  /** A read resolves with the value, an animation with `{ finished }`. */
  read: boolean;
  callback: ((result: { finished: boolean }) => void) | undefined;
  /** The composite it is a run of. Not kept by it: a run must not keep the
   * values it animates (an endless loop would outlive its component). */
  composite: WeakRef<CompositeImpl> | undefined;
  constructor(
    resolve: (v: any) => void,
    read: boolean,
    callback: ((result: { finished: boolean }) => void) | undefined,
    composite: WeakRef<CompositeImpl> | undefined,
  ) {
    this.resolve = resolve;
    this.read = read;
    this.callback = callback;
    this.composite = composite;
  }
}

/** The ends waited for, by animation (or read request) id. */
const pending: Map<number, End> = new Map<number, End>();

/** A promise of the end `start(id)` asks the core for (a new animation or
 * read id). What `start` throws rejects it. */
function wait<T>(
  start: (id: number) => void,
  read: boolean,
  callback?: (result: { finished: boolean }) => void,
  composite?: WeakRef<CompositeImpl>,
): Promise<T> {
  const id = newAnimation();
  let resolve: (v: any) => void = (v: any): void => {};
  const p = new Promise<T>((done: (v: T) => void): void => {
    resolve = done;
  });
  pending.set(id, new End(resolve, read, callback, composite));
  try {
    start(id);
  } catch (e) {
    pending.delete(id);
    return Promise.reject(e);
  }
  return p;
}

/** The core's reports: `[[id, finished, value], ...]`. A `start` callback
 * that throws is rethrown once all settled. */
setFinishedListener((list: string): void => {
  const ends: any = JSON.parse(list);
  let failure: Error | undefined = undefined;
  const count: number = ends.length;
  for (let i = 0; i < count; i++) {
    const id: number = ends[i][0];
    const finished: boolean = ends[i][1];
    const value: any = ends[i][2];
    const end = pending.get(id);
    if (end === undefined) continue;
    pending.delete(id);
    const c = end.composite?.deref();
    if (c !== undefined && c.running === id) c.running = 0;
    try {
      const callback = end.callback;
      if (callback !== undefined) callback({ finished: finished });
    } catch (e) {
      if (failure === undefined) failure = e instanceof Error ? e : new Error(String(e));
    }
    if (end.read) end.resolve(typeof value === "number" ? value : 0);
    else end.resolve({ finished: finished });
  }
  if (failure !== undefined) throw failure;
});

/** A driver as the host decodes it: `{ kind, to, config }`. */
function driverSpec(kind: string, to: number | undefined, config: unknown): unknown {
  return { kind: kind, to: to, config: config };
}

/** A settable, animatable animated value. */
export class AnimatedValue extends AnimatedNode {
  constructor(value: number) {
    const made = given !== null;
    super();
    if (!made) send([VALUE, this.__av, Number(value)]);
  }

  /** The value of node `id`, which Rust made: `held` is what Rust keeps
   * with it. */
  static wrap(id: number, held: HeldValue): AnimatedValue {
    given = { id: id, held: held };
    return new AnimatedValue(0);
  }

  /** Jumps to `value`, stopping any animation. */
  set(value: number): void {
    send([SET, this.__av, value]);
  }

  /** Stops the running animation where it is; resolves with `{ value }`,
   * the value there. */
  stop(): Promise<{ value: number }> {
    try {
      send([STOP, this.__av]);
    } catch (e) {
      return Promise.reject(e);
    }
    return this.getValue().then((value: number): { value: number } => ({ value: value }));
  }

  /** The current value (with its offset), read where it moves (the UI
   * thread): settles within a frame. */
  getValue(): Promise<number> {
    const node = this.__av;
    return wait<number>((id: number): void => send([READ, node, id]), true);
  }

  /** An offset added to the value: bindings see value + offset. */
  setOffset(offset: number): void {
    send([SET_OFFSET, this.__av, offset]);
  }

  /** Adds the offset to the value and makes it 0. */
  flattenOffset(): void {
    send([FLATTEN_OFFSET, this.__av]);
  }

  /** Moves the value into the offset and makes the value 0. */
  extractOffset(): void {
    send([EXTRACT_OFFSET, this.__av]);
  }

  /** Animates to `to` over `duration` ms. Resolves with `{ finished }`. */
  timing(to: number, options?: TimingConfig): Promise<{ finished: boolean }> {
    return this.start(driverSpec("timing", to, options));
  }

  /** Springs to `to`. Resolves with `{ finished }`. */
  spring(to: number, options?: Omit<SpringConfig, "toValue">): Promise<{ finished: boolean }> {
    return this.start(driverSpec("spring", to, options));
  }

  /** Coasts from `velocity` (units per second) and slows down. */
  decay(options?: DecayConfig): Promise<{ finished: boolean }> {
    return this.start(driverSpec("decay", undefined, options));
  }

  /** Plays `keyframes` as CSS keyframes play. Resolves with `{ finished }`. */
  keyframes(keyframes: KeyframeValue[], options?: KeyframeTiming): Promise<{ finished: boolean }> {
    return new CompositeImpl({ type: "keyframes", node: this.__av, keyframes: keyframes, config: options }, [this]).start();
  }

  private start(driver: unknown): Promise<{ finished: boolean }> {
    const node = this.__av;
    return wait<{ finished: boolean }>((id: number): void => send([START, node, id, driver]), false);
  }
}

/** Creates an animated value. */
export function createAnimatedValue(value?: number): AnimatedValue {
  return new AnimatedValue(value === undefined ? 0 : value);
}

// ----- composites -----

/** An animation built with `Animated`: its spec (what the host decodes),
 * run natively, steps and all. */
class CompositeImpl implements CompositeAnimation {
  readonly key: number;
  readonly spec: unknown;
  /** The values it animates, which live as long as it does. */
  readonly values: AnimatedNode[];
  /** Releases what the core keeps of it. */
  private readonly held: HeldValue;
  /** The running animation's id (0: none). */
  running: number = 0;

  constructor(spec: unknown, values: AnimatedNode[]) {
    this.key = nextComposite;
    nextComposite += 2;
    this.spec = spec;
    this.values = values;
    this.held = new HeldValue("composite", this.key);
  }

  /** Runs it (again, stopping a run of it first). */
  start(callback?: (result: { finished: boolean }) => void): Promise<{ finished: boolean }> {
    try {
      this.stop();
    } catch (e) {
      return Promise.reject(e);
    }
    const self = this;
    return wait<{ finished: boolean }>(
      (id: number): void => {
        self.running = id;
        send([START_COMPOSITE, id, self.key, self.spec]);
      },
      false,
      typeof callback === "function" ? callback : undefined,
      new WeakRef<CompositeImpl>(this),
    );
  }

  /** Stops it where it is. */
  stop(): void {
    if (this.running !== 0) send([STOP_ANIMATION, this.running]);
  }

  /** Stops it and puts its values back where they were when it started. */
  reset(): void {
    send([RESET_COMPOSITE, this.key]);
  }
}

/** A composite of kind `type` of those in `list` (others are left out),
 * with `more` in its spec. */
function group(type: string, list: CompositeAnimation[], more?: { stopTogether: boolean }): CompositeAnimation {
  const children: unknown[] = [];
  // (Each kept once: a child placed many times over holds as many.)
  const values = new Set<AnimatedNode>();
  if (Array.isArray(list)) {
    for (const c of list) {
      if (!(c instanceof CompositeImpl)) continue;
      children.push(c.spec);
      for (const v of c.values) values.add(v);
    }
  }
  return new CompositeImpl({ type: type, children: children, ...more }, [...values]);
}

function valueId(value: AnimatedNode): number {
  if (!(value instanceof AnimatedNode)) throw new TypeError("not an animated value");
  return value.__av;
}

function driverComposite(kind: string, value: AnimatedValue, config: unknown): CompositeAnimation {
  return new CompositeImpl({ type: "run", node: valueId(value), driver: driverSpec(kind, undefined, config) }, [value]);
}

function sequence(list: CompositeAnimation[]): CompositeAnimation {
  return group("sequence", list);
}

function parallel(list: CompositeAnimation[], config?: { stopTogether?: boolean }): CompositeAnimation {
  const together = config === undefined || config.stopTogether === undefined ? true : config.stopTogether;
  return group("parallel", list, { stopTogether: together });
}

function delay(ms: number): CompositeAnimation {
  return new CompositeImpl({ type: "delay", ms: ms }, []);
}

/** A driver's samples: `{ kind, config }` from `from` (0) at `fps` (60). */
function samples(kind: string, config: any, fps?: number): number[] {
  const from: number = config !== undefined && typeof config.from === "number" ? config.from : 0;
  const parsed: number[] = JSON.parse(sampleDriver(givenJson(driverSpec(kind, undefined, config)), from, fps === undefined ? 60 : fps));
  return parsed;
}

/** Animations composed natively (React Native's `Animated`). */
export const Animated: AnimatedModule = {
  timing: (value: AnimatedValue, config: TimingConfig & { toValue: number }): CompositeAnimation =>
    driverComposite("timing", value, config),
  spring: (value: AnimatedValue, config: SpringConfig): CompositeAnimation => driverComposite("spring", value, config),
  decay: (value: AnimatedValue, config?: DecayConfig): CompositeAnimation => driverComposite("decay", value, config),
  sequence: sequence,
  parallel: parallel,
  stagger: (
    ms: number,
    list: CompositeAnimation[],
    config?: { from?: "first" | "last" | "center" | number },
  ): CompositeAnimation => {
    const from = givenJson(config === undefined ? null : config.from === undefined ? null : config.from);
    const staged: CompositeAnimation[] = [];
    const count = Array.isArray(list) ? list.length : 0;
    for (let i = 0; i < count; i++) {
      staged.push(sequence([delay(Number(ms) * staggerDelay(from, i, count)), list[i]]));
    }
    return parallel(staged, { stopTogether: true });
  },
  delay: delay,
  loop: (
    animation: CompositeAnimation,
    config?: { iterations?: number; resetBeforeIteration?: boolean },
  ): CompositeAnimation => {
    if (!(animation instanceof CompositeImpl)) throw new TypeError("loop: an animation");
    const iterations = config === undefined || config.iterations === undefined ? -1 : config.iterations;
    const reset =
      config === undefined || config.resetBeforeIteration === undefined ? true : config.resetBeforeIteration;
    return new CompositeImpl(
      { type: "loop", child: animation.spec, iterations: iterations, reset: reset },
      animation.values,
    );
  },
  keyframes: (value: AnimatedValue, config: KeyframesConfig): CompositeAnimation =>
    new CompositeImpl({ type: "keyframes", node: valueId(value), config: config }, [value]),
  add: (a: AnimatedNode, b: AnimatedNode | number): AnimatedNode => math("add", a, b),
  subtract: (a: AnimatedNode, b: AnimatedNode | number): AnimatedNode => math("sub", a, b),
  multiply: (a: AnimatedNode, b: AnimatedNode | number): AnimatedNode => math("mul", a, b),
  divide: (a: AnimatedNode, b: AnimatedNode | number): AnimatedNode => math("div", a, b),
  modulo: (a: AnimatedNode, b: AnimatedNode | number): AnimatedNode => math("mod", a, b),
  diffClamp: (
    a: AnimatedNode,
    min: number | AnimatedNode,
    max: number | AnimatedNode,
    options?: { snap?: boolean },
  ): AnimatedNode => a.diffClamp(min, max, options),
  sampleSpring: (config: SpringConfig & { from?: number }, fps?: number): number[] => samples("spring", config, fps),
  sampleDecay: (config: DecayConfig & { from?: number }, fps?: number): number[] => samples("decay", config, fps),
};

// ----- Easing -----

/** The default parameter of curve `name` (the core's table). */
function curveDefault(name: string): number {
  const curves: any = tables().curves;
  const count: number = curves.length;
  for (let i = 0; i < count; i++) {
    const c: any = curves[i];
    if (c[0] === name) {
      const d: any = c[2];
      return typeof d === "number" ? d : 0;
    }
  }
  return 0;
}

function curve(name: EasingCurveName): EasingCurve {
  return { curve: name, mode: "in" };
}

function curveWith(name: EasingCurveName, param: number | undefined): EasingCurve {
  return { curve: name, param: param === undefined ? curveDefault(name) : param, mode: "in" };
}

/** `e` in `mode`: a curve's mode set; `out` also turns a Bézier or the
 * named in / out easings around. */
function withMode(e: Easing, mode: "in" | "out" | "inOut"): Easing {
  const v: any = e;
  if (Array.isArray(v)) {
    if (mode !== "out") return e;
    return [1 - v[2], 1 - v[3], 1 - v[0], 1 - v[1]];
  }
  if (typeof v === "object" && v !== null) {
    if (typeof v.curve === "string") {
      const c: EasingCurve = { curve: v.curve, param: v.param, mode: mode };
      return c;
    }
    return e;
  }
  if (mode === "out" && v === "easeIn") return "easeOut";
  if (mode === "out" && v === "easeOut") return "easeIn";
  return e;
}

/** Easing functions (React Native's `Easing`): curves in their "in" form,
 * turned around with `out` / `inOut`. */
export const Easing: EasingModule = {
  linear: "linear",
  ease: "ease",
  bezier: (x1: number, y1: number, x2: number, y2: number): Easing => [x1, y1, x2, y2],
  steps: (count: number, position?: StepPosition): EasingSteps =>
    position === undefined ? { steps: count } : { steps: count, position: position },
  in: (e: Easing): Easing => withMode(e, "in"),
  out: (e: Easing): Easing => withMode(e, "out"),
  inOut: (e: Easing): Easing => withMode(e, "inOut"),
  sample: (easing: Easing, count: number): number[] => {
    const parsed: number[] = JSON.parse(sampleEasing(givenJson(easing), Number(count)));
    return parsed;
  },
  quad: curve("quad"),
  cubic: curve("cubic"),
  poly: (n?: number): EasingCurve => curveWith("poly", n),
  sin: curve("sin"),
  circle: curve("circle"),
  exp: curve("exp"),
  elastic: (bounciness?: number): EasingCurve => curveWith("elastic", bounciness),
  back: (s?: number): EasingCurve => curveWith("back", s),
  bounce: curve("bounce"),
};

// ----- motions -----

/** The ready-made motions as data. */
export const motions: Readonly<Record<MotionName, MotionPreset>> = presets((name: MotionName): MotionPreset => tables().motions[name]);

/** A motion's channels, in the core's order (the order of a motion's
 * `nodes`), and where each rests. */
const channelNames: string[] = [];
const channelRest: number[] = [];
function readChannels(): void {
  if (channelNames.length > 0) return;
  const list: any = tables().channels;
  const count: number = list.length;
  for (let i = 0; i < count; i++) {
    const name: string = list[i][0];
    const rest: number = list[i][1];
    channelNames.push(name);
    channelRest.push(rest);
  }
}

function channelIndex(name: string): number {
  const i = channelNames.indexOf(name);
  if (i < 0) throw new Error(`nsh: no motion channel ${name}`);
  return i;
}

/** Whether `motion` (a name or a spec) asks to play even with less motion. */
function ignoresReduceMotion(motion: MotionName | MotionSpec): boolean {
  const m: any = motion;
  return typeof m === "object" && m !== null && m.ignoreReduceMotion === true;
}

/** Animated values for a view's opacity and transform, and motions to play
 * on them (`createMotion`). */
class MotionImpl implements Motion {
  private readonly values: AnimatedValue[];
  readonly opacity: AnimatedValue;
  readonly translateX: AnimatedValue;
  readonly translateY: AnimatedValue;
  readonly rotate: AnimatedValue;
  readonly rotateX: AnimatedValue;
  readonly rotateY: AnimatedValue;
  readonly scale: AnimatedValue;
  readonly scaleX: AnimatedValue;
  readonly scaleY: AnimatedValue;
  readonly transform: MotionTransform;
  readonly style: { opacity: AnimatedValue; transform: MotionTransform };

  constructor(starts: (number | null)[], initial: any) {
    readChannels();
    const values: AnimatedValue[] = [];
    for (let i = 0; i < channelNames.length; i++) {
      const start = i < starts.length ? starts[i] : null;
      let value = channelRest[i];
      if (typeof start === "number") value = start;
      else if (initial !== undefined && initial !== null && typeof initial[channelNames[i]] === "number")
        value = initial[channelNames[i]];
      values.push(new AnimatedValue(value));
    }
    this.values = values;
    this.opacity = values[channelIndex("opacity")];
    this.translateX = values[channelIndex("translateX")];
    this.translateY = values[channelIndex("translateY")];
    this.rotate = values[channelIndex("rotate")];
    this.rotateX = values[channelIndex("rotateX")];
    this.rotateY = values[channelIndex("rotateY")];
    this.scale = values[channelIndex("scale")];
    this.scaleX = values[channelIndex("scaleX")];
    this.scaleY = values[channelIndex("scaleY")];
    // `scale` folded into each axis.
    this.transform = [
      { translateX: this.translateX },
      { translateY: this.translateY },
      { rotate: this.rotate },
      { rotateX: this.rotateX },
      { rotateY: this.rotateY },
      { scaleX: this.scale.mul(this.scaleX) },
      { scaleY: this.scale.mul(this.scaleY) },
    ];
    this.style = { opacity: this.opacity, transform: this.transform };
  }

  /** The same motion as an animation to compose, not started. */
  animation(motion: MotionName | MotionSpec, options?: MotionPlayOptions): CompositeAnimation {
    // Less motion, asked for by the user: it lands where it ends.
    const reduced =
      reduceMotionNow() &&
      !(options !== undefined && options.ignoreReduceMotion === true) &&
      !ignoresReduceMotion(motion);
    const nodes: number[] = [];
    for (const v of this.values) nodes.push(v.__av);
    return new CompositeImpl(
      { type: "motion", nodes: nodes, motion: motion, options: options, reduced: reduced },
      this.values,
    );
  }

  /** Plays a preset or a motion of your own; a new one interrupts the one
   * playing. Resolves with `{ finished }`. */
  play(motion: MotionName | MotionSpec, options?: MotionPlayOptions): Promise<{ finished: boolean }> {
    try {
      return this.animation(motion, options).start();
    } catch (e) {
      return Promise.reject(e);
    }
  }

  /** Stops it where it is. */
  stop(): void {
    for (const v of this.values) send([STOP, v.__av]);
  }

  /** Stops it and puts every channel back at rest. */
  reset(): void {
    for (let i = 0; i < this.values.length; i++) this.values[i].set(channelRest[i]);
  }
}

/** Creates a motion: an animated value for each channel, at rest (or where
 * `initial` says; where `enter` starts, which then plays at once). */
export function createMotion(options?: MotionOptions): Motion {
  const enter = options === undefined ? undefined : options.enter;
  const starts: (number | null)[] = enter === undefined ? [] : JSON.parse(motionStart(givenJson(enter)));
  const m = new MotionImpl(starts, options === undefined ? undefined : options.initial);
  if (enter !== undefined) m.play(enter, options);
  return m;
}

// ----- LayoutAnimation -----

function configureNext(config: LayoutAnimationConfig, onEnd?: () => void): void {
  const ms = configureLayout(givenJson(config));
  if (typeof onEnd === "function") setTimeout(onEnd, ms);
}

/** Animates the layout changes of the next render natively. */
export const LayoutAnimation: LayoutAnimationModule = {
  configureNext: configureNext,
  create: (duration: number, type?: LayoutAnimationType, property?: LayoutAnimationProperty): LayoutAnimationConfig => {
    const t: LayoutAnimationType = type === undefined ? "easeInEaseOut" : type;
    const p: LayoutAnimationProperty = property === undefined ? "opacity" : property;
    return { duration: duration, create: { type: t, property: p }, update: { type: t }, delete: { type: t, property: p } };
  },
  get Types(): LayoutAnimationTypes {
    return tables().types;
  },
  get Properties(): LayoutAnimationProperties {
    return tables().properties;
  },
  get Presets(): LayoutAnimationPresets {
    return tables().presets;
  },
  easeInEaseOut: (onEnd?: () => void): void => configureNext(tables().presets.easeInEaseOut, onEnd),
  linear: (onEnd?: () => void): void => configureNext(tables().presets.linear, onEnd),
  spring: (onEnd?: () => void): void => configureNext(tables().presets.spring, onEnd),
};
