// `nsh:rt`: the renderer compiled JSX calls, on ts-lite. Host elements are
// nodes the core is told of through `native:nsh` (ops); dynamic children
// and props are render effects of the reactive graph (`nsh-reactive`).
import {
  create,
  createText,
  setText,
  insertNode,
  removeNode,
  setProp,
  listen,
  setDispatcher,
  setFrames,
  addFont,
  setJsResponder,
  clearJsResponder,
  measureNode,
  setForget,
  Held,
} from "native:nsh";
import {
  Cell,
  batch,
  dispose,
  memo,
  onCleanup,
  renderEffect,
  root,
  track,
  untracked,
  write,
  Owner,
} from "nsh-reactive";
import type {
  Bounds,
  CoalescedSample,
  GestureResponderEvent,
  InputRef,
  JSX,
  ListRef,
  Modifiers,
  NativeComponentRef,
  Point,
  PointerType,
  ResponderGestureState,
  RevealOptions,
  ScrollRef,
  TouchPoint,
  VideoRef,
  WebViewRef,
} from "nsh:types";
import { installWeb } from "nsh:web";
// The declarations' types (that module imports `nsh:impl`, which imports this
// one: types only).
import type { ListProps, ListSlot, ReadonlyListSource } from "nsh:decl.d.ts";

/** The calls waiting for the core's answers, by number (settled by
 * `runtime/components.ts`'s reply listener). */
export const replies: Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }> = new Map<
  number,
  { resolve: (v: any) => void; reject: (e: Error) => void }
>();

/** A promise of the core's answer to call `call`. */
export function awaitReply<R>(call: number): Promise<R> {
  return new Promise<R>((resolve: (v: R) => void, reject: (e: Error) => void): void => {
    replies.set(call, { resolve: (v: any): void => resolve(v), reject });
  });
}

const warned: Set<string> = new Set<string>();

function notYet(name: string): void {
  if (warned.has(name)) return;
  warned.add(name);
  console.warn(`${name} is not supported on ts-lite yet`);
}

/** A host element (or text) the core knows by its id: what `ref` gets
 * (`ViewRef` and the refs of the elements; their methods are not
 * implemented yet). */
export class ViewNode implements InputRef, ScrollRef, ListRef, NativeComponentRef, WebViewRef, VideoRef {
  id: number;
  tag: string;
  /** Tells the core to free its node when this one is collected. */
  held: Held | null;
  // The tree: a node lives as long as the one it is in, or whoever holds it.
  parent: ViewNode | null = null;
  first: ViewNode | null = null;
  last: ViewNode | null = null;
  next: ViewNode | null = null;
  previous: ViewNode | null = null;
  /** Its event handlers, by name. */
  handlers: Map<string, any> | null = null;
  constructor(id: number, tag: string, held: Held | null) {
    this.id = id;
    this.tag = tag;
    this.held = held;
  }
  /** What Rust reads a view by, where one is passed as a value
   * (`<Scrollbar scroll={ref} />`; `JsonHost::node`). */
  toJSON(): { id: number; tag: string } {
    return { id: this.id, tag: this.tag };
  }
  focus(): void {
    notYet("focus()");
  }
  command(name: string, args?: unknown): void {
    notYet("command()");
  }
  blur(): void {
    notYet("blur()");
  }
  commitComposition(): void {
    notYet("commitComposition()");
  }
  clearSelection(): void {
    notYet("clearSelection()");
  }
  selectAll(): void {
    notYet("selectAll()");
  }
  measure(): Promise<{ bounds: Bounds; pagePosition: Point } | null> {
    // (Answered as module functions' calls are: `runtime/components.ts`.)
    return awaitReply<{ bounds: Bounds; pagePosition: Point } | null>(measureNode(this.id));
  }
  reveal(options?: RevealOptions): void {
    notYet("reveal()");
  }
  animateLayout(transition?: any): void {
    notYet("animateLayout()");
  }
  setSelection(start: number, end?: number): void {
    notYet("setSelection()");
  }
  insertText(text: string): void {
    notYet("insertText()");
  }
  scrollTo(options: { x?: number; y?: number; animated?: boolean }): void {
    notYet("scrollTo()");
  }
  zoomTo(options: { scale: number; x?: number; y?: number; animated?: boolean }): void {
    notYet("zoomTo()");
  }
  scrollToEnd(options?: { animated?: boolean }): void {
    notYet("scrollToEnd()");
  }
  scrollToOffset(options: { offset: number; animated?: boolean }): void {
    notYet("scrollToOffset()");
  }
  scrollToIndex(options: {
    index: number;
    animated?: boolean;
    viewPosition?: number;
    viewOffset?: number;
  }): void {
    notYet("scrollToIndex()");
  }
  measureScrollPosition(): Promise<{ index: number; offset: number } | null> {
    notYet("measureScrollPosition()");
    return Promise.resolve(null);
  }
  // `WebViewRef` and `VideoRef` (stubs, as the other refs' methods).
  reload(): void {
    notYet("reload()");
  }
  goBack(): void {
    notYet("goBack()");
  }
  goForward(): void {
    notYet("goForward()");
  }
  stopLoading(): void {
    notYet("stopLoading()");
  }
  injectJavaScript(script: string): void {
    notYet("injectJavaScript()");
  }
  evaluate(
    script: string,
    options?: { timeout?: number },
  ): Promise<{ value: null | boolean | number | string | unknown[] | { [key: string]: unknown } }> {
    notYet("evaluate()");
    return Promise.reject(new Error("evaluate() is not supported on ts-lite yet"));
  }
  postMessage(data: string): void {
    notYet("postMessage()");
  }
  sendInput(
    input:
      | { type: "click"; x: number; y: number }
      | { type: "text"; text: string }
      | { type: "key"; key: "Enter" | "Tab" | "Escape" | "Backspace" },
  ): void {
    notYet("sendInput()");
  }
  load(options: { src: string; headers?: Record<string, string> }): void {
    notYet("load()");
  }
  seek(seconds: number): void {
    notYet("seek()");
  }
}

