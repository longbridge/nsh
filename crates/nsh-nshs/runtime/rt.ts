// `nsh:rt`: the renderer compiled JSX calls, on nshs: components and
// control flow here, the nodes in `nsh:dom`, lists in `nsh:list`.
import {
  Held,
  addFont,
  createTemplate,
  keepTemplate,
  lazyRows,
  metaUrl,
  setFrames,
  setRecover,
  templateElement,
  templateText,
} from "native:nsh";
import { Cell, Failure, Owner, batch, boundaryKey, currentOwner, dispose, guarded, memo, onCleanup, provide, recover, root, runWithOwner, sharesReads, track, untracked, write } from "nsh-reactive";
import { ViewNode, dropPlaceholder, enterEventOf, giveRef, growing, live, newIds, ownOutput, placeholder, placed } from "nsh:dom";
import type { JSX } from "nsh:types";

export * from "nsh:dom";
export { list } from "nsh:list";

/** A font import (`import pacifico from "./Pacifico.ttf"`): the engine
 * loads `url`; the import is the family name it registers. */
export function font(url: string, family: string): string {
  addFont(url);
  return family;
}

// The host stopped the code that ran: no run is left, nor a view's event.
setRecover((): void => {
  recover();
  enterEventOf(0);
});

/** Display frames: the `requestAnimationFrame` callbacks (`nsh:globals`),
 * with the time the frame began (`ago` ms before now). */
setFrames(
  (ago: number): void => {
    batch((): void => {
      __nshRunFrames(Math.max(0, performance.now() - ago));
    });
  },
  (): boolean => __nshWantsFrame(),
);

// ----- components and control flow -----

/** A component's render (`() => Comp(props)`), untracked. */
export function component<R>(render: () => R): R {
  return untracked(render);
}

/** A component given no props (`<App />`; it may take no parameter). */
export function bare<R>(c: (props: {}) => R): R {
  return untracked((): R => c({}));
}

export function cond(when: () => unknown, then: () => JSX.Element, otherwise?: () => JSX.Element): JSX.Element {
  const w = memo<boolean>((): boolean => !!when(), null, false);
  return live(
    memo<JSX.Element>(
      (): JSX.Element => {
        if (w()) return untracked(then);
        return otherwise === undefined ? undefined : untracked(otherwise);
      },
      null,
      true,
    ),
  );
}

/** `<If when={x}>{(x) => …}</If>`: `render` gets an accessor of `when`'s
 * value, which keeps the last truthy one (the branch may read it while it
 * goes). */
export function condWith<T>(
  when: () => T,
  render: (value: () => NonNullable<T>) => JSX.Element,
  otherwise?: () => JSX.Element,
): JSX.Element {
  let last: NonNullable<T> | undefined = undefined;
  const value = (): NonNullable<T> => {
    const x = when();
    if (x) last = x as NonNullable<T>;
    return last as NonNullable<T>;
  };
  return cond(when, (): JSX.Element => render(value), otherwise);
}

/** `If` as a value (`const Condition = If`). */
export function If<T>(props: {
  when: T;
  else?: JSX.Element;
  children?: JSX.Element | ((value: () => NonNullable<T>) => JSX.Element);
}): JSX.Element {
  const p: any = props;
  return condWith<any>(
    (): any => p.when,
    // (What a function child reads runs nothing again but what shows it.)
    (value: () => any): JSX.Element =>
      memo<any>(
        (): any => {
          const children: any = p.children;
          return typeof children === "function" ? untracked((): any => children(value)) : children;
        },
        null,
        true,
      ),
    (): JSX.Element => memo<any>((): any => p.else, null, true),
  );
}

/** `Each` as a value. */
export function Each<T>(props: {
  of: readonly T[] | null | undefined;
  key?: ((item: T, index: number) => unknown) | "index";
  children: (item: () => T, index: () => number) => JSX.Element;
}): JSX.Element {
  return each<T>((): readonly T[] | null | undefined => props.of, props.children, props.key);
}

/** `<ErrorBoundary fallback>`: its children, or its fallback once something
 * under them failed (a component's body, a binding, an effect, a listener).
 * The children render in a memo of their own, whose context names the
 * boundary's cell; the outer one running again disposes it. */
export function ErrorBoundary(props: {
  fallback: JSX.Element | ((error: unknown, reset: () => void) => JSX.Element);
  children?: JSX.Element;
}): JSX.Element {
  const failed = new Cell<Failure | null>(null, null, false);
  return live(
    memo<JSX.Element>(
      (): JSX.Element => {
        track(failed);
        const failure = failed.value;
        if (failure === null) {
          return memo<JSX.Element>(
            (): JSX.Element => {
              provide(boundaryKey, failed);
              return props.children;
            },
            null,
            false,
          );
        }
        return untracked((): JSX.Element => {
          const fallback = props.fallback;
          if (typeof fallback !== "function") return fallback;
          return fallback(failure.error, (): void => write(failed, null));
        });
      },
      null,
      true,
    ),
  );
}

