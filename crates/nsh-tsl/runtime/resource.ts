// `nsh:resource`: `resource(...)`, `computed(async fn)`, `linkedSignal`,
// `<Loading>` (nsh-js's `resource.rs` and `dom.rs`' Loading, in TS on the
// runtime's own reactive core).
//
// A resource holds four cells (the value, the error, the state, a refetch
// counter). One render effect per resource reads the source (or, for
// `computed(async fn)`, what the fetcher reads before its first `await`) and
// starts a load; the effect's cleanup aborts the load and marks it as no
// longer counting, so a load superseded or orphaned changes nothing when it
// ends. Temporary (docs/nsh-integration.md in the ts-lite repository): the
// load's `signal` is the small `LoadAbort` below, not a web `AbortSignal`.
import { batch, Cell, computation, lookup, memo, notify, onCleanup, provide, renderEffect, run as runComputation, track, untracked, write } from "nsh-reactive";
import type { Resource, ResourceInfo, ResourceState } from "nsh:decl.d.ts";
import type { JSX } from "nsh:types";

/** What aborts a load: `addEventListener("abort", f)`, `aborted`, `reason`. */
class LoadAbort {
  aborted: boolean = false;
  reason: unknown = undefined;
  onabort: (() => void) | null = null;
  private listeners: (() => void)[] = [];
  addEventListener(type: string, listener: () => void): void {
    if (type === "abort") this.listeners.push(listener);
  }
  removeEventListener(type: string, listener: () => void): void {
    this.listeners = this.listeners.filter((l: () => void): boolean => l !== listener);
  }
  throwIfAborted(): void {
    if (this.aborted) throw new Error("aborted");
  }
  abort(reason: unknown): void {
    if (this.aborted) return;
    this.aborted = true;
    this.reason = reason;
    const all = this.listeners;
    this.listeners = [];
    if (this.onabort !== null) this.onabort();
    for (const l of all) l();
  }
}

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
  /** The boundary the first load holds, until it ends. */
  held: Cell<number> | null = null;

  constructor(initial: T | undefined, hasInitial: boolean) {
    this.value = new Cell<T | undefined>(initial, null, false);
    this.state = new Cell<ResourceState>(hasInitial ? "ready" : "unresolved", null, false);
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
    const abort = new LoadAbort();
    let live = true;
    onCleanup((): void => {
      live = false;
      abort.abort(new Error("superseded"));
    });
    const info: ResourceInfo = { signal: abort, refetching: this.refetching };
    this.refetching = false;
    return { info: info, current: (): boolean => live };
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
          batch((): void => {
            write(this.value, v as T);
            write(this.error, undefined);
            write(this.state, "ready");
            this.release();
          });
        },
        (e: unknown): void => {
          if (!current()) return;
          batch((): void => {
            write(this.error, e);
            write(this.state, "errored");
            this.release();
          });
        },
      );
    } else {
      write(this.value, result as T);
      write(this.error, undefined);
      write(this.state, "ready");
      this.release();
    }
  }

  /** The resource object: a function with the controls. */
  face(): Resource<T> {
    const read = (): T | undefined => {
      track(this.value);
      return this.value.value;
    };
    read.loading = (): boolean => {
      track(this.state);
      return this.state.value === "pending" || this.state.value === "refreshing";
    };
    read.error = (): unknown => {
      track(this.error);
      return this.error.value;
    };
    read.state = (): ResourceState => {
      track(this.state);
      return this.state.value;
    };
    read.refetch = (): void => {
      this.refetching = true;
      write(this.trigger, this.trigger.value + 1);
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
  renderEffect((): void => {
    track(loader.trigger);
    const s = read();
    if (s === undefined || s === null || s === false) {
      if (loader.value.value === undefined) write(loader.state, "unresolved");
      loader.release();
      return;
    }
    const run = loader.info();
    loader.follow(
      untracked((): unknown => fetcher(s, run.info)),
      run.current,
    );
  });
  return loader.face();
}

/** `computed(fn, options)`: a resource when `fn` returns a promise, else a
 * memo (`equals` / `always` from the options). ts-lite cannot tell an
 * `async` function at run time, so `fn`'s first run decides: it is given
 * the load's info, which a sync `fn` gets as `previous` instead of
 * `undefined` (temporary, docs/nsh-integration.md). What `fn` reads (an
 * async one: before its first `await`) is tracked either way. */
export function computedOrResource(
  fn: (arg: any) => any,
  options: any,
  equals: ((a: any, b: any) => boolean) | null,
  always: boolean,
): any {
  const has = options !== undefined && options !== null && options.initialValue !== undefined;
  const loader = new Loader<unknown>(has ? options.initialValue : undefined, has);
  const cell = new Cell<any>(undefined, null, always);
  // 0: not run yet; 1: a memo; 2: a resource.
  let mode = 0;
  const c = computation((): void => {
    track(loader.trigger);
    if (mode === 1) {
      const next = fn(cell.value);
      const changed = always || (equals !== null ? !equals(cell.value, next) : cell.value !== next);
      if (changed) {
        cell.value = next;
        notify(cell);
      }
      return;
    }
    const run = loader.info();
    const result = fn(run.info);
    if (mode === 0 && !(result instanceof Promise)) {
      mode = 1;
      cell.value = result;
      return;
    }
    mode = 2;
    loader.follow(result, run.current);
  }, false);
  runComputation(c);
  if (mode === 1) {
    return (): any => {
      if (c.stale && !c.disposed) runComputation(c);
      track(cell);
      return cell.value;
    };
  }
  loader.hold();
  return loader.face();
}

/** `linkedSignal(fn)`: a signal set to `fn()` again whenever what it reads
 * changes, writable meanwhile. */
export function linkedSignal(fn: () => any, options?: any): any {
  const eq = options !== undefined && typeof options.equals === "function" ? options.equals : null;
  const always = options !== undefined && options.equals === false;
  const cell = new Cell<any>(undefined, eq, always);
  let first = true;
  renderEffect((): void => {
    const v = fn();
    if (first) {
      first = false;
      cell.value = v;
      return;
    }
    write(cell, v);
  });
  const read = (): any => {
    track(cell);
    return cell.value;
  };
  read.set = (next: any): void => write(cell, next);
  read.update = (f: (v: any) => any): void => write(cell, f(cell.value));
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
