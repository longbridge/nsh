// `nsh`: the API apps write against, on ts-lite (the part implemented so
// far; see docs/nsh-integration.md in the ts-lite repository).
import {
  batch as batchFn,
  memo,
  onCleanup,
  root,
  untracked as untrackedFn,
  userEffect,
  lookup,
  provide,
  Cell,
  track,
  write,
} from "nsh-reactive";
import { ViewNode, bindProp, element, insert, prop, rootNode, spread } from "nsh:rt";
import { beginMainWindow, openMainWindow, windowsSupported } from "native:nsh-desktop";
import {
  appInfoJson,
  colorScheme as colorSchemeName,
  environmentJson,
  hostAvailable,
  inputModality as inputModalityName,
  hostCall,
  hostParams,
  hostPost,
  perfMonitor,
  perfStatsJson,
  platformJson,
  setEnvironmentListener,
  setHostListener,
  setPerfMonitor,
  setAppearance,
  setPerfMonitorMode,
  tokenJson,
} from "native:nsh";
import { reduceMotion as reduceMotionNow } from "native:nsh-animated";
import { insetsKey } from "nsh:navigation";
import { computedOrResource, linkedSignal as linkedSignalImpl, resource as resourceImpl } from "nsh:resource";
import { Image as imageModule, WebView as webViewModule } from "nsh:rust:impl";
// The declarations' types (the module imports this one's values back).
import type {
  AppInfo,
  FpsMode,
  PanHandler,
  PanResponderCallbacks,
  PanResponderGestureState,
  PanResponderInstance,
  GpuViewProps,
  ImageModule,
  InitializedResource,
  NativeComponentProps,
  NativeComponentSpec,
  PerfStats,
  PlatformInfo,
  Resource,
  ResourceInfo,
  ResourceOptions,
  ResourceSource,
  SizeClass,
  Tokens,
  VideoProps,
  WebViewModule,
  WebViewProps,
} from "nsh:decl.d.ts";
import type {
  Edges,
  GestureResponderEvent,
  ImageAsset,
  ImageProps,
  JSX,
  OS,
  OverlayProps,
  PixelSize,
  ScreenEffectProps,
  ScreenTransitionProps,
  ScrollProps,
  ShaderEffectProps,
  ShaderProps,
  ShaderTransitionProps,
  Size,
  TextProps,
  TouchProps,
  ViewProps,
} from "nsh:types";

// The types of elements, props and events (nsh's declarations).
export * from "nsh:types";
// `Canvas` and its context (`runtime/canvas.ts`).
export { Canvas, CanvasGradient, CanvasRenderingContext2D, Path2D } from "nsh:canvas";
// Animated values, `Animated`, `Easing`, motions (`runtime/animated.ts`).
export { Animated, AnimatedNode, AnimatedValue, createAnimatedValue, createMotion, Easing, LayoutAnimation, motions } from "nsh:animated";
// The app's keyboard shortcuts (`runtime/keymap.ts`).
export { keymap } from "nsh:keymap";

export type Accessor<T> = () => T;

export interface Signal<T> {
  (): T;
  set(value: T): void;
  update(fn: (value: T) => T): void;
}

export interface SignalOptions<T> {
  /** When a new value counts as a change (default `===`); `false`: always. */
  equals?: false | ((previous: T, next: T) => boolean);
}

function equalsOf<T>(options?: SignalOptions<T>): ((a: T, b: T) => boolean) | null {
  if (options === undefined) return null;
  const eq = options.equals;
  if (eq === undefined || eq === false) return null;
  return eq;
}

function always<T>(options?: SignalOptions<T>): boolean {
  return options !== undefined && options.equals === false;
}

export function signal<T>(value: T, options?: SignalOptions<T>): Signal<T> {
  const cell = new Cell<T>(value, equalsOf<T>(options), always<T>(options));
  const read = (): T => {
    track(cell);
    return cell.value;
  };
  read.set = (next: T): void => {
    write(cell, next);
  };
  read.update = (fn: (value: T) => T): void => {
    write(cell, fn(cell.value));
  };
  return read;
}

