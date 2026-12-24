// Run with --target android: a seek asked before the video is prepared starts it there, and goes with its source.
import { open, test } from "nsh/test";

test("a video opened and sought in one turn starts where it was sought", async () => {
  const app = await open("./VideoEarlySeek.tsx");
  await app.press("Open at 2 s");
  await app.waitFor("ends 1, middle false", { timeout: 10_000 });
});

test("a seek of a source replaced before it loads is dropped", async () => {
  const app = await open("./VideoEarlySeek.tsx");
  await app.press("Open after another");
  await app.waitFor("ends 1, middle true", { timeout: 10_000 });
});
