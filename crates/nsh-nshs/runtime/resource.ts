// `nsh:resource`: `resource(...)`, `computed(async fn)`, `linkedSignal`,
// `<Loading>` (nsh-js's `resource.rs` and `dom.rs`' Loading, in TS on the
// runtime's own reactive core).
//
// A resource holds four cells (the value, the error, the state, a refetch
// counter). One render effect per resource reads the source (or, for
// `computed(async fn)`, what the fetcher reads before its first `await`) and
// starts a load; the effect's cleanup aborts the load and marks it as no
// longer counting, so a load superseded or orphaned changes nothing when it
// ends. The load's `signal` is an `AbortController`'s (`nsh:globals`).
import { batch, Cell, CLEAN, Computation, computation, current, derive, lookup, memo, notify, onCleanup, parkable, provide, runNew as runComputation, settle, track, untracked, write } from "nsh-reactive";
import type { Resource, ResourceInfo, ResourceState } from "nsh:decl.d.ts";
import type { JSX } from "nsh:types";

/** The context key of a `<Loading>` boundary's count of first loads. */
const loadingKey: object = {};

/** The boundary around, if any: its count of first loads. */
function boundary(): Cell<number> | null {
  const found = lookup(loadingKey);
  return found.found ? (found.value as Cell<number>) : null;
}

/** A value loaded asynchronously (`resource`, `computed(async fn)`). */
class Loader<T> {
  value: Cell<T | undefined>;
  error: Cell<unknown> = new Cell<unknown>(undefined, null, false);
  state: Cell<ResourceState>;
  trigger: Cell<number> = new Cell<number>(0, null, false);
  refetching: boolean = false;
  /** Whether the latest load is still to end. */
  loads: boolean = false;
  /** The boundary the first load holds, until it ends. */
  held: Cell<number> | null = null;
  /** What starts the loads, once it stopped ([`parkable`]). */
  parked: Computation | null = null;

  constructor(initial: T | undefined, hasInitial: boolean) {
    this.value = new Cell<T | undefined>(initial, null, false);
    this.state = new Cell<ResourceState>(hasInitial ? "ready" : "unresolved", null, false);
  }

  /** `c` starts the loads: it may stop when nothing follows them. */
  from(c: Computation): void {
    parkable(c, [this.value, this.error, this.state], (): void => {
      this.parked = c;
    });
  }

  /** Has what starts the loads, if it stopped, start them again. */
  private follows(): void {
    const c = this.parked;
    if (c === null) return;
    this.parked = null;
    untracked((): void => settle(c));
  }

  /** Makes the `<Loading>` boundary around wait for the first load. */
  hold(): void {
    const b = boundary();
    if (b === null || this.state.value === "ready") return;
    this.held = b;
    write(b, b.value + 1);
    // (Released when the owner goes, if the load has not ended.)
    onCleanup((): void => this.release());
  }

  /** The first load ended (or it went): the boundary stops waiting for it. */
  release(): void {
    const b = this.held;
    if (b === null) return;
    this.held = null;
    write(b, b.value - 1);
  }

  /** A new load's info (in a computation: aborted when it runs again or goes). */
  info(): { info: ResourceInfo; current: () => boolean } {
    const abort = new AbortController();
    let live = true;
    this.loads = true;
    onCleanup((): void => {
      live = false;
      // (One that has ended is not aborted.)
      if (this.loads) abort.abort(new Error("superseded"));
    });
    const info: ResourceInfo = { signal: abort.signal, refetching: this.refetching };
    this.refetching = false;
    return { info: info, current: (): boolean => live };
  }

  /** A load failed with `e`. */
  fail(e: unknown): void {
    this.loads = false;
    batch((): void => {
      write(this.error, e);
      write(this.state, "errored");
      this.release();
    });
  }

  /** Follows a load's result: settles only while it still counts. */
  follow(result: unknown, current: () => boolean): void {
    if (result instanceof Promise) {
      write(this.state, this.value.value === undefined ? "pending" : "refreshing");
      // (`Promise.resolve`: a promise of any type argument, as
      // `Promise<unknown>`.)
      Promise.resolve<unknown>(result as unknown).then(
        (v: unknown): void => {
          if (!current()) return;
          this.loads = false;
          batch((): void => {
            write(this.value, v as T);
            write(this.error, undefined);
            write(this.state, "ready");
            this.release();
          });
        },
        (e: unknown): void => {
          if (current()) this.fail(e);
        },
      );
    } else {
      this.loads = false;
      write(this.value, result as T);
      write(this.error, undefined);
      write(this.state, "ready");
      this.release();
    }
  }

  /** The resource object: a function with the controls. */
  face(): Resource<T> {
    const read = (): T | undefined => {
      this.follows();
      track(this.value);
      return this.value.value;
    };
    read.loading = (): boolean => {
      this.follows();
      track(this.state);
      return this.state.value === "pending" || this.state.value === "refreshing";
    };
    read.error = (): unknown => {
      this.follows();
      track(this.error);
      return this.error.value;
    };
    read.state = (): ResourceState => {
      this.follows();
      track(this.state);
      return this.state.value;
    };
    read.refetch = (): void => {
      this.refetching = true;
      write(this.trigger, this.trigger.value + 1);
      this.follows();
    };
    read.mutate = (value: T): T => {
      write(this.value, value);
      write(this.error, undefined);
      write(this.state, "ready");
      return value;
    };
    return read;
  }
}

/** `resource(fetcher)` / `resource(source, fetcher)` (see the declarations):
 * the source read tracked, the fetcher untracked. */
