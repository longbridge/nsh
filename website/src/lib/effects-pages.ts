// The way between the Effects wall and the effects' pages. It is one document:
// at the press a stage is laid out where the next page has it and the tile's
// picture grows into it, whatever the network does; the page itself is fetched
// meanwhile and put round the stage. So the picture that has arrived is the one
// that stays, and the way back starts as fast. The addresses are real: each is a
// page of its own when it is loaded, opened in a tab or without scripts.
import { addCopyButton } from './code-copy';
import { askAgain, inBuild, initSource, initStage, initTiles, loadRuntime, openEarly, saveData, shapeIn } from './effects-client';
import type { Opens } from './effects';

/** How long the picture moves, and how long everything else fades, in milliseconds. */
const MOVE = 340;
const FADE = 180;
/** The tile's picture has gone over into the stage's own by then, or begins to on the way back. */
const CROSS = 110;
/** What a page's head says about it. */
const ABOUT = 'link[rel="canonical"], link[hreflang], meta[name="description"], meta[property^="og:"]';

/** A page as it was fetched. */
interface Page {
  title: string;
  head: Element[];
  /** The links of the bar and the footer: the bar's lead to this page in other versions. */
  links: (string | null)[];
  scripts: string;
  view: HTMLElement;
}

/** What is shown: the wall or an effect's page. */
interface View {
  path: string;
  root: HTMLElement;
}

interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** The way that is under way. `box` is where its picture is now. */
interface Move {
  path?: string;
  box?: () => Box;
  end: () => void;
}

const calm = matchMedia('(prefers-reduced-motion: reduce)');
const pathOf = (address: string) => new URL(address, location.href).pathname.replace(/(.)\/$/, '$1');
/** The effect a path is the page of; '' for the wall, null for any other page. */
export const effectAt = (path: string) => {
  const match = /(?:^|\/)effects(?:\/([a-z0-9-]+))?$/.exec(path);
  return match ? (match[1] ?? '') : null;
};
const stageOf = (view: View) => view.root.querySelector<HTMLElement>('.effect__stage');
/** What an effect's page has under the name: its source, and the tiles of others. */
const belowIn = ({ root }: Pick<View, 'root'>) => root.querySelectorAll<HTMLElement>('.effect__body, .effect__more');
const pictureOf = (tile: Element | null | undefined) => tile?.querySelector<HTMLElement>('.effect-tile__picture') ?? null;
const tileIn = (view: View, path: string) => {
  const id = effectAt(path);
  return id ? pictureOf(view.root.querySelector(`.effect-tile[data-effect="${id}"]`)) : null;
};
const inSight = (box: Box) => box.y + box.height > 0 && box.y < innerHeight;

/** The site's ease, quick off the mark: `cubic-bezier(0.2, 0, 0, 1)`. */
export function ease(t: number) {
  let [low, high] = [0, 1];
  let u = t;
  for (let i = 0; i < 24; i++) {
    u = (low + high) / 2;
    if (0.6 * (1 - u) ** 2 * u + u ** 3 < t) low = u;
    else high = u;
  }
  return 3 * (1 - u) * u ** 2 + u ** 3;
}

/**
 * The frames that show an element laid out at `rest` as the box between `from`
 * and `to`, and, for a child of it at `child` (from the corner of `rest`), those
 * that fill that box with `whole` (the child's surroundings) without stretching
 * it. Transforms alone, so that the picture moves on while the page works.
 */
export function flight(rest: Box, from: Box, to: Box, inner: { child: { x: number; y: number }; whole: { width: number; height: number } }[], steps = 40) {
  const outer: string[] = [];
  const inners: string[][] = inner.map(() => []);
  const scales: [number, number][] = [];
  for (let i = 0; i <= steps; i++) {
    const k = ease(i / steps);
    const at = (key: keyof Box) => from[key] + (to[key] - from[key]) * k;
    const [width, height] = [at('width'), at('height')];
    const [sx, sy] = [width / rest.width, height / rest.height];
    scales.push([sx, sy]);
    outer.push(`translate(${at('x') - rest.x}px, ${at('y') - rest.y}px) scale(${sx}, ${sy})`);
    inner.forEach(({ child, whole }, n) => {
      const cover = Math.max(width / whole.width, height / whole.height);
      const x = (width - cover * whole.width) / 2 + cover * child.x;
      const y = (height - cover * whole.height) / 2 + cover * child.y;
      inners[n].push(`translate(${x / sx - child.x}px, ${y / sy - child.y}px) scale(${cover / sx}, ${cover / sy})`);
    });
  }
  return { outer, inners, scales };
}

