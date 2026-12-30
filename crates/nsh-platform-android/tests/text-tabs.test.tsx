// Run with --target android: a text with tabs stays on one line where there is room (`TextLayouts.Prepared.desired`).
// Its natural width left out how far the tabs reach, so its last word always wrapped.
import { expect, open, test } from "nsh/test";

const COUNT = 4; // `LINES` of TextTabs.tsx

test("a text with tabs takes one line", async () => {
  const app = await open("./TextTabs.tsx");
  const line = app.layout("id:plain")!.height;
  for (let i = 0; i < COUNT; i++) {
    expect(app.layout(`id:own-${i}`)!.height).toBe(line);
    expect(app.layout(`id:wide-${i}`)!.height).toBe(line);
  }
});

test("a text with tabs still wraps where it does not fit", async () => {
  const app = await open("./TextTabs.tsx");
  expect(app.layout("id:narrow")!.height).toBeGreaterThan(app.layout("id:plain")!.height);
});
