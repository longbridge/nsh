// The Effects wall's layout: a set mosaic of whole rows, so its outer edges
// stay flush for any number of effects. It holds on wide screens; narrower
// ones show the same tiles in the same order: large ones across and small
// ones in pairs, or one below the other. A banner, the season's effect, stands
// above it across the whole row; the mosaic is the same without it.

/** The wall's columns. A large tile takes 7 of them, a small one 5. */
export const COLUMNS = 12;
const LARGE = 7;

export interface Place {
  /** Grid lines: the first column and the one after the last. */
  column: [number, number];
  row: number;
  /** Two for a large tile beside two small ones. */
  rows: 1 | 2;
  /** Whether its picture has its own proportion; the others fill what their row gives them. */
  sets: boolean;
  /** Across the whole row above the mosaic. */
  banner?: boolean;
}

/**
 * Places `count` tiles in order: one large beside two small, the next such row
 * turned round, and a pair of a wide and a small one where three do not go up.
 * A last one alone has the row to itself: one more takes its place beside it.
 * With `banner` the first tile has a row of its own above them.
 */
export function mosaic(count: number, banner = false): Place[] {
  if (banner && count > 0) {
    const rest = mosaic(count - 1).map((place) => ({ ...place, row: place.row + 1 }));
    return [{ column: [1, COLUMNS + 1], row: 1, rows: 1, sets: true, banner }, ...rest];
  }
  const places: Place[] = [];
  let row = 1;
  let turned = false;
  while (places.length < count) {
    const left = count - places.length;
    const split = turned ? COLUMNS - LARGE + 1 : LARGE + 1;
    const [start, end]: [number, number][] = [[1, split], [split, COLUMNS + 1]];
    if (left === 1) {
      places.push({ column: [1, COLUMNS + 1], row, rows: 1, sets: true });
    } else if (left === 2 || (left === 4 && !turned)) {
      places.push({ column: start, row, rows: 1, sets: turned }, { column: end, row, rows: 1, sets: !turned });
      row += 1;
    } else {
      const large: Place = { column: turned ? end : start, row, rows: 2, sets: false };
      const small = [row, row + 1].map((at): Place => ({ column: turned ? start : end, row: at, rows: 1, sets: true }));
      places.push(...(turned ? [...small, large] : [large, ...small]));
      row += 2;
    }
    turned = !turned;
  }
  return places;
}