/** The core's root (id 1); JS gives even ids. */
export const rootNode: ViewNode = new ViewNode(1, "root", null);
let nextId = 2;

function newId(): number {
  const id = nextId;
  nextId += 2;
  return id;
}

export function element(tag: string): ViewNode {
  const id = newId();
  create(id, tag);
  return new ViewNode(id, tag, new Held(id));
}

function textOf(v: any): string {
  if (v === undefined || v === null || v === true || v === false) return "";
  return String(v);
}

export function text(value: any): ViewNode {
  const id = newId();
  createText(id, textOf(value));
  return new ViewNode(id, "#text", new Held(id));
}

// ----- the tree -----

/** Takes `child` out of the list of its parent's children. */
function unlink(child: ViewNode): void {
  const parent = child.parent;
  if (parent === null) return;
  const next = child.next;
  const previous = child.previous;
  if (previous === null) parent.first = next;
  else previous.next = next;
  if (next === null) parent.last = previous;
  else next.previous = previous;
  child.parent = null;
  child.next = null;
  child.previous = null;
}

/** Puts `child` in `parent` before `before` (`null`: at the end), wherever
 * it was. */
export function insertBefore(parent: ViewNode, child: ViewNode, before: ViewNode | null): void {
  unlink(child);
  const previous = before === null ? parent.last : before.previous;
  child.parent = parent;
  child.next = before;
  child.previous = previous;
  if (previous === null) parent.first = child;
  else previous.next = child;
  if (before === null) parent.last = child;
  else before.previous = child;
  insertNode(parent.id, child.id, before === null ? 0 : before.id);
}

/** Takes `child` out of `parent` (unless it went elsewhere since). */
function remove(parent: ViewNode, child: ViewNode): void {
  if (child.parent !== parent) return;
  if (touchesFollowed()) touchRemoved(child);
  unlink(child);
  removeNode(parent.id, child.id);
}

function isAncestor(node: ViewNode, of: ViewNode): boolean {
  let at: ViewNode | null = of;
  while (at !== null) {
    if (at === node) return true;
    at = at.parent;
  }
  return false;
}

// ----- children -----

function isText(v: any): boolean {
  const t = typeof v;
  return t === "string" || t === "number";
}

/** The nodes `value` renders (functions called, arrays flattened). */
function collect(value: any, out: ViewNode[]): void {
  if (value === undefined || value === null || value === true || value === false) return;
  if (value instanceof ViewNode) {
    out.push(value);
    return;
  }
  if (typeof value === "function") {
    collect(value(), out);
    return;
  }
  if (Array.isArray(value)) {
    const items: any[] = value;
    for (const item of items) collect(item, out);
    return;
  }
  if (isText(value)) {
    out.push(text(value));
    return;
  }
}