// (One implementation: a resource when `fn` gives a promise, `nsh:resource`.)
export function computed<T>(fn: (info: ResourceInfo) => Promise<T>, options: ResourceOptions<T> & { initialValue: T }): InitializedResource<T>;
export function computed<T>(fn: (info: ResourceInfo) => Promise<T>, options?: ResourceOptions<T>): Resource<T>;
export function computed<T>(fn: (previous: T | undefined) => T, options?: SignalOptions<T>): Accessor<T>;
// (Generic: a memo's accessor is made as a function of the type its readers
// call, without conversions.)
export function computed<T>(fn: (arg: any) => T | Promise<T>, options?: any): any {
  return computedOrResource<T>(fn, options, equalsOf<T>(options), always<T>(options));
}

export function resource<T>(fetcher: (info: ResourceInfo) => T | Promise<T>, options: ResourceOptions<T> & { initialValue: T }): InitializedResource<T>;
export function resource<T>(fetcher: (info: ResourceInfo) => T | Promise<T>, options?: ResourceOptions<T>): Resource<T>;
export function resource<S, T>(source: ResourceSource<S>, fetcher: (source: S, info: ResourceInfo) => T | Promise<T>, options: ResourceOptions<T> & { initialValue: T }): InitializedResource<T>;
export function resource<S, T>(source: ResourceSource<S>, fetcher: (source: S, info: ResourceInfo) => T | Promise<T>, options?: ResourceOptions<T>): Resource<T>;
export function resource(a: any, b?: any, c?: any): any {
  return resourceImpl(a, b, c);
}

export function linkedSignal<T>(fn: () => T, options?: SignalOptions<T>): Signal<T> {
  return linkedSignalImpl(fn, options);
}

export { Loading } from "nsh:resource";

export function effect(fn: () => void | (() => void)): void {
  userEffect((): void => {
    const r: any = fn();
    if (typeof r === "function") onCleanup((): void => r());
  });
}

export function batch<T>(fn: () => T): T {
  return batchFn(fn);
}

export function untracked<T>(fn: () => T): T {
  return untrackedFn(fn);
}

export function cleanup(fn: () => void): void {
  onCleanup(fn);
}

export interface Context<T> {
  (): T;
  key: object;
  Provider: (props: { value: T; children?: JSX.Element }) => JSX.Element;
}

export function context<T>(defaultValue: T): Context<T> {
  const key = {};
  const read = (): T => {
    const found = lookup(key);
    return found.found ? (found.value as T) : defaultValue;
  };
  read.key = key;
  // `<Ctx.Provider value={…}>`: an owner that sets the value, then reads
  // the children under it (once: they do not run it again).
  read.Provider = (props: { value: T; children?: JSX.Element }): JSX.Element =>
    memo<JSX.Element>(
      (): JSX.Element =>
        untrackedFn((): JSX.Element => {
          provide(key, props.value);
          return props.children;
        }),
      null,
      false,
    );
  return read;
}

export function provideContext<T>(ctx: Context<T>, value: T): void {
  provide(ctx.key, value);
}

/** Renders `app` as the app root; returns a function that removes it. */
export function mount(app: (props: any) => unknown, props?: unknown): () => void {
  return root((dispose: () => void): (() => void) => {
    // On a desktop the app's content goes in the implicit first window, a
    // modal in the root the platform opens as the main window (nsh-js's
    // `begin_implicit` / `finish_implicit`); elsewhere in the root itself.
    // (What the app sets and asks of the main window while it renders goes
    // with the window's opening.)
    const win: ViewNode | null = windowsSupported() ? element("modal") : null;
    if (win !== null) {
      beginMainWindow(win.id);
      insert(rootNode, win);
    }
    const out: any = untrackedFn((): unknown => app(props === undefined ? {} : props));
    if (win === null) {
      insert(rootNode, out);
    } else {
      insert(win, out);
      openMainWindow(win.id);
    }
    return dispose;
  });
}

