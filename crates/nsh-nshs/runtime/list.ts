// `nsh:list`: `<List>`, the virtualized, recycling list (nsh-js's
// `list.rs`). Only the rows near the viewport exist: the core decides which,
// asks for cells (`bindRows`) and reuses them: a recycled cell gets a new
// index, which its item follows. Positions, columns, sticky headers and
// viewability are the core's.
import { bindCell, listChanged, listDiff, listTyped, setListHandlers } from "native:nsh";
import {
  Cell,
  Owner,
  batch,
  currentOwner,
  memo,
  onCleanup,
  renderEffect,
  root,
  runWithOwner,
  track,
  untracked,
  write,
} from "nsh-reactive";
import { Elements, ViewNode, element, insert, insertBefore, prop, remove, setHandler, slotContent, takesElement } from "nsh:dom";
import type { JSX } from "nsh:types";
import type { ListProps, ListSlot, ReadonlyListSource, ViewToken } from "nsh:decl.d.ts";

/** The rows of a list: an array or an immutable indexed snapshot, of which
 * only the rows shown are read. */
type Rows<T> = readonly T[] | ReadonlyListSource<T>;

/** The props the list itself uses; every other goes to its scroll view, as
 * on a `<Scroll>`. */
const OWN: Set<string> = new Set<string>([
  "each",
  "children",
  "ref",
  "keyExtractor",
  "itemType",
  "initialScrollIndex",
  "initialScrollAtEnd",
  "onViewableItemsChange",
  "header",
  "footer",
  "empty",
  "separator",
  // (Sent first: the core takes the others by it.)
  "viewport",
]);

/** What the core is told when a prop is not given. */
const DEFAULTS: [string, number][] = [
  ["estimatedItemSize", 50],
  ["loadMoreThreshold", 1],
  ["loadMoreAtStartThreshold", 1],
];

/** The longest changed stretch whose rows are matched by key; a longer one
 * (a bulk sort) changes as one splice. */
const KEYED_LIMIT = 4096;

/** The most rows of a snapshot: the core keeps some bytes for each. */
const MAX_ROWS = 1 << 22;

/** The most kinds of rows a list tells apart (`itemType`): an app that gives
 * each row one of its own fills no more. */
const MAX_TYPES = 256;

function isIndex(value: unknown, max: number): boolean {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= max;
}

/** How many rows `rows` has. */
function countOf<T>(rows: Rows<T>): number {
  if (rows === undefined || rows === null) return 0;
  if (Array.isArray(rows)) return rows.length;
  if (typeof rows.at !== "function") throw new TypeError("List source requires an at(index) method");
  const splice: unknown = rows.spliceFrom;
  if (splice !== undefined && typeof splice !== "function") {
    throw new TypeError("List source spliceFrom must be a function");
  }
  const count: number = rows.length;
  if (!isIndex(count, MAX_ROWS)) {
    throw new RangeError("List source length must be an integer between 0 and 4194304");
  }
  return count;
}

function rowAt<T>(rows: Rows<T>, index: number): T {
  if (Array.isArray(rows)) return rows[index];
  return rows.at(index);
}

/** What the events call `item`: the `keyExtractor`'s key, else its `key` or
 * `id`, else its index. */
function keyOf<T>(extract: ((item: T, index: number) => string) | undefined, item: T, index: number): string {
  if (extract !== undefined) return extract(item, index);
  const about: any = item;
  return String(about.key ?? about.id ?? index);
}

/** A cell the core reuses, and the row it shows. */
class RowCell {
  node: ViewNode;
  index: Cell<number>;
  dispose: () => void;
  constructor(node: ViewNode, index: Cell<number>, dispose: () => void) {
    this.node = node;
    this.index = index;
    this.dispose = dispose;
  }
}

/** A list, as the core asks it. */
interface BoundList {
  bind(binds: number[]): void;
  rowKey(index: number): string;
  rowType(index: number): number;
}

const lists: Map<number, BoundList> = new Map<number, BoundList>();

class VirtualList<T> implements BoundList {
  node: ViewNode;
  props: ListProps<T>;
  /** What the list was made under: its cells are roots under it. */
  owner: Owner | null;
  disposed: boolean = false;
  items: () => Rows<T>;
  /** How many rows `items` has. */
  count: number = 0;
  /** The cells, by slot. */
  cells: (RowCell | null)[] = [];
  /** The header's, footer's and empty cells' ends. */
  extras: Map<string, () => void> = new Map<string, () => void>();
  /** The viewable range reported last (`-1`: none), and the latest. */
  reported: [number, number] = [-1, -1];
  latest: [number, number] = [-1, -1];
  timer: any = undefined;
  /** Whether the core asks the rows' kinds: `itemType` is a function. */
  typed: boolean = false;
  /** The kinds `itemType` gave, numbered from 1. */
  types: Map<unknown, number> = new Map<unknown, number>();

