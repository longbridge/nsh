// `nsh:web`: what the web globals (`nsh:globals`: `fetch`, `Blob`, `URL`,
// `crypto`) reach the host through, which a global file cannot import:
// `native:web`'s functions and the `url` module's WHATWG parser, installed
// when the runtime starts (`nsh:rt` calls `installWeb`). What happens to
// `fetch`'s requests comes back to the globals' `__nshFetchEvent`.
import {
  blobBytes,
  createObjectUrl,
  dataUrl,
  decodeUtf8,
  encodeUtf8,
  fetchCancel,
  fetchStart,
  randomUuid,
  revokeObjectUrl,
  setFetchListener,
} from "native:web";
import { URL as WhatwgURL } from "url";
import { connect, type WebSocketConnection } from "websocket";

/** A global `WebSocket`'s connection: the `websocket` module's, read
 * until it closes. */
class SocketLink implements __NshSocketLink {
  readonly sink: __NshSocketSink;
  connection: WebSocketConnection | null = null;
  /** `close` before the connection opened: its code and reason. */
  closing: [number | undefined, string | undefined] | null = null;
  constructor(url: string, sink: __NshSocketSink) {
    this.sink = sink;
    connect(url).then(
      (connection: WebSocketConnection): void => {
        this.connection = connection;
        const closing = this.closing;
        if (closing !== null) {
          void connection.close(closing[0] ?? null, closing[1] ?? null).catch((): void => {});
          sink.closed(closing[0] ?? 1005, closing[1] ?? "", false);
          return;
        }
        sink.opened();
        void this.pump(connection);
      },
      (): void => {
        sink.failed();
        sink.closed(1006, "", false);
      },
    );
  }
  async pump(connection: WebSocketConnection): Promise<void> {
    try {
      while (true) {
        const message = await connection.read();
        if (message === null) break;
        if (typeof message === "string") this.sink.text(message);
        else this.sink.binary(message);
      }
      this.sink.closed(connection.closeCode ?? 1005, connection.closeReason ?? "", true);
    } catch (e) {
      this.sink.failed();
      this.sink.closed(1006, "", false);
    }
  }
  send(data: string | Uint8Array): void {
    const connection = this.connection;
    if (connection === null) return;
    void connection.write(data).catch((): void => {
      this.sink.failed();
    });
  }
  close(code: number | undefined, reason: string | undefined): void {
    const connection = this.connection;
    if (connection === null) {
      this.closing = [code, reason];
      return;
    }
    void connection.close(code ?? null, reason ?? null).catch((): void => {});
  }
}

/** A `url` module's URL as the globals' `URL` wraps it. (Its own type
 * does not match `__NshWhatwgUrl` on ts-lite: a readonly field of a class
 * type is not taken for one of an interface type.) */
class Whatwg {
  readonly url: WhatwgURL;
  constructor(url: WhatwgURL) {
    this.url = url;
  }
  get href(): string {
    return this.url.href;
  }
  set href(value: string) {
    this.url.href = value;
  }
  get origin(): string {
    return this.url.origin;
  }
  get protocol(): string {
    return this.url.protocol;
  }
  set protocol(value: string) {
    this.url.protocol = value;
  }
  get username(): string {
    return this.url.username;
  }
  set username(value: string) {
    this.url.username = value;
  }
  get password(): string {
    return this.url.password;
  }
  set password(value: string) {
    this.url.password = value;
  }
  get host(): string {
    return this.url.host;
  }
  set host(value: string) {
    this.url.host = value;
  }
  get hostname(): string {
    return this.url.hostname;
  }
  set hostname(value: string) {
    this.url.hostname = value;
  }
  get port(): string {
    return this.url.port;
  }
  set port(value: string) {
    this.url.port = value;
  }
  get pathname(): string {
    return this.url.pathname;
  }
  set pathname(value: string) {
    this.url.pathname = value;
  }
  get search(): string {
    return this.url.search;
  }
  set search(value: string) {
    this.url.search = value;
  }
  get hash(): string {
    return this.url.hash;
  }
  set hash(value: string) {
    this.url.hash = value;
  }
  get searchParams(): URLSearchParams {
    return this.url.searchParams;
  }
}

let installed = false;

/** Hands the web globals the host (once). */
export function installWeb(): void {
  if (installed) return;
  installed = true;
  __nshSetWeb({
    fetchStart: (id: number, request: string, body: number[], blob: number, start: number, end: number): void => {
      fetchStart(id, request, body, blob, start, end);
    },
    fetchCancel: (id: number): void => {
      fetchCancel(id);
    },
    blobBytes: (handle: number, start: number, end: number): number[] => blobBytes(handle, start, end),
    createObjectURL: (handle: number, start: number, end: number, body: number[], type: string): string =>
      createObjectUrl(handle, start, end, body, type),
    revokeObjectURL: (url: string): void => {
      revokeObjectUrl(url);
    },
    dataUrl: (url: string): string => dataUrl(url),
    decodeUtf8: (bytes: number[]): string => decodeUtf8(bytes),
    encodeUtf8: (text: string): number[] => encodeUtf8(text),
    randomUUID: (): string => randomUuid(),
    parseUrl: (url: string, base: string | undefined): __NshWhatwgUrl =>
      new Whatwg(base === undefined ? new WhatwgURL(url) : new WhatwgURL(url, base)),
    webSocket: (url: string, sink: __NshSocketSink): __NshSocketLink => new SocketLink(url, sink),
  });
  setFetchListener((id: number, kind: string, json: string, bytes: number[]): void => {
    __nshFetchEvent(id, kind, json, bytes);
  });
}