// The primitives: compiled in place by the JSX compiler (`nsh-jsx`); their
// signatures type the elements' props. Called as functions (`View(props)`,
// nsh's gallery helpers) they make the same host element.
function hostElement(tag: string, props: any): JSX.Element {
  const node = element(tag);
  spread(node, props);
  // (Read once, in the insert: a getter's children are made each read.)
  insert(node, (): any => props.children);
  return node;
}
export function View(props: ViewProps): JSX.Element {
  return hostElement("view", props);
}
export function Text(props: TextProps): JSX.Element {
  return hostElement("text", props);
}
export function Scroll(props: ScrollProps): JSX.Element {
  return hostElement("scroll", props);
}
/** `Image`, with `Image.getSize` / `Image.prefetch` (nsh's Rust module). */
function imageComponent(): ((props: ImageProps) => JSX.Element) & ImageModule {
  const component = (props: ImageProps): JSX.Element => hostElement("image", props);
  component.getSize = (src: string | ImageAsset): Promise<PixelSize> => imageModule.getSize(src);
  component.prefetch = (src: string | ImageAsset): Promise<void> => imageModule.prefetch(src);
  return component;
}
export const Image: ((props: ImageProps) => JSX.Element) & ImageModule = imageComponent();
/** `WebView`, with `WebView.available()` and the rest of nsh's Rust module. */
function webViewComponent(): ((props: WebViewProps) => JSX.Element) & WebViewModule {
  const component = (props: WebViewProps): JSX.Element => hostElement("webview", props);
  component.inputAvailable = (): Promise<boolean> => webViewModule.inputAvailable();
  component.evaluateAvailable = (): Promise<boolean> => webViewModule.evaluateAvailable();
  component.available = (): Promise<boolean> => webViewModule.available();
  return component;
}
export const WebView: ((props: WebViewProps) => JSX.Element) & WebViewModule = webViewComponent();
export function Video(props: VideoProps): JSX.Element {
  return hostElement("video", props);
}
export function Overlay(props: OverlayProps): JSX.Element {
  return hostElement("overlay", props);
}
export function List(props: any): any {
  return undefined;
}
export function Shader(props: ShaderProps): JSX.Element {
  return hostElement("shader", props);
}
export function ShaderEffect(props: ShaderEffectProps): JSX.Element {
  return hostElement("shadereffect", props);
}
export function ShaderTransition(props: ShaderTransitionProps): JSX.Element {
  return hostElement("shadertransition", props);
}
export function ScreenEffect(props: ScreenEffectProps): JSX.Element {
  return hostElement("screeneffect", props);
}
export function ScreenTransition(props: ScreenTransitionProps): JSX.Element {
  return hostElement("screentransition", props);
}

let panStates = 0;

/** A pan's gesture state across the responder's events (nsh-js's
 * `touch.rs`): since the grant once the view is the responder. */
class PanState implements PanResponderGestureState {
  stateID: number;
  moveX: number = 0;
  moveY: number = 0;
  x0: number = 0;
  y0: number = 0;
  dx: number = 0;
  dy: number = 0;
  vx: number = 0;
  vy: number = 0;
  numberActiveTouches: number = 0;
  // The centroid, time and touch count of the last update.
  lastX: number = 0;
  lastY: number = 0;
  lastT: number = 0;
  lastN: number = 0;
  constructor() {
    this.stateID = ++panStates;
  }

  /** A grant or a first finger: the gesture starts here. */
  reset(e: GestureResponderEvent): void {
    const c = touchesCentroid(e);
    this.moveX = c[0];
    this.moveY = c[1];
    this.x0 = c[0];
    this.y0 = c[1];
    this.dx = 0;
    this.dy = 0;
    this.vx = 0;
    this.vy = 0;
    this.numberActiveTouches = c[2];
    this.remember(c[0], c[1], e.timestamp, c[2]);
  }

