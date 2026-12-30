// Run with --target android (API 31+). Plain blur bars can use pictures.
// Tinting the first bar forces the overlapping blur to record a render node.
import { type App, expect, open, test } from "nsh/test";

async function fling(app: App, seq: number, delta: number, horizontal = false) {
  await app.drag("id:page", horizontal ? { x: delta, y: 0 } : { x: 0, y: delta });
  // A slow fling can outlive app.drag. Never reuse the previous result.
  await app.waitFor(`text:/ seq:${seq}$/`, { timeout: 4000 });
  const report = app.texts().find((t) => t.endsWith(` seq:${seq}`))!;
  const values: Record<string, number> = {};
  for (const field of report.split(" ")) {
    const [name, value] = field.split(":");
    values[name!] = Number(value);
  }
  return values;
}

async function compareFlings(app: App, horizontal = false) {
  await app.press("id:toggle");
  await app.waitFor("text:blur:off");
  // A return fling can stop at the edge. Compare each direction with its own run.
  const forward = await fling(app, 1, -120, horizontal);
  const back = await fling(app, 2, 120, horizontal);
  expect(forward.dist).toBeGreaterThan(80);
  expect(Math.min(forward.events, back.events)).toBeGreaterThan(3);

  await app.press("id:toggle");
  await app.waitFor("text:blur:on");
  let seq = 2;
  async function check(delta: number) {
    const baseline = delta < 0 ? forward : back;
    const r = await fling(app, ++seq, delta, horizontal);
    // Check progress as well as duration. A single jump can be shorter than
    // the drag itself, and Android still sends a delayed momentum end.
    expect(r.dist).toBeGreaterThan(baseline.dist * 0.8);
    expect(r.events).toBeGreaterThan(Math.max(3, baseline.events * 0.5));
    expect(r.dur).toBeGreaterThan(baseline.dur * 0.6);
    expect(r.maxStep).toBeLessThan(Math.min(r.dist * 0.7, baseline.maxStep * 3));
  }
  await check(-120);
  await check(120);
  await app.press("id:tint");
  await app.waitFor("text:tint:on");
  await check(-120);
}

test("a vertical fling under stacked blurs keeps moving smoothly", async () => {
  const app = await open("./BackdropScrollFling.tsx");
  await app.waitFor("id:page");
  await compareFlings(app);
});

test("a horizontal fling under stacked blurs keeps moving smoothly", async () => {
  const app = await open("./BackdropScrollFling.tsx");
  await app.press("id:axis");
  await app.waitFor("text:axis:x");
  await compareFlings(app, true);
});

test("a zoomed Scroll keeps flinging under stacked blurs", async () => {
  const app = await open("./BackdropScrollFling.tsx");
  await app.press("id:zoom");
  await app.waitFor("text:zoom:on");
  await app.press("id:zoom2");
  await app.waitFor("text:scale:2.0");
  await compareFlings(app);
});

test("a native smooth scroll snaps to the next interval under stacked blurs", async () => {
  const app = await open("./BackdropScrollFling.tsx");
  await app.press("id:snap");
  await app.waitFor("text:snap:on");
  const first = await fling(app, 1, -120);
  expect(first.events).toBeGreaterThan(3);
  expect(first.end).toBe(200);
  await app.press("id:tint");
  await app.waitFor("text:tint:on");
  const next = await fling(app, 2, -120);
  expect(next.events).toBeGreaterThan(3);
  expect(next.end).toBe(400);
});
