import { afterAll, beforeAll, expect, spyOn, test } from 'bun:test';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { builtEffects, effectSource, hasSince, loadEffects, mediaFiles, mediaHref, moreEffects, photographers, type Effect } from '../src/lib/effects';
import { lineHtml, sourceParts } from '../src/lib/effect-source';
import { COLUMNS, mosaic } from '../src/lib/mosaic';

const website = join(import.meta.dir, '..');
const play = join(website, 'public/play');

let root: string;
const put = (path: string, content: string | object) => {
  const file = join(root, path);
  mkdirSync(join(file, '..'), { recursive: true });
  writeFileSync(file, typeof content === 'string' ? content : JSON.stringify(content));
};
const about = { name: 'Name', description: 'It moves.', goodFor: 'Good for tests.', use: 'showpiece', techniques: ['Drag'], stage: 'wide', height: 320, platforms: ['Web'], credit: { kind: 'own' } };
const by = (photographer: string, page: string) => ({ photographer, page, licence: 'A licence' });

beforeAll(() => {
  root = mkdtempSync(join(tmpdir(), 'nsh-effects-'));
  put('order.json', ['b', 'broken', 'a', 'gone', 'unsaid', 'uncredited', 'undated', 'a', 7, '../a']);
  put('photos/photos.json', { shore: { of: [by('Someone', 'https://example.com/1')] }, sheet: { of: [by('Someone', 'https://example.com/1'), by('Other', 'https://example.com/2'), by('Someone', 'https://example.com/3')] } });
  put('effects/a/App.tsx', '<Image src="/effects/photos/shore-small.webp" /> <Image src="/effects/photos/sheet.webp" />');
  put('effects/a/effect.json', { ...about, stage: 'phone' });
  for (const file of ['still.webp', 'loop.mp4', 'stage.webp']) put(`effects/a/${file}`, '');
  put('effects/b/App.tsx', '');
  put('effects/b/effect.json', { ...about, since: '0.12.0' });
  for (const file of ['stage.webp', 'stage-tall.webp', 'stage-square.webp']) put(`effects/b/${file}`, '');
  put('effects/broken/App.tsx', '');
  put('effects/broken/effect.json', '{');
  put('effects/unsaid/App.tsx', '');
  put('effects/unsaid/effect.json', { ...about, techniques: undefined });
  put('effects/undated/App.tsx', '');
  put('effects/undated/effect.json', { ...about, since: 12 });
  put('effects/uncredited/App.tsx', '');
  put('effects/uncredited/effect.json', { ...about, credit: { kind: 'inspired', title: 'Work' } });
});
afterAll(() => rmSync(root, { recursive: true }));

test('the catalog is read in its order, without an effect that cannot be read or lacks what its page needs', () => {
  const [b, a, ...more] = loadEffects(root);
  expect(more).toEqual([]);
  expect(b).toMatchObject({ id: 'b', demo: 'fx-b', since: '0.12.0', photos: [], media: { stage: 'effects/b/stage.webp', tall: 'effects/b/stage-tall.webp', square: 'effects/b/stage-square.webp' } });
  expect(a.media).toEqual({ poster: 'effects/a/still.webp', loop: 'effects/a/loop.mp4', stage: 'effects/a/stage.webp' });
  expect(mediaHref(a.media.poster!)).toBe('/effects/a/still.webp');
});

test('a catalog whose order or photographs cannot be read has no effects, and the log says so', () => {
  const warn = spyOn(console, 'warn').mockImplementation(() => {});
  const good = { 'order.json': readFileSync(join(root, 'order.json'), 'utf8'), 'photos/photos.json': readFileSync(join(root, 'photos/photos.json'), 'utf8') };
  try {
    for (const [file, content] of Object.entries(good)) {
      for (const broken of ['{', 'null', undefined]) {
        if (broken === undefined) rmSync(join(root, file));
        else put(file, broken);
        warn.mockClear();
        expect([file, broken, loadEffects(root)]).toEqual([file, broken, []]);
        expect(warn.mock.calls.flat().join()).toContain('no Effects pages');
      }
      put(file, content);
    }
    expect(loadEffects(root)).toHaveLength(2);
  } finally {
    warn.mockRestore();
  }
});