export function resource(a: any, b?: any, c?: any): any {
  const withSource = typeof b === "function";
  const options: any = withSource ? c : b;
  const has = options !== undefined && options !== null && options.initialValue !== undefined;
  const loader = new Loader<unknown>(has ? options.initialValue : undefined, has);
  const fetcher: (s: unknown, info: ResourceInfo) => unknown = withSource ? b : (s: unknown, info: ResourceInfo): unknown => a(info);
  const read: () => unknown = !withSource ? (): unknown => true : typeof a === "function" ? a : (): unknown => a;
  loader.hold();
  const loads = computation((): void => {
    track(loader.trigger);
    const s = read();
    if (s === undefined || s === null || s === false) {
      batch((): void => {
        write(loader.error, undefined);
        write(loader.state, loader.value.value === undefined ? "unresolved" : "ready");
      });
      loader.release();
      return;
    }
    const run = loader.info();
    let result: unknown;
    try {
      result = untracked((): unknown => fetcher(s, run.info));
    } catch (e) {
      loader.fail(e);
      return;
    }
    loader.follow(result, run.current);
  }, false);
  runComputation(loads);
  loader.from(loads);
  return loader.face();
}

/** `info` for a function taking an `A`: `undefined` for one that takes the
 * value before, which is none yet. */
function infoAs<A>(info: any): A | undefined {
  try {
    return info as A;
  } catch {
    return undefined;
  }
}

/** `computed(fn, options)`: a resource when `fn` returns a promise, else a
 * memo (`equals` / `always` from the options). nshs cannot tell an
 * `async` function at run time, so `fn`'s first run decides: it is given
 * the load's info where it takes one (`A`). What `fn` reads (an async one:
 * before its first `await`) is tracked either way. (`T` is what `fn`
 * returns, a promise or not: most are memos, which make no loader and
 * convert nothing.) */
export function computedOrResource<T, A>(
  fn: (arg: A) => T,
  options: any,
  equals: ((a: T, b: T) => boolean) | null,
  always: boolean,
): any {
  const has = options !== undefined && options !== null && options.initialValue !== undefined;
  const newLoader = (): Loader<unknown> => new Loader<unknown>(has ? options.initialValue : undefined, has);
  let loader: Loader<unknown> | null = null;
  const cell = new Cell<T | undefined>(undefined, null, always);
  const takes = fn.length > 0;
  const nothing = undefined as any as A;
  let ran = false;
  let memo = false;
  const c = derive(cell, (): void => {
    if (memo) {
      const next = fn(takes ? (cell.value as any as A) : nothing);
      const prev = cell.value as T;
      const changed = always || (equals !== null ? !equals(prev, next) : prev !== next);
      if (changed) {
        cell.value = next;
        notify(cell);
      }
      return;
    }
    let l = loader;
    if (l === null && takes) l = newLoader();
    const before = l === null ? null : l.info();
    const value = fn(before === null ? nothing : (infoAs<A>(before.info) as A));
    const result: unknown = value;
    if (!ran && !(result instanceof Promise)) {
      ran = true;
      memo = true;
      if (l !== null) l.loads = false;
      cell.value = value;
      return;
    }
    ran = true;
    if (l === null) l = newLoader();
    loader = l;
    track(l.trigger);
    l.follow(result, (before === null ? l.info() : before).current);
  });
  runComputation(c);
  const made = loader as Loader<unknown> | null;
  if (made === null) {
    parkable(c, [cell]);
    return (): T => {
      if (c.state !== CLEAN) current(c);
      track(cell);
      return cell.value as T;
    };
  }
  made.hold();
  made.from(c);
  return made.face();
}

/** Brings `c`, which sets the `cell` of a `linkedSignal`, up to date for the
 * app reading it: one whose last run threw runs again only while there is no
 * value, as one the app set since holds. */
function settleLinked(c: Computation, cell: Cell<any>): void {
  if (cell.value === undefined) current(c);
  else settle(c);
}

/** `linkedSignal(fn)`: a signal set to `fn()` again whenever what it reads
 * changes, writable meanwhile. */
export function linkedSignal(fn: () => any, options?: any): any {
  const eq = options !== undefined && typeof options.equals === "function" ? options.equals : null;
  const always = options !== undefined && options.equals === false;
  const cell = new Cell<any>(undefined, eq, always);
  let first = true;
  const c = derive(cell, (): void => {
    const v = fn();
    if (first) {
      first = false;
      if (cell.value === undefined) {
        cell.value = v;
        return;
      }
      // (The first run threw, and the app set a value since.)
    }
    write(cell, v);
  });
  runComputation(c);
  const read = (): any => {
    if (c.state !== CLEAN) settleLinked(c, cell);
    track(cell);
    return cell.value;
  };
  // (Up to date first, or the run still to come would replace the value.)
  read.set = (next: any): void => {
    if (c.state !== CLEAN) current(c);
    write(cell, next);
  };
  read.update = (f: (v: any) => any): void => {
    if (c.state !== CLEAN) settleLinked(c, cell);
    const next = f(cell.value);
    if (c.state !== CLEAN) current(c);
    write(cell, next);
  };
  return read;
}

/** `<Loading fallback>`: the children, or the fallback while a resource
 * made under them loads its first value; once shown they stay. */
export function Loading(props: { fallback?: JSX.Element | (() => JSX.Element); children?: JSX.Element }): JSX.Element {
  const count = new Cell<number>(0, null, false);
  const view = memo<JSX.Element>(
    (): JSX.Element => {
      provide(loadingKey, count);
      return props.children;
    },
    null,
    false,
  );
  let shown = false;
  const out = memo<JSX.Element>(
    (): JSX.Element => {
      if (!shown) {
        track(count);
        if (count.value > 0) {
          const f = props.fallback;
          return typeof f === "function" ? f() : f;
        }
        shown = true;
      }
      return view();
    },
    null,
    false,
  );
  return out;
}
