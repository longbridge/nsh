// `nsh:touch`: the core's events, delivered to the nodes' handlers, and the
// gesture responder (nsh-js's `touch.rs` and the web platform's
// `gesture.js`): views with a touch or responder handler listen to touches
// (`onTouch`), which arrive with the path of listening views from the target
// outwards. Touch handlers capture inwards and bubble outwards; the
// responder is negotiated with the `…ShouldSetResponder` handlers, which
// also get the gesture since the first finger went down. A view with
// `panActivation` is not asked: it becomes the responder when the platform
// activates its pan (`activated`).
import { clearJsResponder, deliversFiles, setDispatcher, setJsResponder, uncaught } from "native:nsh";
import { batch, caughtFor, guarded, untracked } from "nsh-reactive";
import { ViewNode, blobOf, enterEventOf, gone, handlerOf, inEventOf, isAncestor, nodeOf, typed } from "nsh:dom";
import type { CoalescedSample, GestureResponderEvent, Modifiers, PointerType, ResponderGestureState, TouchPoint } from "nsh:types";

const TOUCH_HANDLERS: Set<string> = new Set<string>([
  "onTouchStart",
  "onTouchMove",
  "onTouchEnd",
  "onTouchCancel",
  "onTouchStartCapture",
  "onTouchMoveCapture",
  "onTouchEndCapture",
  "onTouchCancelCapture",
  "onStartShouldSetResponder",
  "onMoveShouldSetResponder",
  "onStartShouldSetResponderCapture",
  "onMoveShouldSetResponderCapture",
  "onResponderGrant",
  "onResponderReject",
  "onResponderStart",
  "onResponderMove",
  "onResponderEnd",
  "onResponderRelease",
  "onResponderTerminate",
  "onResponderTerminationRequest",
]);

/** How many touch handlers each view has. */
const touchHandlers: Map<number, number> = new Map<number, number>();
/** The views waiting for their pan (`panActivation`). */
const panGated: Set<number> = new Set<number>();

/** Whether handler `name` is one of the touches or of the responder. */
export function isTouchHandler(name: string): boolean {
  return TOUCH_HANDLERS.has(name);
}

/** View `id` got (`on`) or lost a touch handler: whether it was the first or
 * the last one. */
export function touchHandlerChanged(id: number, on: boolean): boolean {
  const before = touchHandlerCount(id);
  const after = before + (on ? 1 : -1);
  if (after > 0) touchHandlers.set(id, after);
  else touchHandlers.delete(id);
  return before === 0 || after === 0;
}

/** Whether view `id` waits for its pan (`panActivation`). */
export function setPanGated(id: number, on: boolean): void {
  if (on) panGated.add(id);
  else panGated.delete(id);
}

/** View `id` was collected. */
export function forgetTouches(id: number): void {
  touchHandlers.delete(id);
  panGated.delete(id);
}

function touchHandlerCount(id: number): number {
  const n = touchHandlers.get(id);
  return n === undefined ? 0 : n;
}

/** A finger of the core's touch event (`payload.rs`). */
interface TouchPointJson {
  identifier: number;
  target: number;
  path: number[];
  pageX: number;
  pageY: number;
  locationX: number;
  locationY: number;
  changed: boolean;
  pointerType: PointerType;
  pressure: number;
  tiltX: number;
  tiltY: number;
  eraser: boolean;
  barrel: boolean;
  coalesced: CoalescedSample[];
  timestamp: number;
}

/** The core's touch event (`payload.rs`). */
interface TouchJson {
  phase: "start" | "move" | "end" | "cancel";
  timestamp: number;
  modifiers: Modifiers;
  activated?: number;
  points: TouchPointJson[];
}

function touchPoint(p: TouchPointJson): TouchPoint {
  return {
    identifier: p.identifier,
    target: p.target,
    pageX: p.pageX,
    pageY: p.pageY,
    locationX: p.locationX,
    locationY: p.locationY,
    timestamp: p.timestamp,
    pointerType: p.pointerType,
    pressure: p.pressure,
    tiltX: p.tiltX,
    tiltY: p.tiltY,
    eraser: p.eraser,
    barrel: p.barrel,
    coalesced: p.coalesced,
  };
}

