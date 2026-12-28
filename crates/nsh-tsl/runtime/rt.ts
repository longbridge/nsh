// `nsh:rt`: the renderer compiled JSX calls, on ts-lite: components and
// control flow here, the nodes in `nsh:dom`, lists in `nsh:list`.
import { metaUrl, addFont, lazyRows, setFrames, setRecover } from "native:nsh";
import { Cell, Failure, Owner, batch, boundaryKey, currentOwner, dispose, guarded, memo, onCleanup, provide, recover, root, runWithOwner, track, untracked, write } from "nsh-reactive";
import { ViewNode, dropPlaceholder, element, giveRef, insertBefore, live, ownOutput, placeholder, prop, text } from "nsh:dom";
import type { JSX } from "nsh:types";

export * from "nsh:dom";
export { list } from "nsh:list";

/** A font import (`import pacifico from "./Pacifico.ttf"`): the engine
 * loads `url`; the import is the family name it registers. */
export function font(url: string, family: string): string {
  addFont(url);
  return family;
}

// The host stopped the code that ran.
setRecover(recover);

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
  end(): void {
    if (this.waiting !== null) dropPlaceholder(this.waiting);
    this.dispose();
  }
}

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
  constructor(render: (item: () => T, index: () => number) => JSX.Element) {
    this.render = render;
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
  const state = new Rows<T>(render);
  onCleanup((): void => {
    for (const r of state.rows) r.end();
    state.rows = [];
  });
  const byIndex = key === "index";
  const keyOf: ((item: T, index: number) => unknown) | null = typeof key === "function" ? key : null;
  const shown = memo<JSX.Element>(
    (): JSX.Element => {
      const items: readonly T[] = list() || [];
      state.owner = currentOwner();
      return untracked((): JSX.Element => {
        const old = state.rows;
        const lazy = items.length > EAGER_ROWS && lazyRows();
        const used: boolean[] = [];
        for (let j = 0; j < old.length; j++) used.push(false);
        // The unused rows by key (`later`: the next with the same one), made
        // when an item is not where it was.
        let byKey: Map<unknown, number> | null = null;
        const later: number[] = [];
        const next: Row<T>[] = [];
        for (let i = 0; i < items.length; i++) {
          const item = items[i];
          const k: unknown = byIndex ? i : keyOf === null ? item : keyOf(item, i);
          let found = i < old.length && !used[i] && old[i].key === k ? i : -1;
          if (found < 0 && old.length > 0) {
            let map = byKey;
            if (map === null) {
              map = new Map<unknown, number>();
              for (let j = 0; j < old.length; j++) later.push(-1);
              for (let j = old.length - 1; j >= 0; j--) {
                const after = map.get(old[j].key);
                if (after !== undefined) later[j] = after;
                map.set(old[j].key, j);
              }
              byKey = map;
            }
            const first = map.get(k);
            found = first === undefined ? -1 : first;
            while (found >= 0 && used[found]) found = later[found];
            if (first !== undefined) map.set(k, found >= 0 ? later[found] : -1);
          }
          if (found >= 0) {
            used[found] = true;
            const r = old[found];
            write(r.item, item);
            write(r.index, i);
            next.push(r);
            continue;
          }
          const r = new Row<T>(k, item, i);
          if (lazy && i >= EAGER_ROWS) state.wait(r);
          else r.make(render);
          next.push(r);
        }
        for (let j = 0; j < old.length; j++) if (!used[j]) old[j].end();
        state.rows = next;
        const out: JSX.Element[] = [];
        for (const r of next) out.push(r.value);
        state.shown = out;
        return out;
      });
    },
    null,
    true,
  );
  return live((): JSX.Element => {
    track(state.version);
    return shown();
  });
}

/** Calls component `c` with the props of `parts` (a function part: a
 * spread whose value changes), read through (getters kept). A prop is the
 * last part's that is not `undefined`: ts-lite gives an object literal's
 * omitted optional properties as `undefined` ones, which must not hide an
 * earlier part's (docs/nsh-integration.md in the ts-lite repository). */
export function merge<P extends object, R>(c: (props: P) => R, ...parts: (Partial<P> | (() => unknown))[]): R {
  const out: any = {};
  const sources: (() => any)[] = [];
  for (const part of parts) {
    const p: any = part;
    // A spread that may change (`{...props()}`, `{...track(...)}`) is
    // followed through a memo: made again when what it reads changes, not
    // on every read, so the handlers and the `ref` of one call share its
    // state (nsh-js's components are host elements, whose `spread` reads
    // one value of the source for all its props).
    if (typeof p === "function") {
      const f: () => any = p;
      sources.push(memo<any>((): any => f(), null, false));
    } else {
      sources.push((): any => p);
    }
  }
  for (let i = 0; i < sources.length; i++) {
    const src: any = sources[i]();
    for (const k in src) {
      Object.defineProperty(out, k, {
        get: (): any => {
          for (let j = sources.length - 1; j >= 0; j--) {
            const v: any = sources[j]()[k];
            if (v !== undefined) return v;
          }
          return undefined;
        },
        enumerable: true,
        configurable: true,
      });
    }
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

export function template(desc: any): any {
  return desc;
}

function build(d: any): ViewNode {
  if (typeof d === "string") return text(d);
  const tag: string = d[0];
  const n = element(tag);
  const props: any = d[1];
  if (props !== null && props !== undefined) {
    for (const k in props) prop(n, k, props[k]);
  }
  const len: number = d.length;
  for (let i = 2; i < len; i++) {
    const c = build(d[i]);
    insertBefore(n, c, null);
  }
  return n;
}

export function clone(t: any): ViewNode {
  return build(t);
}


export function setup(...args: any[]): void {}

export function target(...args: any[]): void {}

export { Owner, dispose, metaUrl };
// (An app's bundle gives its translations this way on nsh-js.)
export { i18n } from "nsh/i18n";
