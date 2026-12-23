// The reactive graph of nsh's runtime on ts-lite: signals, memos and
// effects with owners, in the manner of Solid (and of nsh-js's graph,
// `nsh_core::reactive`). Writes mark the computations that read the
// written value stale; stale memos and render effects run before user
// effects, and a memo read while stale runs first.

export type Cleanup = () => void;

/** What owns computations and cleanups, and holds context values. */
export class Owner {
  owner: Owner | null;
  owned: Computation[] = [];
  cleanups: Cleanup[] = [];
  context: Map<object, unknown> | null = null;
  disposed: boolean = false;
  constructor(owner: Owner | null) {
    this.owner = owner;
  }
}

/** Something computations read: a signal, or a memo's value. */
export class Source {
  observers: Computation[] = [];
}

/** A function run again when what it read changes. */
export class Computation extends Owner {
  fn: () => void;
  sources: Source[] = [];
  /** A user effect: runs after memos and render effects. */
  user: boolean;
  stale: boolean = false;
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
const pending: Computation[] = [];
const effects: Computation[] = [];

export function currentOwner(): Owner | null {
  return owner;
}

/** Notes that the running computation read `s`. */
export function track(s: Source): void {
  const l = listener;
  if (l === null || l.disposed) return;
  if (s.observers.indexOf(l) < 0) {
    s.observers.push(l);
    l.sources.push(s);
  }
}

function mark(c: Computation): void {
  if (c.stale || c.disposed) return;
  c.stale = true;
  if (c.user) effects.push(c);
  else pending.push(c);
}

/** Marks what read `s` stale and, outside a batch, runs it. */
export function notify(s: Source): void {
  const observers = s.observers.slice();
  for (const o of observers) mark(o);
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
    while (pending.length > 0 || effects.length > 0) {
      const c = pending.length > 0 ? pending.shift()! : effects.shift()!;
      if (c.stale && !c.disposed) run(c);
    }
  } finally {
    flushing = false;
  }
}

/** Unlinks `o`'s sources, disposes what it owns and runs its cleanups. */
function clean(o: Owner): void {
  if (o instanceof Computation) {
    for (const s of o.sources) {
      const i = s.observers.indexOf(o);
      if (i >= 0) s.observers.splice(i, 1);
    }
    o.sources = [];
  }
  const owned = o.owned;
  o.owned = [];
  for (const child of owned) dispose(child);
  const cleanups = o.cleanups;
  o.cleanups = [];
  for (const f of cleanups) f();
}

export function dispose(o: Owner): void {
  clean(o);
  o.disposed = true;
}

export function run(c: Computation): void {
  clean(c);
  c.stale = false;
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

/** Runs `fn` now and again when what it read changes. */
export function renderEffect(fn: () => void): void {
  const c = computation(fn, false);
  run(c);
}

/** Runs `fn` after the current update, and again when what it read changes. */
export function userEffect(fn: () => void): void {
  const c = computation(fn, true);
  c.stale = true;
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
  const c = computation((): void => {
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
  }, false);
  run(c);
  return (): T => {
    if (c.stale && !c.disposed) run(c);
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
