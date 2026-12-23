// The Effects pages in the browser: which tile plays, and the wall's filter.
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
  const buttons = [...root.querySelectorAll<HTMLButtonElement>('[data-filter]')];
  const chip = root.querySelector<HTMLButtonElement>('[data-technique]')!;
  const status = root.querySelector<HTMLElement>('[data-status]')!;
  const names = JSON.parse(chip.dataset.names!) as Record<string, string>;

  let category = '';
  let technique = '';
  const apply = () => {
    const shown = tiles.filter(
      (tile) =>
        (!category || tile.dataset.category === category) &&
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
