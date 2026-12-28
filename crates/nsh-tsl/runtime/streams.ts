// `nsh:streams`: the Streams Standard (`ReadableStream` of default and byte
// sources with their readers, `WritableStream`, `TransformStream`, piping,
// the queuing strategies, the text streams), typed as nsh declares them
// (nsh-js's `web/streams`). An app that names one of them imports it from
// here (`WEB_MODULES` in lib.rs); others do not load it, unless they fetch.
//
// ts-lite rejects promises with errors only: another reason
// (`writer.abort("stop")`) is wrapped in one that reads as it
// (`__nshError`).
import { TextDecoder, TextEncoder } from "nsh:encoding";

/** A promise settled from outside. */
class Deferred {
  readonly promise: Promise<void>;
  __resolve: () => void = (): void => {};
  __reject: (e: Error) => void = (): void => {};
  settled = false;
  constructor() {
    this.promise = new Promise<void>((resolve: () => void, reject: (e: Error) => void): void => {
      this.__resolve = resolve;
      this.__reject = reject;
    });
    // (Nobody has to listen to it.)
    this.promise.catch((): void => {});
  }
  static resolved(): Deferred {
    const d = new Deferred();
    d.resolve();
    return d;
  }
  static rejected(e: Error): Deferred {
    const d = new Deferred();
    d.reject(e);
    return d;
  }
  resolve(): void {
    if (this.settled) return;
    this.settled = true;
    this.__resolve();
  }
  reject(e: Error): void {
    if (this.settled) return;
    this.settled = true;
    this.__reject(e);
  }
}

/** Runs `f` (an algorithm of the app's) and calls `done` once what it
 * returned settled, `failed` when it threw or rejected. */
function run(f: () => any, done: () => void, failed: (e: Error) => void): void {
  let result: any;
  try {
    result = f();
  } catch (e) {
    const error = e;
    queueMicrotask((): void => failed(error));
    return;
  }
  Promise.resolve(result).then((): void => done(), failed);
}

function rejected(message: string): Promise<void> {
  return Promise.reject<void>(new TypeError(message));
}

// ----- queuing strategies -----

export interface QueuingStrategy<T = any> {
  highWaterMark?: number;
  size?: (chunk: T) => number;
}

export class ByteLengthQueuingStrategy {
  readonly highWaterMark: number;
  readonly size: (chunk: ArrayBufferView) => number = (chunk: ArrayBufferView): number => chunk.byteLength;
  constructor(init: { highWaterMark: number }) {
    this.highWaterMark = init.highWaterMark;
  }
}

export class CountQueuingStrategy {
  readonly highWaterMark: number;
  readonly size: (chunk: any) => number = (): number => 1;
  constructor(init: { highWaterMark: number }) {
    this.highWaterMark = init.highWaterMark;
  }
}

function markOf(given: number | undefined, fallback: number): number {
  if (given === undefined) return fallback;
  if (given !== given || given < 0) throw new RangeError("invalid highWaterMark");
  return given;
}

/** Chunks waiting, with their sizes. */
class Queue<T> {
  items: T[] = [];
  sizes: number[] = [];
  head = 0;
  total = 0;
  get length(): number {
    return this.items.length - this.head;
  }
  push(item: T, size: number): void {
    if (size !== size || size < 0 || size === Infinity) throw new RangeError("invalid chunk size");
    this.items.push(item);
    this.sizes.push(size);
    this.total += size;
  }
  shift(): T {
    const item = this.items[this.head];
    this.total -= this.sizes[this.head];
    this.head++;
    if (this.head === this.items.length) this.clear();
    else if (this.head > 64 && this.head * 2 > this.items.length) {
      this.items = this.items.slice(this.head);
      this.sizes = this.sizes.slice(this.head);
      this.head = 0;
    }
    return item;
  }
  clear(): void {
    this.items = [];
    this.sizes = [];
    this.head = 0;
    this.total = 0;
  }
}

// ----- ReadableStream -----

export interface UnderlyingDefaultSource<R = any> {
  start?(controller: ReadableStreamDefaultController<R>): any;
  pull?(controller: ReadableStreamDefaultController<R>): void | PromiseLike<void>;
  cancel?(reason?: any): void | PromiseLike<void>;
  type?: undefined;
}

export interface UnderlyingByteSource {
  type: "bytes";
  autoAllocateChunkSize?: number;
  start?(controller: ReadableByteStreamController): any;
  pull?(controller: ReadableByteStreamController): void | PromiseLike<void>;
  cancel?(reason?: any): void | PromiseLike<void>;
}

export type ReadableStreamReadResult<T> = { done: false; value: T } | { done: true; value?: T };

export interface StreamPipeOptions {
  preventAbort?: boolean;
  preventCancel?: boolean;
  preventClose?: boolean;
  signal?: AbortSignal;
}

/** What a read of a stream calls, once. */
export class ReadRequest<T> {
  readonly chunk: (value: T) => void;
  readonly close: (value: T | undefined) => void;
  readonly error: (e: Error) => void;
  constructor(chunk: (value: T) => void, close: (value: T | undefined) => void, error: (e: Error) => void) {
    this.chunk = chunk;
    this.close = close;
    this.error = error;
  }
}

/** A `ReadRequest` settling the promise of a `read()`. */
function reading<T>(start: (request: ReadRequest<T>) => void): Promise<ReadableStreamReadResult<T>> {
  return new Promise<ReadableStreamReadResult<T>>(
    (resolve: (r: ReadableStreamReadResult<T>) => void, reject: (e: Error) => void): void =>
      start(
        new ReadRequest<T>(
          (value: T): void => resolve({ done: false, value }),
          (value: T | undefined): void => resolve({ done: true, value }),
          reject,
        ),
      ),
  );
}

/** The controller of a stream of either kind. */
abstract class StreamController<R> {
  abstract __pullSteps(request: ReadRequest<R>): void;
  abstract __cancelSteps(reason: any): Promise<void>;
  abstract __releaseSteps(): void;
}

export class ReadableStreamDefaultController<R = any> extends StreamController<R> {
  __stream: ReadableStream<R>;
  __source: UnderlyingDefaultSource<R> | null;
  __mark: number;
  __size: ((chunk: R) => number) | null;
  __queue: Queue<R> = new Queue<R>();
  __started = false;
  __pulling = false;
  __pullAgain = false;
  __closing = false;

  constructor(stream: ReadableStream<R>, source: UnderlyingDefaultSource<R> | null, mark: number, size: ((chunk: R) => number) | null) {
    super();
    this.__stream = stream;
    this.__source = source;
    this.__mark = mark;
    this.__size = size;
  }

  __start(): void {
    const source = this.__source;
    const result: any = source !== null && source.start !== undefined ? source.start(this) : undefined;
    Promise.resolve(result).then(
      (): void => {
        this.__started = true;
        this.__pull();
      },
      (e: Error): void => this.__fail(e),
    );
  }

  get desiredSize(): number | null {
    const state = this.__stream.__state;
    return state === "errored" ? null : state === "closed" ? 0 : this.__mark - this.__queue.total;
  }