const pages = new Map<string, Page | Promise<Page>>();
const opens = new Map<string, Opens>();
let main: HTMLElement;
let now: View;
/** The wall, once it has been open: kept as it was left. */
let wall: (View & { y: number }) | undefined;
let move: Move | undefined;
/** Tells apart what was asked for last. */
let turn = 0;

const scripts = (doc: Document) => [...doc.querySelectorAll<HTMLScriptElement>('script[type="module"][src]')].map((script) => script.getAttribute('src')).sort().join();
const shellLinks = (doc: Document) => [...doc.querySelectorAll('.site-nav a, .site-nav ~ footer a')];
const viewIn = (doc: Document) => doc.querySelector<HTMLElement>('#main > .effects, #main > .effect');

function read(doc: Document): Page {
  return {
    title: doc.title,
    head: [...doc.head.querySelectorAll(ABOUT)],
    links: shellLinks(doc).map((link) => link.getAttribute('href')),
    scripts: scripts(doc),
    view: document.importNode(viewIn(doc)!, true),
  };
}

/** The page at `path`, fetched once. */
function pageAt(path: string): Page | Promise<Page> {
  const known = pages.get(path);
  if (known) return known;
  const asked = fetch(path).then(async (answer) => {
    if (!answer.ok) throw new Error(`${answer.status}`);
    const page = read(new DOMParser().parseFromString(await answer.text(), 'text/html'));
    pages.set(path, page);
    return page;
  });
  pages.set(path, asked);
  asked.catch(() => pages.delete(path));
  return asked;
}

/** Makes a view that has come to rest work: its tiles, its demo, its source. */
function start({ root }: View) {
  initTiles(root);
  loadRuntime(root);
  const stage = root.querySelector<HTMLElement>('.effect__stage');
  if (!stage) return;
  initStage(stage);
  const source = root.querySelector<HTMLElement>('[data-code]')!;
  addCopyButton(source.querySelector('pre')!, initSource(source));
}

/** Learns what the links of a view open with, and loads it as the reader reaches for one. */
function know(root: ParentNode) {
  for (const link of root.querySelectorAll<HTMLAnchorElement>('a[data-opens]')) {
    const path = pathOf(link.href);
    const what = JSON.parse(link.dataset.opens!) as Opens;
    opens.set(path, what);
    const reach = () => {
      if (saveData()) return;
      openEarly(what);
      Promise.resolve(pageAt(path)).catch(() => {});
    };
    for (const event of ['pointerenter', 'touchstart', 'focus']) link.addEventListener(event, reach, { passive: true });
  }
}

/** The stage of an effect with its opening picture, where its page has it, and nothing round it yet. */
function layOut(path: string, { stage, stills, squareTo }: Opens): View {
  const root = document.createElement('div');
  root.className = 'effect';
  root.lang = 'en';
  // Below it is the ground alone until the page is there.
  root.style.minHeight = '120vh';
  root.innerHTML = '<div class="effect__bar"></div><div class="effect__stage"><div class="effect__device"><div class="effect__still"><img alt="" decoding="sync" fetchpriority="high" draggable="false"></div></div></div>';
  root.querySelector<HTMLElement>('.effect__stage')!.dataset.stage = stage;
  const picture = root.querySelector('img')!;
  // `wide` is the one that no rule hides; more than one: they fill the stage.
  if (Object.keys(stills).length > 1) picture.dataset.opening = 'wide';
  picture.src = stills[shapeIn(innerWidth, innerHeight, stills, squareTo)] ?? stills.wide ?? '';
  return { path, root };
}

/** Puts an effect's page round its stage: the bar and the name first, what is below once all stands. */
function fill({ root }: Pick<View, 'root'>, page: Page) {
  if (root.dataset.filled !== undefined) return;
  root.dataset.filled = '';
  const view = page.view.cloneNode(true) as HTMLElement;
  if (view.dataset.runtime) root.dataset.runtime = view.dataset.runtime;
  const stage = root.querySelector('.effect__stage')!;
  root.querySelector('.effect__bar')!.replaceWith(view.querySelector('.effect__bar')!);
  if (wall) root.querySelector<HTMLAnchorElement>('.effect__bar a')!.href = wall.path;
  const [frame, needs] = [view.querySelector('.effect__stage iframe'), view.querySelector('.effect__needs')];
  if (frame) stage.querySelector('.effect__device')!.prepend(frame);
  if (needs) stage.append(needs);
  view.querySelector('.effect__stage')!.remove();
  stage.after(...view.children);
  for (const below of belowIn({ root })) below.hidden = true;
  know(root);
}

