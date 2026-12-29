// `ref.focus()` on a web view gives its page the keyboard (#8388)
// (`nsh test crates/nsh-platform-macos/tests/host --target macos`).
import { expect, open, test } from "nsh/test";

test("focus() on a web view gives its page the keyboard", async () => {
  const app = await open("./WebFocus.tsx");
  await app.waitFor("Loaded: true", { timeout: 10_000 });
  await app.press("id:give");
  await app.keyboard.press("a");
  await app.waitFor("Page: [a]");
  // Away from a field that edits, too.
  await app.type("id:field", "b");
  await app.waitFor("Field: [b]");
  await app.press("id:give");
  await app.keyboard.press("c");
  await app.waitFor("Page: [ac]");
  expect(app.shows("Field: [b]")).toBe(true);
});