  /** Moves the gesture to `e`'s touches (a finger going down or up makes
   * the centroid jump, which is no movement). */
  update(e: GestureResponderEvent): void {
    const time = e.timestamp;
    const c = touchesCentroid(e);
    const x = c[0];
    const y = c[1];
    const n = c[2];
    if (time === this.lastT && n === this.lastN) return;
    this.numberActiveTouches = n;
    if (n === 0) {
      // The last finger lifted: the gesture ends where the fingers were.
      this.remember(this.lastX, this.lastY, time, 0);
      return;
    }
    if (n === this.lastN) {
      // Timestamps are milliseconds, velocities per second.
      const dt = Math.max(time - this.lastT, 1) / 1000;
      this.dx += x - this.lastX;
      this.dy += y - this.lastY;
      this.vx = this.vx * 0.3 + ((x - this.lastX) / dt) * 0.7;
      this.vy = this.vy * 0.3 + ((y - this.lastY) / dt) * 0.7;
    }
    this.moveX = x;
    this.moveY = y;
    this.remember(x, y, time, n);
  }

  remember(x: number, y: number, t: number, n: number): void {
    this.lastX = x;
    this.lastY = y;
    this.lastT = t;
    this.lastN = n;
  }
}

/** The centroid of `e.touches` and their number. */
function touchesCentroid(e: GestureResponderEvent): [number, number, number] {
  let x = 0;
  let y = 0;
  for (const p of e.touches) {
    x += p.pageX;
    y += p.pageY;
  }
  const n = e.touches.length;
  const d = Math.max(n, 1);
  return [x / d, y / d, n];
}

/** `PanResponder` (React Native's): `{ panHandlers }` tracking a pan's
 * gesture state (`dx`, `vx`, ...) across the responder's events. */
export const PanResponder: { create(config: PanResponderCallbacks): PanResponderInstance } = {
  create(config: PanResponderCallbacks): PanResponderInstance {
    const gs = new PanState();
    const ask = (f: PanHandler<boolean> | undefined, e: GestureResponderEvent, fallback: boolean): boolean =>
      f === undefined ? fallback : f(e, gs);
    const tell = (f: PanHandler | undefined, e: GestureResponderEvent): void => {
      if (f !== undefined) f(e, gs);
    };
    const handlers: TouchProps = {
      onStartShouldSetResponderCapture: (e: GestureResponderEvent): boolean => {
        if (e.touches.length === 1) gs.reset(e);
        gs.numberActiveTouches = e.touches.length;
        return ask(config.onStartShouldSetPanResponderCapture, e, false);
      },
      onStartShouldSetResponder: (e: GestureResponderEvent): boolean => ask(config.onStartShouldSetPanResponder, e, false),
      onMoveShouldSetResponderCapture: (e: GestureResponderEvent): boolean => {
        gs.update(e);
        return ask(config.onMoveShouldSetPanResponderCapture, e, false);
      },
      onMoveShouldSetResponder: (e: GestureResponderEvent): boolean => {
        gs.update(e);
        return ask(config.onMoveShouldSetPanResponder, e, false);
      },
      // The gesture starts at the grant.
      onResponderGrant: (e: GestureResponderEvent): boolean => {
        gs.reset(e);
        tell(config.onPanResponderGrant, e);
        return ask(config.onShouldBlockNativeResponder, e, true);
      },
      onResponderReject: (e: GestureResponderEvent): void => tell(config.onPanResponderReject, e),
      onResponderStart: (e: GestureResponderEvent): void => {
        gs.update(e);
        tell(config.onPanResponderStart, e);
      },
      onResponderMove: (e: GestureResponderEvent): void => {
        gs.update(e);
        tell(config.onPanResponderMove, e);
      },
      onResponderEnd: (e: GestureResponderEvent): void => {
        gs.update(e);
        tell(config.onPanResponderEnd, e);
      },
      onResponderRelease: (e: GestureResponderEvent): void => {
        try {
          tell(config.onPanResponderRelease, e);
        } finally {
          gs.stateID = ++panStates;
        }
      },
      onResponderTerminate: (e: GestureResponderEvent): void => {
        try {
          tell(config.onPanResponderTerminate, e);
        } finally {
          gs.stateID = ++panStates;
        }
      },
      onResponderTerminationRequest: (e: GestureResponderEvent): boolean =>
        ask(config.onPanResponderTerminationRequest, e, true),
    };
    return { panHandlers: handlers };
  },
};

