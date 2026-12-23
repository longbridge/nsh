import { expect, test } from 'bun:test';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { EFFECTS, MEDIA_BUDGET, TILE_WIDTH, builtEffects, mediaOverBudget, relatedEffects, slugOf } from '../src/lib/effects';
import { COLUMNS, masonry, wallStyles } from '../src/lib/masonry';

const website = join(import.meta.dir, '..');
const ratios = EFFECTS.map((effect) => effect.height / TILE_WIDTH);

test('every effect has its own address and a demo named after it', () => {
  expect(new Set(EFFECTS.map((effect) => effect.id)).size).toBe(EFFECTS.length);
  for (const effect of EFFECTS) {
    expect(effect.id).toBe(slugOf(effect.id));
    expect(effect.demo).toBe(`fx-${effect.id}`);
    expect(effect.techniques.length).toBeGreaterThan(0);
    expect(effect.platforms.length).toBeGreaterThan(0);
  }
});

test('the card pack comes first and is the tallest', () => {
  expect(EFFECTS[0].id).toBe('card-pack');
  expect(Math.max(...EFFECTS.slice(1).map((effect) => effect.height))).toBeLessThan(EFFECTS[0].height);
});

test("a demo's own credit is the page's", () => {
  for (const effect of builtEffects(website)) {
    const source = readFileSync(join(website, 'demos', `${effect.demo}.tsx`), 'utf8');
    const credit = /^\/\/ Inspired by .*?: (https:\S+)$/m.exec(source);
    if (credit) expect(credit[1]).toBe(effect.inspiredBy.url);
  }
});

test('an effect without its demo is left out', () => {
  const root = mkdtempSync(join(tmpdir(), 'nsh-effects-'));
  try {
    expect(builtEffects(root)).toEqual([]);
    mkdirSync(join(root, 'demos'));
    writeFileSync(join(root, 'demos/fx-gooey-switch.tsx'), '');
    expect(builtEffects(root).map((effect) => effect.id)).toEqual(['gooey-switch']);
  } finally {
    rmSync(root, { recursive: true });
  }
});

test('no still or loop is over its budget', () => {
  expect(mediaOverBudget(website)).toEqual([]);

  const root = mkdtempSync(join(tmpdir(), 'nsh-effects-'));
  try {
    expect(mediaOverBudget(root)).toEqual([]);
    const folder = join(root, 'public/effects');
    mkdirSync(folder, { recursive: true });
    for (const [type, most] of Object.entries(MEDIA_BUDGET)) {
      writeFileSync(join(folder, `fits${type}`), Buffer.alloc(most));
      writeFileSync(join(folder, `large${type}`), Buffer.alloc(most + 1));
    }
    expect(mediaOverBudget(root).map((line) => line.split(':')[0]).sort()).toEqual(['large.mp4', 'large.webp']);
  } finally {
    rmSync(root, { recursive: true });
  }
});

test('related effects start with the same category and never repeat the page', () => {
  const pack = EFFECTS[0];
  const related = relatedEffects(pack, EFFECTS);
  expect(related).toHaveLength(3);
  expect(related[0].id).toBe('holographic-card');
  expect(related).not.toContain(pack);
  expect(relatedEffects(pack, [pack])).toEqual([]);
});

test('each tile goes to the shortest column, in order', () => {
  const { tiles, columns } = masonry([3, 1, 1, 1], 2, 0);
  expect(tiles.map((tile) => tile.column)).toEqual([0, 1, 1, 1]);
  expect(tiles.map((tile) => tile.above)).toEqual([0, 0, 1, 2]);
  expect(columns.map((column) => column.above)).toEqual([3, 3]);
});

test('the wall has a layout for every number of columns, and none without tiles breaks it', () => {
  for (const n of COLUMNS) {
    const { tiles } = masonry(ratios, n);
    expect(tiles.slice(0, n).map((tile) => tile.column)).toEqual(Array.from({ length: n }, (_, i) => i));
  }
  const { wall, tiles } = wallStyles(ratios);
  expect(Object.keys(wall)).toEqual(COLUMNS.map((n) => `--height-${n}`));
  expect(tiles).toHaveLength(ratios.length);
  expect(wallStyles([]).tiles).toEqual([]);
});

test('the built pages, sitemap and llms.txt list the same effects', () => {
  const dist = join(website, process.env.SITE_TEST_DIST ?? 'dist');
  const read = (file: string) => readFileSync(join(dist, file), 'utf8');
  const effects = builtEffects(website);
  expect(existsSync(join(dist, 'effects/index.html'))).toBe(effects.length > 0);
  for (const { id } of effects) {
    for (const prefix of ['', 'zh-CN/']) {
      const page = read(`${prefix}effects/${id}/index.html`);
      expect(page).toContain('data-theme-only="dark"');
      expect(read(`${prefix}effects/index.html`)).toContain(`data-effect="${id}"`);
      expect(read('sitemap.xml')).toContain(`/${prefix}effects/${id}</loc>`);
    }
    expect(read('llms.txt')).toContain(`/effects/${id}.md)`);
    expect(read(`effects/${id}.md`)).toContain('## Source');
  }
});
