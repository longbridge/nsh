// `nsh`: the API apps write against, on nshs (the part implemented so
// far; see docs/nsh-integration.md in the nshs repository).
import {
  batch as batchFn,
  currentOwner,
  hotHooks,
  memo,
  onCleanup,
  root,
  inEffect,
  untracked as untrackedFn,
  userEffect,
  lookup,
  provide,
  Cell,
  track,
  write,
} from "nsh-reactive";
import { bindProp, element, handler, insert, prop, setRootHandler, spread } from "nsh:rt";
import { firstScheme, mountRoot, ownScheme, schemesUsed } from "nsh:windows";
import {
  accentIn,
  appInfoJson,
  colorScheme as colorSchemeName,
  environmentJson,
  hostAvailable,
  inputModality as inputModalityName,
  hostParams,
  perfMonitor,
  perfStatsJson,
  platformJson,
  setEnvironmentListener,
  reportsWrites as hostReportsWrites,
  reportUncaught,
  reportWrite,
  setHostListener,
  setPerfMonitor,
  setAppearance,
  setAppFontScale,
  setAppTheme,
  setPerfMonitorMode,
  setSnapMargin,
  tokenJson,
} from "native:nsh";
import { reduceMotion as reduceMotionNow } from "native:nsh-animated";
import { nativeSet } from "nsh:natives";
import { insetsKey } from "nsh:navigation";
import { computedOrResource, linkedSignal as linkedSignalImpl, resource as resourceImpl } from "nsh:resource";
import { host as platformHost, Image as imageModule, WebView as webViewModule } from "nsh:rust:impl";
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
  LocaleSettings,
  NativeComponentProps,
  NativeComponentSpec,
  NetworkState,
  PerfStats,
  PlatformInfo,
  ReservedRegion,
  Resource,
  ResourceInfo,
  ResourceOptions,
  ResourceSource,
  SizeClass,
  Theme,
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
export { Canvas, CanvasGradient, CanvasRenderingContext2D, OffscreenCanvas, Path2D } from "nsh:canvas";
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

const reportsWrites = hostReportsWrites();
/** The signals written in effects that were reported, and where. */
const reported = new WeakSet<object>();
const reportedAt = new Set<string>();

/** The stack here (an error has one once it is thrown). */
function callers(): string {
  try {
    throw new Error();
  } catch (e) {
    return e.stack ?? "";
  }
}

/** Debug builds: reports, once, that the app writes `cell` in an effect. */
function noteWrite(cell: object): void {
  if (!inEffect() || reported.has(cell)) return;
  reported.add(cell);
  const stack = callers();
  if (reportedAt.has(stack)) return;
  reportedAt.add(stack);
  reportWrite(stack);
}

export function signal<T>(): Signal<T | undefined>;
export function signal<T>(value: T, options?: SignalOptions<T>): Signal<T>;
export function signal<T>(given?: T, options?: SignalOptions<T>): Signal<T> {
  const value = given as T;
  const cell = new Cell<T>(value, equalsOf<T>(options), always<T>(options));
  const read = (): T => {
    track(cell);
    return cell.value;
  };
  read.set = (next: T): void => {
    if (reportsWrites) noteWrite(cell);
    write(cell, next);
  };
  read.update = (fn: (value: T) => T): void => {
    if (reportsWrites) noteWrite(cell);
    write(cell, fn(cell.value));
  };
  return read;
}