// ----- the platform -----

/** What the platform reports, as `platformJson()` gives it. */
interface PlatformFacts {
  name: string;
  os: OS;
  version: string;
  idiom: "phone" | "pad" | "mac" | "tv" | "desktop" | "terminal";
  desktop: boolean;
  catalyst: boolean;
}

const facts: PlatformFacts = JSON.parse(platformJson());

class Platform implements PlatformInfo {
  readonly name: string = facts.name;
  readonly os: OS = facts.os;
  readonly version: string = facts.version;
  readonly idiom: "phone" | "pad" | "mac" | "tv" | "desktop" | "terminal" = facts.idiom;
  readonly desktop: boolean = facts.desktop;
  readonly catalyst: boolean = facts.catalyst;

  // `spec` read by name (its platforms are any names): dynamic.
  select<T>(spec: any): T | undefined {
    const keys: string[] = [this.name, this.os, this.desktop ? "desktop" : "mobile"];
    if (this.os !== "web") keys.push("native");
    keys.push("default");
    for (const key of keys) {
      const value: T | undefined = spec[key];
      if (value !== undefined) return value;
    }
    return undefined;
  }
}

export const platform: PlatformInfo = new Platform();

// What the platform reports, by kind, bumped when it changes. The accessors
// read computeds of their own part, so that a change of one (the window's
// size as it is dragged, the numbers of the performance monitor every
// second) does not make what reads another run again.

/** The window, the appearance, the user's settings, the lifecycle. */
const environment = signal<number>(0);
/** The design tokens. */
const tokens = signal<number>(0);
/** The performance monitor and what it measured. */
const monitor = signal<number>(0);
/** What the user gives input with. */
const modality = signal<number>(0);

function bump(s: Signal<number>): void {
  s.update((n: number): number => n + 1);
}

setEnvironmentListener((what: string): void => {
  if (what === "tokens") {
    tokenValues.clear();
    bump(tokens);
  } else if (what === "monitor") bump(monitor);
  else if (what === "modality") bump(modality);
  else bump(environment);
});

const colorScheme$ = computed<"light" | "dark">((): "light" | "dark" => {
  environment();
  return colorSchemeName() === "dark" ? "dark" : "light";
});
export const colorScheme: Accessor<"light" | "dark"> = (): "light" | "dark" => colorScheme$();

/** Whether the user asked for less motion (reactive). */
/** The environment's facts the accessors below read, as `environmentJson()` gives them. */
interface EnvironmentFacts {
  window: Size;
  safeArea: Edges;
  keyboard: { height: number; duration: number };
  fontScale: number;
  pixelRatio: number;
  locale: string;
  horizontalSizeClass: SizeClass;
  verticalSizeClass: SizeClass;
  screenReader: boolean;
  lifecycle: "active" | "inactive" | "background";
}

/** The environment now, read again when the platform reports a change. */
const facts$ = computed<EnvironmentFacts>((): EnvironmentFacts => {
  environment();
  return JSON.parse<EnvironmentFacts>(environmentJson());
});

