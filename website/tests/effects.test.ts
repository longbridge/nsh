import { expect, test } from 'bun:test';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { CATEGORIES, CREDITED, EFFECTS, MEDIA_BUDGET, TILE_WIDTH, builtEffects, mediaOverBudget, relatedEffects, slugOf, sourcesOf, type Effect } from '../src/lib/effects';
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

test('filters have addresses of their own', () => {
  expect(CATEGORIES.map(slugOf)).toEqual(['input', 'menus-search', 'lists-sheets', 'data', 'cards']);
});

test('every effect credits its source, on its page and in its demo', () => {
  for (const { credit } of EFFECTS) {
    expect(Object.keys(CREDITED)).toContain(credit.kind);
    expect(sourcesOf(credit).length === 0).toBe(credit.kind === 'own');
    for (const source of sourcesOf(credit)) {
      expect(source.title.trim()).not.toBe('');
      expect(source.creator.trim()).not.toBe('');
      expect(source.url).toMatch(/^https:\/\/\S+$/);
    }
  }
  for (const { demo, credit } of builtEffects(website)) {
    const source = readFileSync(join(website, 'demos', `${demo}.tsx`), 'utf8');
    if (credit.kind === 'own') expect(source).not.toMatch(/^\/\/ (Inspired by|Recreated from|Our own idea)/m);
    else expect(source).toMatch(new RegExp(`^// ${CREDITED[credit.kind]} `, 'm'));
    for (const { title, creator, url } of sourcesOf(credit)) expect(source).toContain(`${title} by ${creator}: ${url}`);
  }
});

test('a showpiece has a filter of its own, every other effect a category', () => {
  for (const { use, category } of EFFECTS) expect(category === undefined).toBe(use === 'showpiece');
});

test('an effect without its demo is left out', () => {
  const root = mkdtempSync(join(tmpdir(), 'nsh-effects-'));
  try {
    expect(builtEffects(root)).toEqual([]);
    mkdirSync(join(root, 'demos'));
    writeFileSync(join(root, 'demos/fx-mini-player.tsx'), '');
    expect(builtEffects(root).map((effect) => effect.id)).toEqual(['mini-player']);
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
  const [first] = EFFECTS;
  const like = (id: string, category: Effect['category']): Effect => ({ ...first, id, category });
  const page = like('page', 'Data');
  const all = [page, like('a', 'Cards'), like('b', 'Input'), like('c', 'Data'), like('d', 'Cards')];
  expect(relatedEffects(page, all).map((effect) => effect.id)).toEqual(['c', 'a', 'b']);
  expect(relatedEffects(page, [page])).toEqual([]);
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
    expect(tiles.slice(0, n).map((tile) => tile.column)).toEqual(Array.from({ length: Math.min(n, ratios.length) }, (_, i) => i));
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
      expect(page).toContain('class="effect__credit"');
      expect(read(`${prefix}effects/index.html`)).toContain(`data-effect="${id}"`);
      expect(read('sitemap.xml')).toContain(`/${prefix}effects/${id}</loc>`);
    }
    expect(read('llms.txt')).toContain(`/effects/${id}.md)`);
    expect(read(`effects/${id}.md`)).toContain('## Source');
  }
});
