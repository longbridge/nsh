// The Effects wall's layout, the same code when the page is built and when a
// filter changes in the browser. It takes proportions, not pixels, and gives
// custom properties for every number of columns, so the built page is laid out
// by CSS alone at any width and nothing moves when the script starts.

/** The numbers of columns the wall lays out for; CSS picks one by the wall's width. */
export const COLUMNS = [1, 2, 3, 4] as const;

export interface Placed {
  column: number;
  /** The tiles above in this column: their heights by the column's width, added up, and how many. */
  above: number;
  gaps: number;
}

/**
 * Places tiles in order, each in the shortest column so far (the first of
 * equals). `ratios` are heights by width; `gap` is the space between tiles, by
 * the width too.
 */
export function masonry(ratios: number[], columns: number, gap = 0.025): { tiles: Placed[]; columns: Placed[] } {
  const ends: Placed[] = Array.from({ length: columns }, (_, column) => ({ column, above: 0, gaps: 0 }));
  const bottom = (end: Placed) => end.above + end.gaps * gap;
  const tiles = ratios.map((ratio) => {
    const end = ends.reduce((best, next) => (bottom(next) < bottom(best) - 1e-9 ? next : best));
    const placed = { ...end };
    end.above += ratio;
    end.gaps += 1;
    return placed;
  });
  return { tiles, columns: ends };
}

const round = (value: number) => Number(value.toFixed(4));

/** The wall's custom properties (its height) and each tile's (its place), for every number of columns. */
export function wallStyles(ratios: number[]): { wall: Record<string, string>; tiles: Record<string, string>[] } {
  const wall: Record<string, string> = {};
  const tiles: Record<string, string>[] = ratios.map((ratio) => ({ '--ratio': String(round(ratio)) }));
  for (const n of COLUMNS) {
    const layout = masonry(ratios, n);
    // The tallest column depends on the width (gaps keep their size), so CSS compares them.
    const heights = layout.columns.map((end) => `calc(${round(end.above)} * var(--column) + ${Math.max(0, end.gaps - 1)} * var(--gap))`);
    wall[`--height-${n}`] = heights.length > 1 ? `max(${heights.join(', ')})` : heights[0];
    layout.tiles.forEach((tile, i) => {
      tiles[i][`--x-${n}`] = String(tile.column);
      tiles[i][`--y-${n}`] = `calc(${round(tile.above)} * var(--column) + ${tile.gaps} * var(--gap))`;
    });
  }
  return { wall, tiles };
}

export const styleText = (style: Record<string, string>) => Object.entries(style).map(([name, value]) => `${name}:${value}`).join(';');
