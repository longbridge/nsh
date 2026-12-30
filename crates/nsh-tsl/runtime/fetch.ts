// `nsh:fetch`: `Blob`, `File` and `FormData`, `URL` with its blob URLs,
// `Headers`, `Request`, `Response` and `fetch`, typed as nsh declares them
// (nsh-js's `web/fetch.rs` and `web/blob.rs`, whose notes on how they
// differ from a browser's hold here too). An app that names one of them
// imports it from here (`WEB_GLOBALS` in lib.rs).
//
// A response's body is a byte stream filled as the platform's network
// stack delivers chunks (the request is paused while much waits unread),
// and a request's `ReadableStream` body is sent chunk by chunk as the
// stack asks for them. What happens to the requests comes to `onEvent`.
import {
  FetchGuard,
  NativeBlob,
  TypedBytes,
  createObjectUrl,
  decodeUtf8,
  fetchCancel,
  fetchFinish,
  fetchPause,
  fetchSend,
  fetchStart,
  headerParam,
  normalizeUrl,
  parseMultipart,
  requestUrl,
  revokeObjectUrl,
  setFetchListener,
} from "native:web";
import { URL as WhatwgURL, URLSearchParams } from "url";
import { setBlobs } from "nsh:dom";
import { bytesOf, utf8 } from "nsh:encoding";
import { ReadableByteStreamController, ReadableStream, ReadableStreamDefaultReader, ReadRequest } from "nsh:streams";

export { URLSearchParams };

function bytesText(bytes: Uint8Array): string {
  return decodeUtf8(bytesOf(bytes));
}

// ----- Blob, File -----

/** (Another value is one as its string.) */
export type BlobPart = BufferSource | Blob | string | number | boolean | null | undefined;

export interface BlobPropertyBag {
  type?: string;
  endings?: "transparent" | "native";
}

/** A type as `Blob` keeps it: ASCII lower case, empty when not printable
 * ASCII. */
function blobType(type: string | undefined): string {
  if (type === undefined) return "";
  for (let i = 0; i < type.length; i++) {
    const c = type.charCodeAt(i);
    if (c < 0x20 || c > 0x7e) return "";
  }
  return type.toLowerCase();
}

