// The keyboard going into a web view's page by a click is a focus of the web
// view, which the views around it hear
// (`nsh test crates/nsh-platform-macos/tests/host --target macos`).
import { open, test } from "nsh/test";

test("the views around a web view hear its page take and lose the keyboard", async () => {
  const app = await open("./WebFocusEvents.tsx");
  await app.waitFor("Loaded: 2", { timeout: 10_000 });
  await app.press("id:one");
  await app.keyboard.press("a");
  await app.waitFor("Typed: [one:a ]");
  await app.waitFor("Focus: [one+]");
  await app.press("id:two");
  await app.keyboard.press("b");
  await app.waitFor("Typed: [one:a two:b ]");
  await app.waitFor("Focus: [one+ one- two+]");
  await app.type("id:field", "c");
  await app.waitFor("Focus: [one+ one- two+ two-]");
});

test("a web view that goes away while its page has the keyboard takes the focus with it", async () => {
  const app = await open("./WebFocusEvents.tsx");
  await app.waitFor("Loaded: 2", { timeout: 10_000 });
  await app.press("id:one");
  await app.keyboard.press("x");
  await app.waitFor("Typed: [one:x ]");
  await app.waitFor("Focus: [one+ one-]");
  await app.press("id:two");
  await app.waitFor("Focus: [one+ one- two+]");
});
