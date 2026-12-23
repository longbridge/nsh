// The Effects pages' data: motion and visual effects, each a demo in
// `demos/fx-<id>.tsx`. The order is the wall's and that of "Previous" and
// "Next". An effect whose demo is not in this checkout is left out of the
// pages (`builtEffects`), so an older version's build shows only what it has.
import { existsSync, readdirSync, statSync } from 'node:fs';
import { extname, join } from 'node:path';

export const CATEGORIES = ['Controls', 'Transitions', 'Cards', 'Text'] as const;
export type Category = (typeof CATEGORIES)[number];

export const TECHNIQUES = ['Drag', 'Spring', 'Shader', '3D', 'Text'] as const;
export type Technique = (typeof TECHNIQUES)[number];

/** How a page shows the running demo: filling the stage, or in a phone's frame. */
export type StageKind = 'wide' | 'phone';

/** What an effect is for: `showpiece` to be looked at, `product` a pattern an everyday app needs. */
export type Use = 'showpiece' | 'product';

export type Platform = 'iOS' | 'Android' | 'macOS' | 'Windows' | 'Linux' | 'Web';

export interface Effect {
  /** The page's address: `/effects/<id>`. */
  id: string;
  name: string;
  /** The demo's name: `demos/<demo>.tsx`. */
  demo: string;
  category: Category;
  use: Use;
  /** `phone` for an effect in the style of a phone app, `wide` for one of a website or desktop app. */
  stage: StageKind;
  /** The tile's height on the wall for a width of `TILE_WIDTH`. */
  height: number;
  /** What it does, in one line. */
  description: string;
  /** Where it is useful, in one line. */
  goodFor: string;
  techniques: Technique[];
  inspiredBy: { name: string; url: string };
  /** Platforms the effect has been run and looked at on. */
  platforms: Platform[];
}

/** The width `Effect.height` is given for. */
export const TILE_WIDTH = 320;

export const EFFECTS: Effect[] = [
  {
    id: 'card-pack',
    name: 'Card pack',
    demo: 'fx-card-pack',
    category: 'Cards',
    use: 'showpiece',
    stage: 'wide',
    height: 560,
    description: 'Tear the foil open along the top, then turn the cards one by one until the rare one.',
    goodFor: 'Good for rewards, collectibles and first-run surprises.',
    techniques: ['Drag', 'Spring', 'Shader', '3D'],
    inspiredBy: { name: 'Card Pack by reacthive', url: 'https://21st.dev/@reacthive/components/card-pack' },
    platforms: ['Web'],
  },
  {
    id: 'liquid-glass-tabs',
    name: 'Liquid glass tab bar',
    demo: 'fx-liquid-glass-tabs',
    category: 'Controls',
    use: 'product',
    stage: 'phone',
    height: 380,
    description: 'A bar of glass that bends what scrolls behind it, with a pill to drag between tabs and a status menu that grows out of the bar.',
    goodFor: 'Good for the main navigation of media and photo apps.',
    techniques: ['Drag', 'Spring', 'Shader'],
    inspiredBy: {
      name: 'Liquid Glass tab bar with expanding status menu',
      url: 'https://kitesmotion.com/a/liquid-glass-tab-bar-with-expanding-status-menu-930074',
    },
    platforms: ['Web'],
  },
  {
    id: 'holographic-card',
    name: 'Holographic card',
    demo: 'fx-holographic-card',
    category: 'Cards',
    use: 'showpiece',
    stage: 'wide',
    height: 440,
    description: 'A card that tilts with the pointer while the color and shine of its foil follow the angle.',
    goodFor: 'Good for wallets, memberships and rewards.',
    techniques: ['Drag', 'Spring', 'Shader', '3D'],
    inspiredBy: {
      name: 'Holographic card with material presets',
      url: 'https://kitesmotion.com/a/holographic-card-with-material-presets-657931',
    },
    platforms: ['Web'],
  },
  {
    id: 'delete-to-dust',
    name: 'Delete to dust',
    demo: 'fx-delete-to-dust',
    category: 'Transitions',
    use: 'showpiece',
    stage: 'phone',
    height: 380,
    description: 'A deleted photo breaks into grains that drift away, or burns from its edge, and comes back on undo.',
    goodFor: 'Good for deleting photos, messages and notes.',
    techniques: ['Shader'],
    inspiredBy: {
      name: 'Delete a photo and it disintegrates into dust',
      url: 'https://kitesmotion.com/a/delete-a-photo-and-it-disintegrates-into-dust-201649',
    },
    platforms: ['Web'],
  },
  {
    id: 'genie-minimize',
    name: 'Genie minimize',
    demo: 'fx-genie-minimize',
    category: 'Transitions',
    use: 'showpiece',
    stage: 'wide',
    height: 340,
    description: 'Windows you can drag pour into their dock icons along a curved funnel, and back out on a click.',
    goodFor: 'Good for windows, players and panels that step aside.',
    techniques: ['Drag', 'Spring', 'Shader'],
    inspiredBy: {
      name: 'macOS genie minimise effect for the web',
      url: 'https://kitesmotion.com/a/macos-genie-minimise-effect-for-the-web-775318',
    },
    platforms: ['Web'],
  },
  {
    id: 'gooey-switch',
    name: 'Gooey switch',
    demo: 'fx-gooey-switch',
    category: 'Controls',
    use: 'showpiece',
    stage: 'wide',
    height: 260,
    description: 'A switch whose knob is a drop of liquid: it stretches, snaps across and pulls a tail behind it.',
    goodFor: 'Good for one setting that deserves attention.',
    techniques: ['Drag', 'Spring', 'Shader'],
    inspiredBy: {
      name: 'Gooey toggle that stretches its knob',
      url: 'https://kitesmotion.com/a/gooey-toggle-that-stretches-its-knob-294186',
    },
    platforms: ['Web'],
  },
  {
    id: 'ripple-transition',
    name: 'Ripple transition',
    demo: 'fx-ripple-transition',
    category: 'Transitions',
    use: 'showpiece',
    stage: 'wide',
    height: 400,
    description: 'A tap sends a ripple across the picture and the next one surfaces behind it; quick taps overlap.',
    goodFor: 'Good for galleries, covers and onboarding.',
    techniques: ['Shader'],
    inspiredBy: {
      name: 'Ripple transition between photos',
      url: 'https://kitesmotion.com/a/ripple-transition-between-photos-089819',
    },
    platforms: ['Web'],
  },
  {
    id: 'mini-player',
    name: 'Mini player',
    demo: 'fx-mini-player',
    category: 'Transitions',
    use: 'product',
    stage: 'phone',
    height: 480,
    description: 'A small player grows into the full one, and follows the finger back down.',
    goodFor: 'Good for music, podcasts and calls in progress.',
    techniques: ['Drag', 'Spring', 'Shader'],
    inspiredBy: {
      name: 'Mini-player that expands like Apple Music',
      url: 'https://kitesmotion.com/a/mini-player-that-expands-like-apple-music-281378',
    },
    platforms: ['Web'],
  },
  {
    id: 'rolling-numbers',
    name: 'Rolling numbers',
    demo: 'fx-rolling-numbers',
    category: 'Text',
    use: 'product',
    stage: 'wide',
    height: 260,
    description: 'Each digit rolls to its next value on its own, while signs and separators slide into place.',
    goodFor: 'Good for balances, counters and live figures.',
    techniques: ['Spring', 'Text'],
    inspiredBy: {
      name: 'Number flow: digits that roll between values',
      url: 'https://kitesmotion.com/a/number-flow-digits-that-roll-between-values-797515',
    },
    platforms: ['Web'],
  },
];

