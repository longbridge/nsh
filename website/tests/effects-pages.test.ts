import { beforeAll, expect, test } from 'bun:test';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

let pages: typeof import('../src/lib/effects-pages');
beforeAll(async () => {
  globalThis.matchMedia ??= (() => ({ matches: false, addEventListener() {} })) as never;
  pages = await import('../src/lib/effects-pages');
});

test('only the wall and the pages of effects are opened within the page', () => {
  const of = (path: string) => pages.effectAt(path);
  expect(['/effects', '/versions/main/effects', '/zh-CN/effects'].map(of)).toEqual(['', '', '']);
  expect(['/effects/top-up', '/versions/main/effects/top-up'].map(of)).toEqual(['top-up', 'top-up']);
  expect(['/', '/docs', '/effects/top-up.md', '/effects/play/index.html', '/docs/side-effects', '/playground'].map(of)).toEqual([null, null, null, null, null, null]);
});

test('the picture is off at once and comes to rest without a stop', () => {
  expect([pages.ease(0), pages.ease(1)].map((k) => +k.toFixed(5))).toEqual([0, 1]);
  // The second frame of 340ms has gone a visible part of the way.
  expect(pages.ease(33 / 340)).toBeGreaterThan(0.03);
  let [last, slower] = [0, false];
  let step = 0;
  for (let i = 1; i <= 100; i++) {
    const [k, was] = [pages.ease(i / 100), step];
    step = k - last;
    expect(step).toBeGreaterThan(0);
    // Faster, then slower, once.
    if (step < was - 1e-6) slower = true;
    else if (slower) expect(step).toBeLessThan(was + 1e-6);
    last = k;
  }
});

/** What `translate(…) scale(…)` makes of a point. */
const move = (transform: string, x: number, y: number) => {
  const [tx, ty, sx, sy] = transform.match(/-?[\d.]+(?:e-?\d+)?/g)!.map(Number);
  return [tx + sx * x, ty + sy * y];
};

test('the stage goes from the box of the tile to its own, and nothing in it is stretched or leaves a gap', () => {
  const rest = { x: 80, y: 112, width: 1280, height: 664 };
  for (const tile of [{ x: 80, y: 410, width: 413, height: 494 }, { x: 513, y: -120, width: 847, height: 494 }, { x: 16, y: 700, width: 358, height: 210 }]) {
    // The stage's own picture, and the tile's.
    const parts = [{ child: { x: 1, y: 1 }, whole: rest }, { child: { x: 1, y: 1 }, whole: tile }];
    const { outer, inners } = pages.flight(rest, tile, rest, parts);
    const box = (i: number) => {
      const [left, top] = move(outer[i], 0, 0);
      const [right, bottom] = move(outer[i], rest.width, rest.height);
      return [rest.x + left, rest.y + top, right - left, bottom - top].map((v) => +v.toFixed(3));
    };
    expect(box(0)).toEqual([tile.x, tile.y, tile.width, tile.height]);
    expect(box(outer.length - 1)).toEqual([rest.x, rest.y, rest.width, rest.height]);
    // At rest nothing is left of the way: the same pixels as without it.
    const own = move(inners[0].at(-1)!, 0, 0).concat(move(inners[0].at(-1)!, 1, 1)).map((v) => +v.toFixed(6));
    expect(own.map(Math.abs)).toEqual([0, 0, 1, 1]);
    parts.forEach(({ child, whole }, n) => {
      inners[n].forEach((inner, i) => {
        // On the screen: through the child's own transform, then the stage's.
        const at = (x: number, y: number) => {
          const [a, b] = move(inner, x, y);
          return move(outer[i], a + child.x, b + child.y);
        };
        const [[x0, y0], [x1, y1]] = [at(0, 0), at(100, 100)];
        expect(Math.abs(x1 - x0 - (y1 - y0))).toBeLessThan(1e-6);
        const scale = (x1 - x0) / 100;
        const [left, top] = move(outer[i], 0, 0);
        const [right, bottom] = move(outer[i], rest.width, rest.height);
        const [a, b] = [x0 - scale * child.x, y0 - scale * child.y];
        expect(a).toBeLessThan(left + 1e-6);
        expect(b).toBeLessThan(top + 1e-6);
        expect(a + scale * whole.width).toBeGreaterThan(right - 1e-6);
        expect(b + scale * whole.height).toBeGreaterThan(bottom - 1e-6);
      });
    });
  }
});

// The page that is open shows the others with its own scripts and styles.
const dist = join(import.meta.dir, '..', process.env.SITE_TEST_DIST ?? 'dist');
test.skipIf(!existsSync(join(dist, 'effects/index.html')))('every Effects page has the same scripts and styles', () => {
  const wall = readFileSync(join(dist, 'effects/index.html'), 'utf8');
  const ids = [...wall.matchAll(/data-effect="([a-z0-9-]+)"/g)].map((match) => match[1]);
  const files = (page: string) =>
    [...readFileSync(join(dist, page, 'index.html'), 'utf8').matchAll(/<script type="module"[^>]* src="([^"]+)"|<link rel="stylesheet" href="([^"]+)"/g)].map((match) => match[1] ?? match[2]).sort();
  expect(files('effects').some((file) => file.includes('EffectsPages'))).toBe(true);
  for (const page of ['zh-CN/effects', ...ids.map((id) => `effects/${id}`)]) expect([page, files(page)]).toEqual([page, files('effects')]);
});
