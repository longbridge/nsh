// `nsh:dom`: the renderer's nodes. Host elements are nodes the core is told
// of through `native:nsh` (ops); dynamic children and props are render
// effects of the reactive graph (`nsh-reactive`).
import {
  create,
  createText,
  createPlaceholder,
  setText,
  insertNode,
  removeNode,
  setProp,
  listen,
  measureNode,
  nodeCommand,
  evaluateScript,
  setForget,
  Held,
} from "native:nsh";
import { Owner, currentOwner, memo, renderEffect, untracked } from "nsh-reactive";
import { platformApplies } from "native:nsh-desktop";
import { MenuFunctions, forgetMenus, setMenuProp } from "nsh:menus";
import { forgetTouches, isTouchHandler, setPanGated, touchHandlerChanged, touchRemoved, touchesFollowed } from "nsh:touch";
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

/** A host element (or text) the core knows by its id: what `ref` gets
 * (`ViewRef` and the refs of the elements). */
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
  /** Sends command `name` to the node's view, in order with the changes
   * made before it. */
  private send(name: string, arg?: unknown): void {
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

/** A row of an `<Each>` not rendered yet: what renders it, where its
 * placeholder is. */
interface PendingRow {
  /** Renders the row: its nodes when they are one node. */
  render: () => ViewNode | null;
  node: ViewNode;
  place: Shown | null;
  /** Its index there. */
  at: number;
}

/** The rows waiting, by their placeholders' ids. */
const pendingRows: Map<number, PendingRow> = new Map<number, PendingRow>();

/** What stands for a row `render` makes once the core asks for it: when it
 * comes near the viewport of the scroll view culling it. */
export function placeholder(render: () => ViewNode | null): ViewNode {
  const id = newId();
  createPlaceholder(id);
  const node = new ViewNode(id, "#placeholder", new Held(id));
  pendingRows.set(id, { render, node, place: null, at: 0 });
  return node;
}

/** The row of placeholder `node` goes without having been rendered. */
export function dropPlaceholder(node: ViewNode): void {
  pendingRows.delete(node.id);
}

/** Renders the rows of placeholders `ids`, each in its place. */
export function renderRows(ids: number[]): void {
  for (const id of ids) {
    const row = pendingRows.get(id);
    if (row === undefined) continue;
    pendingRows.delete(id);
    const node = row.render();
    const place = row.place;
    if (node === null || place === null || place.nodes[row.at] !== row.node) continue;
    insertBefore(place.parent, node, row.node);
    remove(place.parent, row.node);
    place.nodes[row.at] = node;
  }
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

/** Puts `child` in `parent` before `before` (`null`: at the end), wherever
 * it was. */
export function insertBefore(into: ViewNode, child: ViewNode, before: ViewNode | null): void {
  const parent = holderOf(into, child);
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
export function remove(from: ViewNode, child: ViewNode): void {
  const parent = holderOf(from, child);
  if (child.parent !== parent) return;
  if (touchesFollowed()) touchRemoved(child);
  unlink(child);
  removeNode(parent.id, child.id);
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
    else if (c.parent === holderOf(parent, c)) kept.push(place);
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
class Shown {
  nodes: ViewNode[] = [];
  parent: ViewNode;
  marker: ViewNode | null;
  constructor(parent: ViewNode, marker: ViewNode | null) {
    this.parent = parent;
    this.marker = marker;
  }
  show(value: any): void {
    const nodes = reconcile(this.parent, value, this.nodes, this.marker);
    this.nodes = nodes;
    if (pendingRows.size === 0) return;
    for (let i = 0; i < nodes.length; i++) {
      if (nodes[i].tag !== "#placeholder") continue;
      const row = pendingRows.get(nodes[i].id);
      if (row !== undefined) {
        row.place = this;
        row.at = i;
      }
    }
  }
}

/** Children, followed when they may change. */
export function insert(parent: ViewNode, value: any, marker?: ViewNode): void {
  const shown = new Shown(parent, marker === undefined ? null : marker);
  if (typeof value === "function") follow(value, shown);
  else if (changes(value)) followItems(value, shown);
  else shown.show(value);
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

export function setHandler(node: ViewNode, name: string, value: any): void {
  const id = node.id;
  let map = node.handlers;
  const had = map !== null && map.has(name);
  const has = typeof value === "function";
  if (has) {
    if (map === null) {
      map = new Map<string, any>();
      node.handlers = map;
      node.owner = currentOwner();
      if (node !== rootNode) listening.set(id, new WeakRef<ViewNode>(node));
    }
    map.set(name, value);
  } else if (map !== null) {
    map.delete(name);
  }
  if (had === has) return;
  if (isTouchHandler(name)) {
    // The touch and responder handlers: the view listens to touches
    // (`onTouch`) while it has any.
    if (touchHandlerChanged(id, has)) listen(id, "onTouch", has);
    return;
  }
  listen(id, name, has);
}

export function prop(node: ViewNode, name: string, value: any): void {
  if (isHandler(name)) {
    setHandler(node, name, value);
    return;
  }
  if (special.has(name) && specialProp(node, name, value)) return;
  const held = HELD.has(name);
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

/** Keeps `value` with `node`, in place of what it kept as `name` (nothing,
 * for a value that is no object). */
export function keep(node: ViewNode, name: string, value: any): void {
  if (typeof value === "object" && value !== null) {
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

/** The props not sent as they are. */
const special: Set<string> = new Set<string>([
  "ref",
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

/** Gives `target` (a signal, set; a function, called) the element `node`,
 * untracked; `false` when it is neither. */
export function giveRef(target: any, node: any): boolean {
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

export function spread(node: ViewNode, source: any, skip?: any): void {
  // The values sent, by prop: those that differ are, and those gone are
  // unset. (An `undefined` never sent is left out: a props object has every
  // property its type declares, which would reset and warn of each.)
  let sent: Map<string, any> = new Map<string, any>();
  renderEffect((): void => {
    const s: any = typeof source === "function" ? source() : source;
    const next: Map<string, any> = new Map<string, any>();
    for (const k in s) {
      if (k === "children") continue;
      if (skip !== undefined && skip !== null && skip[k] !== undefined) continue;
      const value: any = s[k];
      if (value === undefined && !sent.has(k)) continue;
      next.set(k, value);
      if (sent.has(k) && sent.get(k) === value && !setAgain(k, value)) continue;
      prop(node, k, value);
    }
    for (const k of sent.keys()) if (!next.has(k)) prop(node, k, undefined);
    sent = next;
  });
}
