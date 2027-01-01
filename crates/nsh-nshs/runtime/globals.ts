// `nsh:globals`: the web globals nsh's apps call that nshs has not got (or
// not as nsh has them) and that need no module of their own: the console,
// frames, DOM errors, events and abort signals, as global declarations (a
// project global file, which runs before the modules) typed as nsh declares
// them. `requestAnimationFrame` callbacks wait here for the
// next display frame, which `nsh:rt` runs. (The other web globals are
// modules a file using one imports: `WEB_GLOBALS` in sources.rs.)
import { log as __log, logs as __logs } from "native:nsh";

/** What the globals keep. */
class __NshGlobals {
  /** The `requestAnimationFrame` callbacks waiting, by handle. */
  frames: Map<number, (time: number) => void> = new Map<number, (time: number) => void>();
  lastFrame = 0;
}

const __nshState = new __NshGlobals();

// ----- console -----

type __NshLog = (...data: unknown[]) => void;

/** `value` as the console shows it (nsh-js's `console.rs`): strings as they
 * are, errors with their stack, functions by name, objects and arrays as
 * JSON. What its own getters and `toString` throw is dropped. */
function __nshShown(value: unknown): string {
  if (typeof value === "string") return value;
  if (typeof value === "symbol") return "";
  if (typeof value === "function") return `[Function ${(value as any).name || "(anonymous)"}]`;
  try {
    if (value instanceof Error) {
      const stack = value.stack ?? "";
      const frames = stack.indexOf("\n    at ");
      return `${value.name}: ${value.message}${frames < 0 ? "" : stack.slice(frames)}`;
    }
    if (typeof value === "object" && value !== null && !(value instanceof Promise)) {
      const json: string | undefined = JSON.stringify(value);
      if (json !== undefined) return json;
    }
  } catch {
    // (A cycle, or what a `toJSON` threw.)
  }
  try {
    return String(value);
  } catch {
    return "";
  }
}

/** Writes to the host's log at `level` (Rust's `log::Level`). */
function __nshLogger(level: number): __NshLog {
  return (...data: unknown[]): void => {
    if (__logs(level)) __log(level, data.map(__nshShown).join(" "));
  };
}

/** (An object, whose functions an app may replace; what the module
 * `console` exports.) */
const __nshConsole: { log: __NshLog; info: __NshLog; debug: __NshLog; warn: __NshLog; error: __NshLog } = {
  log: __nshLogger(3),
  info: __nshLogger(3),
  debug: __nshLogger(4),
  warn: __nshLogger(2),
  error: __nshLogger(1),
};
const console = __nshConsole;

// ----- Frames and microtasks -----

/** Calls `callback` once the code running now returned. */
function queueMicrotask(callback: () => void): void {
  __queueMicrotask(callback);
}

/** Calls `callback` at the next display frame with the frame's time
 * (`performance.now()` when it began); returns its handle. */
function requestAnimationFrame(callback: (time: number) => void): number {
  const g = __nshState;
  g.lastFrame++;
  g.frames.set(g.lastFrame, callback);
  return g.lastFrame;
}

/** Withdraws the callback of `handle`, if it has not run (none has
 * `undefined`, which code that never asked for a frame has). */
function cancelAnimationFrame(handle?: number | null): void {
  if (typeof handle === "number") __nshState.frames.delete(handle);
}

/** Runs the callbacks requested so far with `time`; those they request
 * wait for the next frame. */
function __nshRunFrames(time: number): void {
  const g = __nshState;
  const due = g.frames;
  g.frames = new Map<number, (time: number) => void>();
  due.forEach((f: (time: number) => void): void => {
    f(time);
  });
}

/** Whether callbacks wait for a frame. */
function __nshWantsFrame(): boolean {
  return __nshState.frames.size > 0;
}

// ----- Event, EventTarget, AbortSignal -----

/** Reports what a listener threw as an uncaught exception (the others run
 * all the same). */
function __nshReport(e: any): void {
  __queueMicrotask((): void => {
    throw e;
  });
}

type BufferSource = ArrayBuffer | ArrayBufferView;

