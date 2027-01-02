// The reactive graph of nsh's runtime on nshs: signals, memos and
// effects with owners, in the manner of Solid (and of nsh-js's graph,
// `nsh_core::reactive`). Writes mark the computations that read the
// written value stale, and what reads those (through memos) pending: a
// pending computation runs only if a memo it reads changed. Memos and render
// effects run before user effects, an owner before what it made, and a memo
// before what reads it, in whatever order they were queued.
//
// That a computation reads a source is one object, in a list of each: so
// unlinking needs no search (a signal may have thousands of readers), and a
// signal or an effect, of which an app has very many with a link or two,
// allocates nothing else. A computation that runs again
// keeps its links as long as it reads the same sources in the same order,
// as most do; those from the first other one on are made anew.

export type Cleanup = () => void;

/** Up to date. */
export const CLEAN = 0;
/** A memo whose last run threw: nothing it read changed since, but reading it
 * runs it again ([`current`]). */
const FAILED = 1;
/** A memo it reads, itself or through others, may change. */
const PENDING = 2;
/** [`PENDING`], and its last run threw: `FAILED + PENDING`. */
const FAILED_PENDING = 3;
/** What it read changed: it runs again. */
const STALE = 4;

/** [`Computation.reads`] of a computation that does not run. */
const ALL = 0x7fffffff;

/** What owns computations and cleanups, and holds context values. */
export class Owner {
  owner: Owner | null;
  /** (Most own nothing and have nothing to clean up: `null` then.) */
  owned: Owner[] | null = null;
  cleanups: Cleanup[] | null = null;
  context: Map<object, unknown> | null = null;
  disposed: boolean = false;
  /** `CLEAN` to `STALE` (computations only). */
  state: number = CLEAN;
  constructor(owner: Owner | null) {
    this.owner = owner;
  }
}

/** Something computations read: a signal, or a memo's value. */
export class Source {
  /** What reads it, in the order it began to. */
  observers: Link | null = null;
  lastObserver: Link | null = null;
  /** The computation that sets it (a memo's). */
  from: Computation | null = null;
  /** Whether it has no value yet. */
  empty(): boolean {
    return false;
  }
}

/** That `target` read `source` when it last ran. */
export class Link {
  source: Source;
  target: Computation;
  /** How many sources `target` read before. */
  slot: number;
  /** The one it read next. */
  nextSource: Link | null = null;
  previousObserver: Link | null;
  nextObserver: Link | null = null;
  constructor(source: Source, target: Computation, slot: number) {
    this.source = source;
    this.target = target;
    this.slot = slot;
    const last = source.lastObserver;
    this.previousObserver = last;
    if (last === null) source.observers = this;
    else last.nextObserver = this;
    source.lastObserver = this;
  }
}