/** Which of `positions` (distinct) are a longest increasing run of them. */
function increasing(positions: number[]): boolean[] {
  // `tails[k]`: the index of the smallest last position of a run of `k + 1`;
  // `before[i]`: the index before `i` in its run.
  const tails: number[] = [];
  const before: number[] = [];
  for (let i = 0; i < positions.length; i++) {
    let low = 0;
    let high: number = tails.length;
    while (low < high) {
      const mid = (low + high) >> 1;
      if (positions[tails[mid]] < positions[i]) low = mid + 1;
      else high = mid;
    }
    before.push(low === 0 ? -1 : tails[low - 1]);
    if (low === tails.length) tails.push(i);
    else tails[low] = i;
  }
  const stays: boolean[] = positions.map((): boolean => false);
  let at = tails.length === 0 ? -1 : tails[tails.length - 1];
  while (at >= 0) {
    stays[at] = true;
    at = before[at];
  }
  return stays;
}

/** Puts `next` in `parent` where `current` was (before `marker`), moving as
 * few nodes as it takes. */
function replace(parent: ViewNode, current: ViewNode[], next: ViewNode[], marker: ViewNode | null): void {
  let start = 0;
  let from = current.length;
  let to = next.length;
  while (start < from && start < to && current[start] === next[start]) start++;
  while (from > start && to > start && current[from - 1] === next[to - 1]) {
    from--;
    to--;
  }
  let before = to < next.length ? next[to] : marker;
  if (start === from) {
    for (let i = start; i < to; i++) insertBefore(parent, next[i], before);
    return;
  }
  if (start === to) {
    for (let i = start; i < from; i++) remove(parent, current[i]);
    return;
  }
  const places: Map<ViewNode, number> = new Map<ViewNode, number>();
  for (let i = start; i < to; i++) places.set(next[i], i);
  // The new places of the nodes that stay, in their present order.
  const kept: number[] = [];
  for (let i = start; i < from; i++) {
    const c = current[i];
    const place = places.get(c);
    if (place === undefined) remove(parent, c);
    else if (c.parent === parent) kept.push(place);
  }
  const stays = increasing(kept);
  const fixed: boolean[] = [];
  for (let i = start; i < to; i++) fixed.push(false);
  for (let i = 0; i < kept.length; i++) if (stays[i]) fixed[kept[i] - start] = true;
  for (let i = to - 1; i >= start; i--) {
    if (!fixed[i - start]) insertBefore(parent, next[i], before);
    before = next[i];
  }
}

function reconcile(parent: ViewNode, value: any, current: ViewNode[], marker: ViewNode | null): ViewNode[] {
  if (isText(value)) {
    const s = textOf(value);
    if (current.length === 1 && current[0].tag === "#text") {
      setText(current[0].id, s);
      return current;
    }
    const t = text(s);
    replace(parent, current, [t], marker);
    return [t];
  }
  const next: ViewNode[] = [];
  collect(value, next);
  replace(parent, current, next, marker);
  return next;
}

/** Whether `value` changes: a function, or a list holding one (consecutive
 * dynamic children share an `insert`; a component among them may give an
 * accessor, as `Dialog` does). */
function changes(value: any): boolean {
  if (typeof value === "function") return true;
  if (!Array.isArray(value)) return false;
  const items: any[] = value;
  for (const item of items) if (changes(item)) return true;
  return false;
}

/** Children that may change: followed by a render effect. */
export function insert(parent: ViewNode, value: any, marker?: ViewNode): void {
  const before = marker === undefined ? null : marker;
  if (changes(value)) {
    let current: ViewNode[] = [];
    renderEffect((): void => {
      current = reconcile(parent, typeof value === "function" ? value() : value, current, before);
    });
    return;
  }
  reconcile(parent, value, [], before);
}

/** A static child at the end. */
export function append(parent: ViewNode, child: any): void {
  if (child instanceof ViewNode) {
    insertBefore(parent, child, null);
    return;
  }
  insert(parent, child);
}

// ----- props -----

/** The nodes with handlers, for the core's events; not kept alive by it. */
const listening: Map<number, WeakRef<ViewNode>> = new Map<number, WeakRef<ViewNode>>([[1, new WeakRef<ViewNode>(rootNode)]]);

function nodeOf(id: number): ViewNode | undefined {
  const ref = listening.get(id);
  return ref === undefined ? undefined : ref.deref();
}

/** The nodes `ids` were collected. */
setForget((ids: number[]): void => {
  for (const id of ids) {
    if (!listening.delete(id)) continue;
    touchHandlers.delete(id);
    panGated.delete(id);
  }
});