/** What the touch and responder handlers get. */
class ResponderEvent implements GestureResponderEvent {
  identifier: number;
  target: number;
  pageX: number;
  pageY: number;
  locationX: number;
  locationY: number;
  timestamp: number;
  pointerType: PointerType;
  pressure: number;
  tiltX: number;
  tiltY: number;
  eraser: boolean;
  barrel: boolean;
  coalesced: CoalescedSample[];
  touches: TouchPoint[];
  changedTouches: TouchPoint[];
  modifiers: Modifiers;
  stopped: boolean = false;
  constructor(about: TouchPoint, touches: TouchPoint[], changed: TouchPoint[], modifiers: Modifiers) {
    this.identifier = about.identifier;
    this.target = about.target;
    this.pageX = about.pageX;
    this.pageY = about.pageY;
    this.locationX = about.locationX;
    this.locationY = about.locationY;
    this.timestamp = about.timestamp;
    this.pointerType = about.pointerType;
    this.pressure = about.pressure;
    this.tiltX = about.tiltX;
    this.tiltY = about.tiltY;
    this.eraser = about.eraser;
    this.barrel = about.barrel;
    this.coalesced = about.coalesced;
    this.touches = touches;
    this.changedTouches = changed;
    this.modifiers = modifiers;
  }
  get nativeEvent(): GestureResponderEvent {
    return this;
  }
  stopPropagation(): void {
    this.stopped = true;
  }
}

/** The gesture since the first finger went down (nsh-core's
 * `PanGesture`): the fingers' centroid, how far it moved and how fast. A
 * finger going down or up makes the centroid jump, which is no movement. */
class TouchGesture {
  moveX: number = 0;
  moveY: number = 0;
  x0: number = 0;
  y0: number = 0;
  dx: number = 0;
  dy: number = 0;
  vx: number = 0;
  vy: number = 0;
  numberActiveTouches: number = 0;
  // The centroid, time and fingers of the last update.
  lastX: number = 0;
  lastY: number = 0;
  lastT: number = 0;
  lastN: number = 0;

  begin(t: TouchJson): void {
    const c = centroid(t);
    this.moveX = c[0];
    this.moveY = c[1];
    this.x0 = c[0];
    this.y0 = c[1];
    this.dx = 0;
    this.dy = 0;
    this.vx = 0;
    this.vy = 0;
    this.numberActiveTouches = c[2];
    this.lastX = c[0];
    this.lastY = c[1];
    this.lastT = t.timestamp;
    this.lastN = c[2];
  }

  update(t: TouchJson): void {
    const c = centroid(t);
    const x = c[0];
    const y = c[1];
    const n = c[2];
    if (t.timestamp === this.lastT && n === this.lastN) return;
    this.numberActiveTouches = n;
    if (n === 0) {
      // The last finger lifted: the gesture ends where the fingers were.
      this.lastT = t.timestamp;
      this.lastN = 0;
      return;
    }
    if (n === this.lastN) {
      // Timestamps are milliseconds, velocities per second.
      const dt = Math.max(t.timestamp - this.lastT, 1) / 1000;
      this.dx += x - this.lastX;
      this.dy += y - this.lastY;
      this.vx = this.vx * 0.3 + ((x - this.lastX) / dt) * 0.7;
      this.vy = this.vy * 0.3 + ((y - this.lastY) / dt) * 0.7;
    }
    this.moveX = x;
    this.moveY = y;
    this.lastX = x;
    this.lastY = y;
    this.lastT = t.timestamp;
    this.lastN = n;
  }

  state(): ResponderGestureState {
    return {
      moveX: this.moveX,
      moveY: this.moveY,
      x0: this.x0,
      y0: this.y0,
      dx: this.dx,
      dy: this.dy,
      vx: this.vx,
      vy: this.vy,
      numberActiveTouches: this.numberActiveTouches,
    };
  }
}