  __open(): boolean {
    return !this.__closing && this.__stream.__state === "readable";
  }

  close(): void {
    if (!this.__open()) throw new TypeError("the stream cannot be closed now");
    this.__closing = true;
    if (this.__queue.length === 0) {
      this.__source = null;
      this.__stream.__close();
    }
  }

  enqueue(chunk?: R): void {
    if (!this.__open()) throw new TypeError("the stream takes no more chunks");
    this.__enqueue(chunk as R);
  }

  __enqueue(chunk: R): void {
    const request = this.__stream.__waiting();
    if (request !== undefined) request.chunk(chunk);
    else {
      try {
        const size = this.__size;
        this.__queue.push(chunk, size === null ? 1 : size(chunk));
      } catch (e) {
        this.__fail(e);
        throw e;
      }
    }
    this.__pull();
  }

  error(e?: any): void {
    this.__fail(__nshError(e));
  }

  __fail(e: Error): void {
    if (this.__stream.__state !== "readable") return;
    this.__queue.clear();
    this.__source = null;
    this.__stream.__error(e);
  }

  __wants(): boolean {
    if (!this.__started || !this.__open()) return false;
    return this.__stream.__reads() > 0 || this.__mark - this.__queue.total > 0;
  }

  __pull(): void {
    if (!this.__wants()) return;
    if (this.__pulling) {
      this.__pullAgain = true;
      return;
    }
    const source = this.__source;
    if (source === null || source.pull === undefined) return;
    this.__pulling = true;
    run(
      (): any => source.pull!(this),
      (): void => {
        this.__pulling = false;
        if (this.__pullAgain) {
          this.__pullAgain = false;
          this.__pull();
        }
      },
      (e: Error): void => this.__fail(e),
    );
  }

  __pullSteps(request: ReadRequest<R>): void {
    if (this.__queue.length === 0) {
      this.__stream.__wait(request);
      this.__pull();
      return;
    }
    const chunk = this.__queue.shift();
    if (this.__closing && this.__queue.length === 0) {
      this.__source = null;
      this.__stream.__close();
    } else this.__pull();
    request.chunk(chunk);
  }

  __cancelSteps(reason: any): Promise<void> {
    this.__queue.clear();
    const source = this.__source;
    this.__source = null;
    return cancelled((): any => (source !== null && source.cancel !== undefined ? source.cancel(reason) : undefined));
  }

  __releaseSteps(): void {}
}

/** The promise of what a source's `cancel` does. */
function cancelled(f: () => any): Promise<void> {
  return new Promise<void>((resolve: () => void, reject: (e: Error) => void): void => run(f, resolve, reject));
}

/** A view a BYOB read (or the controller, for a default one) gave to fill. */
class PullInto {
  readonly buffer: ArrayBuffer;
  readonly offset: number;
  readonly length: number;
  filled = 0;
  readonly least: number;
  readonly elementSize: number;
  /** The view of the kind given, over a part of the buffer. */
  readonly make: (buffer: ArrayBuffer, offset: number, length: number) => any;
  /** Whose read it is for: none's when the reader let go of it. */
  reader: "default" | "byob" | "none";
  constructor(
    buffer: ArrayBuffer,
    offset: number,
    length: number,
    least: number,
    elementSize: number,
    make: (buffer: ArrayBuffer, offset: number, length: number) => any,
    reader: "default" | "byob",
  ) {
    this.buffer = buffer;
    this.offset = offset;
    this.length = length;
    this.least = least;
    this.elementSize = elementSize;
    this.make = make;
    this.reader = reader;
  }
  view(): any {
    return this.make(this.buffer, this.offset, this.filled / this.elementSize);
  }
}

function bytesView(buffer: ArrayBuffer, offset: number, length: number): any {
  return new Uint8Array(buffer, offset, length);
}

export class ReadableStreamBYOBRequest {
  __controller: ReadableByteStreamController | null;
  __view: Uint8Array | null;
  constructor(controller: ReadableByteStreamController, view: Uint8Array) {
    this.__controller = controller;
    this.__view = view;
  }
  get view(): ArrayBufferView | null {
    return this.__view;
  }
  __owner(): ReadableByteStreamController {
    const c = this.__controller;
    if (c === null) throw new TypeError("the request was answered already");
    return c;
  }
  respond(bytesWritten: number): void {
    this.__owner().__respond(bytesWritten);
  }
  respondWithNewView(view: ArrayBufferView): void {
    this.__owner().__respondWith(view);
  }
}

export class ReadableByteStreamController extends StreamController<any> {
  __stream: ReadableStream<any>;
  __source: UnderlyingByteSource | null;
  __mark: number;
  __auto: number;
  /** The chunks, and how much of the first was read. */
  __queue: Uint8Array[] = [];
  __read = 0;
  __total = 0;
  __pulls: PullInto[] = [];
  __request: ReadableStreamBYOBRequest | null = null;
  __started = false;
  __pulling = false;
  __pullAgain = false;
  __closing = false;

  constructor(stream: ReadableStream<any>, source: UnderlyingByteSource, mark: number) {
    super();
    this.__stream = stream;
    this.__source = source;
    this.__mark = mark;
    const auto = source.autoAllocateChunkSize;
    if (auto === 0) throw new TypeError("autoAllocateChunkSize must be greater than 0");
    this.__auto = auto ?? 0;
  }

  __start(): void {
    const source = this.__source;
    const result: any = source !== null && source.start !== undefined ? source.start(this) : undefined;
    Promise.resolve(result).then(
      (): void => {
        this.__started = true;
        this.__pull();
      },
      (e: Error): void => this.__fail(e),
    );
  }

  get byobRequest(): ReadableStreamBYOBRequest | null {
    if (this.__request === null && this.__pulls.length > 0) {
      const p = this.__pulls[0];
      this.__request = new ReadableStreamBYOBRequest(this, new Uint8Array(p.buffer, p.offset + p.filled, p.length - p.filled));
    }
    return this.__request;
  }
  __dropRequest(): void {
    const r = this.__request;
    if (r === null) return;
    r.__controller = null;
    r.__view = null;
    this.__request = null;
  }

  get desiredSize(): number | null {
    const state = this.__stream.__state;
    return state === "errored" ? null : state === "closed" ? 0 : this.__mark - this.__total;
  }

  close(): void {
    if (this.__closing || this.__stream.__state !== "readable") throw new TypeError("the stream cannot be closed now");
    if (this.__total > 0) {
      this.__closing = true;
      return;
    }
    if (this.__pulls.length > 0) {
      const p = this.__pulls[0];
      if (p.filled % p.elementSize !== 0) {
        const e = new TypeError("the bytes written end within an element of the view");
        this.__fail(e);
        throw e;
      }
    }
    this.__closing = true;
    this.__source = null;
    this.__stream.__close();
  }