function isHandler(name: string): boolean {
  if (name.length < 3 || !name.startsWith("on")) return false;
  const c = name.charCodeAt(2);
  return c >= 65 && c <= 90;
}

/** A handler of the root (id 1: `onBackPress`, `onBackProgress`), or none
 * (`undefined`). */
export function setRootHandler(name: string, value: any): void {
  setHandler(rootNode, name, value);
}

function setHandler(node: ViewNode, name: string, value: any): void {
  const id = node.id;
  let map = node.handlers;
  const had = map !== null && map.has(name);
  const has = typeof value === "function";
  if (has) {
    if (map === null) {
      map = new Map<string, any>();
      node.handlers = map;
      if (node !== rootNode) listening.set(id, new WeakRef<ViewNode>(node));
    }
    map.set(name, value);
  } else if (map !== null) {
    map.delete(name);
  }
  if (had === has) return;
  if (TOUCH_HANDLERS.has(name)) {
    // The touch and responder handlers: the view listens to touches
    // (`onTouch`) while it has any.
    const before = touchHandlerCount(id);
    const after = before + (has ? 1 : -1);
    if (after > 0) touchHandlers.set(id, after);
    else touchHandlers.delete(id);
    if (before === 0 || after === 0) listen(id, "onTouch", after > 0);
    return;
  }
  listen(id, name, has);
}

export function prop(node: ViewNode, name: string, value: any): void {
  if (isHandler(name)) {
    setHandler(node, name, value);
    return;
  }
  if (name === "ref") {
    if (typeof value === "function") value(node);
    return;
  }
  if (name === "panActivation") {
    if (value === undefined || value === null) panGated.delete(node.id);
    else panGated.add(node.id);
  }
  setProp(node.id, name, value);
}

export function bindProp(node: ViewNode, name: string, get: () => any): void {
  renderEffect((): void => {
    prop(node, name, get());
  });
}

export function spread(node: ViewNode, source: any, skip?: any): void {
  // (An `undefined` never sent is left out: a props object has every
  // property its type declares, which would reset and warn of each.)
  const sent: Set<string> = new Set<string>();
  renderEffect((): void => {
    const s: any = typeof source === "function" ? source() : source;
    for (const k in s) {
      if (k === "children") continue;
      if (skip !== undefined && skip !== null && skip[k] !== undefined) continue;
      const value: any = s[k];
      if (value === undefined && !sent.has(k)) continue;
      sent.add(k);
      prop(node, k, value);
    }
  });
}

// ----- touches and the gesture responder -----
//
// nsh-js's `touch.rs` (and the web platform's `gesture.js`): views with a
// touch or responder handler listen to touches (`onTouch`), which arrive
// with the path of listening views from the target outwards. Touch
// handlers capture inwards and bubble outwards; the responder is
// negotiated with the `…ShouldSetResponder` handlers, which also get the
// gesture since the first finger went down. A view with `panActivation`
// is not asked: it becomes the responder when the platform activates its
// pan (`activated`).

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
}

/** Whether view `id` is `of` or around it (both with handlers). */
function isAncestorOf(id: number, of: number): boolean {
  const node = nodeOf(id);
  const inner = nodeOf(of);
  return node !== undefined && inner !== undefined && isAncestor(node, inner);
}

function touchHandler(id: number, name: string): any {
  const node = nodeOf(id);
  if (node === undefined) return undefined;
  const map = node.handlers;
  return map === null ? undefined : map.get(name);
}

function runTouch(id: number, name: string, e: ResponderEvent): any {
  const h: any = touchHandler(id, name);
  if (typeof h !== "function") return undefined;
  return h(e);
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
  if (currentGrant() === ours.grant) setJsResponder(id, block);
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
    return h(e, gs) === true;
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
  const ours: Ours = { grant: currentGrant() };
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
function touchesFollowed(): boolean {
  return responder !== null || touchPaths.size > 0;
}

/** Node `subtree` leaves the tree: its views leave the fingers' paths, and
 * a responder in it is terminated. */
function touchRemoved(subtree: ViewNode): void {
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
  if (e !== null) runTouch(r, "onResponderTerminate", e);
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
  const handler = touchHandler(id, name);
  if (typeof handler !== "function") return;
  // An empty payload is `undefined` (a press's default event comes encoded).
  const event: any = payload === "" ? undefined : JSON.parse(payload);
  batch((): void => {
    handler(event);
  });
});

/** A font import (`import pacifico from "./Pacifico.ttf"`): the engine
 * loads `url`; the import is the family name it registers. */
