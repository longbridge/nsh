// `nsh:globals`: the web globals nsh's apps call that ts-lite has not got,
// as global declarations (a project global file), typed as nsh declares
// them (its globals.d.ts) where ts-lite can. `requestAnimationFrame`
// callbacks wait here for the next display frame, which `nsh:rt` runs
// (`setFrames`). A global file imports nothing: what reaches the host
// (`fetch`'s requests, blob bytes, URL parsing, random UUIDs) goes through
// the hooks `nsh:web` installs when the runtime starts (`__nshSetWeb`).

/** What the globals keep. */
class __NshGlobals {
  /** The `requestAnimationFrame` callbacks waiting, by handle. */
  frames: Map<number, (time: number) => void> = new Map<number, (time: number) => void>();
  lastFrame = 0;
  /** The host (`nsh:web`). */
  web: __NshWebHost | null = null;
  /** The blobs of the blob URLs made, by URL (`fetch` reads them). */
  blobUrls: Map<string, Blob> = new Map<string, Blob>();
  /** The requests in flight, by id. */
  fetches: Map<number, __NshFetch> = new Map<number, __NshFetch>();
  lastFetch = 0;
}

// ts-lite runs a global file's code after the modules the app imports
// (`nsh:rt`, which installs the host, and any that request a frame or a
// fetch as they load), and before the app's module: what they kept stays
// (`__nshKept` reads the variable before it is initialized).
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

// ----- the host (`nsh:web`) -----

/** What the `url` module's `URL` has: the global `URL` wraps one. */
interface __NshWhatwgUrl {
  href: string;
  readonly origin: string;
  protocol: string;
  username: string;
  password: string;
  host: string;
  hostname: string;
  port: string;
  pathname: string;
  search: string;
  hash: string;
  readonly searchParams: URLSearchParams;
}

/** The query of a `URL` (`url.searchParams`): the `url` module's
 * `URLSearchParams`. (No global constructor yet.) */
interface URLSearchParams {
  readonly size: number;
  append(name: string, value: string): void;
  delete(name: string, value?: string): void;
  get(name: string): string | null;
  getAll(name: string): string[];
  has(name: string, value?: string): boolean;
  set(name: string, value: string): void;
  sort(): void;
  toString(): string;
}

/** What `nsh:web` hands the globals (`native:web`'s functions, the `url`
 * module's parser). Bytes cross as arrays of numbers. */
interface __NshWebHost {
  /** Starts request `id` (JSON: method, url, headers, redirect, cache)
   * with `body`, or blob `blob`'s bytes from `start` to `end`. */
  fetchStart(id: number, request: string, body: number[], blob: number, start: number, end: number): void;
  fetchCancel(id: number): void;
  blobBytes(handle: number, start: number, end: number): number[];
  createObjectURL(handle: number, start: number, end: number, body: number[], type: string): string;
  revokeObjectURL(url: string): void;
  /** `{ type, bytes }` as JSON, `""` for an invalid URL. */
  dataUrl(url: string): string;
  decodeUtf8(bytes: number[]): string;
  encodeUtf8(text: string): number[];
  randomUUID(): string;
  /** Throws a `TypeError` for an invalid URL. */
  parseUrl(url: string, base: string | undefined): __NshWhatwgUrl;
  /** Opens a WebSocket to `url` (the `websocket` module's connection),
   * telling `sink` what happens. */
  webSocket(url: string, sink: __NshSocketSink): __NshSocketLink;
}

/** What a `WebSocket` hears of its connection. */
interface __NshSocketSink {
  opened(): void;
  text(data: string): void;
  binary(bytes: Uint8Array): void;
  /** The connection failed (an `error` event, then `closed`). */
  failed(): void;
  closed(code: number, reason: string, clean: boolean): void;
}

/** A `WebSocket`'s connection. */
interface __NshSocketLink {
  send(data: string | Uint8Array): void;
  close(code: number | undefined, reason: string | undefined): void;
}

/** Installs the host (`nsh:web`, at the runtime's start). */
function __nshSetWeb(host: __NshWebHost): void {
  __nshGlobals().web = host;
}

function __nshHost(): __NshWebHost {
  const host = __nshGlobals().web;
  if (host === null) throw new TypeError("the web globals need nsh's runtime (import from \"nsh\")");
  return host;
}

/** The bytes of `source` (`ArrayBuffer` or a view of one). */
function __nshBufferBytes(source: BufferSource): number[] {
  const view = source instanceof ArrayBuffer ? new Uint8Array(source) : new Uint8Array(source.buffer, source.byteOffset, source.byteLength);
  const out: number[] = [];
  const n = view.length;
  for (let i = 0; i < n; i++) out.push(view[i]);
  return out;
}

/** `bytes` in a new `ArrayBuffer`. */
function __nshArrayBuffer(bytes: number[]): ArrayBuffer {
  return new Uint8Array(bytes).buffer;
}

// ----- DOMException, Event, EventTarget -----

type BufferSource = ArrayBuffer | ArrayBufferView;

/** The legacy codes of the DOM's error names. */
function __nshDomCode(name: string): number {
  switch (name) {
    case "IndexSizeError":
      return 1;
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
  readonly code: number;
  constructor(message?: string, name?: string) {
    super(message ?? "");
    this.name = name ?? "Error";
    this.code = __nshDomCode(this.name);
  }
}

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
  readonly type: string;
  readonly bubbles: boolean;
  readonly cancelable: boolean;
  readonly composed: boolean;
  readonly isTrusted: boolean = false;
  readonly timeStamp: number;
  __target: EventTarget | null = null;
  __current: EventTarget | null = null;
  __phase = 0;
  __canceled = false;
  __stopped = false;
  __stoppedNow = false;
  __passive = false;

  constructor(type: string, init?: EventInit) {
    this.type = type;
    this.bubbles = init?.bubbles ?? false;
    this.cancelable = init?.cancelable ?? false;
    this.composed = init?.composed ?? false;
    this.timeStamp = performance.now();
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
    return this.__phase;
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
    if (this.cancelable && !this.__passive) this.__canceled = true;
  }
  stopPropagation(): void {
    this.__stopped = true;
  }
  stopImmediatePropagation(): void {
    this.__stopped = true;
    this.__stoppedNow = true;
  }
}