const windowSize$ = computed<Size>((): Size => facts$().window, {
  equals: (a: Size, b: Size): boolean => a.width === b.width && a.height === b.height,
});
export const windowSize: Accessor<Size> = (): Size => windowSize$();
const safeArea$ = computed<Edges>((): Edges => facts$().safeArea, {
  equals: (a: Edges, b: Edges): boolean =>
    a.top === b.top && a.right === b.right && a.bottom === b.bottom && a.left === b.left,
});
export const safeArea: Accessor<Edges> = (): Edges => safeArea$();
interface KeyboardFrame {
  height: number;
  duration: number;
}
const keyboardFrame$ = computed<KeyboardFrame>((): KeyboardFrame => facts$().keyboard, {
  equals: (a: KeyboardFrame, b: KeyboardFrame): boolean => a.height === b.height && a.duration === b.duration,
});
export const keyboardFrame: Accessor<{ height: number; duration: number }> = (): { height: number; duration: number } =>
  keyboardFrame$();
/** The insets of the page or dialog around (`nsh:navigation` provides
 * them), else the surface's safe area. */
export function safeAreaInsets(): Accessor<Edges> {
  const found = lookup(insetsKey);
  return found.found ? (found.value as Accessor<Edges>) : safeArea;
}
const fontScale$ = computed<number>((): number => facts$().fontScale);
export const fontScale: Accessor<number> = (): number => fontScale$();
const pixelRatio$ = computed<number>((): number => facts$().pixelRatio);
export const pixelRatio: Accessor<number> = (): number => pixelRatio$();
const locale$ = computed<string>((): string => facts$().locale);
export const locale: Accessor<string> = (): string => locale$();
const horizontalSizeClass$ = computed<SizeClass>((): SizeClass => facts$().horizontalSizeClass);
export const horizontalSizeClass: Accessor<SizeClass> = (): SizeClass => horizontalSizeClass$();
const verticalSizeClass$ = computed<SizeClass>((): SizeClass => facts$().verticalSizeClass);
export const verticalSizeClass: Accessor<SizeClass> = (): SizeClass => verticalSizeClass$();
const screenReader$ = computed<boolean>((): boolean => facts$().screenReader);
export const screenReaderEnabled: Accessor<boolean> = (): boolean => screenReader$();
type Lifecycle = "active" | "inactive" | "background";
const lifecycle$ = computed<Lifecycle>((): Lifecycle => facts$().lifecycle);
export const lifecycle: Accessor<"active" | "inactive" | "background"> = (): "active" | "inactive" | "background" =>
  lifecycle$();
/** What the user last gave the surface input with (reactive), `null`
 * until the first input. */
export const inputModality: Accessor<"keyboard" | "pointer" | null> = (): "keyboard" | "pointer" | null => {
  modality();
  const name = inputModalityName();
  return name === "keyboard" ? "keyboard" : name === "pointer" ? "pointer" : null;
};

/** Shows the app in `scheme`'s appearance (`"system"`: the system's). */
export function setColorScheme(scheme: "light" | "dark" | "system"): void {
  if (!setAppearance(scheme)) throw new TypeError('setColorScheme: expected "light", "dark" or "system"');
  bump(environment);
}

/** The app as it was built: `nsh.json`'s `"id"`, `"name"`, `"version"`
 * and `"build"` (a development build). */
export function appInfo(): AppInfo {
  return JSON.parse<AppInfo>(appInfoJson());
}

/** `props` split in two: the properties `keys` names, and the others.
 * Reads stay live (each property of either part reads `props`'s). */
export function split<T extends object, K extends readonly (keyof T)[]>(
  props: T,
  keys: K,
): [Pick<T, K[number]>, Omit<T, K[number]>] {
  const source: any = props;
  const picked: any = {};
  const rest: any = {};
  const names: string[] = [];
  for (const k of keys) names.push(String(k));
  for (const name of Object.keys(source)) {
    const target: any = names.includes(name) ? picked : rest;
    Object.defineProperty(target, name, { get: (): any => source[name], enumerable: true });
  }
  return [picked as Pick<T, K[number]>, rest as Omit<T, K[number]>];
}

// ----- design tokens -----

/** The tokens read, by name (`dark ` before it in the dark appearance). */
const tokenValues: Map<string, any> = new Map<string, any>();