/** The centroid of the fingers down during `t` (an end or a cancel lists
 * the lifted ones too) and their number. */
function centroid(t: TouchJson): [number, number, number] {
  const lifted = t.phase === "end" || t.phase === "cancel";
  let x = 0;
  let y = 0;
  let n = 0;
  for (const p of t.points) {
    if (lifted && p.changed) continue;
    x += p.pageX;
    y += p.pageY;
    n++;
  }
  const d = Math.max(n, 1);
  return [x / d, y / d, n];
}

/** The listening views of each finger down, innermost first. */
const touchPaths: Map<number, number[]> = new Map<number, number[]>();
let responder: number | null = null;
/** Grants so far: a responder and its grant tell one gesture's from the
 * next (a handler may re-enter the dispatch). */
let grants = 0;
const gesture: TouchGesture = new TouchGesture();
/** The last finger dispatched, for a terminate when the responder goes. */
let lastTouch: ResponderEvent | null = null;

/** The current responder's grant; -1: no responder. */
function currentGrant(): number {
  return responder === null ? -1 : grants;
}

/** A dispatch's responder: the grant it found, or the one it made. */
interface Ours {
  grant: number;
  /** Whether it is of a move. */
  moved: boolean;
}

/** Whether view `id` is `of` or around it (both with handlers). */
function isAncestorOf(id: number, of: number): boolean {
  const node = nodeOf(id);
  const inner = nodeOf(of);
  return node !== undefined && inner !== undefined && isAncestor(node, inner);
}

function touchHandler(id: number, name: string): any {
  const node = nodeOf(id);
  return node === undefined ? undefined : handlerOf(node, name);
}

function runTouch(id: number, name: string, e: ResponderEvent): any {
  const h: any = touchHandler(id, name);
  if (typeof h !== "function") return undefined;
  // As the view's event: it reads its window's color scheme.
  const before = enterEventOf(id);
  try {
    return h(e);
  } catch (error) {
    touchThrew(id, error);
    return undefined;
  } finally {
    enterEventOf(before);
  }
}

/** A touch handler of view `id` threw `error`: the error boundary around the
 * view shows it and the gesture goes on; without one it ends what the event
 * still had to do, as on QuickJS and the web. */
function touchThrew(id: number, error: Error): void {
  const node = nodeOf(id);
  if (!caughtFor(node === undefined ? null : node.owner, error)) throw error;
}

function release(): void {
  if (responder === null) return;
  responder = null;
  clearJsResponder();
}

/** Makes `id` the responder; `ours` gets its grant before any handler runs
 * (one may throw or re-enter). */
function grant(id: number, e: ResponderEvent, ours: Ours): void {
  responder = id;
  grants++;
  ours.grant = grants;
  const block = runTouch(id, "onResponderGrant", e) === true;
  // A nested dispatch may already have released or replaced this grant.
  // One as a finger goes down leaves the presses inside be.
  if (currentGrant() === ours.grant) setJsResponder(id, block, ours.moved);
}

/** View `wanting` wants the touches: it becomes the responder unless the
 * current one refuses to let go. */
function takeOver(wanting: number, e: ResponderEvent, ours: Ours): void {
  const r = responder;
  if (r !== null) {
    if (typeof touchHandler(r, "onResponderTerminationRequest") === "function") {
      if (runTouch(r, "onResponderTerminationRequest", e) === false) {
        runTouch(wanting, "onResponderReject", e);
        return;
      }
    }
    if (currentGrant() !== ours.grant) return;
    release();
    runTouch(r, "onResponderTerminate", e);
  }
  grant(wanting, e, ours);
}

/** Asks `path` whether a view wants to become the responder (`kind`:
 * `onStartShouldSetResponder` or `onMoveShouldSetResponder`), from the
 * views around both the target and the current responder, the responder
 * itself and views waiting for their pan left out. */