  constructor(props: ListProps<T>) {
    this.props = props;
    this.node = element("list");
    this.owner = currentOwner();
    lists.set(this.node.id, this);
    onCleanup((): void => this.dispose());
    this.items = memo<Rows<T>>(
      (previous: Rows<T> | undefined): Rows<T> => this.read(previous),
      null,
      false,
    );
    renderEffect((): void => {
      this.items();
      listChanged(this.node.id, this.count);
    });
    this.forward();
    this.slots();
    if ("onViewableItemsChange" in props) {
      setHandler(this.node, "onViewableItemsChange", (range: any): void => this.viewable(range.first, range.last));
    }
    if (props.initialScrollAtEnd) {
      this.node.scrollToEnd({ animated: false });
    } else {
      const index: unknown = props.initialScrollIndex;
      if (typeof index === "number") this.node.scrollToIndex({ index: Math.max(index, 0), animated: false });
    }
    prop(this.node, "ref", props.ref);
  }

  private dispose(): void {
    this.disposed = true;
    lists.delete(this.node.id);
    if (this.timer !== undefined) clearTimeout(this.timer);
    for (const cell of this.cells) if (cell !== null) cell.dispose();
    this.cells = [];
    this.extras.forEach((end: () => void): void => end());
    this.extras.clear();
  }

  /** The rows now: the core learns how they changed from `previous`, and the
   * cells follow their rows. */
  private read(previous: Rows<T> | undefined): Rows<T> {
    const next: Rows<T> = this.props.each;
    if (next === previous) return next;
    const before = this.count;
    const count = countOf<T>(next);
    if (previous !== undefined && before > 0) {
      if (Array.isArray(previous) && Array.isArray(next)) this.compare(previous, next);
      else this.splice(previous, before, next, count);
    }
    this.count = count;
    return next;
  }

  /** The change from snapshot to snapshot, as the new one tells it (all of
   * its rows when it does not): neither is scanned. */
  private splice(previous: Rows<T>, before: number, next: Rows<T>, count: number): void {
    let at = 0;
    let removed = before;
    let inserted = count;
    if (!Array.isArray(next)) {
      const told: any = untracked((): unknown => next.spliceFrom?.(previous));
      if (told !== undefined) {
        const valid =
          Array.isArray(told) &&
          told.length === 3 &&
          told.every((n: unknown): boolean => isIndex(n, 0xffffffff)) &&
          told[0] + told[1] <= before &&
          before - told[1] + told[2] === count;
        if (!valid) throw new RangeError("Invalid indexed list splice");
        at = told[0];
        removed = told[1];
        inserted = told[2];
      }
    }
    if (removed === 0 && inserted === 0) return;
    this.moved(before, count, at, before - at - removed, [], []);
  }

  /** The change from array to array: the common start and end stay, and the
   * rows between are matched by key (by identity without a
   * `keyExtractor`), so those that stay keep their cells, their measures
   * and the reader's place wherever they go. */
  private compare(old: readonly T[], next: readonly T[]): void {
    const extract = this.props.keyExtractor;
    const key = (item: T, index: number): unknown => {
      if (extract === undefined) return item;
      try {
        return extract(item, index);
      } catch (e) {
        // (No row's: reported when the row is drawn or named.)
        return NaN;
      }
    };
    const same = (i: number, j: number): boolean =>
      old[i] === next[j] || (extract !== undefined && key(old[i], i) === key(next[j], j));
    const before = old.length;
    const count = next.length;
    const most = Math.min(before, count);
    let start = 0;
    while (start < most && same(start, start)) start++;
    let end = 0;
    while (end < most - start && same(before - 1 - end, count - 1 - end)) end++;
    const removed = before - start - end;
    const inserted = count - start - end;
    if (removed === 0 && inserted === 0) return;
    const olds: number[] = [];
    const news: number[] = [];
    if (removed > 0 && inserted > 0 && removed <= KEYED_LIMIT && inserted <= KEYED_LIMIT) {
      // The keys as numbers, equal where `===` holds (`-1`: `NaN`, no
      // row's twice).
      const numbers: Map<unknown, number> = new Map<unknown, number>();
      const numberOf = (k: unknown): number => {
        if (k !== k) return -1;
        const known = numbers.get(k);
        if (known !== undefined) return known;
        const n = numbers.size;
        numbers.set(k, n);
        return n;
      };
      for (let i = start; i < before - end; i++) olds.push(numberOf(key(old[i], i)));
      for (let i = start; i < count - end; i++) news.push(numberOf(key(next[i], i)));
    }
    this.moved(before, count, start, end, olds, news);
  }