/** `parts` in one. */
function concat(parts: Uint8Array[]): Uint8Array {
  if (parts.length === 1) return parts[0];
  let length = 0;
  for (const p of parts) length += p.length;
  const out = new Uint8Array(length);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

function viewOf(source: BufferSource): Uint8Array {
  return source instanceof ArrayBuffer ? new Uint8Array(source) : new Uint8Array(source.buffer, source.byteOffset, source.byteLength);
}

const NO_BYTES = new Uint8Array(0);

/** A stream of `bytes` (a copy: the reader may write to them). */
function bytesStream(bytes: Uint8Array): ReadableStream<Uint8Array> {
  return new ReadableStream<Uint8Array>({
    type: "bytes",
    start(c: ReadableByteStreamController): void {
      if (bytes.length > 0) c.enqueue(bytes.slice());
      c.close();
    },
  });
}

export class Blob {
  /** Its bytes, which nothing writes to: a view of them when TypeScript
   * holds them, else a part of what Rust holds (a picked file's). */
  __view: Uint8Array = NO_BYTES;
  __native: NativeBlob | null = null;
  __start = 0;
  __end = 0;
  __type: string;

  constructor(blobParts?: Iterable<BlobPart>, options?: BlobPropertyBag) {
    const endings = options?.endings;
    if (endings !== undefined && endings !== "transparent" && endings !== "native") {
      throw new TypeError(`invalid endings \`${String(endings)}\``);
    }
    this.__type = blobType(options?.type);
    if (blobParts === undefined) return;
    const parts: Uint8Array[] = [];
    for (const part of blobParts) {
      if (part instanceof Blob) parts.push(part.__all());
      else if (part instanceof ArrayBuffer || ArrayBuffer.isView(part)) parts.push(viewOf(part));
      else {
        const text = String(part);
        parts.push(utf8(endings === "native" ? text.replace(/\r\n?/g, "\n") : text));
      }
    }
    // (One part's own bytes may change later.)
    if (parts.length > 0) this.__view = parts.length === 1 ? parts[0].slice() : concat(parts);
  }

  /** A blob of `bytes`, which nothing else writes to. */
  static __of(bytes: Uint8Array, type: string): Blob {
    const out = new Blob(undefined, { type });
    out.__view = bytes;
    return out;
  }

  get size(): number {
    return this.__native !== null ? this.__end - this.__start : this.__view.length;
  }
  get type(): string {
    return this.__type;
  }

  /** Its bytes (not to be written to). */
  __all(): Uint8Array {
    const native = this.__native;
    return native === null ? this.__view : new Uint8Array(__adoptBytes(native.bytes(this.__start, this.__end)));
  }

  slice(start?: number, end?: number, contentType?: string): Blob {
    const size = this.size;
    const at = (n: number | undefined, fallback: number): number => {
      if (n === undefined) return fallback;
      const i = Math.trunc(n) || 0;
      return i < 0 ? Math.max(size + i, 0) : Math.min(i, size);
    };
    const from = at(start, 0);
    const to = Math.max(at(end, size), from);
    const out = new Blob(undefined, { type: contentType });
    if (this.__native !== null) {
      out.__native = this.__native;
      out.__start = this.__start + from;
      out.__end = this.__start + to;
    } else out.__view = this.__view.subarray(from, to);
    return out;
  }

  arrayBuffer(): Promise<ArrayBuffer> {
    return this.bytes().then((b: Uint8Array): ArrayBuffer => b.buffer);
  }
  bytes(): Promise<Uint8Array> {
    return Promise.resolve(this.__native !== null ? this.__all() : this.__view.slice());
  }
  text(): Promise<string> {
    return Promise.resolve(bytesText(this.__all()));
  }
  stream(): ReadableStream<Uint8Array> {
    return bytesStream(this.__all());
  }
  get [Symbol.toStringTag](): string {
    return "Blob";
  }
}

export class File extends Blob {
  readonly name: string;
  readonly lastModified: number;
  readonly webkitRelativePath: string = "";
  constructor(fileBits: Iterable<BlobPart>, fileName: string, options?: BlobPropertyBag & { lastModified?: number }) {
    super(fileBits, options);
    this.name = String(fileName);
    const modified = options?.lastModified;
    this.lastModified = modified === undefined ? Date.now() : Math.trunc(modified) || 0;
  }
  get [Symbol.toStringTag](): string {
    return "File";
  }
}

/** A blob (a file when `name` is not null) of the bytes Rust holds as
 * `handle` (a picked file's). */
function nativeBlob(handle: number, size: number, type: string, name: string | null, lastModified: number): Blob {
  const out: Blob = name === null ? new Blob(undefined, { type }) : new File([], name, { type, lastModified });
  out.__native = new NativeBlob(handle);
  out.__end = size;
  return out;
}
setBlobs(nativeBlob);

// ----- FormData -----

export type FormDataEntryValue = File | string;

/** The entry of `value` named `name`. */
function formEntry(name: string, value: string | Blob | number | boolean | null | undefined, fileName: string | undefined): [string, FormDataEntryValue] {
  if (!(value instanceof Blob)) {
    if (fileName !== undefined) throw new TypeError("a filename needs a Blob value");
    return [String(name), String(value)];
  }
  if (value instanceof File && fileName === undefined) return [String(name), value];
  const type = value.type;
  const file =
    value instanceof File ? new File([], fileName ?? value.name, { type, lastModified: value.lastModified }) : new File([], fileName ?? "blob", { type });
  file.__view = value.__view;
  file.__native = value.__native;
  file.__start = value.__start;
  file.__end = value.__end;
  return [String(name), file];
}

export class FormData {
  __entries: [string, FormDataEntryValue][] = [];

  append(name: string, value: string | Blob | number | boolean | null | undefined, fileName?: string): void {
    this.__entries.push(formEntry(name, value, fileName));
  }
  set(name: string, value: string | Blob | number | boolean | null | undefined, fileName?: string): void {
    const entry = formEntry(name, value, fileName);
    const out: [string, FormDataEntryValue][] = [];
    let found = false;
    for (const e of this.__entries) {
      if (e[0] !== entry[0]) out.push(e);
      else if (!found) {
        out.push(entry);
        found = true;
      }
    }
    if (!found) out.push(entry);
    this.__entries = out;
  }
  delete(name: string): void {
    this.__entries = this.__entries.filter((e: [string, FormDataEntryValue]): boolean => e[0] !== name);
  }
  get(name: string): FormDataEntryValue | null {
    for (const e of this.__entries) if (e[0] === name) return e[1];
    return null;
  }
  getAll(name: string): FormDataEntryValue[] {
    const out: FormDataEntryValue[] = [];
    for (const e of this.__entries) if (e[0] === name) out.push(e[1]);
    return out;
  }
  has(name: string): boolean {
    return this.__entries.some((e: [string, FormDataEntryValue]): boolean => e[0] === name);
  }
  forEach(callback: (value: FormDataEntryValue, key: string, parent: FormData) => void, thisArg?: unknown): void {
    for (let i = 0; i < this.__entries.length; i++) callback(this.__entries[i][1], this.__entries[i][0], this);
  }
  entries(): IterableIterator<[string, FormDataEntryValue]> {
    return this.__entries.slice().values();
  }
  keys(): IterableIterator<string> {
    return this.__entries.map((e: [string, FormDataEntryValue]): string => e[0]).values();
  }
  values(): IterableIterator<FormDataEntryValue> {
    return this.__entries.map((e: [string, FormDataEntryValue]): FormDataEntryValue => e[1]).values();
  }
  [Symbol.iterator](): IterableIterator<[string, FormDataEntryValue]> {
    return this.entries();
  }

  /** It as `multipart/form-data`: the body and its type. */
  __encode(): Extracted {
    // (Each entry's bytes in one, and what they are as JSON.)
    const parts: Uint8Array[] = [];
    const about: { name: string; filename: string | null; type: string; size: number }[] = [];
    for (const [name, value] of this.__entries) {
      const bytes = value instanceof File ? value.__all() : utf8(value);
      const file = value instanceof File ? value : null;
      parts.push(bytes);
      about.push({ name, filename: file === null ? null : file.name, type: file === null ? "" : file.type, size: bytes.length });
    }
    const form = new TypedBytes("", JSON.stringify(about), bytesOf(parts.length === 0 ? NO_BYTES : concat(parts)));
    return { body: BodyData.of(new Uint8Array(__adoptBytes(form.take()))), type: form.type() };
  }

  /** The form in `bytes`, a body of type `type`. */
  static __decode(bytes: Uint8Array, type: string): FormData {
    const out = new FormData();
    const essence = type.split(";")[0].trim().toLowerCase();
    if (essence === "application/x-www-form-urlencoded") {
      new URLSearchParams(bytesText(bytes)).forEach((value: string, name: string): void => {
        out.__entries.push([name, value]);
      });
      return out;
    }
    if (essence !== "multipart/form-data") throw new TypeError("the body is not form data");
    const boundary = headerParam(type, "boundary");
    if (boundary === null) throw new TypeError("the multipart body has no boundary");
    const json = parseMultipart(bytesOf(bytes), boundary);
    if (json === null) throw new TypeError("the multipart body is malformed");
    const parts: { name: string; filename: string | null; type: string; start: number; end: number }[] = JSON.parse(json);
    for (const p of parts) {
      const value = bytes.subarray(p.start, p.end);
      if (p.filename === null) {
        out.__entries.push([p.name, bytesText(value)]);
        continue;
      }
      const file = new File([], p.filename, { type: p.type });
      file.__view = value;
      out.__entries.push([p.name, file]);
    }
    return out;
  }
  get [Symbol.toStringTag](): string {
    return "FormData";
  }
}

// ----- URL -----

/** The blobs of the blob URLs made, by URL (`fetch` reads them). */
const blobUrls = new Map<string, Blob>();

/** The `url` module's `URL`, with blob URLs. */
export class URL extends WhatwgURL {
  constructor(url: string | WhatwgURL, base?: string | WhatwgURL) {
    super(url, base);
  }
  static parse(url: string | WhatwgURL, base?: string | WhatwgURL): URL | null {
    return URL.canParse(url, base) ? new URL(url, base) : null;
  }

  /** A `blob:` URL `fetch` reads `blob` from, until revoked; an `<Image>`
   * of it shows it. */
  static createObjectURL(blob: Blob): string {
    const url = createObjectUrl(blob.__native, blob.__start, blob.__end, bytesOf(blob.__view), blob.type);
    blobUrls.set(url, blob);
    return url;
  }
  static revokeObjectURL(url: string): void {
    const key = url.split("#")[0];
    blobUrls.delete(key);
    revokeObjectUrl(key);
  }
  get [Symbol.toStringTag](): string {
    return "URL";
  }
}

// ----- Headers -----

export type HeadersInit = Headers | Record<string, string> | Iterable<[string, string]>;

/** Whether `name` is an HTTP token (a header's name, a method). */
function isToken(name: string): boolean {
  return /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(name);
}

/** A header's value without HTTP whitespace around it; throws for one
 * with a line break or NUL. */
function headerValue(value: string): string {
  const v = String(value).replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, "");
  if (/[\0\r\n]/.test(v)) throw new TypeError(`invalid header value: ${JSON.stringify(value)}`);
  return v;
}

