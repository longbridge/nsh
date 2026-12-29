// Run by run.py, which serves the pages: a page that cannot be loaded is an `onError` and no `onLoad`, though WebView
// finishes it as any page (`WebBox.Client`).
import { type App, expect, open, test } from "nsh/test";

const site = "http://127.0.0.1:8790";
const heard = (app: App) => app.texts().at(-1)!.split(" | ");

/** What the app hears once `id` is pressed, until nothing more comes. */
async function hears(app: App, id: string): Promise<string[]> {
  await app.press(`id:${id}`);
  await app.waitUntil(() => heard(app).some((line) => line.startsWith("idle")), { timeout: 10000 });
  await new Promise((done) => setTimeout(done, 700));
  return heard(app);
}

const loaded = (path: string) => ["start", `load ${site}/${path}`, `idle ${site}/${path}`, "injected"];

test("a server that cannot be reached is an error and no load, loaded again too", async () => {
  const app = await open("./App.tsx");
  const failed = ["start", "error net::ERR_CONNECTION_REFUSED", "idle http://127.0.0.1:8792/page"];
  expect(await hears(app, "unreachable")).toEqual(failed);
  expect(await hears(app, "reload")).toEqual(failed);
  expect(await hears(app, "page")).toEqual(loaded("page"));
  expect(await hears(app, "redirected-unreachable")).toEqual(failed);
});

test("a certificate that is not trusted is an error and no load, after a redirect too", async () => {
  const app = await open("./App.tsx");
  expect(await hears(app, "page")).toEqual(loaded("page"));
  const refused = ["error net::ERR_CERT_AUTHORITY_INVALID", "idle https://127.0.0.1:8791/page"];
  expect(await hears(app, "untrusted")).toEqual(refused);
  expect(await hears(app, "redirected")).toEqual(refused);
  expect(await hears(app, "missing")).toEqual(loaded("missing"));
});

test("the first page of a web view refused for its certificate is an error", async () => {
  const app = await open("./App.tsx");
  const lines = await hears(app, "untrusted");
  expect(lines).toEqual(["error net::ERR_CERT_AUTHORITY_INVALID", "idle https://127.0.0.1:8791/page"]);
});

test("a page whose image and frame are refused for their certificate is a load", async () => {
  const app = await open("./App.tsx");
  expect(await hears(app, "resources")).toEqual(loaded("resources"));
});

test("a page the server answers with an error status is a load", async () => {
  const app = await open("./App.tsx");
  expect(await hears(app, "missing")).toEqual(loaded("missing"));
});

test("a page opened at a part of it that fails is an error and no load", async () => {
  const app = await open("./App.tsx");
  expect(await hears(app, "page-part")).toEqual(loaded("page#part"));
  const refused = ["error net::ERR_CERT_AUTHORITY_INVALID", "idle https://127.0.0.1:8791/page#part"];
  expect(await hears(app, "untrusted-part")).toEqual(refused);
  expect(await hears(app, "redirected-part")).toEqual(refused);
  const unreachable = ["start", "error net::ERR_CONNECTION_REFUSED", "idle http://127.0.0.1:8792/page#part"];
  expect(await hears(app, "unreachable-part")).toEqual(unreachable);
});
