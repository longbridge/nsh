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
import { Computation, collect, currentOwner } from "nsh-reactive";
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
 * whether the value (an array) is its arguments. */
export interface RenderCall {
  f: any;
  value: any;
  spread: boolean;
}

export function rendered({ f, value, spread }: RenderCall): any {
  return spread ? f(value[0], value[1]) : f(value);
}

/** The nodes drawn for a value. */
class Drawn {
  root: ViewNode;
  /** Something in them followed a signal that changed. */
  changed: boolean = false;
  constructor(root: ViewNode) {
    this.root = root;
  }
}

/** What a render function drew in `place`. */
export class Redraw {
  private place: Shown;
  /** What the next value may show in. */
  private drawn: Drawn | null = null;
  private chances: number = CHANCES;
  constructor(place: Shown) {
    this.place = place;
  }

  /** What `call` gives, in the views of the one before if they do. */
  draw(call: RenderCall): any {
    const before = this.drawn;
    this.drawn = null;
    // (A touch on the views before ends when they go.)
    if (this.chances <= 0 || touchesFollowed()) return rendered(call);
    const first = nextNode();
    const refs = refsGiven();
    const made: Computation[] = [];
    const outer = collect(made);
    let root: any;
    try {
      root = rendered(call);
    } finally {
      collect(outer);
    }
    if (!(root instanceof ViewNode) || root.id < first || refs !== refsGiven() || !isOwn(made, currentOwner()) || !isPlain(root)) {
      this.chances -= HELD_TAKES;
      return root;
    }
    const old = before !== null && this.shows(before) && isAlike(root, before.root, before.root.id - root.id) ? before.root : null;
    const done = draw(first, root.id, old === null ? 0 : old.id);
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
    } else {
      // (Another time: this update is animated.)
      return root;
    }
    const drawn = new Drawn(root);
    watch(made, drawn);
    this.drawn = drawn;
    return root;
  }

  /** Whether `before` is in its place as it was drawn. */
  private shows(before: Drawn): boolean {
    const nodes = this.place.nodes;
    return !before.changed && nodes.length === 1 && nodes[0] === before.root && before.root.parent === this.place.parent;
  }
}

/** Whether `c` may change the nodes: it runs again once what it read does.
 * (A user effect has no nodes of its own.) */
function follows(c: Computation): boolean {
  return c.sources !== null && !c.user;
}

/** Whether all of `made` that may run again go with `owner`. */
function isOwn(made: Computation[], owner: Owner | null): boolean {
  for (const c of made) {
    if (!follows(c)) continue;
    let o: Owner | null = c.owner;
    while (o !== null && o !== owner) o = o.owner;
    if (o === null) return false;
  }
  return true;
}

/** Tells `drawn` once one of `made` runs again. */
function watch(made: Computation[], drawn: Drawn): void {
  for (const c of made) {
    if (!follows(c)) continue;
    const fn = c.fn;
    c.fn = (): void => {
      drawn.changed = true;
      fn();
    };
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