type EventListenerOrEventListenerObject = ((event: Event) => void) | { handleEvent(event: Event): void };

interface AddEventListenerOptions {
  capture?: boolean;
  once?: boolean;
  passive?: boolean;
  signal?: AbortSignal;
}

interface EventInit {
  bubbles?: boolean;
  cancelable?: boolean;
  composed?: boolean;
}

class Event {
  static readonly NONE: 0 = 0;
  static readonly CAPTURING_PHASE: 1 = 1;
  static readonly AT_TARGET: 2 = 2;
  static readonly BUBBLING_PHASE: 3 = 3;
  readonly NONE: 0 = 0;
  readonly CAPTURING_PHASE: 1 = 1;
  readonly AT_TARGET: 2 = 2;
  readonly BUBBLING_PHASE: 3 = 3;
  readonly composed: boolean;
  readonly timeStamp: number;
  __type: string;
  __bubbles: boolean;
  __cancelable: boolean;
  __trusted = false;
  __target: EventTarget | null = null;
  __current: EventTarget | null = null;
  __dispatching = false;
  __canceled = false;
  __stopped = false;
  __stoppedNow = false;
  __passive = false;

  constructor(type: string, init?: EventInit) {
    // (Of `any`, without one.)
    const given: unknown = type;
    if (given === undefined) throw new TypeError("an Event needs a type");
    this.__type = String(type);
    this.__bubbles = init?.bubbles ?? false;
    this.__cancelable = init?.cancelable ?? false;
    this.composed = init?.composed ?? false;
    this.timeStamp = performance.now();
  }

  get type(): string {
    return this.__type;
  }
  get bubbles(): boolean {
    return this.__bubbles;
  }
  get cancelable(): boolean {
    return this.__cancelable;
  }
  /** Whether the runtime dispatched it. */
  get isTrusted(): boolean {
    return this.__trusted;
  }
  get target(): EventTarget | null {
    return this.__target;
  }
  /** `target` (legacy). */
  get srcElement(): EventTarget | null {
    return this.__target;
  }
  get currentTarget(): EventTarget | null {
    return this.__current;
  }
  get eventPhase(): number {
    return this.__dispatching ? 2 : 0;
  }
  get defaultPrevented(): boolean {
    return this.__canceled;
  }
  get returnValue(): boolean {
    return !this.__canceled;
  }
  set returnValue(value: boolean) {
    if (!value) this.preventDefault();
  }
  get cancelBubble(): boolean {
    return this.__stopped;
  }
  set cancelBubble(value: boolean) {
    if (value) this.__stopped = true;
  }

  composedPath(): EventTarget[] {
    const current = this.__current;
    return current === null ? [] : [current];
  }
  preventDefault(): void {
    if (this.__cancelable && !this.__passive) this.__canceled = true;
  }
  stopPropagation(): void {
    this.__stopped = true;
  }
  stopImmediatePropagation(): void {
    this.__stopped = true;
    this.__stoppedNow = true;
  }
  /** Sets `type`, `bubbles` and `cancelable` of an event not dispatched
   * yet (legacy). */
  initEvent(type: string, bubbles?: boolean, cancelable?: boolean): void {
    if (this.__dispatching) return;
    this.__type = String(type);
    this.__bubbles = bubbles ?? false;
    this.__cancelable = cancelable ?? false;
    this.__canceled = false;
    this.__stopped = false;
    this.__stoppedNow = false;
    this.__trusted = false;
    this.__target = null;
  }
  get [Symbol.toStringTag](): string {
    return "Event";
  }
}

class CustomEvent<T = any> extends Event {
  readonly detail: T;
  constructor(type: string, init?: EventInit & { detail?: T }) {
    super(type, init);
    this.detail = (init?.detail ?? null) as T;
  }
  get [Symbol.toStringTag](): string {
    return "CustomEvent";
  }
}

/** A listener an `EventTarget` holds: `callback`, or its handler
 * attribute's value (`onabort`) when null. */
