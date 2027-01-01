// `nsh:dom`: the renderer's nodes. Host elements are nodes the core is told
// of through `native:nsh` (ops); dynamic children and props are render
// effects of the reactive graph (`nsh-reactive`).
import {
  create,
  createText,
  createPlaceholder,
  setText,
  insertNode,
  insertText,
  removeNode,
  setFunctionProp,
  setProp,
  listen,
  measureNode,
  nodeCommand,
  evaluateScript,
  restore,
  setForget,
  Held,
} from "native:nsh";
import { Computation, Owner, answered, currentOwner, edited, memo, rebound, renderEffect, runWithOwner, textEffect, untracked } from "nsh-reactive";
import { platformApplies } from "native:nsh-desktop";
import { MenuFunctions, forgetMenus, setMenuProp } from "nsh:menus";
import { forgetTouches, isTouchHandler, setPanGated, touchHandlerChanged, terminateRemoved, touchRemoved, touchesFollowed } from "nsh:touch";
import type { Bounds, InputRef, JSX, ListRef, NativeComponentRef, Point, RevealOptions, ScrollRef, VideoRef, WebViewRef } from "nsh:types";

/** The calls waiting for the core's answers, by number (settled by
 * `runtime/components.ts`'s reply listener). */
export const replies: Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }> = new Map<
  number,
  { resolve: (v: any) => void; reject: (e: Error) => void }
>();

/** A promise of the core's answer to call `call`. */
export function awaitReply<R>(call: number): Promise<R> {
  return new Promise<R>((resolve, reject): void => {
    replies.set(call, { resolve: (v: any): void => resolve(v), reject });
  });
}

/** A `Blob` or `File` of the bytes Rust holds. */
type Blobs = (handle: number, size: number, type: string, name: string | null, lastModified: number) => any;
let blobs: Blobs | undefined;
/** `make` makes the files Rust gives (`nsh:fetch`'s, in apps that say they
 * use them; others see what is known of one). */
export function setBlobs(make: Blobs): void {
  blobs = make;
}
export function blobOf(handle: number, size: number, type: string, name: string | null, lastModified: number): any {
  return blobs?.(handle, size, type, name, lastModified) ?? { size, type, name, lastModified };
}

/** A host element (or text) the core knows by its id: what `ref` gets
 * (`ViewRef` and the refs of the elements). */
/** An event handler of a view, and its next one: few have more than some. */
class Handler {
  name: string;
  call: any;
  next: Handler | null;
  constructor(name: string, call: any, next: Handler | null) {
    this.name = name;
    this.call = call;
    this.next = next;
  }
}