/** What the browser, search and sharing are told about the page. */
function tell(page: Page) {
  document.title = page.title;
  document.head.querySelectorAll(ABOUT).forEach((old) => old.remove());
  document.head.append(...page.head.map((element) => document.importNode(element, true)));
  const links = shellLinks(document);
  // Not from the Chinese wall, which keeps its bar round an English page.
  if (page.links.length === links.length && page.head.length > 0 && !document.documentElement.lang.startsWith('zh')) {
    links.forEach((link, i) => page.links[i] !== null && link.setAttribute('href', page.links[i]!));
  }
}

const boxOf = (element: Element): Box => {
  const { x, y, width, height } = element.getBoundingClientRect();
  return { x, y, width, height };
};

/** The tile's picture as it is seen now, its loop included. */
function pictureNow(tile: HTMLElement): HTMLElement {
  const layer = document.createElement('div');
  const { width, height } = boxOf(tile);
  layer.style.cssText = `position:absolute;inset:0 auto auto 0;width:${width}px;height:${height}px;pointer-events:none`;
  const [image, video] = [tile.querySelector('img'), tile.querySelector('video')];
  const add = (picture: HTMLElement) => {
    picture.style.cssText = 'position:absolute;inset:0;width:100%;height:100%;object-fit:cover';
    layer.append(picture);
  };
  if (image) {
    const copy = image.cloneNode() as HTMLImageElement;
    copy.decoding = 'sync';
    copy.loading = 'eager';
    add(copy);
  }
  if (video?.dataset.playing !== undefined && video.videoWidth) {
    const canvas = document.createElement('canvas');
    [canvas.width, canvas.height] = [video.videoWidth, video.videoHeight];
    canvas.getContext('2d')?.drawImage(video, 0, 0);
    add(canvas);
  }
  return layer;
}

/**
 * Shows `next` in place of the view that is there, whose picture grows out of
 * its tile or goes back into it. `y` is where `next` is scrolled to. Resolves
 * when all stands; false when another way was taken before.
 */
