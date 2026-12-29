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

test("a fling under stacked backdrop blurs does not jump or speed up", async () => {
  const app = await open("./BackdropScrollFling.tsx");
  await app.waitFor("id:page");

  // Baseline without backdrop blurs.
  await app.press("id:toggle");
  await app.drag("id:page", { x: 0, y: -120 });
  await app.wait(1500);
  const offReport = parse(app.texts().find((t) => t.startsWith("dist:")) ?? "");
  await app.drag("id:page", { x: 0, y: 120 });
  await app.wait(1500);

  // Three consecutive flings under three stacked blurred overlays.
  await app.press("id:toggle");
  const onReports: Record<string, number>[] = [];
  for (const dy of [-120, 120, -120]) {
    await app.drag("id:page", { x: 0, y: dy });
    await app.wait(1500);
    onReports.push(parse(app.texts().find((t) => t.startsWith("dist:")) ?? ""));
  }

  expect(offReport.dist ?? 0).toBeGreaterThan(80);
  for (const r of onReports) {
    expect(r.dist ?? 0).toBeGreaterThan(80);
    expect(r.maxStep ?? 999).toBeLessThan(120);
    expect(r.dur ?? 0).toBeGreaterThan((offReport.dur ?? 0) * 0.6);
  }
});