/** A category or technique in an address: `Page turn` → `page-turn`. */
export const slugOf = (name: string) => name.toLowerCase().replace(/\s+/g, '-');

const ROOT = process.cwd();

/** The effects this checkout has the demo of. */
export function builtEffects(root = ROOT): Effect[] {
  return EFFECTS.filter((effect) => existsSync(join(root, 'demos', `${effect.demo}.tsx`)));
}

/**
 * The files of an effect's tile below `public/`, made by
 * `scripts/effects-media.py`: a still and a short silent loop that starts on
 * it. Without them the tile shows the name alone. `stage` is a phone effect's
 * whole screen, as its page's phone frame shows it.
 */
export function effectMedia(id: string, root = ROOT): { poster?: string; loop?: string; stage?: string } {
  const file = (path: string) => (existsSync(join(root, 'public', path)) ? path : undefined);
  return { poster: file(`effects/${id}.webp`), loop: file(`effects/${id}.mp4`), stage: file(`effects/${id}-stage.webp`) };
}

/** The most bytes a still and a loop may take; `scripts/effects-media.py` picks its quality to stay within them. */
export const MEDIA_BUDGET = { '.webp': 40_000, '.mp4': 400_000 };

/** The files below `public/effects/` that are over their budget, each with its size. */
export function mediaOverBudget(root = ROOT): string[] {
  const folder = join(root, 'public/effects');
  if (!existsSync(folder)) return [];
  return readdirSync(folder).flatMap((file) => {
    const most = MEDIA_BUDGET[extname(file) as keyof typeof MEDIA_BUDGET];
    const { size } = statSync(join(folder, file));
    return most !== undefined && size > most ? [`${file}: ${size} bytes, at most ${most}`] : [];
  });
}

/** Up to `count` other effects, those of the same category and with the most techniques in common first. */
export function relatedEffects(effect: Effect, all: Effect[], count = 3): Effect[] {
  const score = (other: Effect) =>
    (other.category === effect.category ? 10 : 0) + other.techniques.filter((t) => effect.techniques.includes(t)).length;
  return all
    .filter((other) => other.id !== effect.id)
    .sort((a, b) => score(b) - score(a))
    .slice(0, count);
}
