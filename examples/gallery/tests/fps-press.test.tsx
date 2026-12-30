// The performance monitor's panel lets a test's presses through to the app
// (`nsh test --target macos --fps`, `.github/workflows/macos.yml`). Without
// `--fps` there is no panel and the presses land as ever.
import { expect, open, test } from "nsh/test";

test("a press reaches the row under the performance monitor's panel", async () => {
  // In a 500 pt wide window the row's center (250, 88) is under the panel.
  const app = await open("./fixtures/smoke-press-blur.tsx", { platform: "macos", width: 500, height: 220 });
  // The panel joins the app's window at its first refresh, half a second in:
  // a press before that lands whether or not the panel takes presses.
  await new Promise((resolve) => setTimeout(resolve, 1000));
  await app.press("id:row");
  await app.waitFor("text:/rows: 1/");
  await app.press("id:row");
  await app.waitFor("text:/rows: 2/");
  expect(app.shows("text:/rows: 2/")).toBe(true);
});