export class ViewNode implements InputRef, ScrollRef, ListRef, NativeComponentRef, WebViewRef, VideoRef {
  /** Negative while the core does not have it ([`restored`]). */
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
  /** Its event handlers. */
  handlers: Handler | null = null;
  /** The owner they were made under: what they throw goes to its error
   * boundary. */
  owner: Owner | null = null;
  /** The functions of its menus, by prop. */
  menus: Map<string, MenuFunctions[]> | null = null;
  /** The props its platform props (`ios={{ … }}`) set, by platform. */
  platform: Map<string, string[]> | null = null;
  /** What its props hold that lives as long as they do: the element of a
   * `tooltip`, animated values. */
  kept: Map<string, any> | null = null;
  /** The view a `<Scroll>`'s children are in, when the app styles it
   * (`contentStyle`). */
  content: ViewNode | null = null;
  /** Where it is among the nodes its place is given ([`replace`]). */
  at: number = 0;
  constructor(id: number, tag: string, held: Held | null) {
    this.id = id;
    this.tag = tag;
    this.held = held;
  }
  /** What Rust reads a view by, where one is passed as a value
   * (`<Scrollbar scroll={ref} />`; `JsonHost::node`). */
  toJSON(): { id: number; tag: string } {
    if (this.id < 0) restored(this);
    return { id: this.id, tag: this.tag };
  }
  /** Sends command `name` to the node's view, in order with the changes
   * made before it. */
  private send(name: string, arg?: unknown): void {
    if (this.id < 0) restored(this);
    named(this);
    const refused = nodeCommand(this.id, name, arg);
    if (refused !== "") throw new TypeError(refused);
  }
  focus(): void {
    this.send("focus");
  }
  blur(): void {
    this.send("blur");
  }
  clearSelection(): void {
    this.send("clearSelection");
  }
  selectAll(): void {
    this.send("selectAll");
  }
  measure(): Promise<{ bounds: Bounds; pagePosition: Point } | null> {
    // (Answered as module functions' calls are: `runtime/components.ts`.)
    return awaitReply<{ bounds: Bounds; pagePosition: Point } | null>(measureNode(this.id, false));
  }
  reveal(options?: RevealOptions): void {
    this.send("reveal", options ?? {});
  }
  animateLayout(transition?: any): void {
    this.send("layoutAnimation", { update: transition ?? {} });
  }
  // `NativeComponentRef`
  command(name: string, args?: unknown): void {
    this.send("native", { name, args });
  }
  // `InputRef`
  setSelection(start: number, end?: number): void {
    this.send("setSelection", { start, end: end ?? start });
  }
  insertText(text: string): void {
    this.send("insertText", text);
  }
  commitComposition(): void {
    this.send("commitComposition");
  }
  // `ScrollRef`, `ListRef`
  scrollTo(options: { x?: number; y?: number; animated?: boolean }): void {
    this.send("scrollTo", options);
  }
  zoomTo(options: { scale: number; x?: number; y?: number; animated?: boolean }): void {
    this.send("zoomTo", options);
  }
  scrollToEnd(options?: { animated?: boolean }): void {
    this.send("scrollToEnd", options ?? {});
  }
  scrollToOffset(options: { offset: number; animated?: boolean }): void {
    this.send("scrollTo", { x: options.offset, y: options.offset, animated: options.animated });
  }
  scrollToIndex(options: {
    index: number;
    animated?: boolean;
    viewPosition?: number;
    viewOffset?: number;
  }): void {
    this.send("scrollToIndex", options);
  }
  measureScrollPosition(): Promise<{ index: number; offset: number } | null> {
    return awaitReply<{ index: number; offset: number } | null>(measureNode(this.id, true));
  }
  // `WebViewRef`
  reload(): void {
    this.send("reload");
  }
  goBack(): void {
    this.send("goBack");
  }
  goForward(): void {
    this.send("goForward");
  }
  stopLoading(): void {
    this.send("stopLoading");
  }
  injectJavaScript(script: string): void {
    this.send("injectJavaScript", script);
  }
  evaluate(
    script: string,
    options?: { timeout?: number },
  ): Promise<{ value: null | boolean | number | string | unknown[] | { [key: string]: unknown } }> {
    const timeout = options?.timeout;
    if (timeout !== undefined && !(timeout > 0 && timeout <= 0xffffffff)) {
      return Promise.reject(new RangeError("evaluate's timeout must be a positive number of milliseconds"));
    }
    return awaitReply<{ value: null | boolean | number | string | unknown[] | { [key: string]: unknown } }>(
      evaluateScript(this.id, script, timeout ?? 0),
    );
  }
  postMessage(data: string): void {
    this.send("postMessage", data);
  }
  sendInput(
    input:
      | { type: "click"; x: number; y: number }
      | { type: "text"; text: string }
      | { type: "key"; key: "Enter" | "Tab" | "Escape" | "Backspace" },
  ): void {
    this.send("sendInput", input);
  }
  load(options: { src: string; headers?: Record<string, string> }): void {
    this.send("load", options);
  }
  // `VideoRef`
  seek(seconds: number): void {
    this.send("seek", seconds);
  }
}

/** The core's root (id 1); JS gives even ids. */
export const rootNode: ViewNode = new ViewNode(1, "root", null);
let nextId = 2;

/** The first of the ids of `count` nodes, which follow each other. */
export function newIds(count: number): number {
  const id = nextId;
  nextId += 2 * count;
  return id;
}

/** The id the next node gets. */
export function nextNode(): number {
  return nextId;
}

function newId(): number {
  return newIds(1);
}

export function element(tag: string): ViewNode {
  const id = newId();
  create(id, tag);
  return new ViewNode(id, tag, new Held(id, 1));
}

function textOf(v: any): string {
  if (v === undefined || v === null || v === true || v === false) return "";
  return String(v);
}

export function text(value: any): ViewNode {
  const id = newId();
  createText(id, textOf(value));
  return new ViewNode(id, "#text", new Held(id, 1));
}

/** A row of an `<Each>` not rendered yet: what renders it, where its
 * placeholder is. */
interface PendingRow {
  /** Renders the row: its nodes when they are one node. */
  render: () => ViewNode | null;
  node: ViewNode;
  place: Shown | null;
}

/** The rows waiting, by their placeholders' ids. */
const pendingRows: Map<number, PendingRow> = new Map<number, PendingRow>();

/** What stands for a row `render` makes once the core asks for it: when it
 * comes near the viewport of the scroll view culling it. */