class CustomEvent<T = any> extends Event {
  readonly detail: T;
  constructor(type: string, init?: { bubbles?: boolean; cancelable?: boolean; composed?: boolean; detail?: T }) {
    super(type, init);
    this.detail = init?.detail as T;
  }
}

/** A listener an `EventTarget` holds. */
class __NshListener {
  readonly callback: EventListenerOrEventListenerObject;
  readonly capture: boolean;
  readonly once: boolean;
  readonly passive: boolean;
  removed = false;
  constructor(callback: EventListenerOrEventListenerObject, capture: boolean, once: boolean, passive: boolean) {
    this.callback = callback;
    this.capture = capture;
    this.once = once;
    this.passive = passive;
  }
}

class EventTarget {
  __listeners: Map<string, __NshListener[]> = new Map<string, __NshListener[]>();

  addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: AddEventListenerOptions | boolean): void {
    if (listener === null) return;
    let capture = false;
    let once = false;
    let passive = false;
    let signal: AbortSignal | null = null;
    if (typeof options === "boolean") capture = options;
    else if (options !== undefined) {
      capture = options.capture ?? false;
      once = options.once ?? false;
      passive = options.passive ?? false;
      signal = options.signal ?? null;
    }
    if (signal !== null && signal.aborted) return;
    let list = this.__listeners.get(type);
    if (list === undefined) {
      list = [];
      this.__listeners.set(type, list);
    }
    for (const l of list) if (l.callback === listener && l.capture === capture) return;
    const entry = new __NshListener(listener, capture, once, passive);
    list.push(entry);
    if (signal !== null) {
      signal.__addAlgorithm((): void => {
        this.__remove(type, entry);
      });
    }
  }

  removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: { capture?: boolean } | boolean): void {
    if (listener === null) return;
    const capture = typeof options === "boolean" ? options : options?.capture ?? false;
    const list = this.__listeners.get(type);
    if (list === undefined) return;
    for (const l of list) {
      if (l.callback === listener && l.capture === capture) {
        this.__remove(type, l);
        return;
      }
    }
  }

  __remove(type: string, entry: __NshListener): void {
    entry.removed = true;
    const list = this.__listeners.get(type);
    if (list === undefined) return;
    const i = list.indexOf(entry);
    if (i >= 0) list.splice(i, 1);
  }

  /** Runs the listeners of `event.type` (no tree: the target only);
   * whether no listener cancelled it. */
  dispatchEvent(event: Event): boolean {
    if (event.__phase !== 0) throw new DOMException("The event is being dispatched", "InvalidStateError");
    event.__target = this;
    event.__current = this;
    event.__phase = 2;
    event.__stopped = false;
    event.__stoppedNow = false;
    const list = this.__listeners.get(event.type);
    if (list !== undefined) {
      for (const l of list.slice()) {
        if (l.removed) continue;
        if (l.once) this.__remove(event.type, l);
        event.__passive = l.passive;
        const callback = l.callback;
        try {
          if (typeof callback === "function") callback(event);
          else callback.handleEvent(event);
        } catch (e) {
          console.error(e);
        }
        event.__passive = false;
        if (event.__stoppedNow) break;
      }
    }
    event.__current = null;
    event.__phase = 0;
    return !event.__canceled;
  }
}

// ----- AbortSignal, AbortController -----

class AbortSignal extends EventTarget {
  __aborted = false;
  __reason: any = undefined;
  __algorithms: Set<() => void> = new Set<() => void>();
  onabort: ((event: Event) => void) | null = null;

  get aborted(): boolean {
    return this.__aborted;
  }
  get reason(): any {
    return this.__reason;
  }

  throwIfAborted(): void {
    if (this.__aborted) throw this.__error();
  }

  /** The reason as an error (ts-lite throws and rejects with errors
   * only: another reason is wrapped in an `AbortError`). */
  __error(): Error {
    const reason: unknown = this.__reason;
    if (reason instanceof Error) return reason;
    const e = new DOMException(String(reason), "AbortError");
    return e;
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
    this.__reason = reason === undefined ? new DOMException("This operation was aborted", "AbortError") : reason;
    const algorithms = this.__algorithms;
    this.__algorithms = new Set<() => void>();
    algorithms.forEach((f: () => void): void => {
      f();
    });
    const event = new Event("abort");
    const handler = this.onabort;
    if (handler !== null) {
      try {
        handler(event);
      } catch (e) {
        console.error(e);
      }
    }
    this.dispatchEvent(event);
  }

  /** A signal aborted already, with `reason`. */
  static abort(reason?: any): AbortSignal {
    const s = new AbortSignal();
    s.__abort(reason);
    return s;
  }

  /** A signal that aborts after `milliseconds` with a `TimeoutError`. */
  static timeout(milliseconds: number): AbortSignal {
    const s = new AbortSignal();
    setTimeout((): void => {
      s.__abort(new DOMException("The operation timed out", "TimeoutError"));
    }, milliseconds);
    return s;
  }

  /** A signal that aborts when the first of `signals` does, with its reason. */
  static any(signals: AbortSignal[]): AbortSignal {
    const s = new AbortSignal();
    for (const from of signals) {
      if (from.aborted) {
        s.__abort(from.reason);
        return s;
      }
    }
    for (const from of signals) {
      from.__addAlgorithm((): void => {
        s.__abort(from.reason);
      });
    }
    return s;
  }
}

class AbortController {
  readonly signal: AbortSignal = new AbortSignal();
  abort(reason?: any): void {
    this.signal.__abort(reason);
  }
}

// ----- Blob, File -----

type BlobPart = BufferSource | Blob | string;

interface BlobPropertyBag {
  type?: string;
  endings?: "transparent" | "native";
}

interface FilePropertyBag extends BlobPropertyBag {
  lastModified?: number;
}

/** A type as `Blob` keeps it: ASCII lower case, empty when not printable
 * ASCII. */
function __nshBlobType(type: string | undefined): string {
  if (type === undefined) return "";
  for (let i = 0; i < type.length; i++) {
    const c = type.charCodeAt(i);
    if (c < 0x20 || c > 0x7e) return "";
  }
  return type.toLowerCase();
}

