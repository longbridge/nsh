// Opens the dense page by a press and holds it: with `--fps -v` the
// `nsh::fps` line of the second holding the press reads the longest
// main-thread frame (`frame .../max`).
import { open, test } from "nsh/test";

test(
  "dense page open",
  async () => {
    const app = await open("./App.tsx", { width: 1800, height: 1050 });
    await app.waitFor("Open");
    await app.wait(2_000);
    // DENSE_LOOPS > 1 opens and closes it again, for a profiler.
    const loops = Number(process.env.DENSE_LOOPS ?? 1);
    for (let i = 0; i < loops; i++) {
      console.log(`@@dense press ${Date.now()}`);
      await app.press("id:open");
      await app.waitFor("Name 0-0");
      console.log(`@@dense shown ${Date.now()}`);
      await app.wait(i + 1 < loops ? 600 : 2_000);
      if (i + 1 < loops) {
        await app.press("id:close");
        await app.waitFor("Open");
        await app.wait(400);
      }
    }
    console.log("@@dense end");
  },
  60_000,
);