// (One implementation: a resource when `fn` gives a promise, `nsh:resource`.)
export function computed<T>(fn: (info: ResourceInfo) => Promise<T>, options: ResourceOptions<T> & { initialValue: T }): InitializedResource<T>;
export function computed<T>(fn: (info: ResourceInfo) => Promise<T>, options?: ResourceOptions<T>): Resource<T>;
export function computed<T>(fn: (previous: T | undefined) => T, options?: SignalOptions<T>): Accessor<T>;
// (Generic: a memo's accessor is made as a function of the type its readers
// call, without conversions; and in what `fn` takes, the load's info or the
// value before.)
export function computed<R, A>(fn: (arg: A) => R, options?: any): any {
  return computedOrResource<R, A>(fn, options, equalsOf<R>(options), always<R>(options));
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
export { ErrorBoundary } from "nsh:rt";

export function effect(fn: () => void | (() => void)): void {
  const hooks = hotHooks();
  if (hooks !== null && currentOwner() === null && hooks.running()) {
    // Made by a module's top-level code, with no owner: it goes when a new
    // version of the module runs.
    root((dispose: () => void): void => {
      hooks.undo(dispose);
      effect(fn);
    });
    return;
  }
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

/** (Returns `fn`: QuickJS's does, undeclared.) */
export function cleanup(fn: () => void): () => void {
  onCleanup(fn);
  return fn;
}

export interface Context<T> {
  (): T;
  key: object;
  Provider: (props: { value: T; children?: JSX.Element }) => JSX.Element;
}

export function context<T>(defaultValue: T): Context<T> {
  const key = {};
  let otherwise = defaultValue;
  const read = (): T => {
    const found = lookup(key);
    return found.found ? (found.value as T) : otherwise;
  };
  const hooks = hotHooks();
  if (hooks !== null) {
    hooks.context(
      key,
      (): unknown => otherwise,
      (value: any): void => {
        otherwise = value;
      },
    );
  }
  read.key = key;
  // `<Ctx.Provider value={…}>`: an owner that sets the value (once), then
  // reads the children under it, again when an expression among them changes.
  read.Provider = (props: { value: T; children?: JSX.Element }): JSX.Element =>
    memo<JSX.Element>(
      (): JSX.Element => {
        provide(key, untrackedFn((): T => props.value));
        return props.children;
      },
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
  const hooks = hotHooks();
  const kept = hooks === null ? null : hooks.reuse(app, props !== undefined);
  if (kept !== null) return kept;
  const remove = root((dispose: () => void): (() => void) => {
    mountRoot((): any => app(props === undefined ? {} : props));
    return dispose;
  });
  if (hooks !== null) hooks.mounted(app, remove);
  return remove;
}

// The primitives: compiled in place by the JSX compiler (`src/jsx`); their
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
export { list as List } from "nsh:list";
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
    // (A platform of its own name first; each key is read once.)
    const keys: string[] = this.name === this.os ? [this.os] : [this.name, this.os];
    keys.push(this.desktop ? "desktop" : "mobile");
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

/** Equality of what a window may have of its own: `===`, but that the first
 * window got a color scheme of its own is a change, once, so that what read
 * the app's runs again and reads its window's. */
function sameInWindows<T>(): (a: T, b: T) => boolean {
  let known = false;
  return (a: T, b: T): boolean => {
    const same = a === b && known === firstScheme.value;
    known = firstScheme.value;
    return same;
  };
}

/** The app's color scheme. (A `memo`, and `schemesUsed` asked before anything
 * else: `token()` and components read it over and over.) */
const colorScheme$: () => "light" | "dark" = memo<"light" | "dark">(
  (): "light" | "dark" => {
    environment();
    track(firstScheme);
    return colorSchemeName() === "dark" ? "dark" : "light";
  },
  sameInWindows<"light" | "dark">(),
  false,
);
/** The window's own, else the app's. */
export const colorScheme: Accessor<"light" | "dark"> = (): "light" | "dark" =>
  schemesUsed ? (ownScheme() ?? colorScheme$()) : colorScheme$();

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
  accentColor: string | null;
  reservedRegions: ReservedRegion[];
  localeSettings: LocaleSettings;
  network: NetworkState;
  wakeCount: number;
  shaders: boolean;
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
/** Whether two values of the environment read the same. */
function sameJson(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}
const accentColor$: () => string | null = memo<string | null>(
  (): string | null => {
    track(firstScheme);
    return facts$().accentColor;
  },
  sameInWindows<string | null>(),
  false,
);
/** In the shade of the color scheme the window shows. */
export const accentColor: Accessor<string | null> = (): string | null => {
  const shown = accentColor$();
  if (!schemesUsed || shown === null) return shown;
  const own = ownScheme();
  if (own === null) return shown;
  return accentIn(own === "dark");
};
const reservedRegions$ = computed<readonly ReservedRegion[]>((): readonly ReservedRegion[] => facts$().reservedRegions, {
  equals: sameJson,
});
export const reservedRegions: Accessor<readonly ReservedRegion[]> = (): readonly ReservedRegion[] => reservedRegions$();
const localeSettings$ = computed<LocaleSettings>((): LocaleSettings => facts$().localeSettings, { equals: sameJson });
export const localeSettings: Accessor<LocaleSettings> = (): LocaleSettings => localeSettings$();
const network$ = computed<NetworkState>((): NetworkState => facts$().network, { equals: sameJson });
export const network: Accessor<NetworkState> = (): NetworkState => network$();
const wakeCount$ = computed<number>((): number => facts$().wakeCount);
export const wakeCount: Accessor<number> = (): number => wakeCount$();
const shaders$ = computed<boolean>((): boolean => facts$().shaders);
export const shadersAvailable: Accessor<boolean> = (): boolean => shaders$();
/** What the user last gave the surface input with (reactive), `null`
 * until the first input. */
export const inputModality: Accessor<"keyboard" | "pointer" | null> = (): "keyboard" | "pointer" | null => {
  modality();
  const name = inputModalityName();
  return name === "keyboard" ? "keyboard" : name === "pointer" ? "pointer" : null;
};

/** What the environment says changed here (`setLocale`). */
export function environmentChanged(): void {
  bump(environment);
}

/** Shows the app in `scheme`'s appearance (`"system"`: the system's). */
export function setColorScheme(scheme: "light" | "dark" | "system"): void {
  if (!setAppearance(scheme)) throw new TypeError('setColorScheme: expected "light", "dark" or "system"');
  bump(environment);
}

/** Shows text at `scale` times its size (`"system"`: the system's scale). */
export function setFontScale(scale: number | "system"): void {
  if (scale === "system") {
    setAppFontScale(null);
    return;
  }
  // (Checked as the f32 the core keeps: 1e300 is no scale.)
  if (typeof scale !== "number" || !Number.isFinite(Math.fround(scale)) || !(Math.fround(scale) > 0)) {
    throw new TypeError('setFontScale: expected a finite number above 0 or "system"');
  }
  setAppFontScale(scale);
  bump(environment);
}

/** The distance overlays without a `margin` keep from the window's edges. */
export function setSnapToWindowMargin(points: number): void {
  if (typeof points !== "number" || !Number.isFinite(points) || points < 0) {
    throw new TypeError("setSnapToWindowMargin: expected a number of points, 0 or more");
  }
  setSnapMargin(points);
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
export function token<K extends keyof Tokens>(name: K): Tokens[K];
export function token(name: string): any {
  // (Any name: `token as any` reads what `setTheme` added.)
  tokens();
  const dark = colorScheme() === "dark";
  const key = dark ? `dark ${name}` : name;
  let value: any = tokenValues.get(key);
  if (value === undefined) {
    value = JSON.parse<any>(tokenJson(name, dark));
    // (None of the theme's.)
    if (value === null) value = undefined;
    tokenValues.set(key, value);
  }
  return value;
}

/** The app's theme from now on, as if `nsh.json` had it (`null`: the one it
 * was built with). */
export function setTheme(theme: Theme | null): void {
  if (theme !== null && theme !== undefined && typeof theme !== "object") {
    throw new TypeError("setTheme: expected a theme ({ cssVars }) or null");
  }
  const refused = setAppTheme(theme === null || theme === undefined ? null : JSON.stringify(theme));
  if (refused !== "") throw new TypeError(`setTheme: ${refused}`);
  tokenValues.clear();
  bump(tokens);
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

/** A name the embedding app's handlers go by: 1 to 128 characters. */
function checkName(name: string): void {
  if (name.length === 0 || name.length > 128) throw new TypeError(`invalid host name "${name}"`);
}

/** Events kept until a listener of their name is added. */
const INBOX_LIMIT = 256;

/** `host`: the channel with the app embedding nsh. Calls and posts are the
 * core's (`nsh-core`'s `runtime::host`: names, grants, timeouts, and where
 * they go); the events and launch parameters are the runtime's. */
class HostChannel {
  readonly params: any = JSON.parse(hostParams());
  private listeners: Map<string, ((data: any) => void)[]> = new Map();
  private inbox: { name: string; data: any }[] = [];
  private listening = 0;

  constructor() {
    setHostListener((name: string, data: string): void => this.receive(name, JSON.parse(data)));
  }

  available(): boolean {
    return hostAvailable();
  }

  on<T = unknown>(name: string, listener: (data: T) => void): () => void {
    checkName(name);
    const f = (data: any): void => listener(data);
    let list = this.listeners.get(name);
    if (list === undefined) {
      list = [];
      this.listeners.set(name, list);
    }
    list.push(f);
    // The events of a platform that has a host of its own (a web page's).
    if (this.listening++ === 0) {
      setRootHandler("onHost", (e: any): void => {
        if (e.type === "event" && typeof e.event === "string") this.emit(e.event, e.payload);
      });
    }
    // What came before the first listener, once the code adding it ran.
    if (this.inbox.some((m) => m.name === name)) {
      Promise.resolve().then((): void => {
        while (this.listens(name)) {
          const i = this.inbox.findIndex((m) => m.name === name);
          if (i < 0) break;
          this.emit(name, this.inbox.splice(i, 1)[0].data);
        }
      });
    }
    const stop = (): void => {
      const now = this.listeners.get(name);
      if (now === undefined) return;
      const i = now.indexOf(f);
      if (i < 0) return;
      now.splice(i, 1);
      if (--this.listening === 0) setRootHandler("onHost", undefined);
    };
    onCleanup(stop);
    return stop;
  }

  call<T = unknown>(name: string, data?: unknown, options?: { timeout?: number }): Promise<T> {
    return platformHost.call(name, data, options) as Promise<any>;
  }

  post(name: string, data?: unknown): void {
    checkName(name);
    if (hostAvailable()) platformHost.post(name, data);
  }

  private listens(name: string): boolean {
    const list = this.listeners.get(name);
    return list !== undefined && list.length > 0;
  }

  /** Calls the listeners of `name`, oldest first; one that throws is
   * reported and the others still run. */
  private emit(name: string, data: any): void {
    const list = this.listeners.get(name);
    if (list === undefined) return;
    for (const f of list.slice()) {
      try {
        batchFn((): void => f(data));
      } catch (e) {
        reportUncaught(e.stack ?? `${e.name}: ${e.message}`);
      }
    }
  }

  /** The embedding app's event `name`: to its listeners, or kept until one
   * is added. */
  private receive(name: string, data: any): void {
    if (this.listens(name)) {
      this.emit(name, data);
      return;
    }
    this.inbox.push({ name, data });
    if (this.inbox.length > INBOX_LIMIT) {
      const gone = this.inbox.splice(0, 1)[0];
      console.warn(
        `nsh/host: the app did not listen to the embedding app's events; the oldest kept ("${gone.name}") was dropped`,
      );
    }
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
      handler(node, "onNativeEvent", (e: { name: string; data: any }): void => {
        const call: any = p[handlerName(e.name)];
        if (typeof call === "function") call(e.data);
      });
    }
    return node;
  };
}

/** The exports of the UI set the embedding app registered as `specifier`,
 * as one object, the same on every call. */
export function nativeModule<T extends object>(specifier: string): T {
  const given: unknown = specifier;
  if (typeof given !== "string") throw new TypeError("nativeModule: a specifier string");
  const set = nativeSet(specifier);
  if (set === undefined) {
    throw new ReferenceError(
      `nativeModule: nothing is registered under "${specifier}"; the embedding app registers its functions as a UI set of that name (\`Registry::ui_set("${specifier}")\` in its engines' UI sets)`,
    );
  }
  return set as T;
}