  /** The core learns that the rows between the first `start` and the last
   * `end` changed (their keys, when they are matched), and each cell goes
   * where its row went. */
  private moved(before: number, count: number, start: number, end: number, olds: number[], news: number[]): void {
    const slots: number[] = [];
    const from: number[] = [];
    for (let slot = 0; slot < this.cells.length; slot++) {
      const cell = this.cells[slot];
      if (cell === null) continue;
      slots.push(slot);
      from.push(cell.index.value);
    }
    const to = listDiff(this.node.id, before, count, start, end, olds, news, from);
    const taken: Set<number> = new Set<number>(to);
    for (let i = 0; i < slots.length; i++) {
      const cell = this.cells[slots[i]];
      if (cell === null) continue;
      if (to[i] >= 0) {
        write(cell.index, to[i]);
      } else if (from[i] < Math.min(before, count) && taken.has(from[i])) {
        // A removed row's cell keeps its index until the core binds it
        // again, and shows the row now there, unless a cell moved there with
        // that row: then it lets its content go, or the row would live in
        // two cells.
        this.cells[slots[i]] = null;
        cell.dispose();
        remove(this.node, cell.node);
      }
    }
  }

  /** The scroll view's props, each sent when it changes. */
  private forward(): void {
    const sent: Map<string, any> = new Map<string, any>();
    const send = (name: string, value: any): void => {
      if (sent.get(name) === value) return;
      sent.set(name, value);
      prop(this.node, name, value);
    };
    const elements = new Elements(this.node);
    renderEffect((): void => {
      const props: any = this.props;
      send("viewport", props.viewport);
      for (const [name, value] of DEFAULTS) send(name, props[name] ?? value);
      for (const name in props) {
        if (OWN.has(name) || DEFAULTS.some((d: [string, number]): boolean => d[0] === name)) continue;
        if (takesElement(name)) elements.bind(name, (): any => props[name]);
        else send(name, props[name]);
      }
      const typed = typeof props.itemType === "function";
      if (typed !== this.typed) {
        this.typed = typed;
        listTyped(this.node.id, typed);
      }
    });
  }

  /** The header and footer, and what shows while there are no rows. */
  private slots(): void {
    const props = this.props;
    if ("header" in props) this.extra("header", (): ListSlot | undefined => props.header);
    if ("footer" in props) this.extra("footer", (): ListSlot | undefined => props.footer);
    if (!("empty" in props)) return;
    renderEffect((): void => {
      this.items();
      const end = this.extras.get("empty");
      if (this.count === 0 && end === undefined) {
        this.extra("empty", (): ListSlot | undefined => props.empty);
      } else if (this.count > 0 && end !== undefined) {
        this.extras.delete("empty");
        end();
      }
    });
  }

  /** A cell of role `role` showing `content`. */
  private extra(role: string, content: () => ListSlot | undefined): void {
    if (this.disposed) return;
    runWithOwner<void>(this.owner, (): void => {
      root<void>((dispose: () => void): void => {
        const cell = element("cell");
        this.extras.set(role, (): void => {
          dispose();
          if (!this.disposed) remove(this.node, cell);
        });
        prop(cell, "slot", role);
        insertBefore(this.node, cell, null);
        insert(cell, (): any => slotContent(content()));
      });
    });
  }

  /** The core's request for rows: `[slot, index, slot, index, …]`. */
  bind(binds: number[]): void {
    const failures: Error[] = [];
    batch<void>((): void => {
      for (let i = 0; i < binds.length && !this.disposed; i += 2) {
        const slot = binds[i];
        const index = binds[i + 1];
        const cell = slot < this.cells.length ? this.cells[slot] : null;
        try {
          if (cell !== null) write(cell.index, index);
          else {
            // (Rows gone since the core asked get no cell: it unbinds the
            // slot once it sees the new count.)
            untracked<Rows<T>>(this.items);
            if (index < this.count) this.make(slot, index);
          }
        } catch (e) {
          failures.push(e);
        }
      }
    });
    // After the batch: the cells' new content went first.
    for (let i = 0; i < binds.length; i += 2) {
      const cell = binds[i] < this.cells.length ? this.cells[binds[i]] : null;
      if (cell !== null) bindCell(cell.node.id, binds[i + 1]);
    }
    if (failures.length > 0) throw failures[0];
  }

