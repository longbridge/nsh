// Command-period is Escape for a keyboard without that key: UIKit reports the
// period's key with Escape's name, `UIKeyInputEscape`, for what it types.
import { open, test } from "nsh/test";

test("Command-period is Escape to a shortcut and to a focused view", async () => {
  const app = await open("./CommandPeriod.tsx");
  await app.keyboard.press("mod+.");
  await app.waitFor("text:fired:escape");
  // A real touch: the pad takes no presses, which `press` needs.
  await app.drag("id:pad", { x: 0, y: 0 });
  await app.keyboard.press("mod+.");
  await app.waitFor("text:heard: Meta/MetaLeft Escape/Period");
});