export function placeholder(render: () => ViewNode | null): ViewNode {
  const id = newId();
  createPlaceholder(id);
  const node = new ViewNode(id, "#placeholder", new Held(id, 1));
  pendingRows.set(id, { render, node, place: null });
  return node;
}

/** The row of placeholder `node` goes without having been rendered. */
export function dropPlaceholder(node: ViewNode): void {
  pendingRows.delete(node.id);
}

/** Where `node` is in `nodes` (-1: nowhere), looked for from `near` on in
 * both directions: rows are rendered next to each other. */
function indexNear(nodes: ViewNode[], node: ViewNode, near: number): number {
  let after = Math.min(near, nodes.length);
  let before = after - 1;
  while (after < nodes.length || before >= 0) {
    if (after < nodes.length) {
      if (nodes[after] === node) return after;
      after++;
    }
    if (before >= 0) {
      if (nodes[before] === node) return before;
      before--;
    }
  }
  return -1;
}

/** Renders the rows of placeholders `ids`, each in its place. */
export function renderRows(ids: number[]): void {
  for (const id of ids) {
    const row = pendingRows.get(id);
    if (row === undefined) continue;
    pendingRows.delete(id);
    const node = row.render();
    const place = row.place;
    if (node === null || place === null) continue;
    const at = indexNear(place.nodes, row.node, place.rendered + 1);
    if (at < 0) continue;
    place.rendered = at;
    insertBefore(place.parent, node, row.node);
    remove(place.parent, row.node);
    place.nodes[at] = node;
  }
}

// ----- the tree -----

/** Takes `child` out of the list of its parent's children. */
export function unlink(child: ViewNode): void {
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

/** The node `parent`'s child `child` is in: a scroll view's content. */
function holderOf(parent: ViewNode, child: ViewNode): ViewNode {
  const content = parent.content;
  return content === null || content === child ? parent : content;
}

/** The view a scroll view's children are in, made (and they moved into it)
 * the first time the app styles it. */
function scrollContent(node: ViewNode): ViewNode {
  if (node.content !== null) return node.content;
  const content = element("view");
  const children: ViewNode[] = [];
  for (let c = node.first; c !== null; c = c.next) children.push(c);
  insertBefore(node, content, node.first);
  node.content = content;
  for (const c of children) insertBefore(content, c, null);
  return content;
}

/** New node `child` is the last one of `parent` (which the core knows). */
export function placed(parent: ViewNode, child: ViewNode): void {
  const previous = parent.last;
  child.parent = parent;
  child.previous = previous;
  if (previous === null) parent.first = child;
  else previous.next = child;
  parent.last = child;
}

/** Links `child`, which is in no node, into `parent` before `before`. */
export function link(parent: ViewNode, child: ViewNode, before: ViewNode | null): void {
  const previous = before === null ? parent.last : before.previous;
  child.parent = parent;
  child.next = before;
  child.previous = previous;
  if (previous === null) parent.first = child;
  else previous.next = child;
  if (before === null) parent.last = child;
  else before.previous = child;
}

/** A new text in `parent`, before `before` (`null`: at the end). */
function textIn(parent: ViewNode, value: any, before: ViewNode | null): ViewNode {
  const id = newId();
  insertText(parent.id, id, before === null ? 0 : before.id, textOf(value));
  const node = new ViewNode(id, "#text", new Held(id, 1));
  link(parent, node, before);
  return node;
}

/** Has the core make `node` and the nodes it was drawn with: its views show
 * what a render function drew after it (`nsh:redraw`), yet the app kept it
 * and uses it again. */
function restored(node: ViewNode): void {
  restore(-node.id);
  let top = node;
  while (top.parent !== null) top = top.parent;
  known(top);
}

/** The core has `node` and what is in it, by the ids kept for them. */
function known(node: ViewNode): void {
  node.id = -node.id;
  for (let c = node.first; c !== null; c = c.next) known(c);
}

/** Puts `child` in `parent` before `before` (`null`: at the end), wherever
 * it was. */
export function insertBefore(into: ViewNode, child: ViewNode, before: ViewNode | null): void {
  if (child.id < 0) restored(child);
  const parent = holderOf(into, child);
  unlink(child);
  link(parent, child, before);
  insertNode(parent.id, child.id, before === null ? 0 : before.id);
}

/** Takes `child` out of `parent` (unless it went elsewhere since). */
export function remove(from: ViewNode, child: ViewNode): void {
  const parent = holderOf(from, child);
  if (child.parent !== parent) return;
  if (touchesFollowed()) touchRemoved(child);
  unlink(child);
  removeNode(parent.id, child.id);
  if (changing === 0) terminateRemoved();
}

/** How many changes of children are being made, one inside the other: a
 * touch responder that goes with one is told once all are complete. */
let changing = 0;

/** Makes the change `make` of children, which runs no app code until it is
 * complete. */
function change(make: () => void): void {
  changing++;
  try {
    make();
  } finally {
    changing--;
    if (changing === 0) terminateRemoved();
  }
}

export function isAncestor(node: ViewNode, of: ViewNode): boolean {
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

/** No nodes; never changed. */
const NONE: ViewNode[] = [];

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
    for (const item of items) {
      if (item instanceof ViewNode) out.push(item);
      else collect(item, out);
    }
    return;
  }
  if (isText(value)) {
    out.push(text(value));
    return;
  }
}

