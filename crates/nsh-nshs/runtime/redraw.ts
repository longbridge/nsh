// `nsh:redraw`: what a render function draws for its next value shows in the
// views it drew before, when they are the same but for their props and texts:
// a table's cells keep their views while it scrolls.
//
// The function runs as ever and makes its nodes. The host compares what makes
// them with what made those before (`src/redraw.rs`), and when they are alike
// changes the ones on screen instead of making others. The nodes just made,
// which the function's effects know, then take the ids of those on screen,
// and the ones before get the ids no view has: the app may have kept one, and
// showing it again makes it (`restored` of `nsh:dom`).
//
// Only views and texts that hold no state are used again: no handler, `ref`,
// transition or animated value, nor one whose props or children changed since
// it was drawn, which is not what the host compares with.
import { draw } from "native:nsh";
import { Computation, computationsMade, currentOwner } from "nsh-reactive";
import type { Owner } from "nsh-reactive";
import { Shown, ViewNode, link, nextNode, refsGiven, unlink } from "nsh:dom";
import { touchesFollowed } from "nsh:touch";

/** What `draw` of the host did: the nodes cannot be used again. */
const HELD = 0;
/** They are made, and can be used. */
const MADE = 1;
/** The nodes before show them. */
const REUSED = 2;

/** How often a function may draw what cannot be used again, or nothing like
 * what it drew before, until it is no longer compared: most that do always
 * do, and pay for it only then. */
const CHANCES = 8;
/** How many of them nodes that cannot be used take. */
const HELD_TAKES = 4;

/** Whether what `place` shows may be used again, by a look at its root: most
 * of what may not (a text alone, which changes in place as it is, what the
 * user presses) pays for no more. */
export function mayRedraw(place: Shown): boolean {
  if (place.nodes.length !== 1) return false;
  const root = place.nodes[0];
  return (root.tag === "view" || root.tag === "text") && root.handlers === null && root.kept === null;
}

/** What a component's render function gets: the function, the value, and
 * whether the value (an array) is its arguments. (No interface, whose fields
 * are looked up each time.) */
export class RenderCall {
  f: any;
  value: any;
  spread: boolean;
  constructor(f: any, value: any, spread: boolean) {
    this.f = f;
    this.value = value;
    this.spread = spread;
  }
}

export function rendered(call: RenderCall): any {
  const f = call.f;
  const value = call.value;
  return call.spread ? f(value[0], value[1]) : f(value);
}

/** What a render function drew in `place`. */
export class Redraw {
  private place: Shown;
  /** What the next value may show in, if anything, and the first id of its
   * nodes. */
  private root: ViewNode | null = null;
  private base: number = 0;
  /** Something in it followed a signal that changed. */
  changed: boolean = false;
  private chances: number = CHANCES;
  constructor(place: Shown) {
    this.place = place;
  }

  /** What `call` gives, in the views of the one before if they do. */
  draw(call: RenderCall): any {
    const before = this.root;
    this.root = null;
    // (A touch on the views before ends when they go.)
    if (this.chances <= 0 || touchesFollowed()) return rendered(call);
    const first = nextNode();
    const refs = refsGiven();
    const computations = computationsMade();
    const root: any = rendered(call);
    if (!(root instanceof ViewNode) || root.id < first || refs !== refsGiven() || !isPlain(root)) {
      this.chances -= HELD_TAKES;
      return root;
    }
    // (All that may run again goes with the nodes: what this runs under made
    // nothing else.)
    const made = computationsMade() - computations;
    const owner = currentOwner();
    follow = false;
    if (made !== 0 && (owner === null || owned(owner) !== made)) {
      this.chances -= HELD_TAKES;
      return root;
    }
    const old = before !== null && this.shows(before) && isAlike(root, before, before.id - root.id) ? before : null;
    const done = draw(first, root.id, old === null ? 0 : old.id, this.base);
    if (done === HELD) {
      this.chances -= HELD_TAKES;
      return root;
    }
    if (done === REUSED && old !== null) {
      this.chances = CHANCES;
      const next = old.next;
      unlink(old);
      link(this.place.parent, root, next);
      exchange(root, old);
      this.place.nodes = [root];
    } else if (done === MADE) {
      this.chances--;
      this.base = first;
    } else {
      // (Another time: this update is animated.)
      return root;
    }
    this.root = root;
    this.changed = false;
    if (follow && owner !== null) watch(owner, this);
    return root;
  }

  /** Whether `before` is in its place as it was drawn. */
  private shows(before: ViewNode): boolean {
    const nodes = this.place.nodes;
    return !this.changed && nodes.length === 1 && nodes[0] === before && before.parent === this.place.parent;
  }
}

/** Whether [`owned`] found one that may run again. */
let follow = false;

/** Whether `c` runs again once what it read changes, and may change nodes: a
 * user effect has none of its own. */
function follows(c: Computation): boolean {
  return c.sources !== null && !c.user;
}

/** How many computations go with `o`. (It may own the owner of its views too,
 * which is none: `madeHere` of `nsh-reactive`.) */
function owned(o: Owner): number {
  const list = o.owned;
  if (list === null) return 0;
  let n = 0;
  for (const c of list) {
    if (c instanceof Computation) {
      n++;
      if (follows(c)) follow = true;
    }
    if (c.owned !== null) n += owned(c);
  }
  return n;
}

/** Tells `redraw` once one of the computations going with `o` runs again. */
function watch(o: Owner, redraw: Redraw): void {
  const list = o.owned;
  if (list === null) return;
  for (const c of list) {
    if (c instanceof Computation && follows(c)) {
      const fn = c.fn;
      c.fn = (): void => {
        redraw.changed = true;
        fn();
      };
    }
    if (c.owned !== null) watch(c, redraw);
  }
}

/** Whether neither `node` nor what is in it has handlers or animated values,
 * nor does Rust have them by their ids. */
function isPlain(node: ViewNode): boolean {
  if (node.kept !== null || node.handlers !== null) return false;
  for (let c = node.first; c !== null; c = c.next) if (!isPlain(c)) return false;
  return true;
}

/** Whether `old` has what `node` has: each node in the same place, and its id
 * `by` from the other's (none came, went or moved since it was made). */
function isAlike(node: ViewNode, old: ViewNode, by: number): boolean {
  if (node.id + by !== old.id || node.tag !== old.tag || old.kept !== null) return false;
  let b = old.first;
  for (let a = node.first; a !== null; a = a.next) {
    if (b === null || !isAlike(a, b, by)) return false;
    b = b.next;
  }
  return b === null;
}

/** `node` and what is in it are the nodes `old` was to the core; the core
 * does not have `old` from now on. */
function exchange(node: ViewNode, old: ViewNode): void {
  const { id, held } = node;
  node.id = old.id;
  node.held = old.held;
  old.id = -id;
  old.held = held;
  let b = old.first;
  for (let a = node.first; a !== null && b !== null; a = a.next) {
    exchange(a, b);
    b = b.next;
  }
}
