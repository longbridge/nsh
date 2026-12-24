// The Effects wall's layout: a pattern of whole rows that repeats, so the outer
// edges stay flush for any number of effects. The catalog's order decides which
// effect gets which place, and each tile's picture is made in its place's shape
// (`record.py` in the catalog), so nothing is cut off.

export const COLUMNS = 12;

/** `big` is as high as two small ones with their names, and so are `tall` and `full`. */
export type Tile = 'big' | 'tall' | 'small' | 'full';

export interface Place {
  tile: Tile;
  /** Grid lines on a wide screen: the first column and the one after the last. */
  column: [number, number];
  row: number;
  rows: 1 | 2;
  /** In two columns: whether it has the row to itself. A `tall` one that has not stands beside the next two small ones. */
  across: boolean;
}

/** One group of the pattern: its tiles, each with its first column, the row within the group and its rows. */
type Group = [tile: Tile, start: number, row: number, rows: 1 | 2, across: boolean][];
const SPAN: Record<Tile, number> = { big: 8, tall: 4, small: 4, full: COLUMNS };

const PATTERN: Group[] = [
  [['big', 1, 0, 2, true], ['small', 9, 0, 1, false], ['small', 9, 1, 1, false]],
  [['tall', 1, 0, 2, false], ['big', 5, 0, 2, true]],
  [['small', 1, 0, 1, false], ['small', 5, 0, 1, false], ['small', 9, 0, 1, true]],
];
const PAIR = PATTERN[1];
const LAST: Group = [['full', 1, 0, 1, true]];

/** Places `count` tiles in order. What is left for less than a whole group is a pair, or one across the row. */
export function mosaic(count: number): Place[] {
  const places: Place[] = [];
  let row = 1;
  for (let step = 0; places.length < count; step++) {
    const left = count - places.length;
    const next = PATTERN[step % PATTERN.length];
    const group = next.length <= left ? next : left === 2 ? PAIR : LAST;
    // Without three small ones after it, a tall one has nothing to stand beside in two columns.
    const alone = group === PAIR && left < PAIR.length + 3;
    for (const [tile, start, at, rows, across] of group) {
      places.push({ tile, column: [start, start + SPAN[tile]], row: row + at, rows, across: across || (tile === 'tall' && alone) });
    }
    row += Math.max(...group.map(([, , at, rows]) => at + rows));
  }
  return places;
}