export function font(url: string, family: string): string {
  addFont(url);
  return family;
}

// The web globals' host (`fetch`, `Blob`, `URL`, `crypto`).
installWeb();

/** Display frames: the `requestAnimationFrame` callbacks (`nsh:globals`),
 * with the time the frame began (`ago` ms before now). */
setFrames(
  (ago: number): void => {
    batch((): void => {
      __nshRunFrames(Math.max(0, performance.now() - ago));
    });
  },
  (): boolean => __nshWantsFrame(),
);

// ----- components and control flow -----

/** A component's render (`() => Comp(props)`), untracked. */
export function component<R>(render: () => R): R {
  return untracked(render);
}

/** A component given no props (`<App />`; it may take no parameter). */
export function bare<R>(c: (props: {}) => R): R {
  return untracked((): R => c({}));
}

export function cond(when: () => unknown, then: () => JSX.Element, otherwise?: () => JSX.Element): JSX.Element {
  const w = memo<boolean>((): boolean => !!when(), null, false);
  return memo<JSX.Element>(
    (): JSX.Element => {
      if (w()) return untracked(then);
      return otherwise === undefined ? undefined : untracked(otherwise);
    },
    null,
    true,
  );
}

/** `<If when={x}>{(x) => …}</If>`: `render` gets an accessor of `when`'s
 * value, which keeps the last truthy one (the branch may read it while it
 * goes). */
export function condWith<T>(
  when: () => T,
  render: (value: () => NonNullable<T>) => JSX.Element,
  otherwise?: () => JSX.Element,
): JSX.Element {
  let last: NonNullable<T> | undefined = undefined;
  const value = (): NonNullable<T> => {
    const x = when();
    if (x) last = x as NonNullable<T>;
    return last as NonNullable<T>;
  };
  return cond(when, (): JSX.Element => render(value), otherwise);
}

class Row<T> {
  key: unknown;
  item: Cell<T>;
  index: Cell<number>;
  value: JSX.Element = undefined;
  dispose: () => void = (): void => {};
  constructor(key: unknown, item: T, index: number) {
    this.key = key;
    this.item = new Cell<T>(item, null, false);
    this.index = new Cell<number>(index, null, false);
  }
}

export function each<T>(
  list: () => readonly T[],
  render: (item: () => T, index: () => number) => JSX.Element,
  key?: (item: T) => unknown,
): JSX.Element {
  let rows: Row<T>[] = [];
  onCleanup((): void => {
    for (const r of rows) r.dispose();
    rows = [];
  });
  return memo<JSX.Element>(
    (): JSX.Element => {
      const items = list();
      return untracked((): JSX.Element => {
        const old = rows;
        const used: boolean[] = [];
        for (let j = 0; j < old.length; j++) used.push(false);
        // The unused rows by key (`later`: the next with the same one), made
        // when an item is not where it was.
        let byKey: Map<unknown, number> | null = null;
        const later: number[] = [];
        const next: Row<T>[] = [];
        for (let i = 0; i < items.length; i++) {
          const item = items[i];
          const k: unknown = key === undefined ? item : key(item);
          let found = i < old.length && !used[i] && old[i].key === k ? i : -1;
          if (found < 0 && old.length > 0) {
            let map = byKey;
            if (map === null) {
              map = new Map<unknown, number>();
              for (let j = 0; j < old.length; j++) later.push(-1);
              for (let j = old.length - 1; j >= 0; j--) {
                const after = map.get(old[j].key);
                if (after !== undefined) later[j] = after;
                map.set(old[j].key, j);
              }
              byKey = map;
            }
            const first = map.get(k);
            found = first === undefined ? -1 : first;
            while (found >= 0 && used[found]) found = later[found];
            if (first !== undefined) map.set(k, found >= 0 ? later[found] : -1);
          }
          if (found >= 0) {
            used[found] = true;
            const r = old[found];
            write(r.item, item);
            write(r.index, i);
            next.push(r);
            continue;
          }
          const r = new Row<T>(k, item, i);
          root((d: () => void): void => {
            r.dispose = d;
            const itemCell = r.item;
            const indexCell = r.index;
            r.value = render(
              (): T => {
                track(itemCell);
                return itemCell.value;
              },
              (): number => {
                track(indexCell);
                return indexCell.value;
              },
            );
          });
          next.push(r);
        }
        for (let j = 0; j < old.length; j++) if (!used[j]) old[j].dispose();
        rows = next;
        const out: JSX.Element[] = [];
        for (const r of next) out.push(r.value);
        return out;
      });
    },
    null,
    true,
  );
}