test('an effect credits each photograph it shows once, by photographer', () => {
  expect(photographers(loadEffects(root)[1].photos)).toEqual([
    { name: 'Someone', pages: ['https://example.com/1', 'https://example.com/3'] },
    { name: 'Other', pages: ['https://example.com/2'] },
  ]);
});

test('a version has the effects of its own release and earlier ones, main all', () => {
  for (const [version, since, has] of [['main', '9.0.0', true], ['v0.11.0', undefined, true], ['v0.11.0', '0.11.0', true], ['v0.11.0', '0.11.1', false], ['v0.11.0', '0.12.0', false], ['v0.12.1', '0.12.0', true], ['v1.0.0', '0.12.0', true]] as const) {
    expect([version, since, hasSince(version, since)]).toEqual([version, since, has]);
  }
});

test('an effect the player has no bundle of is left out', () => {
  const effects = loadEffects(root);
  const folder = mkdtempSync(join(tmpdir(), 'nsh-play-'));
  try {
    // Without a player the pages show the sources alone.
    expect(builtEffects(folder, effects)).toEqual(effects);
    mkdirSync(join(folder, 'demos'));
    writeFileSync(join(folder, 'index.html'), '');
    expect(builtEffects(folder, effects)).toEqual([]);
    for (const { demo } of effects.slice(0, 1)) writeFileSync(join(folder, 'demos', `${demo}.js`), '');
    expect(builtEffects(folder, effects)).toEqual(effects.slice(0, 1));
  } finally {
    rmSync(folder, { recursive: true });
  }
});

test("a source's lines keep their text, with one element for neighbors of a color", async () => {
  const line = [{ content: 'if', color: '#8250DF' }, { content: ' ', color: '#24292F' }, { content: 'else', color: '#8250df' }, { content: ' a<b&c', color: '#24292f' }];
  expect(lineHtml(line)).toBe('<span class="k">if else</span> a&lt;b&amp;c');

  const text = (html: string) => html.replace(/<[^>]+>/g, '').replace(/&lt;/g, '<').replace(/&amp;/g, '&');
  const code = 'import { mount } from "nsh";\nmount(() => <View />, 1 < 2 && 3);';
  // The page's part may be a comment alone.
  for (const source of ['', code, `${'// What it is.\n'.repeat(60)}${code}`]) {
    const { first, rest } = await sourceParts(source);
    expect(text(first + rest)).toBe(source);
    expect(first.split('\n').length).toBeLessThanOrEqual(40);
    expect(rest !== '').toBe(source.length > 200);
  }
  expect((await sourceParts(code)).first).toContain('<span class="k">');
});

test('more effects are the next on the wall, around its end, without the page itself', () => {
  const [first] = loadEffects(root);
  const all = ['a', 'b', 'c', 'd', 'e'].map((id): Effect => ({ ...first, id }));
  const after = (at: number, of = all) => moreEffects(of[at], of).map((effect) => effect.id);
  expect(after(0)).toEqual(['b', 'c', 'd']);
  expect(after(3)).toEqual(['e', 'a', 'b']);
  expect(after(1, all.slice(0, 2))).toEqual(['a']);
  expect(after(0, all.slice(0, 1))).toEqual([]);
});

test('the mosaic fills whole rows, whatever the number of effects', () => {
  for (let count = 0; count <= 20; count++) {
    const places = mosaic(count);
    expect(places).toHaveLength(count);
    const cells = places.flatMap(({ column: [from, to], row, rows }) =>
      Array.from({ length: (to - from) * rows }, (_, i) => `${row + Math.floor(i / (to - from))}:${from + (i % (to - from))}`));
    // No two tiles overlap and no cell stays empty.
    expect(new Set(cells).size).toBe(cells.length);
    const last = Math.max(0, ...places.map(({ row, rows }) => row + rows - 1));
    expect(cells.length).toBe(last * COLUMNS);
    // Every row has a tile that gives it its height.
    for (let row = 1; row <= last; row++) expect(places.some((place) => place.sets && place.row === row)).toBe(true);
  }
});