class __NshListener {
  readonly type: string;
  callback: EventListenerOrEventListenerObject | null;
  readonly capture: boolean;
  readonly once: boolean;
  readonly passive: boolean;
  removed = false;
  constructor(type: string, callback: EventListenerOrEventListenerObject | null, capture: boolean, once: boolean, passive: boolean) {
    this.type = type;
    this.callback = callback;
    this.capture = capture;
    this.once = once;
    this.passive = passive;
  }
}

class EventTarget {
  __listeners: __NshListener[] = [];
  /** The handler attributes (`onabort`), whose listeners run in the order
   * they were first set. */
  __handlers: Map<string, (event: any) => void> | null = null;

  addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: AddEventListenerOptions | boolean): void {
    if (listener === null || listener === undefined) return;
    let capture = false;
    let once = false;
    let passive = false;
    let signal: AbortSignal | undefined = undefined;
    if (typeof options === "boolean") capture = options;
    else if (options !== undefined) {
      capture = options.capture ?? false;
      once = options.once ?? false;
      passive = options.passive ?? false;
      signal = options.signal;
    }
    if (signal !== undefined && signal.aborted) return;
    for (const l of this.__listeners) {
      if (l.type === type && l.capture === capture && l.callback === listener) return;
    }
    const entry = new __NshListener(type, listener, capture, once, passive);
    this.__listeners.push(entry);
    signal?.__addAlgorithm((): void => this.__remove(entry));
  }

  removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: { capture?: boolean } | boolean): void {
    if (listener === null || listener === undefined) return;
    const capture = typeof options === "boolean" ? options : options?.capture ?? false;
    for (const l of this.__listeners) {
      if (l.type === type && l.capture === capture && l.callback === listener) {
        this.__remove(l);
        return;
      }
    }
  }

  __remove(entry: __NshListener): void {
    entry.removed = true;
    const i = this.__listeners.indexOf(entry);
    if (i >= 0) this.__listeners.splice(i, 1);
  }

  /** The value of handler attribute `on<type>`. */
  __handler(type: string): ((event: any) => void) | null {
    return this.__handlers?.get(type) ?? null;
  }

  __setHandler(type: string, handler: ((event: any) => void) | null): void {
    const handlers = this.__handlers ?? new Map<string, (event: any) => void>();
    this.__handlers = handlers;
    const known = handlers.has(type);
    if (handler !== null && handler !== undefined) {
      handlers.set(type, handler);
      if (!known) this.__listeners.push(new __NshListener(type, null, false, false, false));
    } else if (known) {
      handlers.delete(type);
      const entry = this.__listeners.find((l: __NshListener): boolean => l.type === type && l.callback === null);
      if (entry !== undefined) this.__remove(entry);
    }
  }

  /** Runs the listeners of `event.type` (no tree: the target's only);
   * whether none cancelled it. */
  dispatchEvent(event: Event): boolean {
    if (!((event as any) instanceof Event)) throw new TypeError("dispatchEvent needs an Event");
    return this.__dispatch(event, false);
  }

  /** Dispatches an event of the runtime's own. */
  __fire(event: Event): void {
    this.__dispatch(event, true);
  }

  __dispatch(event: Event, trusted: boolean): boolean {
    if (event.__dispatching) throw new DOMException("The event is already being dispatched.", "InvalidStateError");
    event.__trusted = trusted;
    event.__dispatching = true;
    event.__target = this;
    event.__current = this;
    this.__phase(event, true);
    this.__phase(event, false);
    event.__dispatching = false;
    event.__current = null;
    event.__stopped = false;
    event.__stoppedNow = false;
    return !event.__canceled;
  }

  /** Runs the capturing listeners, or the others. */
  __phase(event: Event, capture: boolean): void {
    if (event.__stopped) return;
    const type = event.__type;
    // (Those there now; one removed meanwhile does not run.)
    const due = this.__listeners.filter((l: __NshListener): boolean => l.type === type && l.capture === capture);
    for (const l of due) {
      if (l.removed) continue;
      if (l.once) this.__remove(l);
      const callback = l.callback ?? this.__handler(type);
      if (callback === null) continue;
      event.__passive = l.passive;
      try {
        if (typeof callback === "function") callback.call(this, event);
        else callback.handleEvent(event);
      } catch (e) {
        __nshReport(e);
      }
      event.__passive = false;
      if (event.__stoppedNow) return;
    }
  }
  get [Symbol.toStringTag](): string {
    return "EventTarget";
  }
}

