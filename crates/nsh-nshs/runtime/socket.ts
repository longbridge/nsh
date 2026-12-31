// `nsh:socket`: the global `WebSocket` (WHATWG), over the `websocket`
// module's connection: the host's transport, its capability checks and its
// quota (nsh-js's `web/websocket.rs`). As a browser's, the constructor
// throws only for a wrong use; a URL the app's capabilities do not grant
// fires `error` and then `close` (1006), as a refused connection does.
import { webSocketRoom } from "native:web";
import { undoWithOwner } from "nsh-reactive";
import { bytesOf, utf8 } from "nsh:encoding";
import { Blob } from "nsh:fetch";
import { URL } from "url";
import { connect, type WebSocketConnection } from "websocket";

export interface WebSocketMessageEvent extends Event {
  readonly data: string | Blob | ArrayBuffer;
}
export interface WebSocketCloseEvent extends Event {
  readonly code: number;
  readonly reason: string;
  readonly wasClean: boolean;
}
export interface WebSocketErrorEvent extends Event {
  readonly message: string;
}

class SocketMessageEvent extends Event {
  readonly data: string | Blob | ArrayBuffer;
  constructor(data: string | Blob | ArrayBuffer) {
    super("message");
    this.data = data;
  }
}

class SocketCloseEvent extends Event {
  readonly code: number;
  readonly reason: string;
  readonly wasClean: boolean;
  constructor(code: number, reason: string, wasClean: boolean) {
    super("close");
    this.code = code;
    this.reason = reason;
    this.wasClean = wasClean;
  }
}

class SocketErrorEvent extends Event {
  readonly message: string;
  constructor(message: string) {
    super("error");
    this.message = message;
  }
}

/** The bytes one message may have, and those that may wait to be sent. */
const LIMIT = 8 * 1024 * 1024;

const CONNECTING = 0;
const OPEN = 1;
const CLOSING = 2;
const CLOSED = 3;

function quota(message: string): Error {
  const e: any = new Error(message);
  e.code = "ERR_NSH_QUOTA_EXCEEDED";
  return e;
}

/** The constructor's `protocols`: distinct HTTP tokens. */
function protocolsOf(protocols: string | string[] | undefined): string[] {
  const list = protocols === undefined ? [] : typeof protocols === "string" ? [protocols] : protocols.map(String);
  list.forEach((p: string, i: number): void => {
    if (!/^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(p) || list.indexOf(p) !== i) {
      throw new SyntaxError("Invalid or duplicate WebSocket protocol");
    }
  });
  return list;
}

export class WebSocket extends EventTarget {
  static readonly CONNECTING: 0 = 0;
  static readonly OPEN: 1 = 1;
  static readonly CLOSING: 2 = 2;
  static readonly CLOSED: 3 = 3;
  readonly CONNECTING: 0 = 0;
  readonly OPEN: 1 = 1;
  readonly CLOSING: 2 = 2;
  readonly CLOSED: 3 = 3;
  readonly url: string;
  readonly extensions: string = "";
  __state = CONNECTING;
  __protocol = "";
  __arrayBuffers = false;
  __connection: WebSocketConnection | null = null;
  /** Bytes given to `send` that the connection has not sent. */
  __buffered = 0;
  /** What was sent last: the next message waits for it. */
  __sent: Promise<void> = Promise.resolve();

  constructor(url: string | URL, protocols?: string | string[]) {
    super();
    const href = String(url);
    if (!URL.canParse(href)) throw new SyntaxError("Invalid WebSocket URL");
    const parsed = new URL(href);
    const asked = protocolsOf(protocols);
    if ((parsed.protocol !== "ws:" && parsed.protocol !== "wss:") || href.includes("#") || parsed.username !== "" || parsed.password !== "") {
      throw new SyntaxError("WebSocket requires a ws/wss URL without credentials or fragment");
    }
    this.url = parsed.href;
    webSocketRoom();
    connect(this.url, { protocols: asked }).then(
      (connection: WebSocketConnection): void => this.__opened(connection),
      (e: Error): void => this.__failed(e),
    );
    // (The component that opened it closes it.)
    undoWithOwner((): void => this.__abandon());
  }