async function show(next: View, y: number, seek: boolean): Promise<boolean> {
  const last = now;
  const before = move;
  const mid = before?.box?.();
  const lastStage = stageOf(last);
  let from = lastStage && (before?.path === last.path && mid ? mid : boxOf(lastStage));
  const opened = tileIn(last, next.path);
  const start = opened && boxOf(opened);
  const top = boxOf(last.root).y;
  // A source of a thousand lines is work in every frame, seen or not.
  for (const below of belowIn(last)) if (!inSight(boxOf(below))) below.hidden = true;
  before?.end();
  now = next;

  // Both lie in the document while one goes: a reader who scrolls moves both.
  const { style } = last.root;
  main.append(next.root);
  style.cssText += ';position:absolute;left:0;right:0;top:0';
  scrollTo(0, y);
  let target = tileIn(next, last.path);
  if (seek && target && !inSight(boxOf(target))) target.scrollIntoView({ block: 'center' });
  style.top = `${top - boxOf(last.root).y}px`;

  const running: Animation[] = [];
  const undo: (() => void)[] = [];
  const animate = (element: Element, frames: Keyframe[], options: KeyframeAnimationOptions) => {
    const animation = element.animate(frames, { fill: 'both', ...options });
    // The first picture after the press has moved already.
    animation.currentTime = 16;
    running.push(animation);
    return animation;
  };
  const fade = (element: Element, to: 0 | 1, duration = FADE, delay = 0) => animate(element, [{ opacity: 1 - to }, { opacity: to }], { duration, delay, easing: 'ease-out' });
  const layer = (view: View, z: number) => {
    view.root.style.zIndex = `${z}`;
    if (!view.root.style.position) view.root.style.position = 'relative';
    undo.push(() => ((view.root.style.zIndex = ''), (view.root.style.position = '')));
  };
  /** Moves a stage between two boxes, over it the picture of `tile` on its way out (0) or in (1). */
  const fly = (stage: HTMLElement, a: Box, b: Box, tile?: HTMLElement, to: 0 | 1 = 0) => {
    const rest = boxOf(stage);
    const device = stage.firstElementChild as HTMLElement;
    const parts: [HTMLElement, { child: { x: number; y: number }; whole: { width: number; height: number } }][] = [];
    const inside = boxOf(device);
    parts.push([device, { child: { x: inside.x - rest.x, y: inside.y - rest.y }, whole: rest }]);
    if (tile) {
      const over = pictureNow(tile);
      stage.append(over);
      const { width, height } = boxOf(tile);
      // The stage's border is outside of what lies in it.
      parts.push([over, { child: { x: 1, y: 1 }, whole: { width, height } }]);
      tile.style.visibility = 'hidden';
      undo.push(() => (over.remove(), (tile.style.visibility = '')));
      if (to) fade(over, 1, CROSS, MOVE - CROSS);
      else {
        // The stage's own picture may still be on its way: the tile's stands for it.
        const own = stage.querySelector('img');
        const gone = () => void (over.isConnected && fade(over, 0, CROSS));
        if (!own || own.complete) gone();
        else own.decode().then(gone, () => {});
        late = own && !own.complete ? own.decode().then(() => new Promise((done) => setTimeout(done, CROSS))).catch(() => {}) : undefined;
      }
    }
    const { outer, inners, scales } = flight(rest, a, b, parts.map(([, inner]) => inner));
    const options = { duration: MOVE };
    stage.style.transformOrigin = '0 0';
    const together = [animate(stage, outer.map((transform) => ({ transform })), options)];
    parts.forEach(([part], i) => {
      part.style.transformOrigin = '0 0';
      together.push(animate(part, inners[i].map((transform) => ({ transform })), options));
    });
    const [r, s] = [parseFloat(getComputedStyle(stage).borderTopLeftRadius) || 0, tile ? parseFloat(getComputedStyle(tile).borderTopLeftRadius) || 0 : 0];
    const small = to ? b : a;
    // The corners stay round while their box is scaled.
    animate(stage, scales.map(([sx, sy], i) => {
      const k = Math.abs(ease(i / (scales.length - 1)) - (to ? 1 : 0));
      const radius = tile && small ? s + (r - s) * k : r;
      return { borderRadius: `${radius / sx}px / ${radius / sy}px` };
    }), options);
    undo.push(() => {
      stage.style.transformOrigin = '';
      for (const [part] of parts) part.style.transformOrigin = '';
    });
    return () => boxOf(stage);
  };
  let late: Promise<unknown> | undefined;
  const nextStage = stageOf(next);
  const others = (view: View) => [...view.root.children].filter((child) => !child.matches('.effect__stage, style'));
  const way: Move = { end: () => {} };
  move = way;

  if (calm.matches) {
    fade(next.root, 1, 120);
    fade(last.root, 0, 120);
  } else if (nextStage && start && opened && inSight(start)) {
    // Out of its tile; from where it is, when it was on its way back.
    layer(next, 2);
    way.path = next.path;
    way.box = fly(nextStage, before?.path === next.path && mid ? mid : start, boxOf(nextStage), opened);
    fade(last.root, 0);
    others(next).forEach((child) => fade(child, 1));
  } else if (lastStage && from && target && inSight(from) && inSight(boxOf(target))) {
    style.zIndex = '2';
    way.path = last.path;
    way.box = fly(lastStage, from, boxOf(target), target, 1);
    others(last).forEach((child) => fade(child, 0));
    fade(next.root, 1);
  } else {
    layer(next, 2);
    // Another effect in the same place, even while that place is still growing.
    if (nextStage && lastStage && from && mid && before?.path === last.path) {
      way.path = next.path;
      const box = boxOf(nextStage);
      way.box = fly(nextStage, from, box);
      fly(lastStage, from, box);
    }
    fade(next.root, 1, FADE);
    fade(last.root, 0, FADE);
  }

  let over = false;
  way.end = () => {
    if (over) return;
    over = true;
    undo.forEach((step) => step());
    running.forEach((animation) => animation.cancel());
    last.root.remove();
    style.cssText = '';
    if (move === way) move = undefined;
  };
  await Promise.all(running.map((animation) => animation.finished)).catch(() => {});
  if (over) return false;
  // In its place, the tile's picture stays until the stage's own has come; the line says that it loads.
  const still = nextStage?.querySelector<HTMLElement>('.effect__still');
  if (late && still) {
    still.dataset.loading = '';
    await late;
    if (over) return false;
  }
  way.end();
  return true;
}

const keyOf = () => (history.state as { effects?: string } | null)?.effects;
const placed = (key: string | undefined) => {
  try {
    return Number(sessionStorage.getItem(`effects-${key}`)) || 0;
  } catch {
    return 0;
  }
};
const place = (key: string | undefined) => {
  try {
    if (key) sessionStorage.setItem(`effects-${key}`, `${Math.round(scrollY)}`);
  } catch {}
};
let key: string | undefined;

