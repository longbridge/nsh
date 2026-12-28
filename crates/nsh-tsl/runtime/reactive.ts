// The reactive graph of nsh's runtime on ts-lite: signals, memos and
// effects with owners, in the manner of Solid (and of nsh-js's graph,
// `nsh_core::reactive`). Writes mark the computations that read the
// written value stale, and what reads those (through memos) pending: a
// pending computation runs only if a memo it reads changed. Memos and render
// effects run before user effects, an owner before what it made, and a memo
// before what reads it, in whatever order they were queued.
//
// A source and the computation reading it each keep the place of the link in
// the other's list, so unlinking swaps the last link in instead of searching:
// a signal may have thousands of readers. A computation that runs again
// keeps its links as long as it reads the same sources in the same order,
// as most do; those from the first other one on are made anew.

export type Cleanup = () => void;

/** Up to date. */
const CLEAN = 0;
/** A memo it reads, itself or through others, may change. */
const PENDING = 1;
/** What it read changed: it runs again. */
const STALE = 2;

/** [`Computation.reads`] of a computation that does not run. */
const ALL = 0x7fffffff;

/** What owns computations and cleanups, and holds context values. */
export class Owner {
  owner: Owner | null;
  /** (Most own nothing and have nothing to clean up: `null` then.) */
  owned: Computation[] | null = null;
  cleanups: Cleanup[] | null = null;
  context: Map<object, unknown> | null = null;
  disposed: boolean = false;
  /** `CLEAN`, `PENDING` or `STALE` (computations only). */
  state: number = CLEAN;
  constructor(owner: Owner | null) {
    this.owner = owner;
  }
}

/** Something computations read: a signal, or a memo's value. */
export class Source {
  observers: Computation[] = [];
  /** By observer, the link's index in its `sources`. */
  observerSlots: number[] = [];
  /** The computation that sets it (a memo's). */
  from: Computation | null = null;
}

/** A function run again when what it read changes. */
export class Computation extends Owner {
  fn: () => void;
  sources: Source[] = [];
  /** By source, the link's index in its `observers`. */
  sourceSlots: number[] = [];
  /** While it runs, how many of its sources it has read: the links after
   * them are of the run before, and a write to those does not concern it. */
  reads: number = ALL;
  /** What it sets (a memo's value). */
  output: Source | null = null;
  /** A user effect: runs after memos and render effects. */
  user: boolean;
  constructor(owner: Owner | null, fn: () => void, user: boolean) {
    super(owner);
    this.fn = fn;
    this.user = user;
  }
}

/** A value and whether a new one counts as a change. */
export class Cell<T> extends Source {
  value: T;
  equals: ((a: T, b: T) => boolean) | null;
  always: boolean;
  constructor(value: T, equals: ((a: T, b: T) => boolean) | null, always: boolean) {
    super();
    this.value = value;
    this.equals = equals;
    this.always = always;
  }
  changes(next: T): boolean {
    if (this.always) return true;
    const eq = this.equals;
    if (eq !== null) return !eq(this.value, next);
    return this.value !== next;
  }
}

let listener: Computation | null = null;
let owner: Owner | null = null;
let batchDepth = 0;
/** Computations running, one inside the other. */
let running = 0;
let flushing = false;
/** Whether a listener runs, whose writes [`flushWrites`] brings forward. */
let flushable = false;
/** Computations to bring up to date, those before `next` taken. */
class Queue {
  items: Computation[] = [];
  next: number = 0;
  push(c: Computation): void {
    this.items.push(c);
  }
  take(): Computation | null {
    if (this.next >= this.items.length) return null;
    const c = this.items[this.next++];
    if (this.next === this.items.length) {
      this.items.length = 0;
      this.next = 0;
    }
    return c;
  }
}

const pending = new Queue();
const effects = new Queue();

export function currentOwner(): Owner | null {
  return owner;
}

/** Notes that the running computation read `s`. */
export function track(s: Source): void {
  const l = listener;
  if (l === null || l.disposed) return;
  const sources = l.sources;
  const n = l.reads;
  // Reading the same source again and again makes one link.
  if (n > 0 && sources[n - 1] === s) return;
  l.reads = n + 1;
  if (n < sources.length) {
    if (sources[n] === s) return;
    unlink(l, n);
  }
  l.sourceSlots.push(s.observers.length);
  s.observerSlots.push(n);
  sources.push(s);
  s.observers.push(l);
}