class Blob {
  /** Its bytes, when TypeScript holds them. */
  __bytes: number[] = [];
  /** The handle of the bytes Rust holds (a picked file's: from `__start`
   * to `__end`), 0 when TypeScript holds them. */
  __handle = 0;
  __start = 0;
  __end = 0;
  __type: string;

  constructor(blobParts?: BlobPart[], options?: BlobPropertyBag) {
    this.__type = __nshBlobType(options?.type);
    if (blobParts === undefined) return;
    const out: number[] = [];
    for (const part of blobParts) {
      let bytes: number[];
      if (typeof part === "string") bytes = __nshHost().encodeUtf8(part);
      else if (part instanceof Blob) bytes = part.__all();
      else bytes = __nshBufferBytes(part);
      for (const b of bytes) out.push(b);
    }
    this.__bytes = out;
  }

  get size(): number {
    return this.__handle !== 0 ? this.__end - this.__start : this.__bytes.length;
  }
  get type(): string {
    return this.__type;
  }

  /** Its bytes. */
  __all(): number[] {
    if (this.__handle === 0) return this.__bytes;
    return __nshHost().blobBytes(this.__handle, this.__start, this.__end);
  }

  slice(start?: number, end?: number, contentType?: string): Blob {
    const size = this.size;
    const at = (n: number | undefined, fallback: number): number => {
      if (n === undefined) return fallback;
      const i = Math.trunc(n);
      return i < 0 ? Math.max(size + i, 0) : Math.min(i, size);
    };
    const from = at(start, 0);
    const to = Math.max(at(end, size), from);
    const out = new Blob([], { type: contentType });
    if (this.__handle !== 0) {
      out.__handle = this.__handle;
      out.__start = this.__start + from;
      out.__end = this.__start + to;
    } else out.__bytes = this.__bytes.slice(from, to);
    return out;
  }

  arrayBuffer(): Promise<ArrayBuffer> {
    return Promise.resolve(__nshArrayBuffer(this.__all()));
  }
  bytes(): Promise<Uint8Array> {
    return Promise.resolve(new Uint8Array(this.__all()));
  }
  text(): Promise<string> {
    return Promise.resolve(__nshHost().decodeUtf8(this.__all()));
  }
}

class File extends Blob {
  readonly name: string;
  readonly lastModified: number;
  readonly webkitRelativePath: string = "";
  constructor(fileBits: BlobPart[], fileName: string, options?: FilePropertyBag) {
    super(fileBits, options);
    this.name = fileName;
    this.lastModified = options?.lastModified ?? Date.now();
  }
}

/** A blob (a file when `name` is not null) of the bytes Rust holds under
 * `handle` (`{ $blob }` from Rust: a picked file's). */
function __nshNativeBlob(handle: number, size: number, type: string, name: string | null, lastModified: number): Blob {
  const out: Blob = name === null ? new Blob([], { type }) : new File([], name, { type, lastModified });
  out.__handle = handle;
  out.__start = 0;
  out.__end = size;
  return out;
}

// ----- URL -----

class URL {
  __url: __NshWhatwgUrl;

  constructor(url: string | URL, base?: string | URL) {
    const b = base === undefined ? undefined : typeof base === "string" ? base : base.href;
    this.__url = __nshHost().parseUrl(typeof url === "string" ? url : url.href, b);
  }

  static canParse(url: string | URL, base?: string | URL): boolean {
    return URL.parse(url, base) !== null;
  }
  static parse(url: string | URL, base?: string | URL): URL | null {
    try {
      return new URL(url, base);
    } catch (e) {
      return null;
    }
  }

  /** A `blob:` URL `fetch` reads `blob` from, until revoked; an `<Image>`
   * of it shows it. */
  static createObjectURL(blob: Blob): string {
    const host = __nshHost();
    const url =
      blob.__handle !== 0
        ? host.createObjectURL(blob.__handle, blob.__start, blob.__end, [], blob.type)
        : host.createObjectURL(0, 0, 0, blob.__bytes, blob.type);
    __nshGlobals().blobUrls.set(url, blob);
    return url;
  }
  static revokeObjectURL(url: string): void {
    __nshGlobals().blobUrls.delete(url);
    __nshHost().revokeObjectURL(url);
  }

  get href(): string {
    return this.__url.href;
  }
  set href(value: string) {
    this.__url.href = value;
  }
  get origin(): string {
    return this.__url.origin;
  }
  get protocol(): string {
    return this.__url.protocol;
  }
  set protocol(value: string) {
    this.__url.protocol = value;
  }
  get username(): string {
    return this.__url.username;
  }
  set username(value: string) {
    this.__url.username = value;
  }
  get password(): string {
    return this.__url.password;
  }
  set password(value: string) {
    this.__url.password = value;
  }
  get host(): string {
    return this.__url.host;
  }
  set host(value: string) {
    this.__url.host = value;
  }
  get hostname(): string {
    return this.__url.hostname;
  }
  set hostname(value: string) {
    this.__url.hostname = value;
  }
  get port(): string {
    return this.__url.port;
  }
  set port(value: string) {
    this.__url.port = value;
  }
  get pathname(): string {
    return this.__url.pathname;
  }
  set pathname(value: string) {
    this.__url.pathname = value;
  }
  get search(): string {
    return this.__url.search;
  }
  set search(value: string) {
    this.__url.search = value;
  }
  get hash(): string {
    return this.__url.hash;
  }
  set hash(value: string) {
    this.__url.hash = value;
  }
  get searchParams(): URLSearchParams {
    return this.__url.searchParams;
  }
  toString(): string {
    return this.__url.href;
  }
  toJSON(): string {
    return this.__url.href;
  }
}

// ----- Headers -----

/** Headers, an object of names and values, or name-value pairs. (nsh
 * takes any iterable of pairs; ts-lite cannot type an array literal of
 * pairs as one yet.) */
type HeadersInit = Headers | Record<string, string> | [string, string][];

/** Whether `name` is an HTTP token (a header's name, a method). */
function __nshIsToken(name: string): boolean {
  if (name.length === 0) return false;
  for (let i = 0; i < name.length; i++) {
    const c = name.charCodeAt(i);
    const ok =
      (c >= 0x30 && c <= 0x39) || (c >= 0x41 && c <= 0x5a) || (c >= 0x61 && c <= 0x7a) || "!#$%&'*+-.^_`|~".indexOf(name.charAt(i)) >= 0;
    if (!ok) return false;
  }
  return true;
}