  enqueue(chunk: ArrayBufferView): void {
    if (this.__closing || this.__stream.__state !== "readable") throw new TypeError("the stream takes no more chunks");
    if (chunk.byteLength === 0) throw new TypeError("an empty chunk");
    const bytes = new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    if (this.__pulls.length > 0) {
      const p = this.__pulls[0];
      this.__dropRequest();
      if (p.reader === "none") this.__release(p);
    }
    if (this.__stream.__byob() !== null) {
      this.__push(bytes);
      this.__fillPulls();
    } else {
      while (this.__total > 0 && this.__stream.__reads() > 0) this.__shiftTo(this.__stream.__waiting()!);
      const request = this.__stream.__waiting();
      if (request === undefined) this.__push(bytes);
      else {
        if (this.__pulls.length > 0) this.__pulls.shift();
        request.chunk(bytes);
      }
    }
    this.__pull();
  }

  /** Closes the stream (once), ending the BYOB reads waiting. */
  __end(): void {
    if (this.__closing || this.__stream.__state !== "readable") return;
    this.close();
    if (this.__pulls.length > 0) this.__respond(0);
  }

  error(e?: any): void {
    this.__fail(__nshError(e));
  }

  __fail(e: Error): void {
    if (this.__stream.__state !== "readable") return;
    this.__dropRequest();
    this.__pulls = [];
    this.__clear();
    this.__source = null;
    this.__stream.__error(e);
  }

  __clear(): void {
    this.__queue = [];
    this.__read = 0;
    this.__total = 0;
  }

  __push(bytes: Uint8Array): void {
    this.__queue.push(bytes);
    this.__total += bytes.byteLength;
  }

  /** Gives the first chunk to a default read. */
  __shiftTo(request: ReadRequest<any>): void {
    const first = this.__queue.shift()!;
    const chunk = this.__read === 0 ? first : first.subarray(this.__read);
    this.__read = 0;
    this.__total -= chunk.byteLength;
    this.__drained();
    request.chunk(chunk);
  }

  __drained(): void {
    if (this.__total === 0 && this.__closing) {
      this.__source = null;
      this.__stream.__close();
    } else this.__pull();
  }

  __wants(): boolean {
    if (!this.__started || this.__closing || this.__stream.__state !== "readable") return false;
    return this.__stream.__reads() > 0 || this.__stream.__intos() > 0 || this.__mark - this.__total > 0;
  }

  __pull(): void {
    if (!this.__wants()) return;
    if (this.__pulling) {
      this.__pullAgain = true;
      return;
    }
    const source = this.__source;
    if (source === null || source.pull === undefined) return;
    this.__pulling = true;
    run(
      (): any => source.pull!(this),
      (): void => {
        this.__pulling = false;
        if (this.__pullAgain) {
          this.__pullAgain = false;
          this.__pull();
        }
      },
      (e: Error): void => this.__fail(e),
    );
  }

  __pullSteps(request: ReadRequest<any>): void {
    if (this.__total > 0) {
      this.__shiftTo(request);
      return;
    }
    if (this.__auto > 0) {
      this.__pulls.push(new PullInto(new ArrayBuffer(this.__auto), 0, this.__auto, 1, 1, bytesView, "default"));
    }
    this.__stream.__wait(request);
    this.__pull();
  }

  __cancelSteps(reason: any): Promise<void> {
    this.__dropRequest();
    this.__pulls = [];
    this.__clear();
    const source = this.__source;
    this.__source = null;
    return cancelled((): any => (source !== null && source.cancel !== undefined ? source.cancel(reason) : undefined));
  }

  __releaseSteps(): void {
    if (this.__pulls.length === 0) return;
    const p = this.__pulls[0];
    p.reader = "none";
    this.__pulls = [p];
  }

  /** What was written to `p`, whose reader let go of it, as a chunk. */
  __release(p: PullInto): void {
    if (p.filled > 0) this.__push(new Uint8Array(p.buffer.slice(p.offset, p.offset + p.filled)));
    this.__pulls.shift();
  }

  /** A BYOB read of `view`. */
  __pullInto(view: ArrayBufferView, least: number, request: ReadRequest<any>): void {
    const kind: any = view;
    const elementSize: number = kind instanceof DataView ? 1 : kind.BYTES_PER_ELEMENT;
    const make =
      kind instanceof Uint8Array
        ? bytesView
        : (buffer: ArrayBuffer, offset: number, length: number): any => new kind.constructor(buffer, offset, length);
    const p = new PullInto(view.buffer, view.byteOffset, view.byteLength, least * elementSize, elementSize, make, "byob");
    if (this.__pulls.length > 0) {
      this.__pulls.push(p);
      this.__stream.__waitInto(request);
      return;
    }
    if (this.__stream.__state === "closed") {
      request.close(p.view());
      return;
    }
    if (this.__total > 0) {
      if (this.__fill(p)) {
        this.__drained();
        request.chunk(p.view());
        return;
      }
      if (this.__closing) {
        const e = new TypeError("the stream ended within an element of the view");
        this.__fail(e);
        request.error(e);
        return;
      }
    }
    this.__pulls.push(p);
    this.__stream.__waitInto(request);
    this.__pull();
  }

  /** Copies the bytes waiting to `p`; whether it has enough then. */
  __fill(p: PullInto): boolean {
    const most = p.filled + Math.min(this.__total, p.length - p.filled);
    const ready = most >= p.least;
    let left = (ready ? most - (most % p.elementSize) : most) - p.filled;
    const to = new Uint8Array(p.buffer, p.offset, p.length);
    while (left > 0) {
      const first = this.__queue[0];
      const n = Math.min(left, first.byteLength - this.__read);
      to.set(first.subarray(this.__read, this.__read + n), p.filled);
      this.__read += n;
      if (this.__read === first.byteLength) {
        this.__queue.shift();
        this.__read = 0;
      }
      this.__total -= n;
      p.filled += n;
      left -= n;
    }
    return ready;
  }

  /** Fills the views waiting with the bytes there are. */
  __fillPulls(): void {
    while (this.__pulls.length > 0 && this.__total > 0) {
      const p = this.__pulls[0];
      if (!this.__fill(p)) return;
      this.__pulls.shift();
      this.__commit(p);
    }
  }

  __commit(p: PullInto): void {
    const closed = this.__stream.__state === "closed";
    const request = p.reader === "default" ? this.__stream.__waiting() : this.__stream.__waitingInto();
    if (request === undefined) return;
    if (closed) request.close(p.view());
    else request.chunk(p.view());
  }

  __first(): PullInto {
    if (this.__pulls.length === 0) throw new TypeError("nothing asks for bytes");
    return this.__pulls[0];
  }

  __respond(written: number): void {
    const p = this.__first();
    if (this.__stream.__state === "closed") {
      if (written !== 0) throw new TypeError("the stream is closed: respond with 0 bytes");
    } else {
      if (written === 0) throw new TypeError("no bytes written");
      if (p.filled + written > p.length) throw new RangeError("more bytes written than the view has");
    }
    this.__responded(p, written);
  }

