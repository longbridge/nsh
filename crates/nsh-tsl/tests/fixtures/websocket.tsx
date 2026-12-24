import { mount, signal, Text } from "nsh";

// The global `WebSocket` over a stand-in connection (the host's
// `webSocket` hook replaced): its states, events and handlers.
const log = signal<string[]>([]);
const put = (line: string): void => log.set([...log(), line]);

const real = __nshHost();
let sink: __NshSocketSink | null = null;
__nshSetWeb({
  fetchStart: (id: number, request: string, body: number[], blob: number, start: number, end: number): void =>
    real.fetchStart(id, request, body, blob, start, end),
  fetchCancel: (id: number): void => real.fetchCancel(id),
  blobBytes: (handle: number, start: number, end: number): number[] => real.blobBytes(handle, start, end),
  createObjectURL: (handle: number, start: number, end: number, body: number[], type: string): string =>
    real.createObjectURL(handle, start, end, body, type),
  revokeObjectURL: (url: string): void => real.revokeObjectURL(url),
  dataUrl: (url: string): string => real.dataUrl(url),
  decodeUtf8: (bytes: number[]): string => real.decodeUtf8(bytes),
  encodeUtf8: (text: string): number[] => real.encodeUtf8(text),
  randomUUID: (): string => real.randomUUID(),
  parseUrl: (url: string, base: string | undefined): __NshWhatwgUrl => real.parseUrl(url, base),
  webSocket: (url: string, s: __NshSocketSink): __NshSocketLink => {
    put(`connect ${url}`);
    sink = s;
    return {
      send: (data: string | Uint8Array): void => put(`send ${typeof data === "string" ? data : data.join(",")}`),
      close: (code: number | undefined, reason: string | undefined): void => put(`close ${code} ${reason}`),
    };
  },
});

try {
  new WebSocket("http://example.com/");
} catch (e) {
  put(`scheme ${(e as DOMException).name}`);
}
const ws = new WebSocket("ws://example.com/chat");
ws.binaryType = "arraybuffer";
put(`state ${ws.readyState} ${ws.url}`);
try {
  ws.send("early");
} catch (e) {
  put(`early ${(e as DOMException).name}`);
}
ws.onopen = () => put(`open ${ws.readyState}`);
ws.onmessage = (event) => {
  const data: unknown = event.data;
  put(`message ${data instanceof ArrayBuffer ? new Uint8Array(data).join(",") : String(data)} ${event.origin}`);
};
ws.addEventListener("message", () => put("listener"));
ws.onclose = (event) => put(`closed ${event.code} ${event.reason} ${event.wasClean} ${ws.readyState}`);
const s = sink!;
s.opened();
ws.send("hi");
ws.send(new Uint8Array([1, 2]));
s.text("echo");
s.binary(new Uint8Array([3, 4]));
ws.close(1000, "done");
put(`closing ${ws.readyState}`);
s.closed(1000, "done", true);

mount(() => <Text>{log().join("\n")}</Text>);
