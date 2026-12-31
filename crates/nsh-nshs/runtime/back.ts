// `nsh:back`: `BackHandler.on` of `nsh/mobile` (nsh-js's hand-written part
// over the registry's module): the back button's and the back gesture's
// listeners, on the root's `onBackPress` / `onBackProgress`.
import { rootBack } from "native:nsh";
import { currentOwner, onCleanup } from "nsh-reactive";
import { setRootHandler } from "nsh:rt";

/** The back button's listeners. */
export interface BackListeners {
  /** Listens to the back button's `press`: `listener` returns true when it
   * handled the press; the most recently added listener runs first. Without
   * one that handles it, the platform goes back (a stack pops, or the app
   * leaves). The returned function stops listening; a listener added while
   * a component renders stops with the component. */
  on(event: "press", listener: () => boolean | void): () => void;
  /** Follows the system's back gesture (predictive back), the most
   * recently added listener first. */
  on(event: "progress", listener: (event: BackProgressEvent) => void): () => void;
}

/** A step of the system's back gesture (`BackHandler.on("progress", ..)`). */
export interface BackProgressEvent {
  phase: "start" | "move" | "end" | "cancel";
  progress: number;
  edge?: "left" | "right";
}

class Listener<F> {
  id: number;
  f: F;
  constructor(id: number, f: F) {
    this.id = id;
    this.f = f;
  }
}

let presses: Listener<() => boolean | void>[] = [];
let steps: Listener<(event: BackProgressEvent) => void>[] = [];
let lastId = 0;

function onBackPress(): void {
  for (let i = presses.length - 1; i >= 0; i--) {
    if (presses[i].f() === true) return;
  }
  rootBack();
}

function onBackProgress(event: BackProgressEvent): void {
  for (let i = steps.length - 1; i >= 0; i--) steps[i].f(event);
}

export function backOn(event: "press", listener: () => boolean | void): () => void;
export function backOn(event: "progress", listener: (event: BackProgressEvent) => void): () => void;
export function backOn(event: string, listener: any): () => void {
  if (event !== "press" && event !== "progress") {
    throw new TypeError('BackHandler.on: the event is "press" or "progress"');
  }
  if (typeof listener !== "function") throw new TypeError("BackHandler.on: a function");
  lastId++;
  const id = lastId;
  if (event === "press") {
    presses.push(new Listener<() => boolean | void>(id, listener));
    if (presses.length === 1) setRootHandler("onBackPress", onBackPress);
  } else {
    steps.push(new Listener<(event: BackProgressEvent) => void>(id, listener));
    if (steps.length === 1) setRootHandler("onBackProgress", onBackProgress);
  }
  const remove = (): void => {
    if (event === "press") {
      const before = presses.length;
      presses = presses.filter((l: Listener<() => boolean | void>): boolean => l.id !== id);
      if (before > 0 && presses.length === 0) setRootHandler("onBackPress", undefined);
    } else {
      const before = steps.length;
      steps = steps.filter((l: Listener<(event: BackProgressEvent) => void>): boolean => l.id !== id);
      if (before > 0 && steps.length === 0) setRootHandler("onBackProgress", undefined);
    }
  };
  if (currentOwner() !== null) onCleanup(remove);
  return remove;
}
