// A test's host message reaches a page nothing else runs: once the engine has
// gone idle, no timer or input is due. Run with
// `nsh test crates/nsh-platform-web/tests/host-message --target web`.
import { open, test } from "nsh/test";

test("a host message reaches an idle page", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("Ticks: 0");
  for (const n of [1, 2]) {
    await app.wait(1500);
    app.host.send("tick", null);
    await app.waitFor(`Ticks: ${n}`, { timeout: 1000 });
  }
});
