// The Effects pages in the browser: which tile plays, and the
// still that covers a detail page's demo while it loads.

import type { Opens, Shape } from './effects';

const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
const touch = matchMedia('(hover: none)');

/** Shows a tile's loop over its still. The file loads the first time it plays. */
function play(tile: HTMLElement) {
  const video = tile.querySelector('video');
  if (!video || tile.dataset.active !== undefined || reducedMotion.matches) return;
  if (saveData()) return;
  tile.dataset.active = '';
  if (!video.src) {
    video.src = video.dataset.src!;
    // Shown from its first frame on, which is the still: nothing jumps.
    video.addEventListener('playing', () => {
      if (tile.dataset.active !== undefined) video.dataset.playing = '';
    });
  }
  // Refused in a power-saving mode, or stopped before it started: the still stays.
  video.play().catch(() => {});
}

function stop(tile: HTMLElement) {
  const video = tile.querySelector('video');
  if (!video || tile.dataset.active === undefined) return;
  delete tile.dataset.active;
  delete video.dataset.playing;
  video.pause();
  if (video.readyState > 0) video.currentTime = 0;
}

const saveData = () => (navigator as { connection?: { saveData?: boolean } }).connection?.saveData === true;
const asked = new Set<string>();

/** Loads `address` into the browser's cache, once, for the page that will ask for it. */
async function early(file: string) {
  const address = await inBuild(file);
  if (asked.has(address)) return;
  asked.add(address);
  try {
    const answer = await fetch(address, { priority: 'low' } as RequestInit);
    // Read to its end, or the cache does not keep it; kept nowhere, as the runtime is large.
    await answer.body?.pipeTo(new WritableStream());
  } catch {
    asked.delete(address);
  }
}

let build: Promise<string> | undefined;

/**
 * A file of the Effects' player (`PLAYER`) in the build the site has now. The
 * name of that build is asked for past every cache: a page the browser kept
 * from before a deployment then still finds a whole player, and never files of
 * two. Any other address is as it was, and so is this one when nobody answers:
 * the player's page there asks again.
 */
export async function inBuild(address: string): Promise<string> {
  const [, folder, file] = /^(.*\/effects\/play\/)(.*)$/.exec(address) ?? [];
  if (!folder) return address;
  build ??= fetch(`${folder}build.txt`, { cache: 'no-store' }).then((answer) => (answer.ok ? answer.text() : Promise.reject(new Error(`${answer.status}`))));
  try {
    return `${folder}${(await build).trim()}/${file}`;
  } catch {
    build = undefined;
    return address;
  }
}

/** Which of its `stills` an effect's page shows in a window of this size: the stage and the choice of `EffectDetail.astro`. */
export function shapeIn(width: number, height: number, stills: Opens['stills'], squareTo = 1.2): Shape {
  const wide = Math.min(width - (width <= 800 ? 32 : 48), 1280);
  const most = width <= 800 ? width - 36 : width < 900 ? Infinity : (width - 48) * 0.597;
  const high = Math.min(Math.max(256, height - 128), ...(width <= 640 ? [800, (wide * 720) / 358] : [Math.max(height - 236, 608), 768, most])) - 2;
  const ratio = (wide - 2) / high;
  if (stills.flat && ratio >= 2.1 && high <= 480) return 'flat';
  if (stills.short && ratio >= 8 / 15 && ratio <= 1) return 'short';
  if (stills.square && ratio >= 0.9 && ratio <= squareTo) return 'square';
  return stills.tall && ratio <= 1 ? 'tall' : 'wide';
}

/** Loads what a link's page opens with as the reader reaches for it (`opensWith`). */
function openEarly(link: HTMLElement) {
  if (saveData() || !link.dataset.opens) return;
  const { files, stills, squareTo } = JSON.parse(link.dataset.opens) as Opens;
  files.forEach(early);
  const still = stills[shapeIn(innerWidth, innerHeight, stills, squareTo)];
  if (still) new Image().src = still;
}

let started = false;

/**
 * Every tile on the page plays while it is pointed at or focused; on touch, the
 * one nearest the middle does, of those at least half on the screen, and only
 * once the page itself has loaded: a loop is as large as all of the stills.
 */