/** A longest increasing run of `positions` (distinct). */
function increasing(positions: number[]): number[] {
  let ordered = 1;
  while (ordered < positions.length && positions[ordered - 1] < positions[ordered]) ordered++;
  if (ordered >= positions.length) return positions;
  // `tails[k]`: the index of the smallest last position of a run of `k + 1`;
  // `before[i]`: the index before `i` in its run.
  const tails: number[] = [];
  const before: number[] = [];
  for (let i = 0; i < positions.length; i++) {
    let low = 0;
    let high: number = tails.length;
    // (Mostly it goes on with the longest run.)
    if (high > 0 && positions[tails[high - 1]] < positions[i]) low = high;
    while (low < high) {
      const mid = (low + high) >> 1;
      if (positions[tails[mid]] < positions[i]) low = mid + 1;
      else high = mid;
    }
    before.push(low === 0 ? -1 : tails[low - 1]);
    if (low === tails.length) tails.push(i);
    else tails[low] = i;
  }
  const run: number[] = [];
  let at = tails[tails.length - 1];
  while (at >= 0) {
    run.push(positions[at]);
    at = before[at];
  }
  run.reverse();
  return run;
}

/** Puts `next` in `place`'s parent where `place.nodes` were (before its
 * marker), moving as few nodes as it takes. */
function replace(place: Shown, next: ViewNode[]): void {
  const parent = place.parent;
  const current = place.nodes;
  let start = 0;
  let from = current.length;
  let to = next.length;
  let before = place.marker;
  while (true) {
    while (start < from && start < to && current[start] === next[start]) start++;
    while (from > start && to > start && current[from - 1] === next[to - 1]) {
      from--;
      to--;
      before = next[to];
    }
    if (from - start < 3 || to - start < 3) break;
    // The first and the last in each other's place.
    const first = current[start];
    const last = current[from - 1];
    if (first !== next[to - 1] || last !== next[start]) break;
    const second = current[start + 1];
    const holder = holderOf(parent, first);
    if (first.parent !== holder || last.parent !== holder || second.parent !== holder) break;
    insertBefore(parent, last, second);
    insertBefore(parent, first, before);
    before = first;
    start++;
    from--;
    to--;
  }
  if (pendingRows.size > 0) {
    for (let i = start; i < to; i++) {
      const row = next[i].tag === "#placeholder" ? pendingRows.get(next[i].id) : undefined;
      if (row !== undefined) row.place = place;
    }
  }
  if (start === from) {
    for (let i = start; i < to; i++) insertBefore(parent, next[i], before);
    return;
  }
  if (start === to) {
    for (let i = start; i < from; i++) remove(parent, current[i]);
    return;
  }
  // (A node that does not stay may say a place too: another's.)
  for (let i = start; i < to; i++) next[i].at = i;
  // The new places of the nodes that stay, in their present order.
  const kept: number[] = [];
  for (let i = start; i < from; i++) {
    const c = current[i];
    const at = c.at;
    if (at < start || at >= to || next[at] !== c) remove(parent, c);
    else if (c.parent === holderOf(parent, c)) kept.push(at);
  }
  const fixed = increasing(kept);
  let last = fixed.length - 1;
  for (let i = to - 1; i >= start; i--) {
    if (last >= 0 && fixed[last] === i) last--;
    else insertBefore(parent, next[i], before);
    before = next[i];
  }
}

/** Whether `value` changes: a function, or a list holding one (consecutive
 * dynamic children share an `insert`; a component among them may give an
 * accessor, as `Dialog` does). */
function changes(value: any): boolean {
  if (value instanceof ViewNode) return false;
  if (typeof value === "function") return true;
  if (!Array.isArray(value)) return false;
  const items: any[] = value;
  for (const item of items) if (!(item instanceof ViewNode) && changes(item)) return true;
  return false;
}

/** The accessors `<If>` and `<Each>` give, to tell them from components: a
 * slot (`header={Header}`, `header={<If …/>}`) follows the one and calls the
 * other. */