  __respondWith(view: ArrayBufferView): void {
    const p = this.__first();
    const n = view.byteLength;
    if (this.__stream.__state === "closed") {
      if (n !== 0) throw new TypeError("the stream is closed: respond with an empty view");
    } else if (n === 0) throw new TypeError("no bytes written");
    if (p.offset + p.filled !== view.byteOffset) throw new RangeError("the view starts elsewhere");
    if (p.filled + n > p.length) throw new RangeError("more bytes written than the view has");
    if (view.buffer !== p.buffer) {
      // (The bytes of a buffer given for the one asked to fill.)
      new Uint8Array(p.buffer).set(new Uint8Array(view.buffer, view.byteOffset, n), view.byteOffset);
    }
    this.__responded(p, n);
  }

  __responded(p: PullInto, written: number): void {
    this.__dropRequest();
    if (this.__stream.__state === "closed") {
      if (p.reader === "none") this.__pulls.shift();
      while (this.__pulls.length > 0 && this.__stream.__intos() > 0) this.__commit(this.__pulls.shift()!);
      return;
    }
    p.filled += written;
    if (p.reader === "none") {
      this.__release(p);
      this.__fillPulls();
    } else if (p.filled >= p.least) {
      this.__pulls.shift();
      const over = p.filled % p.elementSize;
      if (over > 0) {
        const end = p.offset + p.filled;
        this.__push(new Uint8Array(p.buffer.slice(end - over, end)));
        p.filled -= over;
      }
      this.__commit(p);
      this.__fillPulls();
    }
    this.__pull();
  }
}

export class ReadableStream<R = any> {
  __state: "readable" | "closed" | "errored" = "readable";
  __reason: Error | null = null;
  __disturbed = false;
  /** Its reader: one of the two. */
  __reader: ReadableStreamDefaultReader<R> | null = null;
  __byobReader: ReadableStreamBYOBReader | null = null;
  __controller: StreamController<R>;
  __bytes: ReadableByteStreamController | null = null;

  constructor(underlyingSource: UnderlyingByteSource, strategy?: { highWaterMark?: number });
  constructor(underlyingSource?: UnderlyingDefaultSource<R>, strategy?: QueuingStrategy<R>);
  constructor(underlyingSource?: UnderlyingByteSource | UnderlyingDefaultSource<R>, strategy?: QueuingStrategy<R>) {
    if (underlyingSource !== undefined && underlyingSource.type === "bytes") {
      if (strategy?.size !== undefined) throw new RangeError("a byte stream's strategy has no size");
      const bytes = new ReadableByteStreamController(this as ReadableStream<any>, underlyingSource, markOf(strategy?.highWaterMark, 0));
      this.__bytes = bytes;
      this.__controller = bytes as StreamController<any> as StreamController<R>;
      bytes.__start();
      return;
    }
    const source = underlyingSource === undefined ? null : (underlyingSource as UnderlyingDefaultSource<R>);
    const controller = new ReadableStreamDefaultController<R>(this, source, markOf(strategy?.highWaterMark, 1), strategy?.size ?? null);
    this.__controller = controller;
    controller.__start();
  }

  /** A stream of the values of `iterable`, read as they are wanted. */
  static from<R>(iterable: Iterable<R> | AsyncIterable<R>): ReadableStream<R> {
    const values = valuesOf(iterable);
    return new ReadableStream<R>(
      {
        async pull(c: ReadableStreamDefaultController<R>): Promise<void> {
          const next = await values.next();
          if (next.done) c.close();
          else c.enqueue(next.value);
        },
        async cancel(): Promise<void> {
          await values.return(undefined);
        },
      },
      { highWaterMark: 0 },
    );
  }

  get locked(): boolean {
    return this.__reader !== null || this.__byobReader !== null;
  }

  cancel(reason?: any): Promise<void> {
    if (this.locked) return rejected("the stream is locked to a reader");
    return this.__cancel(reason);
  }

  getReader(options: { mode: "byob" }): ReadableStreamBYOBReader;
  getReader(): ReadableStreamDefaultReader<R>;
  getReader(options?: { mode: "byob" }): ReadableStreamBYOBReader | ReadableStreamDefaultReader<R> {
    if (options?.mode === "byob") return new ReadableStreamBYOBReader(this as ReadableStream<any>);
    return new ReadableStreamDefaultReader<R>(this);
  }

  // (`W`: a stream taking more than `R` does too.)
  pipeThrough<T, W = R>(transform: { writable: WritableStream<W>; readable: ReadableStream<T> }, options?: StreamPipeOptions): ReadableStream<T> {
    if (this.locked) throw new TypeError("the stream is locked to a reader");
    if (transform.writable.locked) throw new TypeError("the writable side is locked to a writer");
    pipe(this, transform.writable, options ?? {}).catch((): void => {});
    return transform.readable;
  }

  pipeTo<W = R>(destination: WritableStream<W>, options?: StreamPipeOptions): Promise<void> {
    if (this.locked) return rejected("the stream is locked to a reader");
    if (destination.locked) return rejected("the destination is locked to a writer");
    return pipe(this, destination, options ?? {});
  }

  tee(): [ReadableStream<R>, ReadableStream<R>] {
    return tee(this);
  }

  async *values(options?: { preventCancel?: boolean }): AsyncGenerator<R> {
    const reader = this.getReader();
    let ended = false;
    try {
      while (true) {
        let next: ReadableStreamReadResult<R>;
        try {
          next = await reader.read();
        } catch (e) {
          ended = true;
          throw e;
        }
        if (next.done) {
          ended = true;
          return;
        }
        yield next.value;
      }
    } finally {
      if (ended || options?.preventCancel === true) reader.releaseLock();
      else {
        const done = reader.cancel();
        reader.releaseLock();
        await done;
      }
    }
  }
  [Symbol.asyncIterator](options?: { preventCancel?: boolean }): AsyncGenerator<R> {
    return this.values(options);
  }

  // What the controllers and readers do to it.

  /** The first default read waiting (it is not any more), if any. */
  __waiting(): ReadRequest<R> | undefined {
    return this.__reader?.__requests.shift();
  }
  __wait(request: ReadRequest<R>): void {
    this.__reader?.__requests.push(request);
  }
  __reads(): number {
    return this.__reader?.__requests.length ?? 0;
  }
  __byob(): ReadableStreamBYOBReader | null {
    return this.__byobReader;
  }
  __waitingInto(): ReadRequest<any> | undefined {
    return this.__byobReader?.__requests.shift();
  }
  __waitInto(request: ReadRequest<any>): void {
    this.__byobReader?.__requests.push(request);
  }
  __intos(): number {
    return this.__byobReader?.__requests.length ?? 0;
  }

  __close(): void {
    if (this.__state !== "readable") return;
    this.__state = "closed";
    const byob = this.__byobReader;
    if (byob !== null) byob.__closed.resolve();
    const reader = this.__reader;
    if (reader === null) return;
    const requests = reader.__requests;
    reader.__requests = [];
    reader.__closed.resolve();
    for (const r of requests) r.close(undefined);
  }

  __error(e: Error): void {
    this.__state = "errored";
    this.__reason = e;
    const byob = this.__byobReader;
    if (byob !== null) {
      const intos = byob.__requests;
      byob.__requests = [];
      byob.__closed.reject(e);
      for (const r of intos) r.error(e);
    }
    const reader = this.__reader;
    if (reader === null) return;
    const requests = reader.__requests;
    reader.__requests = [];
    reader.__closed.reject(e);
    for (const r of requests) r.error(e);
  }