/** The design token `name` of the app's theme in the appearance shown
 * (reactive): a color as `#rrggbbaa`, a number, a font family. */
export function token<K extends keyof Tokens>(name: K): Tokens[K] {
  tokens();
  const dark = colorScheme$() === "dark";
  const key = dark ? `dark ${name}` : name;
  let value: any = tokenValues.get(key);
  if (value === undefined) {
    value = JSON.parse<any>(tokenJson(name, dark));
    tokenValues.set(key, value);
  }
  return value as Tokens[K];
}

// ----- the performance monitor -----

/** Whether the platform's performance monitor measures (reactive). */
export const fpsEnabled: Accessor<boolean> = (): boolean => {
  monitor();
  return perfMonitor();
};

/** What the performance monitor measured last (reactive), `null` while
 * it does not measure. */
const perfStats$ = computed<PerfStats | null>((): PerfStats | null => {
  monitor();
  return JSON.parse<PerfStats | null>(perfStatsJson());
});
export const perfStats: Accessor<PerfStats | null> = (): PerfStats | null => perfStats$();

/** Asks the platform to turn its performance monitor on or off;
 * `fpsEnabled()` follows what it did. */
export function setFpsEnabled(enabled: boolean): void {
  setPerfMonitor(enabled);
}

/** How the performance monitor shows. */
export function setFpsMode(mode: FpsMode): void {
  setPerfMonitorMode(mode);
}

const reduceMotion$ = computed<boolean>((): boolean => {
  environment();
  return reduceMotionNow();
});
export const reduceMotion: Accessor<boolean> = (): boolean => reduceMotion$();

// ----- the embedding app (`host`) -----

/** An `Error` with a `code` (`ERR_NSH_HOST_ERROR`, ...). */
function codeError(message: string, code: string): Error {
  const e = new Error(message);
  const any: any = e;
  any.code = code;
  return e;
}

/** A name the embedding app's handlers go by: 1 to 128 characters. */
function checkName(name: string): void {
  if (name.length === 0 || name.length > 128) throw new TypeError(`invalid host name "${name}"`);
}

/** Events kept until a listener of their name is added. */
const INBOX_LIMIT = 256;

/** `host`: the channel with the app embedding nsh (calls, posts, events
 * and launch parameters). Calls wait for their answers without a timeout
 * and `capabilities.host` is not checked yet (docs/nsh-integration.md in
 * the ts-lite repository). */