/** A header's value without HTTP whitespace around it; throws for one
 * with a line break or NUL. */
function __nshHeaderValue(value: string): string {
  const v = value.replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, "");
  if (/[\0\r\n]/.test(v)) throw new TypeError(`invalid header value: ${JSON.stringify(value)}`);
  return v;
}

function __nshHeaderName(name: string): string {
  if (!__nshIsToken(name)) throw new TypeError(`invalid header name: ${JSON.stringify(name)}`);
  return name.toLowerCase();
}

class Headers {
  /** Names (lower case) and values, in order; names may repeat. */
  __list: [string, string][] = [];
  /** A response's: changes throw. */
  __immutable = false;

  constructor(init?: HeadersInit) {
    if (init === undefined) return;
    if (init instanceof Headers) {
      for (const pair of init.__list) this.__list.push([pair[0], pair[1]]);
    } else if (Array.isArray(init)) {
      for (const pair of init) {
        if (pair.length !== 2) throw new TypeError("a header is a name and a value");
        this.append(pair[0], pair[1]);
      }
    } else {
      const record = init as Record<string, string>;
      for (const name of Object.keys(record)) this.append(name, record[name]);
    }
  }

  __check(): void {
    if (this.__immutable) throw new TypeError("these headers cannot change");
  }

  append(name: string, value: string): void {
    this.__check();
    this.__list.push([__nshHeaderName(name), __nshHeaderValue(value)]);
  }
  delete(name: string): void {
    this.__check();
    const n = __nshHeaderName(name);
    this.__list = this.__list.filter((pair: [string, string]): boolean => pair[0] !== n);
  }
  get(name: string): string | null {
    const n = __nshHeaderName(name);
    const values: string[] = [];
    for (const pair of this.__list) if (pair[0] === n) values.push(pair[1]);
    return values.length === 0 ? null : values.join(", ");
  }
  getSetCookie(): string[] {
    const out: string[] = [];
    for (const pair of this.__list) if (pair[0] === "set-cookie") out.push(pair[1]);
    return out;
  }
  has(name: string): boolean {
    const n = __nshHeaderName(name);
    for (const pair of this.__list) if (pair[0] === n) return true;
    return false;
  }
  set(name: string, value: string): void {
    this.__check();
    const n = __nshHeaderName(name);
    const v = __nshHeaderValue(value);
    const out: [string, string][] = [];
    let found = false;
    for (const pair of this.__list) {
      if (pair[0] !== n) out.push(pair);
      else if (!found) {
        out.push([n, v]);
        found = true;
      }
    }
    if (!found) out.push([n, v]);
    this.__list = out;
  }

  /** The pairs as iterated: sorted by name, the values of a name joined
   * (`set-cookie`'s apart). */
  __sorted(): [string, string][] {
    const names: string[] = [];
    for (const pair of this.__list) if (names.indexOf(pair[0]) < 0) names.push(pair[0]);
    names.sort();
    const out: [string, string][] = [];
    for (const n of names) {
      if (n === "set-cookie") {
        for (const v of this.getSetCookie()) out.push([n, v]);
      } else {
        const v = this.get(n);
        if (v !== null) out.push([n, v]);
      }
    }
    return out;
  }

  forEach(callback: (value: string, key: string, parent: Headers) => void, thisArg?: unknown): void {
    for (const pair of this.__sorted()) callback(pair[1], pair[0], this);
  }
  entries(): IterableIterator<[string, string]> {
    return this.__sorted().values();
  }
  keys(): IterableIterator<string> {
    return this.__sorted()
      .map((pair: [string, string]): string => pair[0])
      .values();
  }
  values(): IterableIterator<string> {
    return this.__sorted()
      .map((pair: [string, string]): string => pair[1])
      .values();
  }
  [Symbol.iterator](): IterableIterator<[string, string]> {
    return this.entries();
  }
}

// ----- bodies -----

/** What a request or a response is made with. (nsh also takes a
 * `ReadableStream`, `FormData` and `URLSearchParams`; ts-lite has not got
 * them yet.) */
type BodyInit = Blob | BufferSource | string;

/** A body: bytes TypeScript holds (arriving in chunks, for a response
 * from the network), or a blob whose bytes Rust holds. */
class __NshBody {
  chunks: number[][] = [];
  /** A blob whose bytes Rust holds (sent as they are). */
  blob: Blob | null = null;
  done = false;
  failed = false;
  error: Error | null = null;
  used = false;
  waiters: (() => void)[] = [];

  static of(bytes: number[]): __NshBody {
    const b = new __NshBody();
    b.chunks.push(bytes);
    b.done = true;
    return b;
  }

  push(bytes: number[]): void {
    if (!this.done) this.chunks.push(bytes);
  }
  __settle(): void {
    const waiters = this.waiters;
    this.waiters = [];
    for (const w of waiters) w();
  }
  end(): void {
    if (this.done) return;
    this.done = true;
    this.__settle();
  }
  fail(error: Error): void {
    if (this.done) return;
    this.done = true;
    this.failed = true;
    this.error = error;
    this.chunks = [];
    this.__settle();
  }

  /** All its bytes, as they are now (complete when `done`). */
  __bytes(): number[] {
    const blob = this.blob;
    if (blob !== null) return blob.__all();
    if (this.chunks.length === 1) return this.chunks[0];
    const out: number[] = [];
    for (const c of this.chunks) for (const b of c) out.push(b);
    return out;
  }

  /** Its bytes once all arrived; it is used then. */
  read(): Promise<number[]> {
    if (this.used) return Promise.reject(new TypeError("the body was used already"));
    this.used = true;
    return new Promise<number[]>((resolve: (bytes: number[]) => void, reject: (reason: Error) => void): void => {
      const settle = (): void => {
        const error = this.error;
        if (error !== null) reject(error);
        else resolve(this.__bytes());
      };
      if (this.done) settle();
      else this.waiters.push(settle);
    });
  }