const accessors: WeakSet<object> = new WeakSet<object>();

/** Marks `get` as an accessor of nodes. */
export function live(get: () => JSX.Element): JSX.Element {
  accessors.add(get);
  return get;
}

/** What a slot given `value` shows: a component is called, an element used
 * as it is. */
export function slotContent(value: any): any {
  if (typeof value !== "function" || accessors.has(value as object)) return value;
  return untracked((): any => value({}));
}

/** The nodes a place of a parent shows now. */
export class Shown {
  nodes: ViewNode[] = NONE;
  /** Where the row rendered last is ([`renderRows`]). */
  rendered: number = -1;
  parent: ViewNode;
  marker: ViewNode | null;
  constructor(parent: ViewNode, marker: ViewNode | null) {
    this.parent = parent;
    this.marker = marker;
  }
  show(value: any): void {
    const current = this.nodes;
    // One node in the place of another, as most are.
    if (value instanceof ViewNode && current.length === 1 && value.tag !== "#placeholder" && !touchesFollowed()) {
      if (current[0] === value) return;
      remove(this.parent, current[0]);
      insertBefore(this.parent, value, this.marker);
      this.nodes = [value];
      return;
    }
    const next: ViewNode[] = [];
    if (!isText(value)) {
      collect(value, next);
    } else if (current.length === 0) {
      const parent = this.parent;
      this.nodes = [textIn(parent.content === null ? parent : parent.content, value, this.marker)];
      return;
    } else if (current.length === 1 && current[0].tag === "#text") {
      setText(current[0].id, textOf(value));
      return;
    } else {
      next.push(text(value));
    }
    if (touchesFollowed()) {
      change((): void => {
        replace(this, next);
        this.nodes = next;
      });
      return;
    }
    replace(this, next);
    this.nodes = next;
  }
}

/** Children, followed when they may change: their place. */
export function insert(parent: ViewNode, value: any, marker?: ViewNode): Shown {
  const shown = new Shown(parent, marker === undefined ? null : marker);
  if (typeof value === "function") follow(value, shown);
  else if (changes(value)) followItems(value, shown);
  else shown.show(value);
  return shown;
}

/** Shows what `get` gives, by an effect. A function it gives (a component
 * whose root is an `<If>`) gets an effect of its own under this one, and so
 * do the functions of a list: a change in what they read runs only theirs,
 * never `get`, which would make a component again. */
function follow(get: any, shown: Shown): void {
  renderEffect((): void => {
    const value: any = get();
    if (typeof value === "function") follow(value, shown);
    else if (changes(value)) followItems(value, shown);
    else shown.show(value);
  });
}

/** Shows a list holding functions, by one effect that reads a memo of each:
 * a change in one runs only that one, and the others' nodes stay. */
function followItems(items: any[], shown: Shown): void {
  const memos: any = itemMemos(items);
  renderEffect((): void => shown.show(memos));
}

/** The memos of [`itemMemo`], which need none of their own. */
const itemMemosMade: WeakSet<object> = new WeakSet<object>();

/** `items` with a memo of each function, unless it is alone. */
function itemMemos(items: any[]): any[] {
  return items.length < 2 ? items : items.map(ownOutput);
}

/** `value`, something rendered, with a memo of each function in it, under
 * the running owner: whoever calls such a function owns the nodes it makes
 * (a row of an `<Each>` owns what it renders, not the parent showing the
 * rows, which would make it again when a row comes or goes). */
export function ownOutput(value: any): any {
  if (typeof value === "function") return itemMemosMade.has(value as object) ? value : itemMemo(value);
  return changes(value) && Array.isArray(value) ? value.map(ownOutput) : value;
}

