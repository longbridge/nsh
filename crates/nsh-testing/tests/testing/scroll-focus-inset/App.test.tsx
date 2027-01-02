// The focus Tab moves shows between the bars a `contentInset` keeps room for.
import { expect, open, test } from "nsh/test";

const HEIGHT = 600;
const start = (mode: string, platform: string) =>
  open("./App.tsx", { platform, width: 390, height: HEIGHT, host: { params: { mode } } } as never);
type App = Awaited<ReturnType<typeof start>>;
const top = (app: App, id: string) => app.layout(`id:${id}`)!.y;

/** The rows' places as Tab goes down all of them and Shift+Tab back up. */
async function walk(app: App, inner = () => 0) {
  const places: [row: number, y: number, inner: number][] = [];
  for (let row = 1; row <= 24; row++) {
    await app.keyboard.press("Tab");
    places.push([row, top(app, `row-${row}`), inner()]);
  }
  for (let row = 23; row >= 1; row--) {
    await app.keyboard.press("shift+Tab");
    places.push([row, top(app, `row-${row}`), inner()]);
  }
  return places;
}

for (const platform of ["macos", "windows", "linux", "web"]) {
  test(`${platform}: a focused row is never behind a bar`, async () => {
    const behind = (await walk(await start("inset", platform))).filter(([, y]) => y < 64 || y + 48 > HEIGHT - 80);
    expect(behind).toEqual([]);
  });

  test(`${platform}: in nested scroll views it is clear of both views' bars`, async () => {
    const app = await start("nested", platform);
    const behind = (await walk(app, () => top(app, "inner"))).filter(
      ([, y, inner]) => y < Math.max(64, inner + 32) || y + 48 > Math.min(HEIGHT - 80, inner + 300 - 40),
    );
    expect(behind).toEqual([]);
  });

  test(`${platform}: a view longer than what the bars leave scrolls in from either side`, async () => {
    const app = await start("tall", platform);
    for (let row = 1; row <= 24; row++) await app.keyboard.press("Tab");
    // 8 points of it show above the bar at the bottom.
    expect(top(app, "tall")).toBe(HEIGHT - 80 - 8);
    await app.keyboard.press("Tab");
    expect(top(app, "tall")).toBe(64 + 16);
    // Down until the row after it lies under the bar at the top and back: 8 points show below the bar.
    for (let row = 1; row <= 10; row++) await app.keyboard.press("Tab");
    for (let row = 9; row >= 1; row--) await app.keyboard.press("shift+Tab");
    expect(top(app, "tall") + 470).toBe(64 + 8);
    await app.keyboard.press("shift+Tab");
    expect(top(app, "tall") + 470).toBe(HEIGHT - 80 - 16);
  });
}

test("without a contentInset every row goes where it always did", async () => {
  const rows = (await walk(await start("padding", "macos"))).map(([row, y]) => [row, y]);
  // Down: each is where it lies until its end is 16 from the viewport's. Up: until its start is 16 from it.
  const down = Array.from({ length: 24 }, (_, i) => [i + 1, Math.min(64 + 56 * i, 536)]);
  const up = Array.from({ length: 23 }, (_, i) => [23 - i, Math.max(480 - 56 * i, 16)]);
  expect(rows).toEqual([...down, ...up]);
});
