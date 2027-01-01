import { Image, mount, signal, Text, View } from "nsh";

// The web globals: `fetch` (a response's text and JSON, a failure, an
// abort), `crypto.randomUUID`, blobs and blob URLs, `URL`.
const log = signal<string[]>([]);
const controller = new AbortController();
const put = (line: string): void => log.set([...log(), line]);

async function texts(): Promise<void> {
  const r = await fetch("https://example.com/text", { headers: { "X-Test": "1" } });
  put(`text ${r.status} ${r.ok} ${r.headers.get("content-type")} ${await r.text()}`);
  // The slow request is in flight now: abort it.
  controller.abort();
}

async function json(): Promise<void> {
  const r = await fetch(new URL("https://example.com/json"), { method: "post", body: "ping" });
  const data: { n: number; s: string } = await r.json();
  put(`json ${data.n} ${data.s} ${r.statusText}`);
}

async function failure(): Promise<void> {
  try {
    await fetch("https://example.com/fail");
    put("fail: resolved");
  } catch (e) {
    put(`fail ${e instanceof TypeError} ${(e as Error).message}`);
  }
}

async function refused(): Promise<void> {
  try {
    await fetch("https://denied.example/");
  } catch (e) {
    const err = e as TypeError & { code: string; resource: string };
    put(`refused ${err.code} ${err.resource}`);
  }
}

async function aborted(): Promise<void> {
  try {
    await fetch("https://example.com/slow", { signal: controller.signal });
    put("abort: resolved");
  } catch (e) {
    put(`abort ${(e as Error).name}`);
  }
}

async function local(): Promise<void> {
  const blob = new Blob(["héllo ", new Uint8Array([119, 111, 114, 108, 100])], { type: "Text/Plain" });
  const url = URL.createObjectURL(blob);
  const r = await fetch(url);
  const d = await fetch("data:text/plain;base64,aGk=");
  put(`blob ${blob.size} ${blob.type} ${url.startsWith("blob:nsh://app/")} ${await r.text()} ${await d.text()}`);
  URL.revokeObjectURL(url);
  try {
    await fetch(url);
  } catch (e) {
    put(`revoked ${(e as Error).message}`);
  }
}

const uuid = crypto.randomUUID();
put(`uuid ${/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(uuid)} ${uuid !== crypto.randomUUID()}`);
const u = new URL("../b?x=1#h", "https://example.com/a/c");
put(`url ${u.href} ${u.host} ${u.searchParams.get("x")}`);

void texts();
void json();
void failure();
void refused();
void aborted();
void local();

// An image of a blob URL: its bytes go with the source.
const png = new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])], { type: "image/png" });
const picture = URL.createObjectURL(png);

mount(() => (
  <View>
    <Image src={picture} style={{ width: 10, height: 10 }} />
    <Text>{log().join("\n")}</Text>
  </View>
));