function itemMemo(get: any): any {
  const read: any = memo<any>(
    (): any => {
      const value: any = get();
      if (typeof value === "function") return ownOutput(value);
      return changes(value) && Array.isArray(value) ? itemMemos(value) : value;
    },
    null,
    true,
  );
  itemMemosMade.add(read as object);
  return read;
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

/** The nodes with handlers, for the core's events, and those Rust has;
 * not kept alive by it. */
const listening: Map<number, WeakRef<ViewNode>> = new Map<number, WeakRef<ViewNode>>([[1, new WeakRef<ViewNode>(rootNode)]]);

export function nodeOf(id: number): ViewNode | undefined {
  const ref = listening.get(id);
  return ref === undefined ? undefined : ref.deref();
}

/** Finds `node` by its id from now on ([`nodeOf`]): Rust has it. */
export function crossed(node: ViewNode): void {
  if (node.id < 0) restored(node);
  if (!listening.has(node.id)) listening.set(node.id, new WeakRef<ViewNode>(node));
}

/** The nodes `ids` were collected. */
setForget((ids: number[]): void => {
  for (const id of ids) {
    if (listening.delete(id)) forgetTouches(id);
    forgetMenus(id);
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

/** Handler `name` of `node`, if it has it. */
export function handlerOf(node: ViewNode, name: string): any {
  for (let h = node.handlers; h !== null; h = h.next) if (h.name === name) return h.call;
  return undefined;
}

export function setHandler(node: ViewNode, name: string, value: any): void {
  const id = node.id;
  let last: Handler | null = null;
  let at = node.handlers;
  while (at !== null && at.name !== name) {
    last = at;
    at = at.next;
  }
  const has = typeof value === "function";
  if (at !== null) {
    if (has) {
      at.call = value;
      return;
    }
    if (last === null) node.handlers = at.next;
    else last.next = at.next;
  } else {
    if (!has) return;
    if (node.owner === null) {
      node.owner = currentOwner();
      if (node !== rootNode) crossed(node);
    }
    node.handlers = new Handler(name, value, node.handlers);
  }
  if (isTouchHandler(name)) {
    // The touch and responder handlers: the view listens to touches
    // (`onTouch`) while it has any.
    if (touchHandlerChanged(id, has)) listen(id, "onTouch", has);
    return;
  }
  listen(id, name, has);
}

/** What a prop is, by its name. */
const PLAIN = 0;
const HANDLER = 1;
const SPECIAL = 2;
const HOLDS = 4;

/** What the props set so far are. */
const kinds: Map<string, number> = new Map<string, number>();

function kindOf(name: string): number {
  const known = kinds.get(name);
  if (known !== undefined) return known;
  let kind = PLAIN;
  if (isHandler(name)) kind = HANDLER;
  else kind = (special.has(name) ? SPECIAL : 0) | (HELD.has(name) ? HOLDS : 0);
  kinds.set(name, kind);
  return kind;
}

export function prop(node: ViewNode, name: string, value: any): void {
  if (node.id < 0) restored(node);
  const kind = kindOf(name);
  if (kind === HANDLER) {
    setHandler(node, name, value);
    return;
  }
  if ((kind & SPECIAL) !== 0 && specialProp(node, name, value)) return;
  const held = (kind & HOLDS) !== 0;
  if (held) keep(node, name, value);
  // (What reads animated values keeps them: `style={{ opacity: v }}`.)
  const animated = setProp(node.id, name, value);
  if (!held && (animated || node.kept !== null)) keep(node, name, animated ? value : undefined);
}

/** The props whose value (an element, an animated value, or an object
 * holding some) lives as long as the view has it. */
const HELD: Set<string> = new Set<string>([
  "pan",
  "pinch",
  "rotation",
  "scrollValue",
  "pullValue",
  "stickyHeaderOffset",
  "uniforms",
  "tooltip",
  "dragPreview",
]);

/** Rust has `node` by its id, which no other element takes (`nsh:redraw`). */
export function named(node: ViewNode): void {
  if (node.kept === null) node.kept = new Map<string, any>();
}

/** Keeps `value` with `node`, in place of what it kept as `name` (nothing,
 * for a value that is no object). */
export function keep(node: ViewNode, name: string, value: any): void {
  if (typeof value === "object" && value !== null) {
    if (value instanceof ViewNode) {
      if (value.id < 0) restored(value);
      named(value);
    } else if (Array.isArray(value)) {
      const items: any[] = value;
      for (const item of items) {
        if (!(item instanceof ViewNode)) continue;
        if (item.id < 0) restored(item);
        named(item);
      }
    }
    if (node.kept === null) node.kept = new Map<string, any>();
    node.kept.set(name, value);
  } else if (node.kept !== null) {
    node.kept.delete(name);
  }
}

/** Whether prop `name` is set again with a value it has: `specialProp`
 * follows it only until what set it runs again. */
function setAgain(name: string, value: any): boolean {
  return typeof value === "function" && (name === "tooltip" || name === "dragPreview");
}

/** The props whose value is an element. Reading one builds it
 * (`tooltip={<Tooltip>…</Tooltip>}` is a getter in a props object), so what
 * reads a whole props object in one effect leaves these to a binding of their
 * own: read with the others, the element would be built again each time any of
 * them changed, and a `Tooltip` on screen would go with the one replaced. */
export function takesElement(name: string): boolean {
  return name === "tooltip" || name === "dragPreview";
}

/** The element props an effect reading all of `node`'s left to bindings of
 * their own ([`bindElement`]), whose owner is the view's: made with this. */
/** What follows the parts of a merged props object (`merge` of `nsh:rt`)
 * that may get props they did not have, by the object. */
export const growing: WeakMap<object, () => void> = new WeakMap<object, () => void>();

/** The computation running reads all props of `props`: it runs again when
 * there are others. */
export function followProps(props: object): void {
  const follow = growing.get(props);
  if (follow !== undefined) follow();
}

export class Elements {
  private node: ViewNode;
  private owner: Owner | null = currentOwner();
  private bound: string[] = [];
  constructor(node: ViewNode) {
    this.node = node;
  }
  /** Prop `name` follows `get` from the first call on. */
  bind(name: string, get: () => any): void {
    if (this.bound.includes(name)) return;
    this.bound.push(name);
    runWithOwner<void>(this.owner, (): void => bindProp(this.node, name, get));
  }
  has(name: string): boolean {
    return this.bound.includes(name);
  }
}

/** The props not sent as they are. */
const special: Set<string> = new Set<string>([
  "ref",
  "canDrop",
  "tooltip",
  "dragPreview",
  "contentStyle",
  "contentClass",
  "panActivation",
  "contextMenu",
  "headerLeftItems",
  "headerRightItems",
  "ios",
  "android",
  "macos",
  "windows",
  "linux",
  "web",
  "desktop",
]);

/** How many elements the app was given. */
let given = 0;

export function refsGiven(): number {
  return given;
}

/** Gives `target` (a signal, set; a function, called) the element `node`,
 * untracked; `false` when it is neither. */
export function giveRef(target: any, node: any): boolean {
  given++;
  if (typeof target !== "function") return false;
  untracked((): void => {
    if (typeof target.set === "function" && typeof target.update === "function") target.set(node);
    else target(node);
  });
  return true;
}

/** Sets a [`special`] prop; `false` when it is sent too. */
function specialProp(node: ViewNode, name: string, value: any): boolean {
  switch (name) {
    case "ref":
      giveRef(value, node);
      return true;
    case "tooltip":
    case "dragPreview":
      // (Given by a function, a component's: followed until what set the
      // prop runs again.)
      if (typeof value !== "function") return false;
      renderEffect((): void => {
        let shown: any = value;
        while (typeof shown === "function") shown = shown();
        keep(node, name, shown);
        setProp(node.id, name, shown);
      });
      return true;
    case "canDrop":
      if (typeof value !== "function") return false;
      setFunctionProp(node.id, name, value, node);
      return true;
    case "contentStyle":
    case "contentClass":
      if (node.tag !== "scroll") return false;
      prop(scrollContent(node), name === "contentStyle" ? "style" : "class", value);
      return true;
    case "panActivation":
      setPanGated(node.id, value !== undefined && value !== null);
      return false;
    case "contextMenu":
    case "headerLeftItems":
    case "headerRightItems":
      setMenuProp(node, name, value);
      return true;
    default:
      platformProps(node, name, value);
      return true;
  }
}

/** `ios={{ … }}` … `desktop={{ … }}`: the props of this platform only, each
 * set on its own; one the next object drops is cleared. */
function platformProps(node: ViewNode, name: string, value: any): void {
  if (!platformApplies(name)) return;
  const keys: string[] = typeof value === "object" && value !== null ? Object.keys(value) : [];
  let map = node.platform;
  if (map === null) {
    map = new Map<string, string[]>();
    node.platform = map;
  }
  const prefix = name === "windows" ? "windows." : "";
  const old = map.get(name);
  if (old !== undefined) for (const k of old) if (!keys.includes(k)) prop(node, prefix + k, undefined);
  for (const k of keys) prop(node, prefix + k, value[k]);
  map.set(name, keys);
}

/** Follows what `get` returns as prop `name`. `made`: an object made by each
 * call (`style={{ … }}`): never the one before, which is not kept for the
 * view's life to compare with. */
export function bindProp(node: ViewNode, name: string, get: () => any, made?: boolean): void {
  if (name === "value" && node.tag === "input") {
    new InputText(node).follow(get);
    return;
  }
  if (made === true) {
    renderEffect((): void => prop(node, name, get()));
    return;
  }
  let first = true;
  let last: any = undefined;
  renderEffect((): void => {
    const value: any = get();
    if (!first && value === last && !setAgain(name, value)) return;
    first = false;
    last = value;
    prop(node, name, value);
  });
}

// ----- events -----

/** The view, or the Rust component, whose event runs (0: none does). */
let eventView = 0;

/** Runs the handler `f` of an event of node `id`. */
export function inEventOf(id: number, f: () => void): void {
  const before = eventView;
  eventView = id;
  try {
    f();
  } finally {
    eventView = before;
  }
}

/** The closest of the node whose event runs and the nodes it is in that `is`
 * accepts: its id (0: none). */
export function closestToEvent(is: (id: number) => boolean): number {
  let at: ViewNode | null = nodeOf(eventView) ?? null;
  while (at !== null && !is(at.id)) at = at.parent;
  return at === null ? 0 : at.id;
}

// ----- what the user types -----

/** What gives an input (or a component with one inside) its text. */
export interface Text {
  text: Computation;
  /** Gives it again. */
  send: () => void;
}

/** What gives the inputs their `value`s, where the app binds them. */
const texts: WeakMap<ViewNode, Text[]> = new WeakMap<ViewNode, Text[]>();
/** The texts of a component's node, once the user typed into an input in it
 * (`runtime/components.ts`). */
let textsOf: ((node: ViewNode) => Text[]) | null = null;

export function setTextsOf(find: (node: ViewNode) => Text[]): void {
  textsOf = find;
}

/** The user typed into input `id`, or into one in the component there: from
 * here on, its own handler first, a write of what its `value` reads, if it is
 * bound, puts it back to that value, one that changes nothing too. */
export function typed(id: number): void {
  const node = nodeOf(id);
  if (node === undefined) return;
  const all = texts.get(node) ?? textsOf?.(node);
  if (all !== undefined) for (const t of all) edited(t.text, t.send);
}

/** What gives input `node` its `value`: an effect of its own, as what the
 * other props read has no part in the text. (An `undefined` never sent is
 * left out, as in [`spread`].) */
class InputText {
  private node: ViewNode;
  private text: Computation | null = null;
  /** What it gave last. */
  last: any = undefined;
  constructor(node: ViewNode) {
    this.node = node;
    // (Found by its id when the user types, handlers or not.)
    crossed(node);
  }
  /** The text is what `get` returns from now on. (A function's props are
   * others on each call: the effect before went with the run that made it.) */
  follow(get: () => any): void {
    const before: any = this.last;
    const old = this.text;
    let text: Computation | null = null;
    text = textEffect((): void => {
      const value: any = get();
      if (value === this.last) return;
      this.last = value;
      prop(this.node, "value", value);
      if (text !== null) answered(text);
    });
    this.text = text;
    const send = (): void => prop(this.node, "value", this.last);
    texts.set(this.node, [{ text, send }]);
    if (old !== null) rebound(old, text, send, this.last === before);
  }
}

/** Whether `props`' own prop `name` is read by a getter. */
function isGetter(props: any, name: string): boolean {
  const own = Object.getOwnPropertyDescriptor(props, name);
  return own !== undefined && own.get !== undefined;
}

export function spread(node: ViewNode, source: any, skip?: any): void {
  const followed = typeof source !== "function";
  const input = node.tag === "input";
  const ownText = followed && input && isGetter(source, "value");
  const text = input && !followed ? new InputText(node) : null;
  const elements = new Elements(node);
  // The values sent, by prop: those that differ are, and those gone are
  // unset. (An `undefined` never sent is left out: a props object has every
  // property its type declares, which would reset and warn of each.)
  let sent: Map<string, any> = new Map<string, any>();
  renderEffect((): void => {
    const s: any = typeof source === "function" ? source() : source;
    if (followed && s !== undefined && s !== null) followProps(s);
    const next: Map<string, any> = new Map<string, any>();
    let given = false;
    for (const k in s) {
      if (k === "children") continue;
      if (skip !== undefined && skip !== null && skip[k] !== undefined) continue;
      if (text !== null && k === "value") {
        given = true;
        text.follow((): any => s.value);
        continue;
      }
      if (ownText && k === "value") continue;
      // (Not one a function gives as a plain value: that is of this call of
      // it, as the handlers beside it are.)
      if (takesElement(k) && (elements.has(k) || isGetter(s, k))) {
        elements.bind(k, (): any => (followed ? source : source())?.[k]);
        continue;
      }
      const value: any = s[k];
      if (value === undefined && !sent.has(k)) continue;
      next.set(k, value);
      if (sent.has(k) && sent.get(k) === value && !setAgain(k, value)) continue;
      prop(node, k, value);
    }
    for (const k of sent.keys()) if (!next.has(k) && !elements.has(k)) prop(node, k, undefined);
    if (text !== null && !given && text.last !== undefined) text.follow((): any => undefined);
    sent = next;
  });
  if (ownText) new InputText(node).follow((): any => source.value);
}