  /** A copy of it, to be read apart (`clone()`). */
  copy(): __NshBody {
    const out = new __NshBody();
    out.blob = this.blob;
    out.chunks = this.chunks.slice();
    out.done = this.done;
    out.failed = this.failed;
    out.error = this.error;
    if (!this.done) {
      this.waiters.push((): void => {
        const error = this.error;
        if (error !== null) out.fail(error);
        else {
          out.chunks = this.chunks.slice();
          out.end();
        }
      });
    }
    return out;
  }
}

/** The body `init` makes and its type (`Content-Type` when the headers
 * set none). */
function __nshExtractBody(init: BodyInit): { body: __NshBody; type: string | null } {
  if (typeof init === "string") return { body: __NshBody.of(__nshHost().encodeUtf8(init)), type: "text/plain;charset=UTF-8" };
  if (init instanceof Blob) {
    const body = new __NshBody();
    if (init.__handle !== 0) body.blob = init;
    else body.chunks.push(init.__bytes);
    body.done = true;
    return { body, type: init.type === "" ? null : init.type };
  }
  return { body: __NshBody.of(__nshBufferBytes(init)), type: null };
}

/** `body`'s bytes once all arrived (none for no body). */
function __nshRead(body: __NshBody | null): Promise<number[]> {
  if (body === null) {
    const none: number[] = [];
    return Promise.resolve(none);
  }
  return body.read();
}

/** The JSON `text` holds. */
function __nshJson(text: Promise<string>): Promise<any> {
  return new Promise<any>((resolve: (value: any) => void, reject: (reason: Error) => void): void => {
    text.then((t: string): void => {
      let value: any = null;
      try {
        value = JSON.parse(t);
      } catch (e) {
        reject(e as Error);
        return;
      }
      resolve(value);
    }, reject);
  });
}

/** A body's type for `blob()`: its `Content-Type`, lower case. */
function __nshMime(headers: Headers): string {
  const v = headers.get("content-type");
  return v === null ? "" : __nshBlobType(v);
}

// ----- Request -----

interface RequestInit {
  method?: string;
  headers?: HeadersInit;
  body?: BodyInit | null;
  duplex?: "half";
  signal?: AbortSignal | null;
  /** "manual" gives the 3xx response itself. */
  redirect?: "follow" | "manual" | "error";
  credentials?: "omit" | "same-origin" | "include";
  cache?: "default" | "no-store" | "reload" | "no-cache" | "force-cache" | "only-if-cached";
  mode?: "same-origin" | "no-cors" | "cors";
  referrer?: string;
  referrerPolicy?: string;
  integrity?: string;
  keepalive?: boolean;
  priority?: "high" | "low" | "auto";
}

/** `method` as requests send it (the standard ones in upper case). */
function __nshMethod(method: string): string {
  if (!__nshIsToken(method)) throw new TypeError(`invalid method: ${JSON.stringify(method)}`);
  const upper = method.toUpperCase();
  if (upper === "CONNECT" || upper === "TRACE" || upper === "TRACK") throw new TypeError(`method ${method} is forbidden`);
  return ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"].indexOf(upper) >= 0 ? upper : method;
}

class Request {
  __method = "GET";
  __url = "";
  __headers: Headers = new Headers();
  __signal: AbortSignal = new AbortSignal();
  __redirect: "follow" | "manual" | "error" = "follow";
  __cache = "default";
  __credentials = "same-origin";
  __mode = "cors";
  __referrer = "about:client";
  __referrerPolicy = "";
  __integrity = "";
  __keepalive = false;
  __body: __NshBody | null = null;

  constructor(input: string | URL | Request, init?: RequestInit) {
    const from = input instanceof Request ? input : null;
    if (from !== null) {
      this.__method = from.__method;
      this.__url = from.__url;
      this.__headers = new Headers(from.__headers);
      this.__signal = from.__signal;
      this.__redirect = from.__redirect;
      this.__cache = from.__cache;
      this.__credentials = from.__credentials;
      this.__mode = from.__mode;
      this.__referrer = from.__referrer;
      this.__referrerPolicy = from.__referrerPolicy;
      this.__integrity = from.__integrity;
      this.__keepalive = from.__keepalive;
    } else {
      const href = typeof input === "string" ? input : (input as URL).href;
      let parsed: URL;
      try {
        parsed = new URL(href);
      } catch (e) {
        throw new TypeError(`Failed to parse URL from ${href}`);
      }
      if (parsed.username !== "" || parsed.password !== "") throw new TypeError(`${href} has credentials`);
      this.__url = parsed.href;
    }
    if (init === undefined) {
      if (from !== null) this.__body = from.__take();
      return;
    }
    if (init.method !== undefined) this.__method = __nshMethod(init.method);
    if (init.headers !== undefined) this.__headers = new Headers(init.headers);
    const signal = init.signal;
    if (signal !== undefined && signal !== null) this.__signal = signal;
    if (init.redirect !== undefined) this.__redirect = init.redirect;
    if (init.cache !== undefined) this.__cache = init.cache;
    if (init.credentials !== undefined) this.__credentials = init.credentials;
    if (init.mode !== undefined) this.__mode = init.mode;
    if (init.referrer !== undefined) this.__referrer = init.referrer;
    if (init.referrerPolicy !== undefined) this.__referrerPolicy = init.referrerPolicy;
    if (init.integrity !== undefined) this.__integrity = init.integrity;
    if (init.keepalive !== undefined) this.__keepalive = init.keepalive;
    const body = init.body;
    if (body !== undefined && body !== null) {
      if (this.__method === "GET" || this.__method === "HEAD") throw new TypeError(`a ${this.__method} request has no body`);
      const made = __nshExtractBody(body);
      this.__body = made.body;
      if (made.type !== null && !this.__headers.has("content-type")) this.__headers.append("content-type", made.type);
    } else if (body === undefined && from !== null) this.__body = from.__take();
  }

  /** The body of a request another is made from: the other's then. */
  __take(): __NshBody | null {
    const body = this.__body;
    if (body !== null && body.used) throw new TypeError("the request's body was used already");
    if (body !== null) this.__body = null;
    return body;
  }