test('eight effects: a large one beside two, the same turned round, and a pair', () => {
  expect(mosaic(8).map(({ column: [from, to], row, rows }) => [from, to, row, rows])).toEqual([
    [1, 8, 1, 2], [8, 13, 1, 1], [8, 13, 2, 1],
    [1, 6, 3, 1], [1, 6, 4, 1], [6, 13, 3, 2],
    [1, 8, 5, 1], [8, 13, 5, 1],
  ]);
});

test('seven effects are the first seven of eight, the last across the row', () => {
  expect(mosaic(7).slice(0, 6)).toEqual(mosaic(8).slice(0, 6));
  expect(mosaic(7)[6]).toMatchObject({ column: [1, COLUMNS + 1], row: 5, sets: true });
});

test('a banner stands above the mosaic, which is the same without it', () => {
  for (const count of [1, 2, 9]) {
    const [banner, ...rest] = mosaic(count, true);
    expect(banner).toEqual({ column: [1, COLUMNS + 1], row: 1, rows: 1, sets: true, banner: true });
    expect(rest.map((place) => ({ ...place, row: place.row - 1 }))).toEqual(mosaic(count - 1));
  }
  expect(mosaic(0, true)).toEqual([]);
});

test('the built pages, sitemap and llms.txt list the same effects', () => {
  const dist = join(website, process.env.SITE_TEST_DIST ?? 'dist');
  // What the catalog says is compared as text: a page writes `'` and `&` as entities.
  const plain = (html: string) => html.replace(/&(?:#(\d+)|(lt|gt|quot|apos));/g, (_, code, name) => (code ? String.fromCharCode(Number(code)) : { lt: '<', gt: '>', quot: '"', apos: "'" }[name as 'lt']!)).replace(/&amp;/g, '&');
  const read = (file: string) => readFileSync(join(dist, file), 'utf8');
  const effects = builtEffects(play);
  for (const file of ['effects/index.html', 'zh-CN/effects/index.html', 'effects.md']) expect(existsSync(join(dist, file))).toBe(effects.length > 0);
  for (const { id, photos } of effects) {
    const page = read(`effects/${id}/index.html`);
    expect(page).toContain('class="effect__credit"');
    // A page that holds only the first lines links the rest where no script brings it.
    const code = page.slice(page.indexOf('data-code'));
    if (existsSync(join(dist, 'effects', id, 'source.json'))) expect(code).toMatch(new RegExp(`<noscript>\\s*<p>\\s*<a href="[^"]*/effects/${id}\\.md"`));
    // The Chinese wall leads to the one page there is.
    for (const wall of ['effects/index.html', 'zh-CN/effects/index.html']) expect(read(wall)).toMatch(new RegExp(`href="[^"]*(?<!zh-CN)/effects/${id}"[^>]* data-effect="${id}"`));
    expect(existsSync(join(dist, 'zh-CN/effects', id))).toBe(false);
    expect(read('sitemap.xml')).toContain(`/effects/${id}</loc></url>`);
    expect(read('sitemap.xml')).not.toContain(`/zh-CN/effects/${id}`);
    expect(read('llms.txt')).toContain(`/effects/${id}.md)`);
    expect(read(`effects/${id}.md`)).toContain('## Source');
    expect(read(`effects/${id}/source.txt`)).toBe(`${effectSource(id)}\n`);
    for (const { name, pages } of photographers(photos)) {
      expect(plain(page)).toContain(name);
      for (const href of pages) expect(plain(page)).toContain(`href="${href}"`);
    }
  }
  for (const { id, file } of mediaFiles()) expect(existsSync(join(dist, 'effects', id, file))).toBe(true);
});