  __cancel(reason: any): Promise<void> {
    this.__disturbed = true;
    if (this.__state === "closed") return Promise.resolve();
    if (this.__state === "errored") return Promise.reject<void>(this.__reason!);
    this.__close();
    const byob = this.__byobReader;
    if (byob !== null) {
      const intos = byob.__requests;
      byob.__requests = [];
      for (const r of intos) r.close(undefined);
    }
    return this.__controller.__cancelSteps(reason);
  }

  __settled(): Deferred {
    if (this.__state === "readable") return new Deferred();
    return this.__state === "closed" ? Deferred.resolved() : Deferred.rejected(this.__reason!);
  }
  get [Symbol.toStringTag](): string {
    return "ReadableStream";
  }
}

async function* valuesOf<R>(iterable: Iterable<R> | AsyncIterable<R>): AsyncGenerator<R> {
  for await (const value of iterable) yield value;
}

const RELEASED = "the reader was released";

export class ReadableStreamDefaultReader<R = any> {
  __stream: ReadableStream<R> | null;
  __requests: ReadRequest<R>[] = [];
  __closed: Deferred;

  constructor(stream: ReadableStream<R>) {
    if (stream.locked) throw new TypeError("the stream is locked to a reader already");
    this.__stream = stream;
    stream.__reader = this;
    this.__closed = stream.__settled();
  }

  get closed(): Promise<void> {
    return this.__closed.promise;
  }

  read(): Promise<ReadableStreamReadResult<R>> {
    return reading<R>((request: ReadRequest<R>): void => this.__read(request));
  }

  __read(request: ReadRequest<R>): void {
    const stream = this.__stream;
    if (stream === null) {
      request.error(new TypeError(RELEASED));
      return;
    }
    stream.__disturbed = true;
    if (stream.__state === "closed") request.close(undefined);
    else if (stream.__state === "errored") request.error(stream.__reason!);
    else stream.__controller.__pullSteps(request);
  }

  releaseLock(): void {
    const stream = this.__stream;
    if (stream === null) return;
    const e = new TypeError(RELEASED);
    if (this.__closed.settled) this.__closed = Deferred.rejected(e);
    else this.__closed.reject(e);
    stream.__controller.__releaseSteps();
    stream.__reader = null;
    this.__stream = null;
    const requests = this.__requests;
    this.__requests = [];
    for (const r of requests) r.error(e);
  }

  cancel(reason?: any): Promise<void> {
    const stream = this.__stream;
    return stream === null ? rejected(RELEASED) : stream.__cancel(reason);
  }
}

export class ReadableStreamBYOBReader {
  __stream: ReadableStream<any> | null;
  __requests: ReadRequest<any>[] = [];
  __closed: Deferred;

  constructor(stream: ReadableStream<any>) {
    if (stream.locked) throw new TypeError("the stream is locked to a reader already");
    if (stream.__bytes === null) throw new TypeError("not a byte stream");
    this.__stream = stream;
    stream.__byobReader = this;
    this.__closed = stream.__settled();
  }

  get closed(): Promise<void> {
    return this.__closed.promise;
  }

  read<T extends ArrayBufferView>(view: T, options?: { min?: number }): Promise<ReadableStreamReadResult<T>> {
    return reading<T>((request: ReadRequest<T>): void => {
      const stream = this.__stream;
      if (stream === null) {
        request.error(new TypeError(RELEASED));
        return;
      }
      const least = options?.min ?? 1;
      if (view.byteLength === 0) {
        request.error(new TypeError("an empty view"));
        return;
      }
      if (least < 1 || least > view.byteLength) {
        request.error(least < 1 ? new TypeError("min must be at least 1") : new RangeError("min is more than the view holds"));
        return;
      }
      stream.__disturbed = true;
      if (stream.__state === "errored") {
        request.error(stream.__reason!);
        return;
      }
      const any = new ReadRequest<any>(
        (value: any): void => request.chunk(value as T),
        (value: any): void => request.close(value as T | undefined),
        request.error,
      );
      stream.__bytes!.__pullInto(view, least, any);
    });
  }

  releaseLock(): void {
    const stream = this.__stream;
    if (stream === null) return;
    const e = new TypeError(RELEASED);
    if (this.__closed.settled) this.__closed = Deferred.rejected(e);
    else this.__closed.reject(e);
    stream.__controller.__releaseSteps();
    stream.__byobReader = null;
    this.__stream = null;
    const requests = this.__requests;
    this.__requests = [];
    for (const r of requests) r.error(e);
  }

  cancel(reason?: any): Promise<void> {
    const stream = this.__stream;
    return stream === null ? rejected(RELEASED) : stream.__cancel(reason);
  }
}

/** Two streams of what `stream` gives. (A byte stream's second one gets
 * copies of the chunks.) */
function tee<R>(stream: ReadableStream<R>): [ReadableStream<R>, ReadableStream<R>] {
  const reader = stream.getReader();
  const isBytes = stream.__bytes !== null;
  const cancels: any[] = [undefined, undefined];
  const gone = [false, false];
  const ended = new Deferred();
  let busy = false;
  let again = false;
  const branches: Branch<R>[] = [];
  const pull = (): void => {
    if (busy) {
      again = true;
      return;
    }
    busy = true;
    reader.__read(
      new ReadRequest<R>(
        (value: R): void =>
          queueMicrotask((): void => {
            again = false;
            if (!gone[0]) branches[0].enqueue(value);
            if (!gone[1]) branches[1].enqueue(isBytes ? ((value as any).slice() as R) : value);
            busy = false;
            if (again) pull();
          }),
        (): void => {
          busy = false;
          for (let i = 0; i < 2; i++) if (!gone[i]) branches[i].close();
          ended.resolve();
        },
        (): void => {
          busy = false;
        },
      ),
    );
  };
  const cancel = (i: number, reason: any): Promise<void> => {
    gone[i] = true;
    cancels[i] = reason;
    if (gone[0] && gone[1]) {
      stream.__cancel(cancels).then(
        (): void => ended.resolve(),
        (e: Error): void => ended.reject(e),
      );
    }
    return ended.promise;
  };
  for (let i = 0; i < 2; i++) branches.push(new Branch<R>(isBytes, pull, (reason: any): Promise<void> => cancel(i, reason)));
  reader.closed.catch((e: Error): void => {
    for (const b of branches) b.fail(e);
    if (!gone[0] || !gone[1]) ended.resolve();
  });
  return [branches[0].stream, branches[1].stream];
}

