// Run with --target android (API 31+): stacked backdrop blurs over a scrolling
// view must not invoke computeScroll during Backdrop.onPreDraw, so a fling
// keeps the same duration and smooth per-frame steps as without blurs.
import { expect, open, test } from "nsh/test";

function parse(text: string) {
  const map: Record<string, number> = {};
  for (const part of text.split(" ")) {
    const [k, v] = part.split(":");
    if (k && v) map[k] = Number(v);
  }
  return map;
}

async function waitReport(app: Awaited<ReturnType<typeof open>>, seq: number) {
  const tag = ` seq:${seq}`;
  for (let i = 0; i < 40; i++) {
    const text = app.texts().find((t) => t.startsWith("dist:") && t.endsWith(tag));
    if (text) return parse(text);
    await app.wait(100);
  }
  return {};
}

test("a fling under stacked backdrop blurs does not jump or speed up", async () => {
  const app = await open("./BackdropScrollFling.tsx");
  await app.waitFor("id:page");
  let seq = 0;

  // Baseline without backdrop blurs.
  await app.press("id:toggle");
  await app.waitFor("text:blur:off");
  await app.drag("id:page", { x: 0, y: -120 });
  const offReport = await waitReport(app, ++seq);
  await app.drag("id:page", { x: 0, y: 120 });
  await waitReport(app, ++seq);

  // Three consecutive flings under three stacked blurred overlays.
  await app.press("id:toggle");
  await app.waitFor("text:blur:on");
  const onReports: Record<string, number>[] = [];
  for (const dy of [-120, 120, -120]) {
    await app.drag("id:page", { x: 0, y: dy });
    onReports.push(await waitReport(app, ++seq));
  }

  expect(offReport.dist ?? 0).toBeGreaterThan(80);
  for (const r of onReports) {
    expect(r.dist ?? 0).toBeGreaterThan(80);
    expect(r.maxStep ?? 999).toBeLessThan(120);
    expect(r.dur ?? 0).toBeGreaterThan((offReport.dur ?? 0) * 0.6);
  }
});

test("a zoomed Scroll fling under stacked backdrop blurs does not stall or speed up", async () => {
  const app = await open("./BackdropScrollFling.tsx");
  await app.waitFor("id:page");
  let seq = 0;

  // Switch to ZScroll and zoom to 2x.
  await app.press("id:zoom");
  await app.waitFor("text:zoom:on");
  await app.press("id:zoom2");
  await app.waitFor("text:scale:2.0");

  // Baseline without backdrop blurs.
  await app.press("id:toggle");
  await app.waitFor("text:blur:off");
  await app.drag("id:page", { x: 0, y: -120 });
  const offReport = await waitReport(app, ++seq);
  await app.drag("id:page", { x: 0, y: 120 });
  await waitReport(app, ++seq);

  // Flings under three stacked blurred overlays must keep flinging smoothly.
  await app.press("id:toggle");
  await app.waitFor("text:blur:on");
  const onReports: Record<string, number>[] = [];
  for (const dy of [-120, 120]) {
    await app.drag("id:page", { x: 0, y: dy });
    onReports.push(await waitReport(app, ++seq));
  }

  expect(offReport.dist ?? 0).toBeGreaterThan(80);
  for (const r of onReports) {
    expect(r.dist ?? 0).toBeGreaterThan(80);
    expect(r.maxStep ?? 999).toBeLessThan(120);
    expect(r.dur ?? 0).toBeGreaterThan((offReport.dur ?? 0) * 0.6);
  }
});
