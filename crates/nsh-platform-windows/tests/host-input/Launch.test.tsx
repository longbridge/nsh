// The development host's own flags are not the app's arguments
// (`nsh test crates/nsh-platform-windows/tests/host-input/Launch.test.tsx --target windows`).
import { open, test } from "nsh/test";

test("the app does not see the host's arguments", async () => {
  const app = await open("./Launch.tsx", { width: 400, height: 200, platform: "windows" });
  await app.waitFor("text:Arguments []");
});