  get onopen(): ((event: Event) => void) | null {
    return this.__handler("open");
  }
  set onopen(handler: ((event: Event) => void) | null) {
    this.__setHandler("open", handler);
  }
  get onmessage(): ((event: WebSocketMessageEvent) => void) | null {
    return this.__handler("message");
  }
  set onmessage(handler: ((event: WebSocketMessageEvent) => void) | null) {
    this.__setHandler("message", handler);
  }
  get onerror(): ((event: WebSocketErrorEvent) => void) | null {
    return this.__handler("error");
  }
  set onerror(handler: ((event: WebSocketErrorEvent) => void) | null) {
    this.__setHandler("error", handler);
  }
  get onclose(): ((event: WebSocketCloseEvent) => void) | null {
    return this.__handler("close");
  }
  set onclose(handler: ((event: WebSocketCloseEvent) => void) | null) {
    this.__setHandler("close", handler);
  }
  get readyState(): number {
    return this.__state;
  }
  /** The subprotocol the server chose. */
  get protocol(): string {
    return this.__protocol;
  }
  get bufferedAmount(): number {
    return this.__buffered;
  }
  get binaryType(): "blob" | "arraybuffer" {
    return this.__arrayBuffers ? "arraybuffer" : "blob";
  }
  set binaryType(type: "blob" | "arraybuffer") {
    // (Another value changes nothing.)
    if (type === "blob" || type === "arraybuffer") this.__arrayBuffers = type === "arraybuffer";
  }

  send(data: string | ArrayBuffer | ArrayBufferView | Blob): void {
    if (this.__state === CONNECTING) throw new DOMException("WebSocket is connecting", "InvalidStateError");
    const connection = this.__connection;
    if (this.__state !== OPEN || connection === null) return;
    let message: string | Uint8Array;
    let size: number;
    if (typeof data === "string") {
      message = data;
      size = utf8(data).length;
    } else {
      // (A copy: the app may change its buffer before it is sent.)
      message = data instanceof Blob ? data.__all() : new Uint8Array(__adoptBytes(bytesOf(data))).slice();
      size = message.length;
    }
    if (size > LIMIT) throw new RangeError("WebSocket message exceeds 8 MiB");
    if (this.__buffered + size > LIMIT) throw quota("WebSocket buffered data exceeds 8 MiB");
    this.__buffered += size;
    this.__sent = this.__sent
      .then((): Promise<void> => connection.write(message))
      .then(
        (): void => {
          this.__buffered -= size;
        },
        // (Why it failed ends the reads: `__pump` tells.)
        (): void => {},
      );
  }

  close(code?: number, reason?: string): void {
    const c = code === undefined ? 1000 : Number(code);
    if (c !== 1000 && !(Number.isInteger(c) && c >= 3000 && c <= 4999)) {
      throw new DOMException("Invalid close code", "InvalidAccessError");
    }
    const r = reason === undefined ? "" : String(reason);
    if (utf8(r).length > 123) throw new SyntaxError("Close reason exceeds 123 bytes");
    if (this.__state >= CLOSING) return;
    this.__state = CLOSING;
    // (What was sent before goes first. One still connecting ends once it
    // opened.)
    const connection = this.__connection;
    if (connection !== null) this.__end(connection, c, r);
    else this.__closing = [c, r];
  }
  __closing: [number, string] | null = null;

  __end(connection: WebSocketConnection, code: number, reason: string): void {
    this.__sent = this.__sent.then((): Promise<void> => connection.close(code, reason)).catch((): void => {});
  }

  /** Ends the connection, telling nobody. */
  __abandon(): void {
    if (this.__state === CLOSED) return;
    this.__state = CLOSED;
    const connection = this.__connection;
    this.__connection = null;
    if (connection !== null) void connection.close(null, null).catch((): void => {});
  }

  __opened(connection: WebSocketConnection): void {
    if (this.__state === CLOSED) {
      void connection.close(null, null).catch((): void => {});
      return;
    }
    this.__connection = connection;
    const closing = this.__closing;
    if (closing !== null) this.__end(connection, closing[0], closing[1]);
    else {
      this.__state = OPEN;
      this.__protocol = connection.protocol;
      this.__fire(new Event("open"));
    }
    void this.__pump(connection);
  }

  /** Delivers what arrives until the connection ends. */
  async __pump(connection: WebSocketConnection): Promise<void> {
    try {
      while (true) {
        const message = await connection.read();
        if (message === null) break;
        if (this.__state !== OPEN) continue;
        const data = typeof message === "string" ? message : this.__arrayBuffers ? message.buffer : Blob.__of(message, "");
        const event = new SocketMessageEvent(data);
        this.__fire(event);
      }
    } catch (e) {
      this.__failed(e);
      return;
    }
    this.__closed(connection.closeCode ?? 1005, connection.closeReason ?? "", connection.closeCode !== 1006);
  }

  __failed(e: Error): void {
    if (this.__state === CLOSED) return;
    // (Closed by the app while connecting: an end, no failure.)
    this.__state = CLOSED;
    this.__fire(new SocketErrorEvent(e.message));
    this.__fire(new SocketCloseEvent(1006, "", false));
  }

  __closed(code: number, reason: string, clean: boolean): void {
    if (this.__state === CLOSED) return;
    this.__state = CLOSED;
    this.__fire(new SocketCloseEvent(code, reason, clean));
  }
  get [Symbol.toStringTag](): string {
    return "WebSocket";
  }
}