/** Calls component `c` with the props of `parts` (a function part: a
 * spread whose value changes), read through (getters kept). A prop is the
 * last part's that is not `undefined`: ts-lite gives an object literal's
 * omitted optional properties as `undefined` ones, which must not hide an
 * earlier part's (docs/nsh-integration.md in the ts-lite repository). */
export function merge<P extends object, R>(c: (props: P) => R, ...parts: (Partial<P> | (() => unknown))[]): R {
  const out: any = {};
  const sources: (() => any)[] = [];
  for (const part of parts) {
    const p: any = part;
    // A spread that may change (`{...props()}`, `{...track(...)}`) is
    // followed through a memo: made again when what it reads changes, not
    // on every read, so the handlers and the `ref` of one call share its
    // state (nsh-js's components are host elements, whose `spread` reads
    // one value of the source for all its props).
    if (typeof p === "function") {
      const f: () => any = p;
      sources.push(memo<any>((): any => f(), null, false));
    } else {
      sources.push((): any => p);
    }
  }
  for (let i = 0; i < sources.length; i++) {
    const src: any = sources[i]();
    for (const k in src) {
      Object.defineProperty(out, k, {
        get: (): any => {
          for (let j = sources.length - 1; j >= 0; j--) {
            const v: any = sources[j]()[k];
            if (v !== undefined) return v;
          }
          return undefined;
        },
        enumerable: true,
        configurable: true,
      });
    }
  }
  return c(out);
}

/** `ref={target}`: calls a function target with the node (`true`), else
 * leaves the assignment to the caller (`false`). */
// (Generic: a component's ref gives what the component does, a `ListRef`.)
export function ref<T>(target: any, node: T, name?: string): boolean {
  if (typeof target === "function") {
    target(node);
    return true;
  }
  return false;
}

export function template(desc: any): any {
  return desc;
}

function build(d: any): ViewNode {
  if (typeof d === "string") return text(d);
  const tag: string = d[0];
  const n = element(tag);
  const props: any = d[1];
  if (props !== null && props !== undefined) {
    for (const k in props) prop(n, k, props[k]);
  }
  const len: number = d.length;
  for (let i = 2; i < len; i++) {
    const c = build(d[i]);
    insertBefore(n, c, null);
  }
  return n;
}

export function clone(t: any): ViewNode {
  return build(t);
}

/** The props of `<List>` that are not the scroll view's. */
const LIST_KEYS: any = {
  each: true,
  children: true,
  keyExtractor: true,
  header: true,
  footer: true,
  empty: true,
  separator: true,
  initialScrollIndex: true,
  initialScrollAtEnd: true,
  onViewableItemsChange: true,
  loadMoreThreshold: true,
  onLoadMoreAtStart: true,
  loadMoreAtStartThreshold: true,
  contentClass: true,
};

function slot(s: ListSlot | undefined): any {
  return typeof s === "function" ? s() : s;
}

/**
 * `<List>`: for now a scroll view rendering every item (no virtualization,
 * separators or viewability; see docs/nsh-integration.md in ts-lite).
 */
/** The rows of `each`: a list source's read into an array (every row; nsh-js
 * reads only those shown). */
function rowsOf<T>(each: readonly T[] | ReadonlyListSource<T>): readonly T[] {
  if (Array.isArray(each)) return each;
  const out: T[] = [];
  for (let i = 0; i < each.length; i++) out.push(each.at(i));
  return out;
}

export function list<T>(props: ListProps<T>): JSX.Element {
  const node = element("scroll");
  spread(node, props, LIST_KEYS);
  const key = props.keyExtractor;
  const rows = each<T>(
    (): readonly T[] => rowsOf<T>(props.each),
    (item: () => T, index: () => number): JSX.Element => props.children(item, index),
    key === undefined ? undefined : (item: T): unknown => key(item, 0),
  );
  insert(node, (): any => {
    // (Narrowed first: ts-lite does not read `length` off the union.)
    const data = props.each;
    const size = Array.isArray(data) ? data.length : data.length;
    const empty = size === 0 && props.empty !== undefined;
    return [slot(props.header), empty ? slot(props.empty) : rows, slot(props.footer)];
  });
  return node;
}

export function metaUrl(): string {
  return "";
}

export function setup(...args: any[]): void {}

export function target(...args: any[]): void {}

export { Owner, dispose };
