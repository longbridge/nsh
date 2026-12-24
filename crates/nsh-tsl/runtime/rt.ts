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
import type { Bounds, InputRef, JSX, ListRef, NativeComponentRef, Point, RevealOptions, ScrollRef, VideoRef, WebViewRef } from "nsh:types";
import { installWeb } from "nsh:web";
// The declarations' types (that module imports `nsh:impl`, which imports this
// one: types only).
import type { ListProps, ListSlot, ReadonlyListSource } from "nsh:decl.d.ts";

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
  constructor(id: number, tag: string) {
    this.id = id;
    this.tag = tag;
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
    notYet("measure()");
    return Promise.resolve(null);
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
export const rootNode: ViewNode = new ViewNode(1, "root");
let nextId = 2;

function newId(): number {
  const id = nextId;
  nextId += 2;
  return id;
}

export function element(tag: string): ViewNode {
  const n = new ViewNode(newId(), tag);
  create(n.id, tag);
  return n;
}

function textOf(v: any): string {
  if (v === undefined || v === null || v === true || v === false) return "";
  return String(v);
}

export function text(value: any): ViewNode {
  const n = new ViewNode(newId(), "#text");
  createText(n.id, textOf(value));
  return n;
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

function sameNodes(a: ViewNode[], b: ViewNode[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

/** Puts `next` in `parent` where `current` was (before `marker`). */
function replace(parent: ViewNode, current: ViewNode[], next: ViewNode[], marker: number): void {
  if (sameNodes(current, next)) return;
  // `current` a prefix of `next` (rows added at the end): only the new.
  let prefix = current.length <= next.length;
  for (let i = 0; prefix && i < current.length; i++) if (current[i] !== next[i]) prefix = false;
  if (prefix) {
    for (let i = current.length; i < next.length; i++) insertNode(parent.id, next[i].id, marker);
    return;
  }
  // `next` in `current`'s order with some gone (a page popped, a dialog
  // closed): only those removed.
  let kept = 0;
  for (let i = 0; i < current.length && kept < next.length; i++) if (current[i] === next[kept]) kept++;
  if (kept === next.length) {
    kept = 0;
    for (const c of current) {
      if (kept < next.length && c === next[kept]) kept++;
      else removeNode(parent.id, c.id);
    }
    return;
  }
  for (const c of current) removeNode(parent.id, c.id);
  for (const n of next) insertNode(parent.id, n.id, marker);
}

function reconcile(parent: ViewNode, value: any, current: ViewNode[], marker: number): ViewNode[] {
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
  const before = marker === undefined ? 0 : marker.id;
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
    insertNode(parent.id, child.id, 0);
    return;
  }
  insert(parent, child);
}

// ----- props -----

const handlers: Map<number, Map<string, any>> = new Map<number, Map<string, any>>();

function isHandler(name: string): boolean {
  if (name.length < 3 || !name.startsWith("on")) return false;
  const c = name.charCodeAt(2);
  return c >= 65 && c <= 90;
}

function setHandler(node: ViewNode, name: string, value: any): void {
  setHandlerOf(node.id, name, value);
}

/** A handler of the root (id 1: `onBackPress`, `onBackProgress`), or none
 * (`undefined`). */
export function setRootHandler(name: string, value: any): void {
  setHandlerOf(1, name, value);
}

function setHandlerOf(id: number, name: string, value: any): void {
  let map = handlers.get(id);
  const had = map !== undefined && map.has(name);
  const has = typeof value === "function";
  if (has) {
    if (map === undefined) {
      map = new Map<string, any>();
      handlers.set(id, map);
    }
    map.set(name, value);
  } else if (map !== undefined) {
    map.delete(name);
  }
  if (had !== has) listen(id, name, has);
}

function json(v: any): string {
  if (v === undefined) return "";
  const s: any = JSON.stringify(v);
  return s === undefined ? "" : s;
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
  setProp(node.id, name, json(value));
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

/** The core's events, delivered to the node's handler (`onPress`). */
setDispatcher((id: number, name: string, payload: string): void => {
  const map = handlers.get(id);
  if (map === undefined) return;
  const handler = map.get(name);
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
        const next: Row<T>[] = [];
        for (let i = 0; i < items.length; i++) {
          const item = items[i];
          const k: unknown = key === undefined ? item : key(item);
          let found = -1;
          for (let j = 0; j < old.length; j++) {
            if (!used[j] && old[j].key === k) {
              found = j;
              break;
            }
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
    sources.push((): any => (typeof p === "function" ? p() : p));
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
    insertNode(n.id, c.id, 0);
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