class AbortSignal extends EventTarget {
  __aborted = false;
  __reason: any = undefined;
  __algorithms: Set<() => void> = new Set<() => void>();
  /** `AbortSignal.any`'s: the signals it was made from (which know it
   * weakly). */
  __sources: AbortSignal[] | null = null;
  __dependents: WeakRef<AbortSignal>[] = [];

  get aborted(): boolean {
    return this.__aborted;
  }
  get reason(): any {
    return this.__reason;
  }
  get onabort(): ((event: Event) => void) | null {
    return this.__handler("abort");
  }
  set onabort(handler: ((event: Event) => void) | null) {
    this.__setHandler("abort", handler);
  }

  throwIfAborted(): void {
    if (this.__aborted) throw this.__reason;
  }

  /** Runs `f` when the signal aborts (fetch's, listeners'); returns what
   * withdraws it. */
  __addAlgorithm(f: () => void): () => void {
    if (this.__aborted) return (): void => {};
    this.__algorithms.add(f);
    return (): void => {
      this.__algorithms.delete(f);
    };
  }

  __abort(reason: any): void {
    if (this.__aborted) return;
    this.__aborted = true;
    this.__reason = reason === undefined ? new DOMException("signal is aborted without reason", "AbortError") : reason;
    const dependents: AbortSignal[] = [];
    for (const weak of this.__dependents) {
      const s = weak.deref();
      if (s === undefined || s.__aborted) continue;
      s.__aborted = true;
      s.__reason = this.__reason;
      dependents.push(s);
    }
    this.__dependents = [];
    this.__abortSteps();
    for (const s of dependents) s.__abortSteps();
  }

  __abortSteps(): void {
    const algorithms = this.__algorithms;
    this.__algorithms = new Set<() => void>();
    for (const f of algorithms) {
      try {
        f();
      } catch (e) {
        __nshReport(e);
      }
    }
    this.__fire(new Event("abort"));
  }

  /** A signal aborted already, with `reason`. */
  static abort(reason?: any): AbortSignal {
    const s = new AbortSignal();
    s.__abort(reason);
    return s;
  }

  /** A signal that aborts after `milliseconds` with a `TimeoutError`. */
  static timeout(milliseconds: number): AbortSignal {
    if (!Number.isFinite(milliseconds) || milliseconds < 0) throw new TypeError("the timeout must be a non-negative number");
    const s = new AbortSignal();
    setTimeout((): void => s.__abort(new DOMException("signal timed out", "TimeoutError")), milliseconds);
    return s;
  }

  /** A signal that aborts when the first of `signals` does, with its reason. */
  static any(signals: Iterable<AbortSignal>): AbortSignal {
    const s = new AbortSignal();
    const list = [...signals];
    for (const from of list) {
      if (!from.__aborted) continue;
      s.__aborted = true;
      s.__reason = from.__reason;
      return s;
    }
    const sources: AbortSignal[] = [];
    for (const from of list) {
      // (A dependent signal's sources stand for it.)
      for (const source of from.__sources ?? [from]) {
        if (sources.includes(source)) continue;
        sources.push(source);
        // (Those collected are dropped now and then.)
        if (source.__dependents.length > 32) {
          source.__dependents = source.__dependents.filter((weak: WeakRef<AbortSignal>): boolean => weak.deref() !== undefined);
        }
        source.__dependents.push(new WeakRef<AbortSignal>(s));
      }
    }
    s.__sources = sources;
    return s;
  }
  get [Symbol.toStringTag](): string {
    return "AbortSignal";
  }
}

class AbortController {
  readonly signal: AbortSignal = new AbortSignal();
  abort(reason?: any): void {
    this.signal.__abort(reason);
  }
  get [Symbol.toStringTag](): string {
    return "AbortController";
  }
}