/** A function run again when what it read changes. */
export class Computation extends Owner {
  fn: () => void;
  /** What it read, in order. */
  sources: Link | null = null;
  /** While it runs, the link of what it read last. */
  lastRead: Link | null = null;
  /** While it runs, how many of its sources it has read: the links after
   * them are of the run before, and a write to those does not concern it. */
  reads: number = ALL;
  /** What it sets (a memo's value). */
  output: Source | null = null;
  /** A user effect: runs after memos and render effects. */
  user: boolean;
  /** It reads for several props at once: a write of what it read cannot be
   * told to be for one of them ([`edited`]). */
  shared: boolean = false;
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
  empty(): boolean {
    return this.value === undefined;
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
  const last = l.lastRead;
  // Reading the same source again and again makes one link.
  if (last !== null && last.source === s) return;
  let link = last === null ? l.sources : last.nextSource;
  if (link === null || link.source !== s) {
    if (link !== null) unlink(l, last);
    link = new Link(s, l, l.reads);
    if (last === null) l.sources = link;
    else last.nextSource = link;
  }
  l.lastRead = link;
  l.reads = link.slot + 1;
}

function queue(c: Computation): void {
  if (c.user) effects.push(c);
  else pending.push(c);
}

/** Marks what reads `s`, itself or through memos, pending. */
function markDownstream(s: Source): void {
  for (let link = s.observers; link !== null; link = link.nextObserver) {
    const o = link.target;
    if (o.state > FAILED || o.disposed || link.slot >= o.reads) continue;
    o.state += PENDING;
    queue(o);
    const out = o.output;
    if (out !== null) markDownstream(out);
  }
}

/** Marks what read `s` stale and, outside a batch, runs it. */
export function notify(s: Source): void {
  // (Marking only queues: the list does not change here.)
  for (let link = s.observers; link !== null; link = link.nextObserver) {
    const o = link.target;
    if (o.disposed || link.slot >= o.reads) continue;
    const clean = o.state <= FAILED;
    o.state = STALE;
    if (clean) {
      queue(o);
      const out = o.output;
      if (out !== null) markDownstream(out);
    }
  }
  // (It would do nothing for a write in a batch, as in an event, or a run.)
  if (batchDepth > 0 || running > 0) return;
  settleRound();
}

export function write<T>(cell: Cell<T>, value: T): void {
  if (edits !== null) noteWritten(cell, edits);
  if (!cell.changes(value)) {
    if (edits !== null) settleRound();
    return;
  }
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
  const state = c.state;
  if (state <= FAILED || c.disposed) return;
  if (state !== STALE) {
    const rest = state - PENDING;
    c.state = rest;
    // (A memo that changes marks `c` stale; one may also dispose it.)
    for (let link = c.sources; link !== null && c.state === rest; link = link.nextSource) {
      const from = link.source.from;
      if (from !== null && from.state > FAILED) update(from);
    }
    if (c.state !== STALE || c.disposed) return;
  }
  run(c);
}

/** Brings `c`, which is not `CLEAN`, up to date for the app reading its value:
 * one whose last run threw runs again, as what it threw for may be something
 * the graph does not know of. */
export function current(c: Computation): void {
  const state = c.state;
  if ((state !== FAILED && state !== FAILED_PENDING) || c.disposed) {
    settle(c);
    return;
  }
  // (In a batch: what its cleanups write may have others read it.)
  batch((): void => run(c));
}

/** Removes `c` from the observers of what it read after `last` (`null`: of
 * all). */
function unlink(c: Computation, last: Link | null): void {
  let link: Link | null;
  if (last === null) {
    link = c.sources;
    c.sources = null;
  } else {
    link = last.nextSource;
    last.nextSource = null;
  }
  while (link !== null) {
    const { source, previousObserver, nextObserver, nextSource } = link;
    if (previousObserver === null) source.observers = nextObserver;
    else previousObserver.nextObserver = nextObserver;
    if (nextObserver === null) source.lastObserver = previousObserver;
    else nextObserver.previousObserver = previousObserver;
    // (What goes through its sources now ends here.)
    link.nextSource = null;
    link = nextSource;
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
    for (let i = owned.length - 1; i >= 0; i--) dispose(owned[i]);
  }
  const cleanups = o.cleanups;
  if (cleanups !== null) {
    o.cleanups = null;
    // (Untracked: what disposes `o` may be a run that tracks.)
    const outer = listener;
    listener = null;
    for (let i = cleanups.length - 1; i >= 0; i--) {
      try {
        cleanups[i]();
      } catch (e) {
        if (uncaught === null) uncaught = e;
      }
    }
    listener = outer;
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
  // (What made the views has the boundary: a handler may throw after it
  // removed its own view, and a view may be held longer than the boundary.)
  if (from instanceof Views) from = from.owner;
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

/** What the current owner ran threw `error`, and it goes on without: what
 * that made goes, and `error` where a computation's own would. */
export function failed(error: Error): void {
  const c = owner;
  // (Before what its cleanups throw.)
  if (!caughtFor(c, error) && uncaught === null) uncaught = error;
  if (c !== null) clean(c);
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
  if (edits !== null) rewrite(edits);
  // (Or the last views made would be kept until others are.)
  if (lastViews) {
    lastViews = false;
    made = null;
    held = null;
  }
  const e = uncaught;
  if (e !== null) {
    uncaught = null;
    throw e;
  }
}

// ----- edits -----

/** The user typed over the text an input is given by `text`. */
class Edit {
  text: Computation;
  /** Gives the input its text again. */
  send: () => void;
  /** What `text` reads was written since. */
  written: boolean = false;
  constructor(text: Computation, send: () => void) {
    this.text = text;
    this.send = send;
  }
}

/** The edits no write answered yet, `null` for none (nearly always: every
 * write asks). A write that leaves a value as it was runs nothing again, so
 * the graph alone would never tell an input to go back to the text the app
 * gives it. */
let edits: Edit[] | null = null;

function keepEdits(list: Edit[]): void {
  edits = list.length > 0 ? list : null;
}

/** The user typed over the text effect `text` gives: once something it reads,
 * itself or through memos, is written, whatever is written, `send` gives the
 * text again, unless `text` gave another one meanwhile ([`answered`]). An edit
 * nothing is written for stays as it is: the app may take it later. */
export function edited(text: Computation, send: () => void): void {
  // (What was written before this edit was written without it.)
  const before = edits;
  const list = before === null ? [] : before.filter((e: Edit): boolean => e.text !== text && !e.text.disposed);
  if (!text.disposed && text.sources !== null) list.push(new Edit(text, send));
  keepEdits(list);
}

/** Effect `text` gave its input another text, which replaced what the user
 * typed. */
export function answered(text: Computation): void {
  if (edits !== null) keepEdits(edits.filter((e: Edit): boolean => e.text !== text));
}

/** Text effect `text` gives an input its text in place of `old`, which went
 * with the run that made it. An edit over the old one's text is over the new
 * one's when that is the `same`; another text replaced what the user typed. */
export function rebound(old: Computation, text: Computation, send: () => void, same: boolean): void {
  if (edits === null) return;
  keepEdits(edits.filter((e: Edit): boolean => {
    if (e.text !== old) return true;
    e.text = text;
    e.send = send;
    return same && (e.written || text.sources !== null);
  }));
}

function noteWritten(s: Source, list: Edit[]): void {
  for (const e of list) if (!e.written && readsOf(e.text, s, new Set<Computation>())) e.written = true;
}

/** Whether `c` read `s`, itself or through the memos in what it read, but for
 * those reading for several props. */
function readsOf(c: Computation, s: Source, seen: Set<Computation>): boolean {
  if (c.shared || seen.has(c)) return false;
  seen.add(c);
  for (let link = c.sources; link !== null; link = link.nextSource) {
    if (link.source === s) return true;
    const from = link.source.from;
    if (from !== null && readsOf(from, s, seen)) return true;
  }
  return false;
}

/** Gives the texts again whose effects had nothing to give, what they read
 * being what it was. */
function rewrite(list: Edit[]): void {
  const written = list.filter((e: Edit): boolean => e.written);
  if (written.length === 0) return;
  keepEdits(list.filter((e: Edit): boolean => !e.written));
  for (const e of written) {
    if (e.text.disposed) continue;
    try {
      e.send();
    } catch (error) {
      if (!caughtFor(e.text, error) && uncaught === null) uncaught = error;
    }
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
  if (o instanceof Computation) {
    unlink(o, null);
    o.lastRead = null;
  }
  clean(o);
  o.disposed = true;
}

/** Memo `c` threw: what it made goes now, and reading it runs it again. */
function memoFailed(c: Computation, out: Source): void {
  const owned = c.owned;
  if (owned !== null) {
    c.owned = null;
    for (let i = owned.length - 1; i >= 0; i--) dispose(owned[i]);
  }
  // (A write in the run may have marked it meanwhile.)
  if (c.state === CLEAN || c.state === PENDING) c.state += FAILED;
  if (out.empty()) tellsNext(c, out);
}

/** `c` threw before it had a value: what read `out` meanwhile is told of the
 * first one, which a first run does not do. */
function tellsNext(c: Computation, out: Source): void {
  const fn = c.fn;
  c.fn = (): void => {
    c.fn = fn;
    fn();
    notify(out);
  };
}

export function run(c: Computation): void {
  // (It may run inside its own run: a memo that reads itself.)
  const nested = c.reads !== ALL;
  c.reads = 0;
  c.lastRead = null;
  if (c.owned !== null || c.cleanups !== null) clean(c);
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
    const out = c.output;
    if (out !== null) memoFailed(c, out);
  } finally {
    const last = c.lastRead;
    if ((last === null ? c.sources : last.nextSource) !== null) unlink(c, last);
    if (!nested) {
      c.reads = ALL;
      c.lastRead = null;
    }
    running--;
    listener = prevListener;
    owner = prevOwner;
  }
}

let computations = 0;

/** How many computations were made so far. */
export function computationsMade(): number {
  return computations;
}

/** The owner of views alone, for how long they are the app's ([`madeHere`],
 * [`heldUnder`]). */
class Views extends Owner {}

/** What [`madeHere`] gave last. */
let made: Views | null = null;
/** What [`heldUnder`] gave last. */
let held: Views | null = null;
/** Whether there is one of the two. */
let lastViews = false;

/** The owner of a view a `ref` was given that has no handlers: nothing
 * disposes it, and nothing it owns throws. */
export const given: Owner = new Views(null);

/** An owner the current one owns, of what this run of it makes: disposed when
 * that runs again or is, as `disposed` of the current one is not. */
export function madeHere(): Owner | null {
  if (owner === null) return null;
  if (made !== null && made.owner === owner && !made.disposed) return made;
  // (Only a computation runs again: what another owner made is gone with it.)
  if (!(owner instanceof Computation)) return owner;
  lastViews = true;
  made = new Views(owner);
  if (owner.owned === null) owner.owned = [made];
  else owner.owned.push(made);
  return made;
}

/** An owner that nothing disposes, of views the app may hold after what made
 * them is gone. It is under `from`, the one they have, so that what they throw
 * goes to the same boundary; under the current one when they have none. */
export function heldUnder(from: Owner | null): Owner {
  const over = from === null ? owner : from instanceof Views ? from.owner : from;
  if (held === null || held.owner !== over) {
    lastViews = true;
    held = new Views(over);
  }
  return held;
}

/** A computation owned by the current owner. */
export function computation(fn: () => void, user: boolean): Computation {
  const c = new Computation(owner, fn, user);
  computations++;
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

/** Runs `fn` now and again when what it read changes, what it throws being
 * the caller's to follow: its computation. */
export function textEffect(fn: () => void): Computation {
  const c = computation(fn, false);
  runNew(c);
  return c;
}

/** The computation running reads for several props at once from now on. */
export function sharesReads(): void {
  if (listener !== null) listener.shared = true;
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

/** Gives `value` to a `ref`, a signal or a function, untracked. (Without a
 * function made for it.) */
export function give(target: any, value: any): void {
  const prev = listener;
  listener = null;
  try {
    if (typeof target.set === "function" && typeof target.update === "function") target.set(value);
    else target(value);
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
  /** The module running now made something others may follow, which `park`
   * stops unless something does (whether it did): once a new version of the
   * module ran. */
  made(park: () => boolean): void;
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

/** `c`, just made, sets `outs`: made by a module's top-level code, it goes on
 * once a new version of the module ran only while something follows them (a
 * component whose code did not change, a signal kept with its value). What
 * reads one later has it run again ([`settle`]); `parked` is told. */
export function parkable(c: Computation, outs: Source[], parked?: () => void): void {
  if (hot === null || owner !== null || !hot.running()) return;
  hot.made((): boolean => {
    for (const out of outs) if (out.observers !== null) return false;
    clean(c);
    unlink(c, null);
    c.state = STALE;
    parked?.();
    return true;
  });
}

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