/** One of the streams of a `tee()`. */
class Branch<R> {
  readonly stream: ReadableStream<R>;
  __bytes: ReadableByteStreamController | null = null;
  __values: ReadableStreamDefaultController<R> | null = null;
  constructor(isBytes: boolean, pull: () => void, cancel: (reason: any) => Promise<void>) {
    if (isBytes) {
      this.stream = new ReadableStream<R>({
        type: "bytes",
        start: (c: ReadableByteStreamController): void => {
          this.__bytes = c;
        },
        pull: (): void => pull(),
        cancel: (reason?: any): Promise<void> => cancel(reason),
      });
    } else {
      this.stream = new ReadableStream<R>({
        start: (c: ReadableStreamDefaultController<R>): void => {
          this.__values = c;
        },
        pull: (): void => pull(),
        cancel: (reason?: any): Promise<void> => cancel(reason),
      });
    }
  }
  enqueue(value: R): void {
    const bytes = this.__bytes;
    if (bytes !== null) bytes.enqueue(value as any as Uint8Array);
    else this.__values!.enqueue(value);
  }
  close(): void {
    const bytes = this.__bytes;
    if (bytes === null) this.__values!.close();
    else bytes.__end();
  }
  fail(e: Error): void {
    const bytes = this.__bytes;
    if (bytes !== null) bytes.error(e);
    else this.__values!.error(e);
  }
}

// ----- WritableStream -----

export interface UnderlyingSink<W = any> {
  start?(controller: WritableStreamDefaultController): any;
  write?(chunk: W, controller: WritableStreamDefaultController): void | PromiseLike<void>;
  close?(): void | PromiseLike<void>;
  abort?(reason?: any): void | PromiseLike<void>;
  type?: undefined;
}

export class WritableStreamDefaultController {
  __fail: (e: Error) => void;
  readonly __aborter: AbortController = new AbortController();
  constructor(fail: (e: Error) => void) {
    this.__fail = fail;
  }
  get signal(): AbortSignal {
    return this.__aborter.signal;
  }
  error(e?: any): void {
    this.__fail(__nshError(e));
  }
}

export class WritableStream<W = any> {
  __state: "writable" | "closed" | "erroring" | "errored" = "writable";
  __reason: Error | null = null;
  __writer: WritableStreamDefaultWriter<W> | null = null;
  __controller: WritableStreamDefaultController;
  __sink: UnderlyingSink<W> | null;
  __mark: number;
  __size: ((chunk: W) => number) | null;
  __queue: Queue<W> = new Queue<W>();
  /** The writes of the chunks in the queue, and the one being done. */
  __writes: Deferred[] = [];
  __writing: Deferred | null = null;
  __started = false;
  __backpressure = false;
  /** `close()` was asked for: done after the queue, then being done. */
  __closeRequest: Deferred | null = null;
  __closing: Deferred | null = null;
  __aborting: Deferred | null = null;
  __abortReason: any = undefined;
  __wasErroring = false;

  constructor(underlyingSink?: UnderlyingSink<W>, strategy?: QueuingStrategy<W>) {
    this.__sink = underlyingSink ?? null;
    this.__mark = markOf(strategy?.highWaterMark, 1);
    this.__size = strategy?.size ?? null;
    const controller = new WritableStreamDefaultController((e: Error): void => {
      if (this.__state === "writable") this.__startErroring(e);
    });
    this.__controller = controller;
    this.__updateBackpressure();
    const sink = this.__sink;
    const result: any = sink !== null && sink.start !== undefined ? sink.start(controller) : undefined;
    Promise.resolve(result).then(
      (): void => {
        this.__started = true;
        this.__advance();
      },
      (e: Error): void => {
        this.__started = true;
        this.__reject(e);
      },
    );
  }

  get locked(): boolean {
    return this.__writer !== null;
  }
  abort(reason?: any): Promise<void> {
    return this.__writer !== null ? rejected("the stream is locked to a writer") : this.__abort(reason);
  }
  close(): Promise<void> {
    if (this.__writer !== null) return rejected("the stream is locked to a writer");
    return this.__close();
  }
  getWriter(): WritableStreamDefaultWriter<W> {
    return new WritableStreamDefaultWriter<W>(this);
  }

  __desired(): number | null {
    if (this.__state === "errored" || this.__state === "erroring") return null;
    return this.__state === "closed" ? 0 : this.__mark - this.__queue.total;
  }

  __closeQueued(): boolean {
    return this.__closeRequest !== null || this.__closing !== null;
  }

  __updateBackpressure(): void {
    const now = this.__mark - this.__queue.total <= 0;
    if (now === this.__backpressure) return;
    this.__backpressure = now;
    const writer = this.__writer;
    if (writer === null || this.__state !== "writable" || this.__closeQueued()) return;
    if (now) writer.__ready = new Deferred();
    else writer.__ready.resolve();
  }

  __write(chunk: W): Promise<void> {
    if (this.__state === "errored") return Promise.reject<void>(this.__reason!);
    if (this.__closeQueued() || this.__state === "closed") return rejected("the stream is closed or closing");
    if (this.__state === "erroring") return Promise.reject<void>(this.__reason!);
    const write = new Deferred();
    let size = 1;
    try {
      const f = this.__size;
      if (f !== null) size = f(chunk);
      this.__queue.push(chunk, size);
    } catch (e) {
      this.__startErroring(e);
      return Promise.reject<void>(e);
    }
    this.__writes.push(write);
    this.__updateBackpressure();
    this.__advance();
    return write.promise;
  }

  __close(): Promise<void> {
    if (this.__state === "closed" || this.__state === "errored") return rejected("the stream is closed or failed");
    if (this.__closeQueued()) return rejected("the stream is closing already");
    const close = new Deferred();
    this.__closeRequest = close;
    const writer = this.__writer;
    if (writer !== null && this.__backpressure && this.__state === "writable") writer.__ready.resolve();
    this.__advance();
    return close.promise;
  }

  __abort(reason: any): Promise<void> {
    if (this.__state === "closed" || this.__state === "errored") return Promise.resolve();
    this.__controller.__aborter.abort(reason);
    // (An abort listener may have ended it.)
    if ((this.__state as string) === "closed" || (this.__state as string) === "errored") return Promise.resolve();
    if (this.__aborting !== null) return this.__aborting.promise;
    this.__wasErroring = this.__state === "erroring";
    const abort = new Deferred();
    this.__aborting = abort;
    this.__abortReason = this.__wasErroring ? undefined : reason;
    if (!this.__wasErroring) this.__startErroring(__nshError(reason));
    return abort.promise;
  }

  __startErroring(e: Error): void {
    this.__state = "erroring";
    this.__reason = e;
    const writer = this.__writer;
    if (writer !== null) writer.__failReady(e);
    if (this.__writing === null && this.__closing === null && this.__started) this.__finishErroring();
  }

  /** An operation of the sink failed. */
  __reject(e: Error): void {
    if (this.__state === "writable") this.__startErroring(e);
    else this.__finishErroring();
  }

  __finishErroring(): void {
    if (this.__state !== "erroring") return;
    this.__state = "errored";
    this.__queue.clear();
    const e = this.__reason!;
    const writes = this.__writes;
    this.__writes = [];
    for (const w of writes) w.reject(e);
    const abort = this.__aborting;
    const sink = this.__sink;
    this.__sink = null;
    if (abort === null) {
      this.__rejectClose();
      return;
    }
    this.__aborting = null;
    if (this.__wasErroring) {
      abort.reject(e);
      this.__rejectClose();
      return;
    }
    const reason = this.__abortReason;
    run(
      (): any => (sink !== null && sink.abort !== undefined ? sink.abort(reason) : undefined),
      (): void => {
        abort.resolve();
        this.__rejectClose();
      },
      (failed: Error): void => {
        abort.reject(failed);
        this.__rejectClose();
      },
    );
  }