/** How many rows an `<Each>` renders as it is made wherever they are: a
 * short one is never lazy, and a long one's first rows need no request. */
const EAGER_ROWS = 32;

class Row<T> {
  key: unknown;
  item: Cell<T>;
  index: Cell<number>;
  value: JSX.Element = undefined;
  /** What `value` is while the row is not rendered. */
  waiting: ViewNode | null = null;
  /** While the rows are matched with a new list: whether it stays, and the
   * next one with the same key. */
  stays: boolean = false;
  twin: Row<T> | null = null;
  dispose: () => void = (): void => {};
  constructor(key: unknown, item: T, index: number) {
    this.key = key;
    this.item = new Cell<T>(item, null, false);
    this.index = new Cell<number>(index, null, false);
  }
  /** Renders the row, under the running owner. */
  make(render: (item: () => T, index: () => number) => JSX.Element): void {
    const itemCell = this.item;
    const indexCell = this.index;
    root((d: () => void): void => {
      this.dispose = d;
      this.value = ownOutput(
        render(
          (): T => {
            track(itemCell);
            return itemCell.value;
          },
          (): number => {
            track(indexCell);
            return indexCell.value;
          },
        ),
      );
    });
  }
  /** Gives it `item`, at `index` now. */
  show(item: T, index: number): void {
    if (this.item.value !== item) write(this.item, item);
    if (this.index.value !== index) write(this.index, index);
  }
  end(): void {
    if (this.waiting !== null) dropPlaceholder(this.waiting);
    this.dispose();
  }
}

/** Whether two keys are the same one (as a `Map` has them: `NaN` is). */
function sameKey(a: unknown, b: unknown): boolean {
  return a === b || (a !== a && b !== b);
}

/** How many rows are passed over in vain, looking for the row of an item
 * after the one before it: what a list scrolls by. Those passed for the first
 * time on the way to the row do not count: each is so once. */
const PASSED = 64;
/** Of how many pairs of a row and an item the keys are compared, rather than
 * looked up in a `Map`. */
const COMPARED = 64;

/** The rows of an `<Each>`. */
class Rows<T> {
  rows: Row<T>[] = [];
  /** What the rows gave, as shown. */
  shown: JSX.Element[] = [];
  /** Changes when a row rendered later has no single node to put in its
   * placeholder's place. */
  version: Cell<number> = new Cell<number>(0, null, false);
  owner: Owner | null = null;
  render: (item: () => T, index: () => number) => JSX.Element;
  keyOf: (item: T, index: number) => unknown;
  constructor(
    render: (item: () => T, index: () => number) => JSX.Element,
    keyOf: (item: T, index: number) => unknown,
  ) {
    this.render = render;
    this.keyOf = keyOf;
  }

  /** Makes the rows those of `items`, the ones whose keys stay kept; `shown`
   * is another list when there are others, or they moved. */
  update(items: readonly T[]): void {
    const old = this.rows;
    const both = Math.min(old.length, items.length);
    // The rows before what changed stay as they are, and those after it.
    let start = 0;
    const keys: unknown[] = [];
    for (; start < both; start++) {
      const key = this.keyOf(items[start], start);
      if (!sameKey(old[start].key, key)) {
        keys.push(key);
        break;
      }
      old[start].show(items[start], start);
    }
    if (start === old.length && start === items.length) return;
    for (let i = start + keys.length; i < items.length; i++) keys.push(this.keyOf(items[i], i));
    let from = old.length;
    let to = items.length;
    while (from > start && to > start && sameKey(old[from - 1].key, keys[to - 1 - start])) {
      from--;
      to--;
    }
    const found = this.match(start, from, keys, to - start);
    const gone: Row<T>[] = [];
    for (let j = start; j < from; j++) {
      if (old[j].stays) old[j].stays = false;
      else gone.push(old[j]);
    }

    const lazy = items.length > EAGER_ROWS && lazyRows();
    const next: Row<T>[] = old.slice(0, start);
    for (let i = start; i < items.length; i++) {
      const row = i < to ? found[i - start] : old[from + i - to];
      if (row !== null) {
        row.show(items[i], i);
        next.push(row);
        continue;
      }
      const made = new Row<T>(keys[i - start], items[i], i);
      if (lazy && i >= EAGER_ROWS) this.wait(made);
      else made.make(this.render);
      next.push(made);
    }
    for (const r of gone) r.end();
    this.rows = next;
    const shown: JSX.Element[] = [];
    for (const r of next) shown.push(r.value);
    this.shown = shown;
  }

