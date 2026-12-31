// Run with --target android. A press lands where the core laid the box out;
// it reaches the box only if the native view is there too.
import { open, test } from "nsh/test";

test("a style without a transition ends the one running", async () => {
  const app = await open("./TransitionCut.tsx");
  await app.waitFor("shift=0 glides=true presses=0");
  await app.press("id:cut");
  await app.waitFor("shift=0 glides=false presses=0");
  // Longer than what was left of the transition.
  await app.wait(500);
  await app.press("id:box");
  await app.waitFor("shift=0 glides=false presses=1");
});