function queue(c: Computation): void {
  if (c.user) effects.push(c);
  else pending.push(c);
}

/** Marks what reads `s`, itself or through memos, pending. */
function markDownstream(s: Source): void {
  const observers = s.observers;
  const slots = s.observerSlots;
  for (let i = 0; i < observers.length; i++) {
    const o = observers[i];
    if (o.state !== CLEAN || o.disposed || slots[i] >= o.reads) continue;
    o.state = PENDING;
    queue(o);
    const out = o.output;
    if (out !== null) markDownstream(out);
  }
}

/** Marks what read `s` stale and, outside a batch, runs it. */
export function notify(s: Source): void {
  // (Marking only queues: the list does not change here.)
  const observers = s.observers;
  const slots = s.observerSlots;
  for (let i = 0; i < observers.length; i++) {
    const o = observers[i];
    if (o.disposed || slots[i] >= o.reads) continue;
    const clean = o.state === CLEAN;
    o.state = STALE;
    if (clean) {
      queue(o);
      const out = o.output;
      if (out !== null) markDownstream(out);
    }
  }
  settleRound();
}

export function write<T>(cell: Cell<T>, value: T): void {
  if (!cell.changes(value)) return;
  cell.value = value;
  notify(cell);
}

/** Whether an effect runs that tracks what it reads: a write in it makes the
 * graph run again from inside a run. */
export function inEffect(): boolean {
  return listener !== null && listener.output === null;
}

/** Runs stale computations until none are left. */
function flush(): void {
  if (flushing) return;
  flushing = true;
  try {
    let c = pending.take() ?? effects.take();
    while (c !== null) {
      update(c);
      c = pending.take() ?? effects.take();
    }
  } finally {
    flushing = false;
  }
}

/** Brings `c` up to date, its owners first, outermost before: they may
 * dispose it, and it may rely on what they checked (a `Show`'s content). */
function update(c: Computation): void {
  let owners: Computation[] | null = null;
  let o = c.owner;
  while (o !== null) {
    if (o.state !== CLEAN && o instanceof Computation) {
      if (owners === null) owners = [o];
      else owners.push(o);
    }
    o = o.owner;
  }
  if (owners !== null) for (let i = owners.length - 1; i >= 0; i--) settle(owners[i]);
  settle(c);
}

/** Brings `c` up to date: runs it if it is stale, or if it is pending and a
 * memo it reads changes. */
export function settle(c: Computation): void {
  if (c.state === PENDING && !c.disposed) {
    c.state = CLEAN;
    // (A memo that changes marks `c` stale; one may also dispose it.)
    for (let i = 0; i < c.sources.length && c.state === CLEAN; i++) {
      const from = c.sources[i].from;
      if (from !== null && from.state !== CLEAN) update(from);
    }
  }
  if (c.state === STALE && !c.disposed) run(c);
}

/** Removes `c` from the observers of its sources from the `from`th on. */
function unlink(c: Computation, from: number): void {
  while (c.sources.length > from) {
    const s = c.sources.pop()!;
    const at = c.sourceSlots.pop()!;
    const last = s.observers.pop()!;
    const slot = s.observerSlots.pop()!;
    if (at < s.observers.length) {
      s.observers[at] = last;
      s.observerSlots[at] = slot;
      last.sourceSlots[slot] = at;
    }
  }
}

function addCleanup(o: Owner, fn: Cleanup): void {
  if (o.cleanups === null) o.cleanups = [fn];
  else o.cleanups.push(fn);
}

/** Disposes what `o` owns and runs its cleanups. */
function clean(o: Owner): void {
  const owned = o.owned;
  if (owned !== null) {
    o.owned = null;
    for (const child of owned) dispose(child);
  }
  const cleanups = o.cleanups;
  if (cleanups !== null) {
    o.cleanups = null;
    for (const f of cleanups) {
      try {
        f();
      } catch (e) {
        if (uncaught === null) uncaught = e;
      }
    }
  }
}

// ----- failures -----

/** An error boundary caught `error`: it shows it once no computation
 * runs. */