export function initTiles() {
  if (started) return;
  started = true;
  const tiles = [...document.querySelectorAll<HTMLElement>('.effect-tile')];
  for (const tile of tiles) {
    const update = () => {
      if (touch.matches) return;
      if (tile.matches(':hover, :focus-visible')) play(tile);
      else stop(tile);
    };
    for (const event of ['pointerenter', 'pointerleave', 'focus', 'blur']) tile.addEventListener(event, update);
  }

  let frame = 0;
  const nearest = () => {
    frame = 0;
    if (!touch.matches || document.readyState !== 'complete') return;
    const middle = innerHeight / 2;
    let best: HTMLElement | undefined;
    let least = Infinity;
    for (const tile of tiles) {
      const box = tile.getBoundingClientRect();
      const seen = Math.min(box.bottom, innerHeight) - Math.max(box.top, 0);
      if (box.height === 0 || seen < Math.min(box.height, innerHeight) / 2) continue;
      const distance = Math.hypot((box.top + box.bottom) / 2 - middle, (box.left + box.right) / 2 - innerWidth / 2);
      if (distance < least) [best, least] = [tile, distance];
    }
    for (const tile of tiles) if (tile !== best) stop(tile);
    if (best) play(best);
  };
  const schedule = () => (frame ||= requestAnimationFrame(nearest));
  addEventListener('scroll', schedule, { passive: true });
  addEventListener('resize', schedule);
  touch.addEventListener('change', () => {
    tiles.forEach(stop);
    schedule();
  });
  reducedMotion.addEventListener('change', () => {
    if (reducedMotion.matches) tiles.forEach(stop);
    else schedule();
  });
  addEventListener('load', schedule);
  for (const link of document.querySelectorAll<HTMLElement>('[data-opens]')) {
    for (const event of ['pointerenter', 'touchstart', 'focus']) link.addEventListener(event, () => openEarly(link), { passive: true });
  }
  // The runtime is the most of what an effect's page waits for: it comes once the wall is there and the browser idle.
  const runtime = document.querySelector<HTMLElement>('[data-runtime]')?.dataset.runtime;
  const load = () => (JSON.parse(runtime!) as string[]).forEach(early);
  const ahead = () => (globalThis.requestIdleCallback ?? setTimeout)(load);
  if (runtime && !saveData()) {
    // An effect's own page needs it now, while the tile still grows into its stage.
    if (document.querySelector('.effect__stage')) load();
    else if (document.readyState === 'complete') ahead();
    else addEventListener('load', ahead);
  }
  schedule();
}

/**
 * Adds the rest of an effect's source to its first lines when the reader comes
 * to it. Returns the whole text, waiting for the rest if it is not there yet;
 * when that fails, the next call asks for it again.
 */
export function initSource(root: HTMLElement): () => Promise<string> {
  const code = root.querySelector('code')!;
  let rest: Promise<void> | undefined;
  // The Markdown page has it all: its link shows while the rest is not here.
  const link = root.querySelector<HTMLElement>('p');
  const load = () =>
    (rest ??= (async () => {
      if (!root.dataset.rest) return;
      try {
        const answer = await fetch(root.dataset.rest);
        if (!answer.ok) throw new Error(`${answer.status}`);
        code.insertAdjacentHTML('beforeend', ((await answer.json()) as { rest: string }).rest);
        if (link) link.hidden = true;
      } catch (error) {
        rest = undefined;
        if (link) link.hidden = false;
        throw error;
      }
    })());
  const seen = new IntersectionObserver(
    ([entry]) => {
      if (!entry.isIntersecting) return;
      seen.disconnect();
      load().catch(() => {});
    },
    { rootMargin: '200px' },
  );
  seen.observe(root);
  return async () => {
    await load();
    return code.textContent ?? '';
  };
}

/** A shader that does not draw, or a picture that does not come, holds the still no longer than this after the app's first views. */
const LONGEST_WAIT = 5000;
const SETTLE_FRAMES = 10;
/** A player that still says "Loading…" this long after its page came is shown saying so. */
const LONGEST_LOAD = 30_000;