  get method(): string {
    return this.__method;
  }
  get url(): string {
    return this.__url;
  }
  get headers(): Headers {
    return this.__headers;
  }
  get signal(): AbortSignal {
    return this.__signal;
  }
  get redirect(): "follow" | "manual" | "error" {
    return this.__redirect;
  }
  get cache(): string {
    return this.__cache;
  }
  get credentials(): string {
    return this.__credentials;
  }
  get mode(): string {
    return this.__mode;
  }
  get referrer(): string {
    return this.__referrer;
  }
  get referrerPolicy(): string {
    return this.__referrerPolicy;
  }
  get integrity(): string {
    return this.__integrity;
  }
  get keepalive(): boolean {
    return this.__keepalive;
  }
  get destination(): string {
    return "";
  }
  get isReloadNavigation(): boolean {
    return false;
  }
  get isHistoryNavigation(): boolean {
    return false;
  }
  get duplex(): "half" {
    return "half";
  }
  get bodyUsed(): boolean {
    const body = this.__body;
    return body !== null && body.used;
  }

  arrayBuffer(): Promise<ArrayBuffer> {
    return __nshRead(this.__body).then((b: number[]): ArrayBuffer => __nshArrayBuffer(b));
  }
  blob(): Promise<Blob> {
    const type = __nshMime(this.__headers);
    return __nshRead(this.__body).then((b: number[]): Blob => {
      const out = new Blob([], { type });
      out.__bytes = b;
      return out;
    });
  }
  bytes(): Promise<Uint8Array> {
    return __nshRead(this.__body).then((b: number[]): Uint8Array => new Uint8Array(b));
  }
  json(): Promise<any> {
    return __nshJson(this.text());
  }
  text(): Promise<string> {
    return __nshRead(this.__body).then((b: number[]): string => __nshHost().decodeUtf8(b));
  }
  clone(): Request {
    const body = this.__body;
    if (body !== null && body.used) throw new TypeError("the request's body was used already");
    const out = new Request(this);
    out.__body = body === null ? null : body.copy();
    this.__body = body;
    return out;
  }
}

// ----- Response -----

interface ResponseInit {
  status?: number;
  statusText?: string;
  headers?: HeadersInit;
}

/** Statuses whose responses have no body. */
function __nshNullBodyStatus(status: number): boolean {
  return status === 101 || status === 103 || status === 204 || status === 205 || status === 304;
}

function __nshRedirectStatus(status: number): boolean {
  return status === 301 || status === 302 || status === 303 || status === 307 || status === 308;
}

class Response {
  __type: "basic" | "default" | "error" = "default";
  __url = "";
  __redirected = false;
  __status: number;
  __statusText: string;
  __headers: Headers;
  __body: __NshBody | null = null;

  constructor(body?: BodyInit | null, init?: ResponseInit) {
    const status = init?.status ?? 200;
    if (status < 200 || status > 599 || Math.trunc(status) !== status) throw new RangeError(`status ${status} is not from 200 to 599`);
    const statusText = init?.statusText ?? "";
    if (/[\r\n]/.test(statusText)) throw new TypeError("invalid status text");
    this.__status = status;
    this.__statusText = statusText;
    const headers = init?.headers;
    this.__headers = headers === undefined ? new Headers() : new Headers(headers);
    if (body !== undefined && body !== null) {
      if (__nshNullBodyStatus(status)) throw new TypeError(`a response of status ${status} has no body`);
      const made = __nshExtractBody(body);
      this.__body = made.body;
      if (made.type !== null && !this.__headers.has("content-type")) this.__headers.append("content-type", made.type);
    }
  }

  /** A response of JSON `data`. */
  static json(data: unknown, init?: ResponseInit): Response {
    const text = JSON.stringify(data);
    if (text === undefined) throw new TypeError("the value has no JSON");
    const r = new Response(text, init);
    r.__headers.set("content-type", "application/json");
    return r;
  }
  /** A network error. */
  static error(): Response {
    const r = new Response(null, { status: 200 });
    r.__type = "error";
    r.__status = 0;
    r.__headers.__immutable = true;
    return r;
  }
  /** A redirect to `url`. */
  static redirect(url: string | URL, status?: number): Response {
    const s = status ?? 302;
    if (!__nshRedirectStatus(s)) throw new RangeError(`status ${s} is no redirect`);
    const href = new URL(typeof url === "string" ? url : url.href).href;
    const r = new Response(null, { status: s, headers: [["location", href]] });
    r.__headers.__immutable = true;
    return r;
  }

  get type(): "basic" | "default" | "error" {
    return this.__type;
  }
  get url(): string {
    return this.__url;
  }
  get redirected(): boolean {
    return this.__redirected;
  }
  get status(): number {
    return this.__status;
  }
  get ok(): boolean {
    return this.__status >= 200 && this.__status <= 299;
  }
  get statusText(): string {
    return this.__statusText;
  }
  get headers(): Headers {
    return this.__headers;
  }
  get bodyUsed(): boolean {
    const body = this.__body;
    return body !== null && body.used;
  }

  arrayBuffer(): Promise<ArrayBuffer> {
    return __nshRead(this.__body).then((b: number[]): ArrayBuffer => __nshArrayBuffer(b));
  }
  blob(): Promise<Blob> {
    const type = __nshMime(this.__headers);
    return __nshRead(this.__body).then((b: number[]): Blob => {
      const out = new Blob([], { type });
      out.__bytes = b;
      return out;
    });
  }
  bytes(): Promise<Uint8Array> {
    return __nshRead(this.__body).then((b: number[]): Uint8Array => new Uint8Array(b));
  }
  json(): Promise<any> {
    return __nshJson(this.text());
  }
  text(): Promise<string> {
    return __nshRead(this.__body).then((b: number[]): string => __nshHost().decodeUtf8(b));
  }
  clone(): Response {
    const body = this.__body;
    if (body !== null && body.used) throw new TypeError("the response's body was used already");
    const out = new Response(null, { status: 200 });
    out.__type = this.__type;
    out.__url = this.__url;
    out.__redirected = this.__redirected;
    out.__status = this.__status;
    out.__statusText = this.__statusText;
    out.__headers = new Headers(this.__headers);
    out.__headers.__immutable = this.__headers.__immutable;
    out.__body = body === null ? null : body.copy();
    return out;
  }
}