function headerName(name: string): string {
  if (!isToken(name)) throw new TypeError(`invalid header name: ${JSON.stringify(name)}`);
  return name.toLowerCase();
}

export class Headers {
  /** Names (lower case) and values, in order; names may repeat. */
  __list: [string, string][] = [];
  /** A response's: changes throw. */
  __immutable = false;

  constructor(init?: HeadersInit) {
    if (init === undefined || init === null) return;
    if (init instanceof Headers) {
      for (const pair of init.__list) this.__list.push([pair[0], pair[1]]);
      return;
    }
    const value: any = init;
    if (typeof value !== "object") throw new TypeError("headers are an object or pairs");
    if (typeof value[Symbol.iterator] === "function") {
      for (const pair of value) {
        const p: any[] = Array.from(pair);
        if (p.length !== 2) throw new TypeError("a header is a name and a value");
        this.append(String(p[0]), String(p[1]));
      }
      return;
    }
    for (const name of Object.keys(value)) this.append(name, String(value[name]));
  }

  /** Those of a response from the network. */
  static __response(list: [string, string][]): Headers {
    const h = new Headers();
    h.__list = list;
    h.__immutable = true;
    return h;
  }

  __check(): void {
    if (this.__immutable) throw new TypeError("these headers cannot change");
  }