function negotiate(kind: string, path: number[], e: ResponderEvent, ours: Ours): void {
  const r = responder;
  let from = 0;
  if (r !== null) {
    while (from < path.length && !isAncestorOf(path[from], r)) from++;
    if (from < path.length && path[from] === r) from++;
  }
  const asked = path.slice(from);
  let gs: ResponderGestureState | null = null;
  const ask = (id: number, name: string): boolean => {
    if (panGated.has(id)) return false;
    const h: any = touchHandler(id, name);
    if (typeof h !== "function") return false;
    if (gs === null) gs = gesture.state();
    const before = enterEventOf(id);
    try {
      return h(e, gs) === true;
    } catch (error) {
      touchThrew(id, error);
      return false;
    } finally {
      enterEventOf(before);
    }
  };
  let wanting = -1;
  const capture = kind + "Capture";
  for (let i = asked.length - 1; i >= 0 && wanting < 0; i--) if (ask(asked[i], capture)) wanting = asked[i];
  for (let i = 0; i < asked.length && wanting < 0; i++) if (ask(asked[i], kind)) wanting = asked[i];
  if (wanting >= 0 && wanting !== r) takeOver(wanting, e, ours);
}

/** `name` on `path` (innermost first): capture outside in, then bubble. */
function twoPhase(path: number[], name: string, e: ResponderEvent): void {
  const capture = name + "Capture";
  for (let i = path.length - 1; i >= 0; i--) {
    if (e.stopped) return;
    runTouch(path[i], capture, e);
  }
  for (const id of path) {
    if (e.stopped) return;
    runTouch(id, name, e);
  }
}

/** Delivers a touch event to the handlers along its path. */
function dispatchTouch(t: TouchJson): void {
  const phase = t.phase;
  if (phase === "start") {
    for (const p of t.points) {
      if (p.changed) touchPaths.set(p.identifier, p.path.filter((id: number): boolean => touchHandlerCount(id) > 0));
    }
  }
  const lifted = phase === "end" || phase === "cancel";
  // The gesture starts with the first fingers: no other was down (two
  // landing together come in one event).
  if (phase === "start" && t.points.every((p: TouchPointJson): boolean => p.changed)) gesture.begin(t);
  else if (phase === "start" || phase === "move") gesture.update(t);
  const down: TouchPoint[] = [];
  const changed: TouchPoint[] = [];
  for (const p of t.points) {
    if (!lifted || !p.changed) down.push(touchPoint(p));
    if (p.changed) changed.push(touchPoint(p));
  }
  if (changed.length === 0) return;
  const about = changed[0];
  const known = touchPaths.get(about.identifier);
  const path: number[] = known === undefined ? [] : known;
  const e = new ResponderEvent(about, down, changed, t.modifiers);
  lastTouch = new ResponderEvent(about, [], [about], t.modifiers);
  // The last finger lifted or the touches were cancelled: the gesture ends,
  // and with it the responder (one finger of several lifting ends nothing).
  const terminal = phase === "cancel" || (phase === "end" && down.length === 0);
  const ours: Ours = { grant: currentGrant(), moved: phase === "move" };
  try {
    const raw = phase === "start" ? "onTouchStart" : phase === "move" ? "onTouchMove" : phase === "end" ? "onTouchEnd" : "onTouchCancel";
    twoPhase(path, raw, e);
    // A raw handler may have removed the responder: negotiating on the old
    // path would grant it again at once.
    if (currentGrant() === ours.grant) {
      e.stopped = false;
      // A pan the platform activated: its view takes the touches.
      const activated = t.activated;
      if (activated !== undefined && panGated.has(activated) && touchHandlerCount(activated) > 0 && responder !== activated) {
        takeOver(activated, e, ours);
      }
      if (phase === "start") negotiate("onStartShouldSetResponder", path, e, ours);
      else if (phase === "move") negotiate("onMoveShouldSetResponder", path, e, ours);
      const r = responder;
      if (r !== null) {
        if (phase === "cancel") {
          release();
          runTouch(r, "onResponderTerminate", e);
        } else {
          runTouch(r, phase === "start" ? "onResponderStart" : phase === "move" ? "onResponderMove" : "onResponderEnd", e);
          if (terminal && currentGrant() === ours.grant) {
            release();
            runTouch(r, "onResponderRelease", e);
          }
        }
      }
    }
  } catch (err) {
    // A handler threw before the gesture's responder was released: it is
    // released all the same, or it would keep the next gestures' touches
    // and native scroll views blocked (not one a re-entered dispatch
    // granted since: that gesture goes on).
    if (terminal && ours.grant !== -1 && currentGrant() === ours.grant) release();
    throw err;
  } finally {
    if (lifted) for (const p of changed) touchPaths.delete(p.identifier);
  }
}