  /** Of the first `count` items from `start` on, with these `keys`, the rows
   * from `start` to `from` that are theirs (which `stay`). */
  private match(start: number, from: number, keys: unknown[], count: number): (Row<T> | null)[] {
    const old = this.rows;
    const found: (Row<T> | null)[] = [];
    if (start === from) {
      for (let k = 0; k < count; k++) found.push(null);
      return found;
    }
    // Most rows are where they were, or a little after the one before: some
    // between them may be gone, as in a list that is filtered.
    const without: number[] = [];
    let after = start;
    let passed = 0;
    // Before which each row was passed already, or is some item's.
    let reached = start;
    for (let k = 0; k < count; k++) {
      const key = keys[k];
      const same = start + k;
      let row: Row<T> | null = null;
      if (same < from && !old[same].stays && sameKey(old[same].key, key)) {
        row = old[same];
        after = same + 1;
      } else {
        const before = passed;
        for (let j = after; j < from; j++) {
          if (!old[j].stays && sameKey(old[j].key, key)) {
            row = old[j];
            passed = before + Math.max(0, Math.min(j, reached) - after);
            reached = Math.max(reached, j + 1);
            after = j + 1;
            break;
          }
          if (passed === PASSED) break;
          passed++;
        }
      }
      if (row === null) without.push(k);
      else row.stays = true;
      found.push(row);
    }
    if (without.length === 0) return found;

    const left: Row<T>[] = [];
    for (let j = start; j < from; j++) if (!old[j].stays) left.push(old[j]);
    if (left.length * without.length <= COMPARED) {
      for (const k of without) {
        for (const row of left) {
          if (row.stays || !sameKey(row.key, keys[k])) continue;
          row.stays = true;
          found[k] = row;
          break;
        }
      }
      return found;
    }
    const byKey: Map<unknown, Row<T>> = new Map<unknown, Row<T>>();
    for (let j = left.length - 1; j >= 0; j--) {
      const row = left[j];
      const twin = byKey.get(row.key);
      row.twin = twin === undefined ? null : twin;
      byKey.set(row.key, row);
    }
    for (const k of without) {
      const first = byKey.get(keys[k]);
      let row: Row<T> | null = first === undefined ? null : first;
      while (row !== null && row.stays) row = row.twin;
      if (row !== null) row.stays = true;
      found[k] = row;
    }
    for (const row of left) row.twin = null;
    return found;
  }

  /** Row `r` later, when its placeholder comes near the viewport. */
  wait(r: Row<T>): void {
    r.waiting = placeholder((): ViewNode | null => {
      const from = this.owner;
      guarded(from, (): void => runWithOwner<void>(from, (): void => r.make(this.render)));
      r.waiting = null;
      const value: any = r.value;
      this.shown[r.index.value] = value;
      if (value instanceof ViewNode) return value;
      write(this.version, this.version.value + 1);
      return null;
    });
    r.value = r.waiting;
  }
}

export function each<T>(
  list: () => readonly T[] | null | undefined | false,
  render: (item: () => T, index: () => number) => JSX.Element,
  key?: ((item: T, index: number) => unknown) | "index",
): JSX.Element {
  const keyOf =
    typeof key === "function"
      ? key
      : key === "index"
        ? (_: T, index: number): unknown => index
        : (item: T): unknown => item;
  const state = new Rows<T>(render, keyOf);
  onCleanup((): void => {
    for (const r of state.rows) r.end();
    state.rows = [];
  });
  const shown = memo<JSX.Element>(
    (): JSX.Element => {
      const items: readonly T[] = list() || [];
      state.owner = currentOwner();
      return untracked((): JSX.Element => {
        state.update(items);
        return state.shown;
      });
    },
    null,
    false,
  );
  return live((): JSX.Element => {
    track(state.version);
    return shown();
  });
}

/** Calls component `c` with the props of `parts` (a function part: a
 * spread whose value changes), read through (getters kept). A prop is that
 * of the last part that has one, `undefined` too. */