/** A response made here (a `data:` or `blob:` URL's). */
function __nshLocalResponse(url: string, bytes: number[], type: string): Response {
  const r = new Response(null, { status: 200, statusText: "OK", headers: [["content-type", type], ["content-length", String(bytes.length)]] });
  r.__type = "basic";
  r.__url = url;
  r.__body = __NshBody.of(bytes);
  r.__headers.__immutable = true;
  return r;
}

// ----- fetch -----

/** A `TypeError` of a request the app's capabilities do not grant. */
class __NshAccessError extends TypeError {
  readonly code: string = "ERR_ACCESS_DENIED";
  readonly permission: string = "network";
  readonly resource: string;
  constructor(message: string, resource: string) {
    super(message);
    this.resource = resource;
  }
}

/** A request in flight. */
class __NshFetch {
  resolve: (r: Response) => void;
  reject: (reason: Error) => void;
  /** Its response's body, once the head came. */
  body: __NshBody | null = null;
  responded = false;
  nullBody: boolean;
  redirectError: boolean;
  /** Withdraws the abort algorithm. */
  unlisten: () => void = (): void => {};
  constructor(resolve: (r: Response) => void, reject: (reason: Error) => void, nullBody: boolean, redirectError: boolean) {
    this.resolve = resolve;
    this.reject = reject;
    this.nullBody = nullBody;
    this.redirectError = redirectError;
  }
}

/** Ends request `id` with `error`: its promise rejects, its body errors. */
function __nshFailFetch(id: number, error: Error): void {
  const f = __nshGlobals().fetches.get(id);
  if (f === undefined) return;
  __nshGlobals().fetches.delete(id);
  f.unlisten();
  if (!f.responded) f.reject(error);
  const body = f.body;
  if (body !== null) body.fail(error);
}

/** HTTP through the platform's network stack (NSURLSession,
 * HttpURLConnection); `data:` and `blob:` URLs are answered locally, and
 * `asset:/` URLs with the app's bundled files. Bodies are read whole. */
function fetch(input: string | URL | Request, init?: RequestInit): Promise<Response> {
  return new Promise<Response>((resolve: (r: Response) => void, reject: (reason: Error) => void): void => {
    let request: Request;
    try {
      request = new Request(input, init);
    } catch (e) {
      reject(e as Error);
      return;
    }
    const signal = request.signal;
    if (signal.aborted) {
      reject(signal.__error());
      return;
    }
    const host = __nshHost();
    const url = request.url;
    const colon = url.indexOf(":");
    const scheme = colon < 0 ? "" : url.substring(0, colon).toLowerCase();
    const failed = (message: string): TypeError => new TypeError(`Network request failed: ${message}`);
    if (scheme === "data") {
      const json = host.dataUrl(url);
      if (json === "") {
        reject(failed("invalid data: URL"));
        return;
      }
      const v: any = JSON.parse(json);
      const bytes: number[] = v.bytes;
      const type: string = v.type;
      resolve(__nshLocalResponse(url, bytes, type));
      return;
    }
    if (scheme === "blob") {
      const hash = url.indexOf("#");
      const blob = request.method === "GET" ? __nshGlobals().blobUrls.get(hash < 0 ? url : url.substring(0, hash)) : undefined;
      if (blob === undefined) {
        reject(failed("no such blob"));
        return;
      }
      resolve(__nshLocalResponse(url, blob.__all(), blob.type));
      return;
    }
    if (scheme !== "http" && scheme !== "https" && scheme !== "asset") {
      reject(failed(`unsupported URL scheme \`${scheme}\``));
      return;
    }
    const headers: [string, string][] = request.headers.__list.slice();
    let accept = false;
    for (const pair of headers) if (pair[0] === "accept") accept = true;
    if (!accept) headers.push(["accept", "*/*"]);
    let body: __NshBody | null = null;
    try {
      body = request.__take();
    } catch (e) {
      reject(e as Error);
      return;
    }
    if (body !== null) body.used = true;
    const g = __nshGlobals();
    g.lastFetch++;
    const id = g.lastFetch;
    const entry = new __NshFetch(resolve, reject, request.method === "HEAD", request.redirect === "error");
    __nshGlobals().fetches.set(id, entry);
    entry.unlisten = signal.__addAlgorithm((): void => {
      if (!__nshGlobals().fetches.has(id)) return;
      host.fetchCancel(id);
      __nshFailFetch(id, signal.__error());
    });
    const hashAt = url.indexOf("#");
    const sent = JSON.stringify({
      method: request.method,
      url: hashAt < 0 ? url : url.substring(0, hashAt),
      headers,
      redirect: request.redirect,
      cache: request.cache,
    });
    const blob = body === null ? null : body.blob;
    if (blob !== null) host.fetchStart(id, sent, [], blob.__handle, blob.__start, blob.__end);
    else host.fetchStart(id, sent, body === null ? [] : body.__bytes(), 0, 0, 0);
  });
}

/** What happened to request `id` (`native:web`'s listener, through
 * `nsh:web`): `head` (JSON), `data` (bytes), `end`, `failed` (the
 * message), `refused` (JSON: message, url). */
function __nshFetchEvent(id: number, kind: string, json: string, bytes: number[]): void {
  const f = __nshGlobals().fetches.get(id);
  if (f === undefined) return;
  if (kind === "head") {
    if (f.responded) return;
    const head: any = JSON.parse(json);
    const status: number = head.status;
    if (f.redirectError && __nshRedirectStatus(status)) {
      __nshHost().fetchCancel(id);
      __nshFailFetch(id, new TypeError('Network request failed: the response was a redirect and redirect is "error"'));
      return;
    }
    const r = new Response(null, { status: 200 });
    r.__type = "basic";
    r.__url = head.url;
    r.__redirected = head.redirected;
    r.__status = status;
    r.__statusText = head.statusText;
    const list: [string, string][] = [];
    const pairs: any[] = head.headers;
    for (const p of pairs) {
      const name: string = p[0];
      const value: string = p[1];
      list.push([name, value]);
    }
    r.__headers.__list = list;
    r.__headers.__immutable = true;
    if (!f.nullBody && !__nshNullBodyStatus(status)) {
      const body = new __NshBody();
      f.body = body;
      r.__body = body;
    }
    f.responded = true;
    f.resolve(r);
  } else if (kind === "data") {
    const body = f.body;
    if (body !== null) body.push(bytes);
  } else if (kind === "end") {
    __nshGlobals().fetches.delete(id);
    f.unlisten();
    const body = f.body;
    if (body !== null) body.end();
  } else if (kind === "failed") {
    __nshFailFetch(id, new TypeError(`Network request failed: ${json}`));
  } else if (kind === "refused") {
    const v: any = JSON.parse(json);
    const message: string = v.message;
    const resource: string = v.url;
    __nshFailFetch(id, new __NshAccessError(`Network request failed: ${message}`, resource));
  }
}

