import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

// The inline script that names what grows between the wall and an effect's page.
const component = readFileSync(join(import.meta.dir, '../src/components/EffectMoves.astro'), 'utf8');
const script = /<script is:inline>([\s\S]*?)<\/script>/.exec(component)![1];

const element = (top = 100) => ({ style: { viewTransitionName: '' }, getBoundingClientRect: () => ({ top, bottom: top + 200 }) });
type Element = ReturnType<typeof element>;

/** A page with tiles, and a stage if it is an effect's own. `fire` is an event of the browser. */
function page({ tiles = {}, stage, from, reduced = false }: { tiles?: Record<string, Element>; stage?: Element; from?: string; reduced?: boolean }) {
  const listeners: Record<string, (event: unknown) => void> = {};
  const root = { dataset: {} as Record<string, string> };
  const document = {
    documentElement: root,
    querySelector: (what: string) => {
      const id = /data-effect="(.+)"/.exec(what)?.[1];
      return what === '.effect__stage' ? (stage ?? null) : id && tiles[id] ? { querySelector: () => tiles[id] } : null;
    },
  };
  const window: Record<string, unknown> = { navigation: from ? { activation: { from: { url: from } } } : undefined };
  new Function('document', 'window', 'navigation', 'matchMedia', 'addEventListener', 'location', 'innerHeight', 'CSS', script)(
    document, window, window.navigation, () => ({ matches: reduced }), (name: string, listener: never) => (listeners[name] = listener), { href: 'https://nsh.dev/effects' }, 800, { escape: (text: string) => text },
  );
  const all = [...Object.values(tiles), ...(stage ? [stage] : [])];
  return {
    root,
    fire: (name: string, event: unknown = {}) => listeners[name](event),
    press: (id: string) => listeners.click({ target: { closest: () => ({ querySelector: () => tiles[id] }) } }),
    named: () => all.filter((one) => one.style.viewTransitionName === 'effect-stage'),
  };
}
const moves = () => {
  let finish = () => {};
  const finished = new Promise<void>((done) => (finish = done));
  return { event: { viewTransition: { finished } }, finish };
};

test('only the tile that is opened is named, and only as the page changes', () => {
  const tiles = { one: element(), other: element() };
  const wall = page({ tiles });
  expect(wall.named()).toEqual([]);
  wall.press('other');
  expect(wall.named()).toEqual([]);
  wall.fire('pageswap', moves().event);
  expect(wall.named()).toEqual([tiles.other]);
  expect(wall.root.dataset.effectMoves).toBe('');
});

test("an effect's page names its stage, or the tile below it that is opened, never both", async () => {
  const [stage, tile] = [element(), element()];
  const effect = page({ stage, tiles: { other: tile } });
  const { event, finish } = moves();
  effect.fire('pagereveal', event);
  expect(effect.named()).toEqual([stage]);
  finish();
  await Bun.sleep(0);
  expect(effect.named()).toEqual([]);
  effect.press('other');
  effect.fire('pageswap', moves().event);
  expect(effect.named()).toEqual([tile]);
});

test('back on the wall the stage shrinks into its own tile, if that is in sight', () => {
  for (const [top, named] of [[100, 1], [900, 0], [-300, 0]] as const) {
    const wall = page({ tiles: { one: element(), some: element(top) }, from: 'https://nsh.dev/effects/some/' });
    wall.fire('pagereveal', moves().event);
    expect([top, wall.named().length]).toEqual([top, named]);
  }
});

test("the browser's own forward and back find the tile by its address", () => {
  const wall = page({ tiles: { one: element(), some: element() } });
  wall.fire('pageswap', { ...moves().event, activation: { entry: { url: 'https://nsh.dev/effects/some' } } });
  expect(wall.named().length).toBe(1);
  // Back where a tile below the stage was opened, with the stage scrolled away.
  const [stage, tile] = [element(-900), element()];
  const effect = page({ stage, tiles: { other: tile }, from: 'https://nsh.dev/effects/other' });
  effect.fire('pagereveal', moves().event);
  expect(effect.named()).toEqual([tile]);
});

test('a browser without the transition, and a reader with reduced motion, get no names', () => {
  const plain = page({ tiles: { one: element() } });
  plain.press('one');
  plain.fire('pageswap');
  plain.fire('pagereveal');
  expect(plain.named()).toEqual([]);
  const calm = page({ tiles: { one: element() }, reduced: true });
  calm.press('one');
  calm.fire('pageswap', moves().event);
  expect(calm.named()).toEqual([]);
});