  __rejectClose(): void {
    const e = this.__reason!;
    const close = this.__closeRequest;
    if (close !== null) {
      close.reject(e);
      this.__closeRequest = null;
    }
    const writer = this.__writer;
    if (writer !== null) writer.__closed.reject(e);
  }

  /** Does what is next, unless an operation of the sink is going on. */
  __advance(): void {
    if (!this.__started || this.__writing !== null || this.__closing !== null) return;
    if (this.__state === "erroring") {
      this.__finishErroring();
      return;
    }
    if (this.__state !== "writable") return;
    const sink = this.__sink;
    if (this.__queue.length === 0) {
      const close = this.__closeRequest;
      if (close === null) return;
      this.__closeRequest = null;
      this.__closing = close;
      run(
        (): any => (sink !== null && sink.close !== undefined ? sink.close() : undefined),
        (): void => this.__closed(close),
        (e: Error): void => {
          this.__closing = null;
          close.reject(e);
          const abort = this.__aborting;
          if (abort !== null) {
            abort.reject(e);
            this.__aborting = null;
          }
          this.__reject(e);
        },
      );
      return;
    }
    // (The chunk counts until it is written.)
    const chunk = this.__queue.items[this.__queue.head];
    const write = this.__writes.shift()!;
    this.__writing = write;
    run(
      (): any => (sink !== null && sink.write !== undefined ? sink.write(chunk, this.__controller) : undefined),
      (): void => {
        this.__writing = null;
        write.resolve();
        if (this.__queue.length > 0) this.__queue.shift();
        if (this.__state === "writable" && !this.__closeQueued()) this.__updateBackpressure();
        this.__advance();
      },
      (e: Error): void => {
        this.__writing = null;
        write.reject(e);
        this.__reject(e);
      },
    );
  }

  __closed(close: Deferred): void {
    this.__closing = null;
    close.resolve();
    if (this.__state === "erroring") {
      // (Closed in time: the error does not count.)
      this.__reason = null;
      const abort = this.__aborting;
      if (abort !== null) {
        abort.resolve();
        this.__aborting = null;
      }
    }
    this.__state = "closed";
    this.__sink = null;
    const writer = this.__writer;
    if (writer !== null) writer.__closed.resolve();
  }
  get [Symbol.toStringTag](): string {
    return "WritableStream";
  }
}

const UNLOCKED = "the writer was released";

export class WritableStreamDefaultWriter<W = any> {
  __stream: WritableStream<W> | null;
  __ready: Deferred;
  __closed: Deferred;

  constructor(stream: WritableStream<W>) {
    if (stream.locked) throw new TypeError("the stream is locked to a writer already");
    this.__stream = stream;
    stream.__writer = this;
    const state = stream.__state;
    if (state === "writable") {
      this.__ready = !stream.__closeQueued() && stream.__backpressure ? new Deferred() : Deferred.resolved();
      this.__closed = new Deferred();
    } else if (state === "closed") {
      this.__ready = Deferred.resolved();
      this.__closed = Deferred.resolved();
    } else {
      this.__ready = Deferred.rejected(stream.__reason!);
      this.__closed = state === "erroring" ? new Deferred() : Deferred.rejected(stream.__reason!);
    }
  }

  get closed(): Promise<void> {
    return this.__closed.promise;
  }
  get ready(): Promise<void> {
    return this.__ready.promise;
  }
  get desiredSize(): number | null {
    const stream = this.__stream;
    if (stream === null) throw new TypeError(UNLOCKED);
    return stream.__desired();
  }

  __failReady(e: Error): void {
    if (this.__ready.settled) this.__ready = Deferred.rejected(e);
    else this.__ready.reject(e);
  }

  abort(reason?: any): Promise<void> {
    const stream = this.__stream;
    return stream === null ? rejected(UNLOCKED) : stream.__abort(reason);
  }
  close(): Promise<void> {
    const stream = this.__stream;
    return stream === null ? rejected(UNLOCKED) : stream.__close();
  }
  write(chunk?: W): Promise<void> {
    const stream = this.__stream;
    return stream === null ? rejected(UNLOCKED) : stream.__write(chunk as W);
  }
  releaseLock(): void {
    const stream = this.__stream;
    if (stream === null) return;
    const e = new TypeError(UNLOCKED);
    this.__failReady(e);
    if (this.__closed.settled) this.__closed = Deferred.rejected(e);
    else this.__closed.reject(e);
    stream.__writer = null;
    this.__stream = null;
  }
}

// ----- piping -----

function pipe<T, W>(source: ReadableStream<T>, dest: WritableStream<W>, options: StreamPipeOptions): Promise<void> {
  const reader = source.getReader();
  const writer = dest.getWriter();
  source.__disturbed = true;
  const { preventAbort, preventCancel, preventClose, signal } = options;
  return new Promise<void>((resolve: () => void, reject: (e: Error) => void): void => {
    let ending = false;
    let write: Promise<void> = Promise.resolve();
    let unlisten: () => void = (): void => {};
    const finish = (e: Error | null): void => {
      writer.releaseLock();
      reader.releaseLock();
      unlisten();
      if (e === null) resolve();
      else reject(e);
    };
    /** Resolves once every write begun is done. */
    const written = async (): Promise<void> => {
      while (true) {
        const last = write;
        await last.catch((): void => {});
        if (last === write) return;
      }
    };
    const end = (action: (() => Promise<void>) | null, e: Error | null): void => {
      if (ending) return;
      ending = true;
      const act = (): void => {
        if (action === null) finish(e);
        else
          action().then(
            (): void => finish(e),
            (failed: Error): void => finish(failed),
          );
      };
      if (dest.__state === "writable" && !dest.__closeQueued()) written().then(act, act);
      else act();
    };
    if (signal !== undefined) {
      const aborted = (): void => {
        const e = signal.__error();
        const reason: any = signal.reason;
        end(async (): Promise<void> => {
          const actions: Promise<void>[] = [];
          if (preventAbort !== true && dest.__state === "writable") actions.push(dest.__abort(reason));
          if (preventCancel !== true && source.__state === "readable") actions.push(source.__cancel(reason));
          await Promise.all(actions);
        }, e);
      };
      if (signal.aborted) {
        aborted();
        return;
      }
      unlisten = signal.__addAlgorithm(aborted);
    }
    reader.closed.then(
      (): void =>
        end(
          preventClose === true
            ? null
            : (): Promise<void> => {
                if (dest.__closeQueued() || dest.__state === "closed") return Promise.resolve();
                if (dest.__state === "errored") return Promise.reject<void>(dest.__reason!);
                return dest.__close();
              },
          null,
        ),
      (e: Error): void => end(preventAbort === true ? null : (): Promise<void> => dest.__abort(e), e),
    );
    if (dest.__closeQueued() || dest.__state === "closed") {
      const e = new TypeError("the destination is closed");
      end(preventCancel === true ? null : (): Promise<void> => source.__cancel(e), e);
      return;
    }
    writer.closed.catch((e: Error): void => end(preventCancel === true ? null : (): Promise<void> => source.__cancel(e), e));
    const step = (): void => {
      if (ending) return;
      writer.ready.then(
        (): void => {
          if (ending) return;
          reader.__read(
            new ReadRequest<T>(
              (value: T): void => {
                write = writer.write(value as any as W);
                write.catch((): void => {});
                step();
              },
              (): void => {},
              (): void => {},
            ),
          );
        },
        (): void => {},
      );
    };
    step();
  });
}

