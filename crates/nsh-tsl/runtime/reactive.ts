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
// a signal may have thousands of readers.

export type Cleanup = () => void;

/** Up to date. */
const CLEAN = 0;
/** A memo it reads, itself or through others, may change. */
const PENDING = 1;
/** What it read changed: it runs again. */
const STALE = 2;

/** What owns computations and cleanups, and holds context values. */
export class Owner {
  owner: Owner | null;
  owned: Computation[] = [];
  cleanups: Cleanup[] = [];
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
let flushing = false;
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
  // Reading the same source again and again makes one link.
  const n = l.sources.length;
  if (n > 0 && l.sources[n - 1] === s) return;
  l.sourceSlots.push(s.observers.length);
  s.observerSlots.push(n);
  l.sources.push(s);
  s.observers.push(l);
}

function queue(c: Computation): void {
  if (c.user) effects.push(c);
  else pending.push(c);
}

/** Marks what reads `s`, itself or through memos, pending. */
function markDownstream(s: Source): void {
  const observers = s.observers;
  for (let i = 0; i < observers.length; i++) {
    const o = observers[i];
    if (o.state !== CLEAN || o.disposed) continue;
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
  for (let i = 0; i < observers.length; i++) {
    const o = observers[i];
    if (o.disposed) continue;
    const clean = o.state === CLEAN;
    o.state = STALE;
    if (clean) {
      queue(o);
      const out = o.output;
      if (out !== null) markDownstream(out);
    }
  }
  if (batchDepth === 0) flush();
}

export function write<T>(cell: Cell<T>, value: T): void {
  if (!cell.changes(value)) return;
  cell.value = value;
  notify(cell);
}

/** Runs stale computations until none are left. */
export function flush(): void {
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

/** Removes `c` from the observers of what it read. */
function unlink(c: Computation): void {
  while (c.sources.length > 0) {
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

/** Unlinks `o`'s sources, disposes what it owns and runs its cleanups. */
function clean(o: Owner): void {
  if (o instanceof Computation) unlink(o);
  if (o.owned.length > 0) {
    const owned = o.owned;
    o.owned = [];
    for (const child of owned) dispose(child);
  }
  if (o.cleanups.length > 0) {
    const cleanups = o.cleanups;
    o.cleanups = [];
    for (const f of cleanups) f();
  }
}

export function dispose(o: Owner): void {
  clean(o);
  o.disposed = true;
}

export function run(c: Computation): void {
  clean(c);
  c.state = CLEAN;
  const prevListener = listener;
  const prevOwner = owner;
  listener = c;
  owner = c;
  try {
    c.fn();
  } finally {
    listener = prevListener;
    owner = prevOwner;
  }
}

/** A computation owned by the current owner. */
export function computation(fn: () => void, user: boolean): Computation {
  const c = new Computation(owner, fn, user);
  if (owner !== null) owner.owned.push(c);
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
  const c = computation(fn, false);
  run(c);
}

/** Runs `fn` after the current update, and again when what it read changes. */
export function userEffect(fn: () => void): void {
  const c = computation(fn, true);
  c.state = STALE;
  effects.push(c);
  if (batchDepth === 0 && !flushing) flush();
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
  run(c);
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
    if (batchDepth === 0) flush();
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
    if (batchDepth === 0) flush();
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
  if (owner !== null) owner.cleanups.push(fn);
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