/** Goes to the wall or an effect's page at `path`; `back` to one that was open, at the place it was left. */
async function go(path: string, back: boolean) {
  const mine = ++turn;
  const id = effectAt(path);
  const what = opens.get(path);
  // Nothing is known of its stage: as any other link.
  if (id && !what) return location.assign(path);
  place(key);
  if (wall === now || !effectAt(now.path)) wall = { ...now, y: scrollY };
  if (!back) history.pushState({ effects: (key = Math.random().toString(36).slice(2)) }, '', path);
  else key = keyOf();
  try {
    let page = pages.get(path);
    let next: View;
    if (id) {
      // On its way while the picture moves, for the demo to start right after.
      askAgain();
      void inBuild(what!.files[0]);
      next = layOut(path, what!);
      if (page && !(page instanceof Promise)) fill(next, page);
      // Its tiles below the stage, for the way back into one of them.
      if (back && next.root.dataset.filled !== undefined) reveal(next);
    } else if (wall?.path === path) next = wall;
    else {
      if (!page || page instanceof Promise) {
        for (const child of now.root.children) if (!child.matches('.effect__stage, style')) child.animate([{ opacity: 0 }], { duration: FADE, fill: 'both' });
        page = await pageAt(path);
        if (mine !== turn) return;
      }
      next = { path, root: page.view.cloneNode(true) as HTMLElement };
      know(next.root);
      initTiles(next.root);
      loadRuntime(next.root);
    }
    const from = now.path;
    const stands = show(next, back ? placed(key) : id ? 0 : (wall?.y ?? 0), !back);
    const known = await pageAt(path);
    if (mine === turn) tell(known);
    if (id && mine === turn && next.root.dataset.filled === undefined) {
      fill(next, known);
      if (!calm.matches) for (const child of next.root.children) if (!child.matches('.effect__stage, style')) child.animate([{ opacity: 0 }, { opacity: 1 }], FADE);
    }
    if (!(await stands) || mine !== turn) return;
    // The site was deployed since: this page's script does not know the new one.
    if (known.scripts !== scripts(document)) return location.replace(path);
    if (id) {
      reveal(next);
      start(next);
      next.root.querySelector<HTMLElement>('h1')?.focus({ preventScroll: true });
    } else {
      wall = { ...next, y: scrollY };
      tileIn(next, from)?.closest('a')?.focus({ preventScroll: true });
    }
  } catch {
    // It did not come: the browser says why, and tries again.
    if (mine === turn) location.replace(path);
  }
}

function reveal({ root }: View) {
  for (const below of belowIn({ root })) below.hidden = false;
  root.style.minHeight = '';
  root.querySelector('h1')?.setAttribute('tabindex', '-1');
}

/** Starts the page that was loaded, and takes over the links between the wall and the effects. */
export function initPages() {
  main = document.getElementById('main')!;
  const root = viewIn(document);
  if (!root) return;
  now = { path: pathOf(location.href), root };
  // As it came, before its scripts change it.
  pages.set(now.path, read(document));
  know(root);
  start(now);

  history.scrollRestoration = 'manual';
  key = keyOf();
  if (key) scrollTo(0, placed(key));
  else history.replaceState({ ...history.state, effects: (key = Math.random().toString(36).slice(2)) }, '');
  addEventListener('pagehide', () => place(key));
  if (effectAt(now.path) && !saveData()) {
    // So that the way back to the wall is as short as the one from it.
    const back = root.querySelector<HTMLAnchorElement>('.effect__bar a')!;
    (globalThis.requestIdleCallback ?? setTimeout)(() => Promise.resolve(pageAt(pathOf(back.href))).catch(() => {}));
  }

  let tile = false;
  document.addEventListener('click', (event) => {
    const link = (event.target as Element).closest?.<HTMLAnchorElement>('.effects a[href], .effect a[href]');
    // The second press of a double click lands on what has come in between.
    if (event.detail > 1 && tile && move) return event.preventDefault();
    if (!link || event.defaultPrevented || event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    if (link.target || link.origin !== location.origin || link.hash) return;
    const path = pathOf(link.href);
    if (effectAt(path) === null) return;
    event.preventDefault();
    tile = link.matches('.effect-tile');
    // One that is on its way out is not pressed any more.
    if (path !== now.path && now.root.contains(link)) void go(path, false);
  });
  addEventListener('popstate', () => {
    const path = pathOf(location.href);
    if (path === now.path) return;
    if (effectAt(path) === null) location.reload();
    else void go(path, true);
  });
}