// ----- TransformStream -----

export interface Transformer<I = any, O = any> {
  start?(controller: TransformStreamDefaultController<O>): any;
  transform?(chunk: I, controller: TransformStreamDefaultController<O>): void | PromiseLike<void>;
  flush?(controller: TransformStreamDefaultController<O>): void | PromiseLike<void>;
  cancel?(reason?: any): void | PromiseLike<void>;
}

export class TransformStreamDefaultController<O = any> {
  /** The readable side's controller, and what fails the writable side. */
  __readable: ReadableStreamDefaultController<O> | null = null;
  __failWritable: (e: Error) => void = (): void => {};

  __out(): ReadableStreamDefaultController<O> {
    const c = this.__readable;
    if (c === null) throw new TypeError("the stream is not ready");
    return c;
  }
  get desiredSize(): number | null {
    return this.__out().desiredSize;
  }
  enqueue(chunk?: O): void {
    const out = this.__out();
    try {
      out.enqueue(chunk);
    } catch (e) {
      this.__failWritable(e);
      throw e;
    }
  }
  error(reason?: any): void {
    const e = __nshError(reason);
    this.__out().error(e);
    this.__failWritable(e);
  }
  terminate(): void {
    const out = this.__out();
    if (out.__open()) out.close();
    this.__failWritable(new TypeError("the stream was terminated"));
  }
}

export class TransformStream<I = any, O = any> {
  readonly readable: ReadableStream<O>;
  readonly writable: WritableStream<I>;

  constructor(transformer?: Transformer<I, O>, writableStrategy?: QueuingStrategy<I>, readableStrategy?: QueuingStrategy<O>) {
    const controller = new TransformStreamDefaultController<O>();
    const started = new Deferred();
    let wanted = new Deferred();
    let writer: WritableStreamDefaultController | null = null;
    let ended: Promise<void> | null = null;
    const out = (): ReadableStreamDefaultController<O> => controller.__readable!;
    const failed = (e: Error): void => {
      wanted.resolve();
      writer?.error(e);
    };
    const step = async (f: () => any): Promise<void> => {
      try {
        await f();
      } catch (e) {
        out().error(e);
        throw e;
      }
    };
    controller.__failWritable = failed;
    this.readable = new ReadableStream<O>(
      {
        start: (c: ReadableStreamDefaultController<O>): Promise<void> => {
          controller.__readable = c;
          return started.promise;
        },
        pull: (): Promise<void> => {
          // (Pulled again once a chunk was written.)
          wanted.resolve();
          return Promise.resolve();
        },
        cancel: async (reason?: any): Promise<void> => {
          if (ended !== null) return ended;
          const cancel = async (): Promise<void> => {
            try {
              if (transformer?.cancel !== undefined) await transformer.cancel(reason);
            } finally {
              failed(__nshError(reason));
            }
          };
          ended = cancel();
          await ended;
        },
      },
      { highWaterMark: readableStrategy?.highWaterMark ?? 0, size: readableStrategy?.size },
    );
    this.writable = new WritableStream<I>(
      {
        start: (c: WritableStreamDefaultController): Promise<void> => {
          writer = c;
          return started.promise;
        },
        write: async (chunk: I): Promise<void> => {
          if (!wants(out())) {
            wanted = new Deferred();
            await wanted.promise;
            if (this.writable.__state === "erroring") throw this.writable.__reason!;
          }
          await step((): any => {
            if (transformer?.transform !== undefined) return transformer.transform(chunk, controller);
            controller.enqueue(chunk as any as O);
            return undefined;
          });
        },
        close: async (): Promise<void> => {
          if (ended !== null) return ended;
          const flush = step((): any => (transformer?.flush !== undefined ? transformer.flush(controller) : undefined));
          ended = flush;
          await flush;
          if (out().__open()) out().close();
        },
        abort: async (reason?: any): Promise<void> => {
          if (ended !== null) return ended;
          const cancel = async (): Promise<void> => {
            try {
              if (transformer?.cancel !== undefined) await transformer.cancel(reason);
            } finally {
              out().error(reason);
            }
          };
          ended = cancel();
          await ended;
        },
      },
      writableStrategy,
    );
    const result: any = transformer !== undefined && transformer.start !== undefined ? transformer.start(controller) : undefined;
    Promise.resolve(result).then(
      (): void => started.resolve(),
      (e: Error): void => started.reject(e),
    );
  }
  get [Symbol.toStringTag](): string {
    return "TransformStream";
  }
}

/** Whether the readable side has room for a chunk (or a read waits). */
function wants<O>(c: ReadableStreamDefaultController<O>): boolean {
  if (!c.__open()) return true;
  return c.__stream.__reads() > 0 || c.__mark - c.__queue.total > 0;
}

// ----- text streams -----

export class TextEncoderStream {
  readonly encoding: "utf-8" = "utf-8";
  readonly readable: ReadableStream<Uint8Array>;
  readonly writable: WritableStream<string>;
  constructor() {
    const encoder = new TextEncoder();
    const t = new TransformStream<string, Uint8Array>({
      transform: (chunk: string, c: TransformStreamDefaultController<Uint8Array>): void => {
        const text = String(chunk);
        if (text.length > 0) c.enqueue(encoder.encode(text));
      },
    });
    this.readable = t.readable;
    this.writable = t.writable;
  }
}

export class TextDecoderStream {
  readonly encoding: string;
  readonly fatal: boolean;
  readonly ignoreBOM: boolean;
  readonly readable: ReadableStream<string>;
  readonly writable: WritableStream<BufferSource>;
  constructor(label?: string, options?: { fatal?: boolean; ignoreBOM?: boolean }) {
    const decoder = new TextDecoder(label, options);
    this.encoding = decoder.encoding;
    this.fatal = decoder.fatal;
    this.ignoreBOM = decoder.ignoreBOM;
    const t = new TransformStream<BufferSource, string>({
      transform: (chunk: BufferSource, c: TransformStreamDefaultController<string>): void => {
        const text = decoder.decode(chunk, { stream: true });
        if (text !== "") c.enqueue(text);
      },
      flush: (c: TransformStreamDefaultController<string>): void => {
        const text = decoder.decode();
        if (text !== "") c.enqueue(text);
      },
    });
    this.readable = t.readable;
    this.writable = t.writable;
  }
}