/**
 * What draws some time after the app's views: shaders, once they are compiled.
 * A `Canvas` draws in the next frame, and one with nothing on it (a pad to
 * sign on) not at all.
 */
const SHADERS = 'canvas.nsh-shader, canvas.nsh-fx-out';
/**
 * Whether the runtime has drawn a shader's `canvas`: it gives it its size as it
 * first does. Its pixels do not tell, as an effect can be clear until it plays.
 */
const drawn = (canvas: HTMLCanvasElement) => canvas.hasAttribute('width');

/** A phone shows no scrollbar at rest, as a browser with a mouse does. */
const NO_SCROLLBARS = '.nsh-scroll { scrollbar-width: none !important; } .nsh-scroll::-webkit-scrollbar { display: none; }';

/** Uncovers the demo once it has drawn its first frame, its shaders included, or has an error to show. */
export function initStage(stage: HTMLElement) {
  const frame = stage.querySelector('iframe');
  const still = stage.querySelector<HTMLElement>('.effect__still');
  if (!frame || !still) return;
  // Without WebGL 2 the demo would show its views on nothing: the still stays, and a line says why.
  const needs = stage.querySelector<HTMLElement>('.effect__needs');
  if (needs && !document.createElement('canvas').getContext('webgl2')) {
    needs.hidden = false;
    needs.textContent = needs.dataset.text!;
    frame.remove();
    return;
  }
  still.dataset.loading = '';
  const address = inBuild(frame.dataset.src!);
  // After the tile has grown into the stage (`EffectMoves.astro`), which names it as the page is first shown.
  requestAnimationFrame(async () => {
    await (globalThis as { effectMoved?: Promise<void> }).effectMoved;
    frame.src = await address;
  });
  let since = 0;
  let loading = 0;
  let page: Document | undefined;
  let asked = false;
  let bars = stage.dataset.stage !== 'phone';

  // The player is on the site's origin: its page says how far it is.
  const ready = (now: number) => {
    const doc = frame.contentDocument;
    if (!doc) return true; // The browser's own error page.
    const app = doc.getElementById('app');
    if (!app) return doc.URL !== 'about:blank' && doc.readyState === 'complete';
    if (!bars) {
      bars = true;
      doc.head.append(Object.assign(doc.createElement('style'), { textContent: NO_SCROLLBARS }));
    }
    const status = doc.getElementById('status');
    if (status && page !== doc) {
      page = doc;
      loading = now;
    }
    // The player's script runs nothing when `nsh.js` does not load: its page
    // would say "Loading…" for good.
    if (status && !asked && doc.readyState === 'complete' && status.textContent === 'Loading…') {
      asked = true;
      fetch(new URL('nsh.js', doc.URL))
        .then((answer) => answer.ok, () => false)
        .then((ok) => ok || (status.textContent = 'The demo did not load.'));
    }
    if (status && status.style.display !== 'none') return status.textContent !== 'Loading…' || now - loading > LONGEST_LOAD;
    // The app's first view (`nsh-v`) comes a while after the player's own root,
    // which is empty and white. It is hidden while the app's fonts load.
    const view = app.querySelector('.nsh-v');
    if (!view || doc.defaultView!.getComputedStyle(view).visibility === 'hidden') return false;
    since ||= now;
    if (now - since > LONGEST_WAIT) return true;
    const seen = (element: Element) => {
      const box = element.getBoundingClientRect();
      return box.width > 0 && box.height > 0 && box.bottom > 0 && box.top < doc.documentElement.clientHeight;
    };
    // `complete` is also true of a picture that failed, which shows nothing more.
    const pictures = [...app.querySelectorAll('img')].every((picture) => picture.complete || !seen(picture));
    return pictures && [...app.querySelectorAll<HTMLCanvasElement>(SHADERS)].every((canvas) => drawn(canvas) || !seen(canvas));
  };
  let frames = 0;
  const look = (now: number) => {
    // Then a few frames more: an effect over other shaders shows them later than its own first frame.
    if (frames > 0 || ready(now)) frames++;
    if (frames > SETTLE_FRAMES) {
      still.dataset.drawn = '';
      delete still.dataset.loading;
    } else requestAnimationFrame(look);
  };
  requestAnimationFrame(look);
}