  /** A new cell for `slot`, showing row `first`. */
  private make(slot: number, first: number): void {
    runWithOwner<void>(this.owner, (): void => {
      root<void>((dispose: () => void): void => {
        const at = new Cell<number>(first, null, false);
        const index = (): number => {
          track(at);
          return at.value;
        };
        // (Past the end, the last one: the rows shrank before the core
        // unbound the cell.)
        const item = memo<T>(
          (last: T | undefined): T => {
            const i = index();
            const rows = this.items();
            return i < this.count ? rowAt<T>(rows, i) : (last as T);
          },
          null,
          false,
        );
        if (this.disposed) {
          dispose();
          return;
        }
        const cell = element("cell");
        while (this.cells.length <= slot) this.cells.push(null);
        this.cells[slot] = new RowCell(cell, at, dispose);
        prop(cell, "slot", slot);
        insertBefore(this.node, cell, null);
        const content: any = untracked<any>((): any => this.props.children(item, index));
        if (this.disposed) return;
        insert(cell, "separator" in this.props ? this.separated(content, index) : content);
      });
    });
  }

  /** `content` with the separator after it (before it in an inverted list),
   * but on the last row. */
  private separated(content: any, index: () => number): () => any {
    // The separator lives with the cell, not with a run of its effect.
    const cell = currentOwner();
    let separator: (() => any) | null = null;
    return (): any => {
      const i = index();
      this.items();
      if (i >= this.count - 1) return content;
      if (separator === null) {
        separator = runWithOwner<() => any>(cell, (): (() => any) =>
          memo<any>((): any => slotContent(this.props.separator), null, false),
        );
      }
      const between: any = separator();
      return this.props.inverted ? [between, content] : [content, between];
    };
  }

  /** What the core calls row `index`: `k` and its key, or `` for a row past
   * the end or without one. */
  rowKey(index: number): string {
    const rows = this.items();
    if (index >= this.count) return "";
    const key: unknown = keyOf<T>(this.props.keyExtractor, rowAt<T>(rows, index), index);
    return typeof key === "string" || typeof key === "number" ? "k" + String(key) : "";
  }

  /** The number of row `index`'s kind (`itemType`): a cell goes to a row of
   * the kind it showed. 0: none, as of a row past the end. */
  rowType(index: number): number {
    const typeOf = this.props.itemType;
    if (typeof typeOf !== "function") return 0;
    const rows = this.items();
    if (index >= this.count) return 0;
    const type: unknown = typeOf(rowAt<T>(rows, index), index);
    if (typeof type !== "string" && (typeof type !== "number" || Number.isNaN(type))) return 0;
    const known = this.types.get(type);
    if (known !== undefined) return known;
    if (this.types.size >= MAX_TYPES) return 0;
    const number = this.types.size + 1;
    this.types.set(type, number);
    return number;
  }

  // ----- viewability -----

  /** The core's report that rows `first` to `last` are viewable: told once
   * they stayed so for `minimumViewTime`. */
  private viewable(first: number, last: number): void {
    this.latest = [first, last];
    const wait = this.props.viewabilityConfig?.minimumViewTime ?? 0;
    if (this.timer !== undefined) clearTimeout(this.timer);
    this.timer = undefined;
    if (!(wait > 0)) {
      this.report();
      return;
    }
    this.timer = setTimeout((): void => {
      this.timer = undefined;
      batch<void>((): void => this.report());
    }, wait);
  }

  /** Calls `onViewableItemsChange`, unless the range is the one told last. */
  private report(): void {
    const [first, last] = this.latest;
    const [oldFirst, oldLast] = this.reported;
    if (first === oldFirst && last === oldLast) return;
    const rows = untracked<Rows<T>>(this.items);
    const extract = this.props.keyExtractor;
    const token = (index: number, isViewable: boolean): ViewToken<T> => {
      const item = rowAt<T>(rows, index);
      return { item, key: keyOf<T>(extract, item, index), index, isViewable };
    };
    const viewableItems: ViewToken<T>[] = [];
    const changed: ViewToken<T>[] = [];
    if (first >= 0) {
      for (let i = first; i <= Math.min(last, this.count - 1); i++) {
        const t = token(i, true);
        viewableItems.push(t);
        if (i < oldFirst || i > oldLast) changed.push({ item: t.item, key: t.key, index: i, isViewable: true });
      }
    }
    if (oldFirst >= 0) {
      for (let i = oldFirst; i <= Math.min(oldLast, this.count - 1); i++) {
        if (i < first || i > last) changed.push(token(i, false));
      }
    }
    if (this.disposed) return;
    const handler = this.props.onViewableItemsChange;
    this.reported = [first, last];
    if (handler !== undefined) handler({ viewableItems, changed });
  }
}

export function list<T>(props: ListProps<T>): JSX.Element {
  return new VirtualList<T>(props).node;
}

setListHandlers(
  (id: number, binds: number[]): void => {
    const list = lists.get(id);
    if (list !== undefined) list.bind(binds);
  },
  (id: number, index: number): string => {
    const list = lists.get(id);
    return list === undefined ? "-" : untracked<string>((): string => list.rowKey(index));
  },
  (id: number, index: number): number => {
    const list = lists.get(id);
    return list === undefined ? 0 : untracked<number>((): number => list.rowType(index));
  },
);
