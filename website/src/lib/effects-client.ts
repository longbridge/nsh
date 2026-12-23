// The Effects pages in the browser: which tile plays, the wall's filter, and
// the still that covers a detail page's demo while it loads.
import { styleText, wallStyles } from './masonry';
import { playSelect } from './sound';

const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
const touch = matchMedia('(hover: none)');

/** Shows a tile's loop over its still. The file loads the first time it plays. */
function play(tile: HTMLElement) {
  const video = tile.querySelector('video');
  if (!video || tile.dataset.active !== undefined || reducedMotion.matches) return;
  if ((navigator as { connection?: { saveData?: boolean } }).connection?.saveData) return;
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

let started = false;

/** Every tile on the page plays while it is pointed at or focused; on touch, the one nearest the middle does. */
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
    if (!touch.matches) return;
    const middle = innerHeight / 2;
    let best: HTMLElement | undefined;
    let least = Infinity;
    for (const tile of tiles) {
      const box = tile.getBoundingClientRect();
      if (box.height === 0 || box.bottom <= 0 || box.top >= innerHeight) continue;
      const distance = Math.hypot((box.top + box.bottom) / 2 - middle, (box.left + box.right) / 2 - innerWidth / 2);
      if (distance < least) [best, least] = [tile, distance];
    }
    for (const tile of tiles) if (tile !== best) stop(tile);
    if (best) play(best);
  };
  const schedule = () => (frame ||= requestAnimationFrame(nearest));
  addEventListener('scroll', schedule, { passive: true });
  addEventListener('resize', schedule);
  document.addEventListener('effects-filter', schedule);
  touch.addEventListener('change', () => {
    tiles.forEach(stop);
    schedule();
  });
  reducedMotion.addEventListener('change', () => {
    if (reducedMotion.matches) tiles.forEach(stop);
    else schedule();
  });
  schedule();
}

/** The wall's categories, and the technique a detail page's link asked for. */
export function initWall(root: HTMLElement) {
  const wall = root.querySelector<HTMLElement>('[data-wall]')!;
  const tiles = [...wall.querySelectorAll<HTMLElement>('.effect-tile')];
  const ratios = tiles.map((tile) => Number(tile.style.getPropertyValue('--ratio')));
  const buttons = [...root.querySelectorAll<HTMLButtonElement>('button[data-filter]')];
  const chip = root.querySelector<HTMLButtonElement>('[data-technique]')!;
  const status = root.querySelector<HTMLElement>('[data-status]')!;
  const names = JSON.parse(chip.dataset.names!) as Record<string, string>;

  let category = '';
  let technique = '';
  const apply = () => {
    const shown = tiles.filter(
      (tile) =>
        (!category || tile.dataset.filter === category) &&
        (!technique || tile.dataset.techniques!.split(' ').includes(technique)),
    );
    const layout = wallStyles(shown.map((tile) => ratios[tiles.indexOf(tile)]));
    wall.style.cssText = styleText(layout.wall);
    for (const tile of tiles) tile.hidden = true;
    shown.forEach((tile, i) => {
      tile.hidden = false;
      tile.style.cssText = styleText(layout.tiles[i]);
    });
    for (const button of buttons) button.setAttribute('aria-pressed', String(button.dataset.filter === category));
    chip.hidden = !technique;
    chip.querySelector('span')!.textContent = names[technique] ?? '';
    chip.setAttribute('aria-label', `Remove filter: ${names[technique] ?? ''}`);
    document.dispatchEvent(new Event('effects-filter'));
    return shown.length;
  };
  const read = () => {
    const query = new URLSearchParams(location.search);
    const wanted = query.get('category') ?? '';
    category = buttons.some((button) => button.dataset.filter === wanted) ? wanted : '';
    technique = Object.hasOwn(names, query.get('technique') ?? '') ? query.get('technique')! : '';
  };
  const choose = () => {
    const query = new URLSearchParams();
    if (category) query.set('category', category);
    if (technique) query.set('technique', technique);
    // The address holds the filter, so Back from an effect returns to it.
    history.replaceState(null, '', `${location.pathname}${query.size ? `?${query}` : ''}`);
    const count = apply();
    status.textContent = `${count} ${count === 1 ? 'effect' : 'effects'}`;
  };

  for (const button of buttons) {
    button.addEventListener('click', () => {
      if (category === button.dataset.filter && !technique) return;
      playSelect();
      // A category is a new choice: it does not narrow a technique further.
      category = button.dataset.filter!;
      technique = '';
      choose();
    });
  }
  chip.addEventListener('click', () => {
    technique = '';
    choose();
    buttons.find((button) => button.dataset.filter === category)?.focus();
  });

  read();
  if (category || technique) apply();
  delete root.dataset.pending;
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

/** A shader that does not draw holds the still no longer than this after the app's first views. */
const LONGEST_WAIT = 2500;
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
    return [...app.querySelectorAll<HTMLCanvasElement>(SHADERS)].every((canvas) => {
      const box = canvas.getBoundingClientRect();
      const seen = box.width > 0 && box.height > 0 && box.bottom > 0 && box.top < doc.documentElement.clientHeight;
      return !seen || drawn(canvas);
    });
  };
  let frames = 0;
  const look = (now: number) => {
    // Then a few frames more: an effect over other shaders shows them later than its own first frame.
    if (frames > 0 || ready(now)) frames++;
    if (frames > SETTLE_FRAMES) still.dataset.drawn = '';
    else requestAnimationFrame(look);
  };
  requestAnimationFrame(look);
}