  append(name: string, value: string): void {
    const n = headerName(name);
    const v = headerValue(value);
    this.__check();
    this.__list.push([n, v]);
  }
  delete(name: string): void {
    const n = headerName(name);
    this.__check();
    this.__list = this.__list.filter((pair: [string, string]): boolean => pair[0] !== n);
  }
  get(name: string): string | null {
    return this.__get(headerName(name));
  }
  __get(name: string): string | null {
    let out: string | null = null;
    for (const pair of this.__list) if (pair[0] === name) out = out === null ? pair[1] : `${out}, ${pair[1]}`;
    return out;
  }
  getSetCookie(): string[] {
    const out: string[] = [];
    for (const pair of this.__list) if (pair[0] === "set-cookie") out.push(pair[1]);
    return out;
  }
  has(name: string): boolean {
    const n = headerName(name);
    return this.__list.some((pair: [string, string]): boolean => pair[0] === n);
  }
  set(name: string, value: string): void {
    const n = headerName(name);
    const v = headerValue(value);
    this.__check();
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
    const names = new Set<string>();
    for (const pair of this.__list) names.add(pair[0]);
    const out: [string, string][] = [];
    for (const n of [...names].sort()) {
      if (n === "set-cookie") for (const v of this.getSetCookie()) out.push([n, v]);
      else out.push([n, this.__get(n) ?? ""]);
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
  get [Symbol.toStringTag](): string {
    return "Headers";
  }
}

// ----- bodies -----

export type BodyInit = ReadableStream<Uint8Array> | Blob | BufferSource | FormData | URLSearchParams | string;

const CONSUMED = "Body has already been consumed";

/** A body: bytes known up front (until something asks for its stream; a
 * blob's, which Rust may hold), or a stream. */
class BodyData {
  bytes: Blob | null = null;
  stream: ReadableStream<Uint8Array> | null = null;
  /** Consumed while still bytes. */
  used = false;

  static of(bytes: Uint8Array): BodyData {
    const b = new BodyData();
    b.bytes = Blob.__of(bytes, "");
    return b;
  }

  get isNull(): boolean {
    return this.bytes === null && this.stream === null;
  }

  /** Its stream, made of its bytes on first use. */
  open(): ReadableStream<Uint8Array> | null {
    const bytes = this.bytes;
    if (this.stream !== null || bytes === null) return this.stream;
    const stream = bytes.stream();
    // (Consumed: an empty, disturbed one.)
    if (this.used) void stream.__cancel(undefined);
    this.stream = stream;
    return stream;
  }

  isUsed(): boolean {
    const stream = this.stream;
    return this.used || (stream !== null && stream.__disturbed);
  }

  /** Whether it is used or locked (Fetch Standard "unusable"). */
  unusable(): boolean {
    const stream = this.stream;
    return this.isUsed() || (stream !== null && stream.locked);
  }

  /** Its bytes, which nothing else writes to unless it holds them still;
   * it is used afterwards. */
  consume(): Promise<Uint8Array> {
    if (this.unusable()) return Promise.reject<Uint8Array>(new TypeError(CONSUMED));
    const stream = this.stream;
    if (stream !== null) return readAll(stream);
    const bytes = this.bytes;
    if (bytes === null) return Promise.resolve(NO_BYTES);
    this.used = true;
    return Promise.resolve(bytes.__all());
  }

  /** A copy of it, to be read apart (`clone()`). */
  copy(): BodyData {
    if (this.isUsed()) throw new TypeError(CONSUMED);
    const out = new BodyData();
    const stream = this.stream;
    if (stream === null) {
      out.bytes = this.bytes;
      return out;
    }
    if (stream.locked) throw new TypeError("the body is locked");
    const [a, b] = stream.tee();
    this.stream = a;
    out.stream = b;
    return out;
  }
}

/** All that `stream` gives. */
function readAll(stream: ReadableStream<Uint8Array>): Promise<Uint8Array> {
  const reader = stream.getReader();
  const chunks: Uint8Array[] = [];
  return new Promise<Uint8Array>((resolve: (bytes: Uint8Array) => void, reject: (e: Error) => void): void => {
    const step = (): void =>
      reader.__read(
        new ReadRequest<Uint8Array>(
          (chunk: Uint8Array): void => {
            if (!((chunk as any) instanceof Uint8Array)) {
              const e = new TypeError("a body's chunk must be a Uint8Array");
              void reader.cancel(e).catch((): void => {});
              reject(e);
              return;
            }
            chunks.push(chunk);
            // (A chunk waiting already comes at once: not deeper for each.)
            queueMicrotask(step);
          },
          (): void => resolve(chunks.length === 0 ? NO_BYTES : concat(chunks)),
          reject,
        ),
      );
    step();
  });
}

/** A body and its type (`Content-Type` when the headers set none). */
interface Extracted {
  body: BodyData;
  type: string | null;
}

function extractBody(init: BodyInit): Extracted {
  if (init instanceof Blob) {
    const body = new BodyData();
    body.bytes = init;
    return { body, type: init.type === "" ? null : init.type };
  }
  if (init instanceof ArrayBuffer || ArrayBuffer.isView(init)) return { body: BodyData.of(viewOf(init).slice()), type: null };
  if (init instanceof FormData) return init.__encode();
  if (init instanceof URLSearchParams) {
    return { body: BodyData.of(utf8(init.toString())), type: "application/x-www-form-urlencoded;charset=UTF-8" };
  }
  if (init instanceof ReadableStream) {
    if (init.__disturbed || init.locked) throw new TypeError("the body stream is disturbed or locked");
    const body = new BodyData();
    body.stream = init;
    return { body, type: null };
  }
  return { body: BodyData.of(utf8(String(init))), type: "text/plain;charset=UTF-8" };
}

/** What requests and responses have of a body. */
export abstract class Body {
  __headers: Headers = new Headers();
  __data: BodyData = new BodyData();

  /** Its body as it arrives (a byte stream), or null. */
  get body(): ReadableStream<Uint8Array> | null {
    return this.__data.open();
  }
  get bodyUsed(): boolean {
    return this.__data.isUsed();
  }
  get headers(): Headers {
    return this.__headers;
  }

  /** Takes `init`'s body, with its type unless the headers have one. */
  __setBody(init: BodyInit): void {
    const { body, type } = extractBody(init);
    this.__data = body;
    if (type === null) return;
    // (A form's boundary is in its type: the body cannot be parsed
    // without.)
    if (init instanceof FormData) this.__headers.set("content-type", type);
    else if (!this.__headers.has("content-type")) this.__headers.append("content-type", type);
  }

  arrayBuffer(): Promise<ArrayBuffer> {
    return this.bytes().then((b: Uint8Array): ArrayBuffer => b.buffer);
  }
  blob(): Promise<Blob> {
    const type = blobType(this.__headers.__get("content-type") ?? "");
    return this.bytes().then((b: Uint8Array): Blob => Blob.__of(b, type));
  }
  bytes(): Promise<Uint8Array> {
    const data = this.__data;
    // (Of a body of bytes: a copy, for a clone or a blob has them too.)
    const held = data.stream === null && data.bytes !== null;
    return data.consume().then((b: Uint8Array): Uint8Array => (held ? b.slice() : b));
  }
  formData(): Promise<FormData> {
    const type = this.__headers.__get("content-type") ?? "";
    return this.__data.consume().then((b: Uint8Array): FormData => FormData.__decode(b, type));
  }
  json(): Promise<any> {
    return this.text().then((text: string): any => JSON.parse(text));
  }
  text(): Promise<string> {
    return this.__data.consume().then(bytesText);
  }
}

// ----- Request -----

export interface RequestInit {
  method?: string;
  headers?: HeadersInit;
  /** A ReadableStream is sent as it is read (chunked), with `duplex: "half"`. */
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
function methodOf(method: string): string {
  if (!isToken(method)) throw new TypeError(`invalid method \`${method}\``);
  const upper = method.toUpperCase();
  if (upper === "CONNECT" || upper === "TRACE" || upper === "TRACK") throw new TypeError(`method \`${method}\` is forbidden`);
  return ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT", "PATCH"].includes(upper) ? upper : method;
}

/** `value` of member `key` of a `RequestInit`, one of `allowed`. */
function oneOf<T extends string>(key: string, value: T | undefined, allowed: string[], fallback: T): T {
  if (value === undefined) return fallback;
  if (!allowed.includes(value)) throw new TypeError(`invalid ${key} \`${value}\``);
  return value;
}

const REFERRER_POLICIES = [
  "",
  "no-referrer",
  "no-referrer-when-downgrade",
  "same-origin",
  "origin",
  "strict-origin",
  "origin-when-cross-origin",
  "strict-origin-when-cross-origin",
  "unsafe-url",
];

export class Request extends Body {
  readonly method: string;
  readonly url: string;
  readonly destination: string = "";
  readonly referrer: string;
  readonly referrerPolicy: string;
  readonly mode: string;
  readonly credentials: string;
  readonly cache: string;
  readonly redirect: "follow" | "manual" | "error";
  readonly integrity: string;
  readonly keepalive: boolean;
  readonly isReloadNavigation: boolean = false;
  readonly isHistoryNavigation: boolean = false;
  readonly signal: AbortSignal;
  readonly duplex: "half" = "half";

  constructor(input: string | WhatwgURL | Request, init?: RequestInit) {
    super();
    const from = input instanceof Request ? input : null;
    this.url = input instanceof Request ? input.url : requestUrl(String(input));
    const i: RequestInit = init ?? {};
    const method = i.method;
    this.method = method === undefined ? (from?.method ?? "GET") : methodOf(String(method));
    this.redirect = oneOf("redirect", i.redirect, ["follow", "error", "manual"], from?.redirect ?? "follow");
    this.credentials = oneOf<string>("credentials", i.credentials, ["omit", "same-origin", "include"], from?.credentials ?? "same-origin");
    this.cache = oneOf<string>(
      "cache",
      i.cache,
      ["default", "no-store", "reload", "no-cache", "force-cache", "only-if-cached"],
      from?.cache ?? "default",
    );
    this.mode = oneOf<string>("mode", i.mode, ["same-origin", "no-cors", "cors"], from?.mode ?? "cors");
    this.referrerPolicy = oneOf("referrerPolicy", i.referrerPolicy, REFERRER_POLICIES, from?.referrerPolicy ?? "");
    oneOf<string>("priority", i.priority, ["high", "low", "auto"], "auto");
    const referrer = i.referrer;
    if (referrer === undefined) this.referrer = from?.referrer ?? "about:client";
    else {
      const url = referrer === "" ? "" : normalizeUrl(referrer);
      if (url === null) throw new TypeError(`invalid referrer \`${referrer}\``);
      this.referrer = url;
    }
    this.integrity = i.integrity ?? from?.integrity ?? "";
    this.keepalive = i.keepalive ?? from?.keepalive ?? false;
    // (Its signal follows the one given, or the input's.)
    const signal = i.signal === undefined ? (from?.signal ?? null) : i.signal;
    this.signal = signal === null ? new AbortSignal() : AbortSignal.any([signal]);
    const headers = i.headers;
    if (headers !== undefined) this.__headers = new Headers(headers);
    else if (from !== null) this.__headers = new Headers(from.__headers);
    const body = i.body;
    const given = body !== undefined && body !== null;
    const inherited = from !== null && !from.__data.isNull;
    if ((given || inherited) && (this.method === "GET" || this.method === "HEAD")) {
      throw new TypeError("Request with GET/HEAD method cannot have body");
    }
    if (body !== undefined && body !== null) {
      this.__setBody(body);
      if (this.__data.stream !== null && i.duplex !== "half") throw new TypeError('a ReadableStream body needs duplex: "half"');
    } else if (from !== null) {
      if (from.__data.unusable()) throw new TypeError("the input request's body is disturbed or locked");
      // The input's body moves here (the input is used).
      this.__data = from.__data;
      from.__data = new BodyData();
      from.__data.used = !this.__data.isNull;
    }
  }

  clone(): Request {
    const body = this.__data.copy();
    const mine = this.__data;
    // (Without a body for the constructor, which would take it.)
    this.__data = new BodyData();
    const out = new Request(this);
    this.__data = mine;
    out.__data = body;
    return out;
  }
  get [Symbol.toStringTag](): string {
    return "Request";
  }
}

// ----- Response -----

export interface ResponseInit {
  status?: number;
  statusText?: string;
  headers?: HeadersInit;
}

/** Statuses whose responses have no body. */
function isNullBodyStatus(status: number): boolean {
  return status === 101 || status === 103 || status === 204 || status === 205 || status === 304;
}

function isRedirectStatus(status: number): boolean {
  return status === 301 || status === 302 || status === 303 || status === 307 || status === 308;
}

export class Response extends Body {
  __type: "basic" | "default" | "error" = "default";
  __url = "";
  __redirected = false;
  __status: number;
  __statusText: string;

  constructor(body?: BodyInit | null, init?: ResponseInit) {
    super();
    const status = Math.trunc(init?.status ?? 200);
    if (!(status >= 200 && status <= 599)) throw new RangeError(`Invalid status: ${status}`);
    const statusText = String(init?.statusText ?? "");
    if (/[^\t\x20-\x7e\x80-\uffff]/.test(statusText)) throw new TypeError("invalid statusText");
    this.__status = status;
    this.__statusText = statusText;
    const headers = init?.headers;
    if (headers !== undefined) this.__headers = new Headers(headers);
    if (body !== undefined && body !== null) {
      if (isNullBodyStatus(status)) throw new TypeError(`a ${status} response cannot have a body`);
      this.__setBody(body);
    }
  }

  /** One made here or from the network. */
  static __make(type: "basic" | "default" | "error", status: number, statusText: string, headers: Headers): Response {
    const r = new Response();
    r.__type = type;
    r.__status = status;
    r.__statusText = statusText;
    r.__headers = headers;
    return r;
  }

  static json(data: unknown, init?: ResponseInit): Response {
    const text = JSON.stringify(data) as string | undefined;
    if (text === undefined) throw new TypeError("the value cannot be serialized to JSON");
    const headers = new Headers(init?.headers);
    if (!headers.has("content-type")) headers.append("content-type", "application/json");
    return new Response(text, { status: init?.status, statusText: init?.statusText, headers });
  }
  static error(): Response {
    return Response.__make("error", 0, "", Headers.__response([]));
  }
  static redirect(url: string | WhatwgURL, status?: number): Response {
    const href = normalizeUrl(String(url));
    if (href === null) throw new TypeError(`Invalid URL: ${String(url)}`);
    const s = status ?? 302;
    if (!isRedirectStatus(s)) throw new RangeError(`Invalid redirect status: ${s}`);
    return Response.__make("default", s, "", Headers.__response([["location", href]]));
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

  clone(): Response {
    const body = this.__data.copy();
    const headers = new Headers(this.__headers);
    headers.__immutable = this.__headers.__immutable;
    const out = Response.__make(this.__type, this.__status, this.__statusText, headers);
    out.__url = this.__url;
    out.__redirected = this.__redirected;
    out.__data = body;
    return out;
  }
  get [Symbol.toStringTag](): string {
    return "Response";
  }
}

/** A response made here (a `data:` or `blob:` URL's). */
function localResponse(url: string, blob: Blob, type: string): Response {
  const list: [string, string][] = [["content-type", type]];
  if (url.startsWith("blob:")) list.push(["content-length", String(blob.size)]);
  const r = Response.__make("basic", 200, "OK", Headers.__response(list));
  r.__url = url;
  r.__data.bytes = blob;
  return r;
}

// ----- fetch -----

/** Response bytes waiting unread before the request is paused. */
const QUEUE_LIMIT = 1 << 20;

/** A `TypeError` of a request the app's capabilities do not grant. */
class AccessError extends TypeError {
  readonly code: string = "ERR_ACCESS_DENIED";
  readonly permission: string = "network";
  readonly resource: string;
  constructor(message: string, resource: string) {
    super(message);
    this.resource = resource;
  }
}

function networkError(message: string): TypeError {
  return new TypeError(`Network request failed: ${message}`);
}

/** A request in flight. */
class Inflight {
  readonly id: number;
  readonly resolve: (r: Response) => void;
  readonly reject: (e: Error) => void;
  /** The response has no body (HEAD). */
  readonly nullBody: boolean;
  readonly redirectError: boolean;
  /** The request's body, when it is a stream. */
  readonly upload: ReadableStreamDefaultReader<Uint8Array> | null;
  responded = false;
  paused = false;
  /** The response body's controller: weakly until someone reads (the
   * request of a response nobody holds is cancelled), then strongly. */
  weak: WeakRef<ReadableByteStreamController> | null = null;
  controller: ReadableByteStreamController | null = null;
  /** Withdraws the abort algorithm. */
  unlisten: () => void = (): void => {};

  constructor(
    id: number,
    resolve: (r: Response) => void,
    reject: (e: Error) => void,
    request: Request,
    upload: ReadableStreamDefaultReader<Uint8Array> | null,
  ) {
    this.id = id;
    this.resolve = resolve;
    this.reject = reject;
    this.nullBody = request.method === "HEAD";
    this.redirectError = request.redirect === "error";
    this.upload = upload;
  }

  /** The controller, if the body is alive. */
  body(): ReadableByteStreamController | null {
    return this.controller ?? this.weak?.deref() ?? null;
  }

  /** Forgets the request, which ended; whether it was in flight. */
  end(): boolean {
    this.unlisten();
    return inflight.delete(this.id);
  }

  /** Cancels what is left of the request's body. */
  cancelUpload(reason: any): void {
    const stream = this.upload?.__stream;
    if (stream === undefined || stream === null || stream.__state !== "readable") return;
    stream.__cancel(reason).catch((): void => {});
  }

  /** Cancels the request: its promise rejects, its body errors. */
  fail(e: Error): void {
    if (!this.end()) return;
    if (!this.responded) this.reject(e);
    this.body()?.error(e);
    this.cancelUpload(e);
  }

  abort(e: Error): void {
    if (!inflight.has(this.id)) return;
    fetchCancel(this.id);
    this.fail(e);
  }

  /** Nobody reads the response any more. */
  drop(reason: any): void {
    if (!this.end()) return;
    fetchCancel(this.id);
    this.cancelUpload(reason);
  }

  head(json: string): void {
    if (this.responded) return;
    const head: { status: number; statusText: string; url: string; redirected: boolean; headers: [string, string][] } = JSON.parse(json);
    if (this.redirectError && isRedirectStatus(head.status)) {
      this.abort(networkError('the response was a redirect and redirect is "error"'));
      return;
    }
    const r = Response.__make("basic", head.status, head.statusText, Headers.__response(head.headers));
    r.__url = head.url;
    r.__redirected = head.redirected;
    if (!this.nullBody && !isNullBodyStatus(head.status)) r.__data.stream = this.stream();
    this.responded = true;
    this.resolve(r);
  }

  /** The body's stream, filled as chunks arrive: pulls resume a paused
   * request. */
  stream(): ReadableStream<Uint8Array> {
    // (Of an object the stream holds: dropped with it.)
    const guard = new FetchGuard(this.id);
    const stream = new ReadableStream<Uint8Array>({
      type: "bytes",
      pull: (c: ReadableByteStreamController): void => {
        this.controller = c;
        if (!this.paused || guard.id() !== this.id) return;
        this.paused = false;
        fetchPause(this.id, false);
      },
      cancel: (reason?: any): void => this.drop(reason),
    });
    this.weak = new WeakRef<ReadableByteStreamController>(stream.__bytes!);
    return stream;
  }

  data(bytes: Uint8Array): void {
    if (this.weak === null) return;
    const c = this.body();
    if (c === null) {
      this.drop(undefined);
      return;
    }
    c.enqueue(bytes);
    // Too much waits unread: pause until the next pull.
    if (c.__total > QUEUE_LIMIT && !this.paused) {
      this.paused = true;
      fetchPause(this.id, true);
    }
  }

  /** The stack wants the next chunk of the request's body. */
  send(): void {
    this.upload?.__read(
      new ReadRequest<Uint8Array>(
        (chunk: Uint8Array): void => {
          if (!inflight.has(this.id)) return;
          if ((chunk as any) instanceof Uint8Array) fetchSend(this.id, bytesOf(chunk));
          else this.abort(new TypeError("a request body chunk must be a Uint8Array"));
        },
        (): void => {
          if (inflight.has(this.id)) fetchFinish(this.id);
        },
        (e: Error): void => this.abort(e),
      ),
    );
  }
}

const inflight = new Map<number, Inflight>();
let lastFetch = 0;

setFetchListener((id: number, kind: string, json: string, bytes): void => {
  const f = inflight.get(id);
  if (f === undefined) return;
  switch (kind) {
    case "head":
      f.head(json);
      break;
    case "data":
      if (bytes.length > 0) f.data(new Uint8Array(__adoptBytes(bytes)));
      break;
    case "end":
      f.end();
      f.body()?.__end();
      f.cancelUpload(undefined);
      break;
    case "failed":
      f.fail(networkError(json));
      break;
    case "refused": {
      const v: { message: string; url: string } = JSON.parse(json);
      f.fail(new AccessError(`Network request failed: ${v.message}`, v.url));
      break;
    }
    case "wanted":
      f.send();
      break;
    case "dropped":
      f.drop(undefined);
      break;
  }
});

/** HTTP through the platform's network stack (NSURLSession,
 * HttpURLConnection); `data:` and `blob:` URLs are answered locally, and
 * `asset:/` URLs with the app's bundled files. */
export function fetch(input: string | WhatwgURL | Request, init?: RequestInit): Promise<Response> {
  return new Promise<Response>((resolve: (r: Response) => void, reject: (e: Error) => void): void => {
    // (What throws here rejects.)
    const request = new Request(input, init);
    const signal = request.signal;
    if (signal.aborted) throw signal.__error();
    const url = request.url;
    const scheme = url.substring(0, url.indexOf(":")).toLowerCase();
    switch (scheme) {
      case "data": {
        const made = new TypedBytes(url, null, []);
        resolve(localResponse(url, Blob.__of(new Uint8Array(__adoptBytes(made.take())), ""), made.type()));
        return;
      }
      case "blob": {
        const blob = request.method === "GET" ? blobUrls.get(url.split("#")[0]) : undefined;
        if (blob === undefined) throw networkError("no such blob");
        resolve(localResponse(url, blob, blob.type));
        return;
      }
      case "http":
      case "https":
      case "asset":
        break;
      default:
        throw networkError(`unsupported URL scheme \`${scheme}\``);
    }
    const headers = request.__headers.__list.slice();
    if (!headers.some((pair: [string, string]): boolean => pair[0] === "accept")) headers.push(["accept", "*/*"]);
    const body = request.__data;
    if (body.unusable()) throw new TypeError("the request body was used");
    const upload = body.stream === null ? null : body.stream.getReader();
    body.used = true;
    lastFetch++;
    const id = lastFetch;
    const f = new Inflight(id, resolve, reject, request, upload);
    inflight.set(id, f);
    f.unlisten = signal.__addAlgorithm((): void => f.abort(signal.__error()));
    const sent = JSON.stringify({
      method: request.method,
      url: url.split("#")[0],
      headers,
      redirect: request.redirect,
      cache: request.cache,
      credentials: request.credentials,
      streamed: upload !== null,
    });
    const blob = body.bytes;
    if (blob === null) fetchStart(id, sent, null, 0, 0, []);
    else fetchStart(id, sent, blob.__native, blob.__start, blob.__end, bytesOf(blob.__view));
  });
}