export function merge<P extends object, R>(c: (props: P) => R, ...parts: (Partial<P> | (() => unknown))[]): R {
  const out: any = {};
  const sources: (() => any)[] = [];
  const followed: (() => any)[] = [];
  // Gives `out` the props of `src` it does not have.
  const take = (src: any): void => {
    for (const k in src) {
      if (Object.hasOwn(out, k)) continue;
      Object.defineProperty(out, k, {
        get: (): any => {
          for (let j = sources.length - 1; j >= 0; j--) {
            const source: any = sources[j]();
            if (source !== undefined && source !== null && Object.hasOwn(source, k)) return source[k];
          }
          return undefined;
        },
        enumerable: true,
        configurable: true,
      });
    }
  };
  for (const part of parts) {
    const p: any = part;
    // A spread that may change (`{...props()}`, `{...track(...)}`) is
    // followed through a memo: made again when what it reads changes, not
    // on every read, so the handlers and the `ref` of one call share its
    // state (nsh-js's components are host elements, whose `spread` reads
    // one value of the source for all its props).
    if (typeof p === "function") {
      const f: () => any = p;
      const value = memo<any>(
        (): any => {
          sharesReads();
          const now: any = f();
          // (What reads all props sees those it did not have before.)
          if (followed.length > 0) take(now);
          return now;
        },
        null,
        false,
      );
      sources.push(value);
      followed.push(value);
    } else {
      sources.push((): any => p);
    }
  }
  for (const source of sources) take(source());
  if (followed.length > 0) {
    growing.set(out, (): void => {
      for (const value of followed) value();
    });
  }
  return c(out);
}

/** `ref={target}`: gives the node to a signal or a function (`true`), else
 * leaves the assignment to the caller (`false`): `name` is the target's when
 * it cannot be assigned. */
// (Generic: a component's ref gives what the component does, a `ListRef`.)
export function ref<T>(target: any, node: T, name?: string): boolean {
  if (giveRef(target, node)) return true;
  if (name !== undefined) {
    throw new TypeError(
      `ref={${name}}: \`${name}\` cannot be assigned (a const or an import) and is neither ` +
        "a signal nor a function: declare it with `let`, or give a signal or a function",
    );
  }
  return false;
}

/** `ref={object[key]}` whose field refused the node with `error`: thrown on,
 * unless the field's type (that of what `field` reads) has only functions.
 * That is a component's `ref={props.ref}` which no one passed: nothing to do.
 * (Asked after the assignment: the answer takes longer than that does.) */
export function refField<T>(error: any, field: () => T): void {
  const held = { field: 0 };
  // (Known when this is compiled for `T`.)
  const calls = { [K in keyof held as NonNullable<T> extends never ? never : NonNullable<T> extends Function ? K : never]: true };
  if (!("field" in calls)) throw error;
}

/** What JSX has of static parts: an element with its constant props, and the
 * views and texts in it. */
class Template {
  /** `[tag, props, ...children]`, a text being a string; `null` when the
   * host has it. */
  desc: any;
  tag: string;
  /** Its nodes, the root first; 0 until it is used. */
  nodes: number = 0;
  uses: number = 0;
  /** What the host keeps it as: 0 while it does not. */
  id: number = 0;
  constructor(desc: any) {
    this.desc = desc;
    this.tag = desc[0];
  }
}

export function template(desc: any): Template {
  return new Template(desc);
}

/** Tells the host of `d`, a child of node `parent`; `node` is its number.
 * Returns the next one's. */
function describe(d: any, parent: number, node: number): number {
  if (typeof d === "string") {
    templateText(parent, d);
    return node + 1;
  }
  templateElement(parent, d[0], d[1]);
  let next = node + 1;
  const length: number = d.length;
  for (let i = 2; i < length; i++) next = describe(d[i], node, next);
  return next;
}

/** Makes what `t` describes, returning the root. The first `count` of its
 * nodes (all, without) live as long as it does; the others are [`part`]s. */
export function clone(t: Template, count?: number): ViewNode {
  if (t.id === 0) {
    // (Most are used once: the host keeps those that are used again.)
    t.nodes = describe(t.desc, -1, 0);
    if (++t.uses === 2) {
      t.id = keepTemplate();
      t.desc = null;
    }
  }
  const id = newIds(t.nodes);
  createTemplate(id, t.id);
  return new ViewNode(id, t.tag, new Held(id, count === undefined ? t.nodes : count));
}

/** Node `node` of what [`clone`] made as `root`, in `parent`: a `tag`. It has
 * the `count` nodes from it on live as long as it does. */
export function part(root: ViewNode, node: number, count: number, parent: ViewNode, tag: string): ViewNode {
  const id = root.id + 2 * node;
  const made = new ViewNode(id, tag, new Held(id, count));
  placed(parent, made);
  return made;
}

export function setup(...args: any[]): void {}

export function target(...args: any[]): void {}

export { Owner, dispose, metaUrl };
// (An app's bundle gives its translations this way on nsh-js.)
export { i18n } from "nsh/i18n";