/** Whether a gesture is followed (a responder, fingers down). */
export function touchesFollowed(): boolean {
  return responder !== null || touchPaths.size > 0;
}

/** The responder that left the tree, told by [`terminateRemoved`], and the
 * touch it is told of. */
let removed: { id: number; event: any } | null = null;

/** Node `subtree` leaves the tree: its views leave the fingers' paths, and
 * a responder in it is one no more: [`terminateRemoved`] tells it. */
export function touchRemoved(subtree: ViewNode): void {
  const within = (id: number): boolean => {
    const node = nodeOf(id);
    return node !== undefined && isAncestor(subtree, node);
  };
  const fingers: number[] = [];
  touchPaths.forEach((path: number[], finger: number): void => {
    fingers.push(finger);
  });
  for (const finger of fingers) {
    const path = touchPaths.get(finger);
    if (path !== undefined) touchPaths.set(finger, path.filter((id: number): boolean => !within(id)));
  }
  const r = responder;
  if (r === null || !within(r)) return;
  release();
  const e = lastTouch;
  if (e !== null) removed = { id: r, event: e };
}

/** Tells a responder that was removed so, once the change that removed it is
 * complete: its handler may read or change what the change was of. */
export function terminateRemoved(): void {
  const gone = removed;
  if (gone === null) return;
  removed = null;
  try {
    untracked((): void => runTouch(gone.id, "onResponderTerminate", gone.event));
  } catch (error) {
    // (The change is made: what made it goes on.)
    uncaught(error);
  }
}

/** Makes the files `event` tells of `File`s, over the bytes of `handles`
 * (one for each file it brings whole, in their order). */
function bringFiles(event: any, handles: number[]): void {
  if (event === undefined || handles.length === 0) return;
  let next = 0;
  const file = (f: any): any => blobOf(handles[next++], f.size, f.type, f.name, f.lastModified);
  const files: any[] = event.files;
  for (let i = 0; i < files.length; i++) {
    const f: any = files[i];
    // (A dropped one's `file`, null when it was too large to read.)
    if (f.status === undefined) files[i] = file(f);
    else if (f.file !== null) f.file = file(f.file);
  }
}

/** Whether event `name` is told of a node that left the tree for good: a
 * closed dialog, a page that slides out. */
function outlives(name: string): boolean {
  return name === "onDismiss" || name === "onTransitionStart" || name === "onTransitionEnd";
}

/** The core's events, delivered to the node's handler (`onPress`). */
setDispatcher((id: number, name: string, payload: string): void => {
  if (name === "onTouch") {
    const touch: TouchJson = JSON.parse(payload);
    batch((): void => {
      untracked((): void => {
        dispatchTouch(touch);
      });
    });
    return;
  }
  // (Before its handler, whose writes answer this edit, and without one: any
  // write after the edit counts.)
  if (name === "onChange" || name === "$typed") typed(id);
  const node = nodeOf(id);
  if (node === undefined) return;
  const handler = handlerOf(node, name);
  if (typeof handler !== "function") return;
  const owner = node.owner;
  if (owner !== null && owner.disposed && gone(node) && !outlives(name)) return;
  // An empty payload is `undefined` (a press's default event comes encoded).
  const event: any = payload === "" ? undefined : JSON.parse(payload);
  if (name === "onPaste" || name === "onFileDrop") bringFiles(event, deliversFiles());
  guarded(owner, (): void => {
    inEventOf(id, (): void => handler(event));
  });
});
