// A page keeps its own website data in a web view made ahead, too
// (`nsh test crates/nsh-platform-ios/tests/spare_web_view --target ios`).
import { open, test } from "nsh/test";

test("a web view made ahead has the data of the page that takes it", async () => {
  const app = await open("./App.tsx");
  const show = async (name: string, found: string) => {
    await app.press(name);
    await app.waitFor(`${name} found ${found}`, { timeout: 10_000 });
  };
  // Closed long enough for the next web view to be ready.
  const close = async () => {
    await app.press("Close");
    await app.wait(1500);
  };

  await app.press("Kept");
  await app.waitUntil(() => app.texts().some((t) => t.startsWith("Kept found")), { timeout: 10_000 });
  await close();
  // Not in the one made ahead, whose data is kept.
  await show("Private", "nothing");
  await close();
  // In the one made ahead, which has a store of its own.
  await show("Private", "nothing");
  await close();
  // Not in the private one made ahead.
  await show("Kept", "Kept");
});
