// `WebViewRef.evaluate` on a real WebView2 page
// (`nsh test crates/nsh-platform-windows/tests/host --target windows`). Headless
// runs evaluate nothing.
import { open, test } from "nsh/test";

test("evaluate answers with a script's value", async () => {
  const app = await open("./App.tsx");
  await app.press("Sum");
  await app.waitFor("Result: 2", { timeout: 10_000 });
});

test("evaluate awaits a returned Promise", async () => {
  const app = await open("./App.tsx");
  await app.press("Title");
  await app.waitFor('Result: "Page"', { timeout: 10_000 });
});

test("a throwing script rejects with its code", async () => {
  const app = await open("./App.tsx");
  await app.press("Throw");
  await app.waitFor("Result: ERR_NSH_WEBVIEW_SCRIPT", { timeout: 10_000 });
});

test("sendInput clicks and types as the user", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Result: none");
  await app.press("Type");
  await app.press("Read");
  await app.waitFor('Result: "a B|true"', { timeout: 10_000 });
});

test("a page without scripts runs the app's, and does not scroll", async () => {
  const app = await open("./ScriptsOff.tsx");
  await app.waitFor("Heard: before, after, hidden", { timeout: 10_000 });
});

test("a page the user cannot scroll keeps its size", async () => {
  const app = await open("./Unscrollable.tsx");
  await app.waitFor("plain, 800 × 900", { timeout: 10_000 });
  await app.waitFor("body scrolls, 800 × 900", { timeout: 10_000 });
  await app.waitFor("both scroll, 200 × 80", { timeout: 10_000 });
  await app.waitFor("html scrolls, 800 × 900", { timeout: 10_000 });
});

test("HTML of any length shows without a base URL", async () => {
  const app = await open("./LongHtml.tsx");
  await app.waitFor("Shown: Long, about:blank", { timeout: 10_000 });
  // NSH answers what its relative URLs ask for, with nothing.
  await app.waitFor("Beside it: script 404, frame blank");
  // A relative link leads nowhere, and is no error.
  await app.press("Follow");
  await app.waitFor("Shown: Long, still", { timeout: 10_000 });
  await app.waitFor("Error: none");
});