class HostChannel {
  readonly params: any = JSON.parse(hostParams());
  private listeners: Map<string, ((data: any) => void)[]> = new Map();
  private inbox: { name: string; data: any }[] = [];
  private calls: Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }> = new Map();
  private nextId = 1;

  constructor() {
    setHostListener((kind: string, key: string, data: string): void => this.receive(kind, key, data));
  }

  available(): boolean {
    return hostAvailable();
  }

  on<T = unknown>(name: string, listener: (data: T) => void): () => void {
    const f = (data: any): void => listener(data);
    let list = this.listeners.get(name);
    if (list === undefined) {
      list = [];
      this.listeners.set(name, list);
    }
    list.push(f);
    // What came before the first listener, once the code adding it ran.
    if (this.inbox.some((m) => m.name === name)) {
      Promise.resolve().then((): void => {
        const kept = this.inbox.filter((m) => m.name === name);
        this.inbox = this.inbox.filter((m) => m.name !== name);
        for (const m of kept) this.emit(m.name, m.data);
      });
    }
    const stop = (): void => {
      const now = this.listeners.get(name);
      if (now === undefined) return;
      const i = now.indexOf(f);
      if (i >= 0) now.splice(i, 1);
    };
    onCleanup(stop);
    return stop;
  }

  call<T = unknown>(name: string, data?: unknown, options?: { timeout?: number }): Promise<T> {
    return new Promise<T>((resolve: (v: T) => void, reject: (e: Error) => void): void => {
      if (name.length === 0 || name.length > 128) {
        reject(new TypeError(`invalid host name "${name}"`));
        return;
      }
      if (!hostAvailable()) {
        reject(codeError(`no host answers "${name}" on this platform`, "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM"));
        return;
      }
      const id = this.nextId++;
      this.calls.set(id, { resolve: (v: any): void => resolve(v), reject });
      const why = hostCall(id, name, JSON.stringify(data === undefined ? null : data));
      if (why !== "") {
        this.calls.delete(id);
        reject(codeError(why, "ERR_NSH_HOST_ERROR"));
      }
    });
  }

  post(name: string, data?: unknown): void {
    checkName(name);
    hostPost(name, JSON.stringify(data === undefined ? null : data));
  }

  private emit(name: string, data: any): void {
    const list = this.listeners.get(name);
    if (list === undefined) return;
    for (const f of list.slice()) f(data);
  }

  private receive(kind: string, key: string, json: string): void {
    if (kind === "event") {
      const data: any = JSON.parse(json);
      const list = this.listeners.get(key);
      if (list === undefined || list.length === 0) {
        this.inbox.push({ name: key, data });
        if (this.inbox.length > INBOX_LIMIT) this.inbox.shift();
        return;
      }
      this.emit(key, data);
      return;
    }
    const id = Number(key);
    const call = this.calls.get(id);
    if (call === undefined) return;
    this.calls.delete(id);
    if (kind === "reply") call.resolve(JSON.parse(json));
    else call.reject(codeError(json, "ERR_NSH_HOST_ERROR"));
  }
}

export const host: HostChannel = new HostChannel();

// ----- native components of the embedding app -----

/** `on` + the event's name capitalized (`tap`: `onTap`). */
function handlerName(event: string): string {
  return event.length === 0 ? "on" : "on" + event[0].toUpperCase() + event.slice(1);
}

/** The component of native component `name` the embedding app registers:
 * its own props go as `$name`, its events to `on<Event>` handlers, the rest
 * as on a view. */
export function nativeComponent<P extends object = {}, E extends object = {}>(
  name: string,
  spec: NativeComponentSpec<P, E>,
): (props: NativeComponentProps<P, E>) => JSX.Element {
  const render = nativeRenderer("native", name, spec.props, spec.events);
  return (props: NativeComponentProps<P, E>): JSX.Element => render(props);
}

/** The component of the GPU views the renderer a UI set registered as
 * `name` draws: a native component's props and events, and children over
 * what it draws. */
export function gpuView<P extends object = {}, E extends object = {}>(
  name: string,
  spec: NativeComponentSpec<P, E>,
): (props: GpuViewProps<P, E>) => JSX.Element {
  const render = nativeRenderer("gpuview", name, spec.props, spec.events);
  return (props: GpuViewProps<P, E>): JSX.Element => render(props);
}

/** Renders element `tag` of native component `name` from props (`gpuview`:
 * with its children). */
function nativeRenderer(
  tag: string,
  name: string,
  props: readonly string[],
  events: readonly string[] | undefined,
): (props: any) => JSX.Element {
  const own: string[] = [];
  for (const k of props) own.push(k);
  const names: string[] = [];
  if (events !== undefined) for (const k of events) names.push(k);
  const skip: Record<string, number> = { children: 1 };
  for (const k of own) skip[k] = 1;
  for (const e of names) skip[handlerName(e)] = 1;
  return (p: any): JSX.Element => {
    const node = element(tag);
    prop(node, "component", name);
    spread(node, p, skip);
    if (tag === "gpuview") insert(node, (): any => p.children);
    for (const key of own) bindProp(node, "$" + key, (): any => p[key]);
    if (names.length > 0) {
      prop(node, "onNativeEvent", (e: { name: string; data: any }): void => {
        const handler: any = p[handlerName(e.name)];
        if (typeof handler === "function") handler(e.data);
      });
    }
    return node;
  };
}