class Caught {
  boundary: Cell<Failure | null>;
  error: Error;
  constructor(boundary: Cell<Failure | null>, error: Error) {
    this.boundary = boundary;
    this.error = error;
  }
}

/** What a boundary shows its fallback for. */
export class Failure {
  error: Error;
  constructor(error: Error) {
    this.error = error;
  }
}

/** The context key of error boundaries: its value is the boundary's cell of
 * the failure it shows. */
export const boundaryKey: object = {};
let caught: Caught[] = [];
/** The first error of the round no boundary caught, thrown where the round
 * began (the write, the end of the batch). */
let uncaught: Error | null = null;

/** The error boundary above `from`, itself included, while it is there. */
function boundaryOf(from: Owner | null): Cell<Failure | null> | null {
  if (from === null || from.disposed) return null;
  let o: Owner | null = from;
  while (o !== null) {
    const context = o.context;
    if (context !== null && context.has(boundaryKey)) return context.get(boundaryKey) as Cell<Failure | null>;
    o = o.owner;
  }
  return null;
}

/** Hands `error` to the boundary above `from`; `false` without one. The
 * first a boundary catches wins: its fallback replaces what failed after. */
export function caughtFor(from: Owner | null, error: Error): boolean {
  const boundary = boundaryOf(from);
  if (boundary === null) return false;
  for (const c of caught) if (c.boundary === boundary) return true;
  caught.push(new Caught(boundary, error));
  return true;
}

/** Runs `fn` in a batch, for a listener made under `from`: what it (or an
 * effect of it) throws goes to the error boundary there, if any. */
export function guarded(from: Owner | null, fn: () => void): void {
  const was = flushable;
  if (batchDepth === 0 && running === 0) flushable = true;
  try {
    batch(fn);
  } catch (e) {
    if (!caughtFor(from, e)) throw e;
    settleRound();
  } finally {
    flushable = was;
  }
}

/** Runs now what the running listener's writes left to run, and goes on
 * batching the rest: before a component's method is called, whose props
 * follow the app's signals through effects. */
export function flushWrites(): void {
  if (!flushable || listener !== null || running > 0 || flushing) return;
  const depth = batchDepth;
  flushable = false;
  batchDepth = 0;
  try {
    settleRound();
  } finally {
    batchDepth = depth;
    flushable = true;
  }
}

/** Ends a round, unless one still runs: brings what is stale up to date,
 * shows what boundaries caught (a fallback may fail in turn), then throws
 * the error none did. */
function settleRound(): void {
  if (batchDepth > 0 || running > 0 || flushing) return;
  flush();
  while (caught.length > 0) {
    const list = caught;
    caught = [];
    batchDepth++;
    for (const c of list) write(c.boundary, new Failure(c.error));
    batchDepth--;
    flush();
  }
  const e = uncaught;
  if (e !== null) {
    uncaught = null;
    throw e;
  }
}

/** The host stopped the code that ran (over its time budget), whose
 * `finally` blocks did not run: the graph as with none running. */
export function recover(): void {
  listener = null;
  owner = null;
  batchDepth = 0;
  running = 0;
  flushing = false;
  flushable = false;
}

export function dispose(o: Owner): void {
  if (o instanceof Computation) unlink(o, 0);
  clean(o);
  o.disposed = true;
}

export function run(c: Computation): void {
  // (It may run inside its own run: a memo that reads itself.)
  const nested = c.reads !== ALL;
  c.reads = 0;
  clean(c);
  c.state = CLEAN;
  const prevListener = listener;
  const prevOwner = owner;
  listener = c;
  owner = c;
  running++;
  try {
    c.fn();
  } catch (e) {
    if (!caughtFor(c, e) && uncaught === null) uncaught = e;
  } finally {
    if (c.reads < c.sources.length) unlink(c, c.reads);
    c.reads = nested ? c.sources.length : ALL;
    running--;
    listener = prevListener;
    owner = prevOwner;
  }
}

/** A computation owned by the current owner. */
export function computation(fn: () => void, user: boolean): Computation {
  const c = new Computation(owner, fn, user);
  if (owner !== null) {
    if (owner.owned === null) owner.owned = [c];
    else owner.owned.push(c);
  }
  return c;
}

