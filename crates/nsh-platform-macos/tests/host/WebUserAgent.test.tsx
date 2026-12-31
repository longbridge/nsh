// macOS `WKWebView` includes a standard `Version/<x> Safari/605.1.15` token in
// its default User-Agent (first view and pre-warmed spare view alike), while an
// explicit `userAgent` prop overrides it and clearing it restores the default
// (`nsh test crates/nsh-platform-macos/tests/host/WebUserAgent.test.tsx --target macos`).
import { open, test } from "nsh/test";

test("default User-Agent includes the Safari token and respects userAgent overrides", async () => {
  const app = await open("./WebUserAgent.tsx");

  await app.waitFor("Step 1: safari", { timeout: 10_000 });

  // Give the idle warm-up time to build a spare WKWebView, then mount a second
  // default view that adopts it.
  await app.wait(1000);
  await app.press("Spare default");
  await app.waitFor("Step 2: safari", { timeout: 10_000 });

  await app.press("Custom agent");
  await app.waitFor("Step 3: NshCustomAgent/1.0", { timeout: 10_000 });

  await app.press("Restore default");
  await app.waitFor("Step 4: safari", { timeout: 10_000 });
});
