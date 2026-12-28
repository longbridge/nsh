// `nsh:globals`: the web globals nsh's apps call that ts-lite has not got
// and that need no module of their own: frames, DOM errors, events and
// abort signals, as global declarations (a project global file) typed as
// nsh declares them. `requestAnimationFrame` callbacks wait here for the
// next display frame, which `nsh:rt` runs. (The other web globals are
// modules a file using one imports: `web_globals` in lib.rs.)

/** What the globals keep. */
class __NshGlobals {
  /** The `requestAnimationFrame` callbacks waiting, by handle. */
  frames: Map<number, (time: number) => void> = new Map<number, (time: number) => void>();
  lastFrame = 0;
}

// ts-lite runs a global file's code after the modules the app imports
// (`nsh:rt`, and any that request a frame as they load), and before the
// app's module: what they kept stays (`__nshKept` reads the variable
// before it is initialized).
var __nshState: __NshGlobals | undefined = __nshKept();

function __nshKept(): __NshGlobals | undefined {
  return __nshState;
}

/** What the globals keep (made on first use). */
function __nshGlobals(): __NshGlobals {
  let state = __nshState;
  if (state === undefined) {
    state = new __NshGlobals();
    __nshState = state;
  }
  return state;
}

/** Calls `callback` once the code running now returned. */
function queueMicrotask(callback: () => void): void {
  __queueMicrotask(callback);
}

/** Calls `callback` at the next display frame with the frame's time
 * (`performance.now()` when it began); returns its handle. */
function requestAnimationFrame(callback: (time: number) => void): number {
  const g = __nshGlobals();
  g.lastFrame++;
  g.frames.set(g.lastFrame, callback);
  return g.lastFrame;
}

/** Withdraws the callback of `handle`, if it has not run. */
function cancelAnimationFrame(handle: number): void {
  __nshGlobals().frames.delete(handle);
}

/** Runs the callbacks requested so far with `time`; those they request
 * wait for the next frame. */
function __nshRunFrames(time: number): void {
  const g = __nshGlobals();
  const due = g.frames;
  g.frames = new Map<number, (time: number) => void>();
  due.forEach((f: (time: number) => void): void => {
    f(time);
  });
}

/** Whether callbacks wait for a frame. */
function __nshWantsFrame(): boolean {
  return __nshGlobals().frames.size > 0;
}

// ----- DOMException, Event, EventTarget, AbortSignal -----

/** The legacy codes of the DOM's error names. */
function __nshDomCode(name: string): number {
  switch (name) {
    case "IndexSizeError":
      return 1;
    case "InvalidCharacterError":
      return 5;
    case "NotFoundError":
      return 8;
    case "NotSupportedError":
      return 9;
    case "InvalidStateError":
      return 11;
    case "SyntaxError":
      return 12;
    case "InvalidAccessError":
      return 15;
    case "TypeMismatchError":
      return 17;
    case "SecurityError":
      return 18;
    case "NetworkError":
      return 19;
    case "AbortError":
      return 20;
    case "QuotaExceededError":
      return 22;
    case "TimeoutError":
      return 23;
    case "DataCloneError":
      return 25;
    default:
      return 0;
  }
}

class DOMException extends Error {
  static readonly INDEX_SIZE_ERR = 1;
  static readonly DOMSTRING_SIZE_ERR = 2;
  static readonly HIERARCHY_REQUEST_ERR = 3;
  static readonly WRONG_DOCUMENT_ERR = 4;
  static readonly INVALID_CHARACTER_ERR = 5;
  static readonly NO_DATA_ALLOWED_ERR = 6;
  static readonly NO_MODIFICATION_ALLOWED_ERR = 7;
  static readonly NOT_FOUND_ERR = 8;
  static readonly NOT_SUPPORTED_ERR = 9;
  static readonly INUSE_ATTRIBUTE_ERR = 10;
  static readonly INVALID_STATE_ERR = 11;
  static readonly SYNTAX_ERR = 12;
  static readonly INVALID_MODIFICATION_ERR = 13;
  static readonly NAMESPACE_ERR = 14;
  static readonly INVALID_ACCESS_ERR = 15;
  static readonly VALIDATION_ERR = 16;
  static readonly TYPE_MISMATCH_ERR = 17;
  static readonly SECURITY_ERR = 18;
  static readonly NETWORK_ERR = 19;
  static readonly ABORT_ERR = 20;
  static readonly URL_MISMATCH_ERR = 21;
  static readonly QUOTA_EXCEEDED_ERR = 22;
  static readonly TIMEOUT_ERR = 23;
  static readonly INVALID_NODE_TYPE_ERR = 24;
  static readonly DATA_CLONE_ERR = 25;
  readonly code: number;
  constructor(message?: string, name?: string) {
    super(message ?? "");
    this.name = name ?? "Error";
    this.code = __nshDomCode(this.name);
  }
  get [Symbol.toStringTag](): string {
    return "DOMException";
  }
  get INDEX_SIZE_ERR(): number {
    return 1;
  }
  get DOMSTRING_SIZE_ERR(): number {
    return 2;
  }
  get HIERARCHY_REQUEST_ERR(): number {
    return 3;
  }
  get WRONG_DOCUMENT_ERR(): number {
    return 4;
  }
  get INVALID_CHARACTER_ERR(): number {
    return 5;
  }
  get NO_DATA_ALLOWED_ERR(): number {
    return 6;
  }
  get NO_MODIFICATION_ALLOWED_ERR(): number {
    return 7;
  }
  get NOT_FOUND_ERR(): number {
    return 8;
  }
  get NOT_SUPPORTED_ERR(): number {
    return 9;
  }
  get INUSE_ATTRIBUTE_ERR(): number {
    return 10;
  }
  get INVALID_STATE_ERR(): number {
    return 11;
  }
  get SYNTAX_ERR(): number {
    return 12;
  }
  get INVALID_MODIFICATION_ERR(): number {
    return 13;
  }
  get NAMESPACE_ERR(): number {
    return 14;
  }
  get INVALID_ACCESS_ERR(): number {
    return 15;
  }
  get VALIDATION_ERR(): number {
    return 16;
  }
  get TYPE_MISMATCH_ERR(): number {
    return 17;
  }
  get SECURITY_ERR(): number {
    return 18;
  }
  get NETWORK_ERR(): number {
    return 19;
  }
  get ABORT_ERR(): number {
    return 20;
  }
  get URL_MISMATCH_ERR(): number {
    return 21;
  }
  get QUOTA_EXCEEDED_ERR(): number {
    return 22;
  }
  get TIMEOUT_ERR(): number {
    return 23;
  }
  get INVALID_NODE_TYPE_ERR(): number {
    return 24;
  }
  get DATA_CLONE_ERR(): number {
    return 25;
  }
}

/** A reason that is no `Error` (`controller.abort("stop")`), where an
 * error is needed (ts-lite throws and rejects with errors only): it reads
 * as the reason. */
class __NshReason extends Error {
  readonly reason: any;
  constructor(reason: any) {
    super(String(reason));
    this.name = "";
    this.reason = reason;
  }
  toString(): string {
    return this.message;
  }
}

/** Reports what a listener threw as an uncaught exception (the others run
 * all the same). */
function __nshReport(e: Error): void {
  __queueMicrotask((): void => {
    throw e;
  });
}

/** `reason` as an error. */
function __nshError(reason: any): Error {
  return reason instanceof Error ? reason : new __NshReason(reason);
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
        if (typeof callback === "function") callback(event);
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
    if (this.__aborted) throw this.__error();
  }

  /** The reason as an error. */
  __error(): Error {
    return __nshError(this.__reason);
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