/** A computation setting `out`, which what reads `out` runs after. */
export function derive(out: Source, fn: () => void): Computation {
  const c = computation(fn, false);
  c.output = out;
  out.from = c;
  return c;
}

/** Runs `fn` now and again when what it read changes. */
export function renderEffect(fn: () => void): void {
  runNew(computation(fn, false));
}

/** Runs `c`, just made. */
export function runNew(c: Computation): void {
  run(c);
  settleRound();
}

/** Runs `fn` after the current update, and again when what it read changes. */
export function userEffect(fn: () => void): void {
  const c = computation(fn, true);
  c.state = STALE;
  effects.push(c);
  settleRound();
}

/** A value computed from what `fn` reads, computed again when that changes. */
export function memo<T>(
  fn: (previous: T | undefined) => T,
  equals: ((a: T, b: T) => boolean) | null,
  always: boolean,
): () => T {
  const cell = new Cell<T | undefined>(undefined, null, always);
  let first = true;
  const c = derive(cell, (): void => {
    const next = fn(cell.value);
    if (first) {
      first = false;
      cell.value = next;
      return;
    }
    const prev = cell.value as T;
    const changed = always || (equals !== null ? !equals(prev, next) : prev !== next);
    if (changed) {
      cell.value = next;
      notify(cell);
    }
  });
  runNew(c);
  return (): T => {
    if (c.state !== CLEAN) settle(c);
    track(cell);
    return cell.value as T;
  };
}

export function batch<T>(fn: () => T): T {
  batchDepth++;
  try {
    return fn();
  } finally {
    batchDepth--;
    settleRound();
  }
}

export function untracked<T>(fn: () => T): T {
  const prev = listener;
  listener = null;
  try {
    return fn();
  } finally {
    listener = prev;
  }
}

/** Runs `fn` with an owner of its own, given the function disposing it. */
export function root<T>(fn: (dispose: () => void) => T): T {
  const o = new Owner(owner);
  const prevOwner = owner;
  const prevListener = listener;
  owner = o;
  listener = null;
  batchDepth++;
  try {
    return fn((): void => dispose(o));
  } finally {
    owner = prevOwner;
    listener = prevListener;
    batchDepth--;
    settleRound();
  }
}

export function runWithOwner<T>(o: Owner | null, fn: () => T): T {
  const prev = owner;
  owner = o;
  try {
    return fn();
  } finally {
    owner = prev;
  }
}

export function onCleanup(fn: Cleanup): void {
  if (owner !== null) addCleanup(owner, fn);
}

// ----- development -----

/** What a development build whose modules are replaced while the app runs
 * (`nsh:hot`) is told. */
export interface HotHooks {
  /** `undo` undoes what the module running now did: it runs when a new
   * version of the module does. */
  undo(undo: () => void): void;
  /** Whether a module's top-level code runs now. */
  running(): boolean;
  /** `mount(app)` is called: what removes the tree a version of the module
   * before mounted, when that one stays. */
  reuse(app: object, hasProps: boolean): (() => void) | null;
  /** `mount(app)` mounted a tree, which `dispose` removes. */
  mounted(app: object, dispose: () => void): void;
  /** A context was made: `read` and `set` its default value. */
  context(key: object, read: () => unknown, set: (value: any) => void): void;
}

let hot: HotHooks | null = null;

export function hotHooks(): HotHooks | null {
  return hot;
}

export function setHotHooks(hooks: HotHooks): void {
  hot = hooks;
}

/** `remove` runs when the current owner (a component, an effect) goes, or,
 * at a module's top level, when a new version of the module runs. */
export function undoWithOwner(remove: () => void): void {
  if (owner !== null) addCleanup(owner, remove);
  else if (hot !== null) hot.undo(remove);
}

/** The value of context `key` above the current owner. */
export function lookup(key: object): { found: boolean; value: unknown } {
  let o = owner;
  while (o !== null) {
    const ctx = o.context;
    if (ctx !== null && ctx.has(key)) return { found: true, value: ctx.get(key) };
    o = o.owner;
  }
  return { found: false, value: undefined };
}

export function provide(key: object, value: unknown): void {
  const o = owner;
  if (o === null) return;
  if (o.context === null) o.context = new Map<object, unknown>();
  o.context.set(key, value);
}