// ----- crypto -----

/** The global `crypto`: what nsh's apps use of it. (nsh's has the `crypto`
 * module's hashes and random values and `subtle` too.) A namespace, so
 * that modules loading before the global file's code runs have it. */
namespace crypto {
  /** A random version 4 UUID, from the system's secure source. */
  export function randomUUID(): string {
    return __nshHost().randomUUID();
  }
}

// ----- WebSocket -----

interface MessageEventInit<T = any> extends EventInit {
  data?: T;
  origin?: string;
  lastEventId?: string;
}

class MessageEvent<T = any> extends Event {
  readonly data: T;
  readonly origin: string;
  readonly lastEventId: string;
  constructor(type: string, init?: MessageEventInit<T>) {
    super(type, init);
    this.data = init?.data as T;
    this.origin = init?.origin ?? "";
    this.lastEventId = init?.lastEventId ?? "";
  }
}

interface CloseEventInit extends EventInit {
  code?: number;
  reason?: string;
  wasClean?: boolean;
}

class CloseEvent extends Event {
  readonly code: number;
  readonly reason: string;
  readonly wasClean: boolean;
  constructor(type: string, init?: CloseEventInit) {
    super(type, init);
    this.code = init?.code ?? 0;
    this.reason = init?.reason ?? "";
    this.wasClean = init?.wasClean ?? false;
  }
}

type BinaryType = "blob" | "arraybuffer";

/** The WHATWG `WebSocket`, over the `websocket` module's connection (the
 * host's transport and its capability checks). Subprotocols and
 * extensions are not negotiated: `protocol` and `extensions` stay `""`. */
class WebSocket extends EventTarget {
  static readonly CONNECTING: 0 = 0;
  static readonly OPEN: 1 = 1;
  static readonly CLOSING: 2 = 2;
  static readonly CLOSED: 3 = 3;
  readonly CONNECTING: 0 = 0;
  readonly OPEN: 1 = 1;
  readonly CLOSING: 2 = 2;
  readonly CLOSED: 3 = 3;
  readonly url: string;
  readonly protocol: string = "";
  readonly extensions: string = "";
  readonly bufferedAmount: number = 0;
  binaryType: BinaryType = "blob";
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;
  __state = 0;
  __link: __NshSocketLink;

  constructor(url: string | URL, protocols?: string | string[]) {
    super();
    const href = typeof url === "string" ? url : url.href;
    const parsed = new URL(href);
    if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") {
      throw new DOMException(`The URL's scheme must be "ws" or "wss": ${href}`, "SyntaxError");
    }
    if (parsed.hash !== "") {
      throw new DOMException("The URL contains a fragment identifier", "SyntaxError");
    }
    this.url = parsed.href;
    const socket = this;
    this.__link = __nshHost().webSocket(this.url, {
      opened: (): void => {
        if (socket.__state !== 0) return;
        socket.__state = 1;
        socket.__fire(new Event("open"), socket.onopen);
      },
      text: (data: string): void => {
        if (socket.__state !== 1) return;
        socket.__message(new MessageEvent<any>("message", { data: data, origin: socket.__origin() }));
      },
      binary: (bytes: Uint8Array): void => {
        if (socket.__state !== 1) return;
        const data: any = socket.binaryType === "arraybuffer" ? bytes.slice().buffer : new Blob([bytes]);
        socket.__message(new MessageEvent<any>("message", { data: data, origin: socket.__origin() }));
      },
      failed: (): void => {
        if (socket.__state === 3) return;
        socket.__fire(new Event("error"), socket.onerror);
      },
      closed: (code: number, reason: string, clean: boolean): void => {
        if (socket.__state === 3) return;
        socket.__state = 3;
        const event = new CloseEvent("close", { code: code, reason: reason, wasClean: clean });
        const handler = socket.onclose;
        if (handler !== null) {
          try {
            handler(event);
          } catch (e) {
            console.error(e);
          }
        }
        socket.dispatchEvent(event);
      },
    });
  }

  get readyState(): number {
    return this.__state;
  }

  send(data: string | ArrayBuffer | ArrayBufferView | Blob): void {
    if (this.__state === 0) throw new DOMException("Still in CONNECTING state", "InvalidStateError");
    if (this.__state !== 1) return;
    if (typeof data === "string") this.__link.send(data);
    else if (data instanceof Blob) this.__link.send(new Uint8Array(data.__all()));
    else this.__link.send(new Uint8Array(__nshBufferBytes(data)));
  }

  close(code?: number, reason?: string): void {
    if (code !== undefined && code !== 1000 && (code < 3000 || code > 4999)) {
      throw new DOMException(`The code must be 1000 or in 3000-4999: ${code}`, "InvalidAccessError");
    }
    if (reason !== undefined && __nshHost().encodeUtf8(reason).length > 123) {
      throw new DOMException("The reason must be at most 123 bytes", "SyntaxError");
    }
    if (this.__state === 2 || this.__state === 3) return;
    this.__state = 2;
    this.__link.close(code, reason);
  }

  __origin(): string {
    return new URL(this.url).origin;
  }

  __message(event: MessageEvent): void {
    const handler = this.onmessage;
    if (handler !== null) {
      try {
        handler(event);
      } catch (e) {
        console.error(e);
      }
    }
    this.dispatchEvent(event);
  }

  __fire(event: Event, handler: ((event: Event) => void) | null): void {
    if (handler !== null) {
      try {
        handler(event);
      } catch (e) {
        console.error(e);
      }
    }
    this.dispatchEvent(event);
  }
}
