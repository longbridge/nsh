// `nsh:components`: Rust components of UI sets (`nsh/base`'s `Button`) on
// nshs. A component is a `View` host whose `component` prop names its
// spec; filled slots are holders inside it (`componentSlot`), its value
// props are decoded in Rust by the spec (`setRustProp`), its events come
// as `onNativeEvent` on the host.
import {
  beginProps,
  endProps,
  HeldValue,
  callHeld,
  classCall,
  classDispose,
  componentCall,
  componentSpec,
  moduleCall,
  setEventListener,
  setListened,
  setMakers,
  setRenderListeners,
  setRowsListener,
  setReplyListener,
  setRustProp,
  settled,
  takeBytes,
} from "native:nsh";
import { AnimatedValue } from "nsh:animated";
import { list } from "nsh:list";
import { Redraw, RenderCall, mayRedraw, rendered } from "nsh:redraw";
import { Elements, Text, ViewNode, awaitReply, blobOf, crossed, element, followProps, inEventOf, insert, insertBefore, named, nodeOf, prop, remove, renderRows, replies, setTextsOf, spread, takesElement } from "nsh:dom";
import {
  Cell,
  Computation,
  Owner,
  answered,
  batch,
  currentOwner,
  dispose,
  failed,
  flushWrites,
  guarded,
  memo,
  onCleanup,
  undoWithOwner,
  renderEffect,
  root,
  runWithOwner,
  textEffect,
  track,
  untracked,
  write,
} from "nsh-reactive";

/** What a component written in Rust takes (`Specs::describe`). */
interface Spec {
  slots: string[];
  items: any;
  events: string[];
  /** Its ref's methods: names, and whether they return promises. */
  methods: any[];
  children: boolean;
  lazy: boolean;
  /** The props that are values. */
  keys: string[];
  /** Of each of `keys`, whether it is the component's own (else a view's). */
  own: boolean[];
}

const specs: Map<string, Spec> = new Map<string, Spec>();

function specOf(name: string): Spec {
  let spec = specs.get(name);
  if (spec === undefined) {
    const text = componentSpec(name);
    if (text === "") throw new Error(`no component ${name}`);
    spec = JSON.parse<Spec>(text);
    specs.set(name, spec);
  }
  return spec;
}

function handlerName(event: string): string {
  return "on" + event.charAt(0).toUpperCase() + event.slice(1);
}

/** Method `method` of the ref of component `name` on `node`, run by the
 * core in order with the UI (`void` methods). */
export function componentOp(name: string, method: string, node: ViewNode, args: unknown[]): void {
  flushWrites();
  componentCall(name, method, node.id, args, false);
}

/** Method `method` of the ref of component `name` on `node`: a promise of
 * its answer. */
export function componentAsync<R>(name: string, method: string, node: ViewNode, args: unknown[]): Promise<R> {
  flushWrites();
  return later<R>((): any => componentCall(name, method, node.id, args, true));
}

/** Whether `props` has `key`, without reading it (a getter's elements are
 * made each read). */
export function hasProp(props: any, key: string): boolean {
  return Object.keys(props).includes(key);
}

/** What was rendered for a prop and key, in a holder the core places. */
class Rendered {
  holder: ViewNode;
  dispose: () => void;
  inline: boolean;
  /** Shows another value (`null`: the function threw and is called anew). */
  update: ((f: any, value: any, spread: boolean) => void) | null;
  constructor(holder: ViewNode, dispose: () => void, inline: boolean, update: ((f: any, value: any, spread: boolean) => void) | null) {
    this.holder = holder;
    this.dispose = dispose;
    this.inline = inline;
    this.update = update;
  }
}

/** What a component with lazy children does: nothing of them is shown, they
 * are, or they are on their way out. */
const GONE = 0;
const SHOWN = 1;
const CLOSING = 2;
/** The event a popup reports as the user opens or closes it. */
const OPEN_CHANGE = "openChange";

/** What the core's events of a component need. */
class ComponentHost {
  node: ViewNode;
  name: string;
  spec: Spec;
  props: any;
  /** The values of `spec.keys` sent last. */
  sent: any[] = [];
  /** What gives it its texts, by the index of their keys, once the user typed
   * into an input in it. */
  texts: Map<number, Text> | null = null;
  /** What it was made under: its handlers' failures go to the error
   * boundary there, and what its render functions make sees its context. */
  owner: Owner | null = currentOwner();
  /** What its render functions rendered, by slot (prop U+001F key). */
  renders: Map<string, Rendered> = new Map<string, Rendered>();
  /** Whether the core places its lazy children: `GONE`, `SHOWN` or
   * `CLOSING`. */
  children: Cell<number> | null = null;
  constructor(node: ViewNode, name: string, spec: Spec, props: any) {
    this.node = node;
    this.name = name;
    this.spec = spec;
    this.props = props;
  }

  listens(name: string): boolean {
    if (this.children !== null && name === OPEN_CHANGE) return true;
    return typeof this.props[handlerName(name)] === "function";
  }

  event(name: string, data: any): void {
    // Its lazy children hear that it closed before the app, which may clear
    // what they read, and that it opened after it, which may set that.
    const children = name === OPEN_CHANGE ? this.children : null;
    const open: any = children === null ? undefined : data?.open;
    if (open === false) this.opened(false);
    try {
      const handler: any = this.props[handlerName(name)];
      if (typeof handler === "function") handler(data);
    } finally {
      if (open === true) this.opened(true);
    }
  }

  /** The component said that it is open, or not, while its children are
   * there. */
  private opened(open: boolean): void {
    const children = this.children;
    if (children !== null && children.value !== GONE) write<number>(children, open ? SHOWN : CLOSING);
  }

  /** Whether it is closed already, on its way out: by its `open` when the app
   * gives one, else by the last `openChange` it reported. */
  private closing(children: Cell<number>): boolean {
    const open: any = this.props.open;
    if (open !== undefined && open !== null) return !open;
    track(children);
    return children.value === CLOSING;
  }

  /** What it shows as its lazy children: `props.children` while they are
   * shown, read again when what the expression reads changes, but not while
   * it closes: `user.set(null)` closes `<Sheet open={user() !==
   * null}>{card(user()!)}</Sheet>`, whose child has no user to show then. The
   * child stays as it is until the component is gone, or is read again when it
   * opens again before. */
  lazyChildren(children: Cell<number>): () => any {
    const when = memo<boolean>(
      (): boolean => {
        track(children);
        return children.value !== GONE;
      },
      null,
      false,
    );
    // What the children were made under. Not the memo's own: a run of the
    // memo would dispose them before it knows that they stay.
    let made: Owner | null = null;
    const release = (): void => {
      const o = made;
      made = null;
      if (o !== null) dispose(o);
    };
    onCleanup(release);
    return memo<any>(
      (last: any): any => {
        if (!when()) {
          release();
          return undefined;
        }
        // (Untracked: opening again reads children that stayed as they are
        // only when something they read changed meanwhile. Then something
        // did: tracked, so that opening again runs this again.)
        if (made !== null && untracked<boolean>((): boolean => this.closing(children))) {
          this.closing(children);
          return last;
        }
        release();
        const o = new Owner(currentOwner());
        try {
          const shown: any = runWithOwner<any>(o, (): any => this.props.children);
          made = o;
          return shown;
        } catch (e) {
          dispose(o);
          throw e;
        }
      },
      null,
      false,
    );
  }

  /** Sends the value of prop `i` of `spec.keys`. */
  send(i: number, value: any): void {
    const key = this.spec.keys[i];
    if (this.spec.own[i]) setRustProp(this.node.id, this.name, key, value, this.node);
    else if (value !== undefined || i < this.sent.length) prop(this.node, key, value);
  }

  /** The user typed into an input in it: from here on, a write of what a text
   * or a number the app gives it reads gives it to the component again. One
   * effect reads all the props and cannot tell which of them a write was for,
   * so each of these gets an effect of its own, the first time the user types
   * with it given: a component no one types into has none. */
  typed(): Text[] {
    let texts = this.texts;
    if (texts === null) {
      texts = new Map<number, Text>();
      this.texts = texts;
    }
    for (let i = 0; i < this.sent.length; i++) {
      const kind = typeof this.sent[i];
      if (!this.spec.own[i] || (kind !== "string" && kind !== "number") || texts.has(i)) continue;
      texts.set(i, this.textOf(i));
    }
    return [...texts.values()];
  }

  private textOf(i: number): Text {
    const key = this.spec.keys[i];
    let last: any = undefined;
    let text: Computation | null = null;
    // (It gives nothing: the effect of all the props does.)
    text = runWithOwner<Computation>(this.owner, (): Computation =>
      textEffect((): void => {
        const value: any = this.props[key];
        if (value !== last && text !== null) answered(text);
        last = value;
      }),
    );
    const send = (): void => {
      beginProps();
      try {
        this.send(i, last);
      } finally {
        endProps();
      }
    };
    return { text, send };
  }

  /** Renders `value` for `slot` with `given`, a function the component
   * holds (`once`: called once, with props reading the latest value), else
   * (`undefined`) with prop `name`'s: in the slot's holder, made the first time. */
  render(name: string, slot: string, value: any, spread: boolean, inline: boolean, given: any, once: boolean): void {
    const f: any = given === undefined ? this.props[name] : given;
    if (typeof f !== "function") return;
    const old = this.renders.get(slot);
    const again = old !== undefined && old.inline === inline ? old.update : null;
    if (again !== null) {
      again(f, value, spread);
      return;
    }
    if (old !== undefined) this.unrender(slot);
    runWithOwner<void>(this.owner, (): void => {
      root<void>((dispose: () => void): void => {
        const holder = element(inline ? "text" : "view");
        prop(holder, "componentRender", slot);
        let update: ((f: any, value: any, spread: boolean) => void) | null = null;
        try {
          update = once ? renderedOnce(holder, f, value) : renderedEach(holder, f, value, spread);
        } catch (e) {
          failed(e);
        }
        // (Empty when `f` threw: the core does not measure the row the
        // holder is for before it is there.)
        insertBefore(this.node, holder, null);
        this.renders.set(slot, new Rendered(holder, dispose, inline, update));
      });
    });
  }

  /** What was rendered for `slot` goes. */
  unrender(slot: string): void {
    const r = this.renders.get(slot);
    if (r === undefined) return;
    this.renders.delete(slot);
    r.dispose();
    remove(this.node, r.holder);
  }

  dispose(): void {
    const all = [...this.renders.values()];
    this.renders.clear();
    for (const r of all) r.dispose();
  }
}

/** The call whose result a holder shows, and what shows the next one's
 * (made for the second, if at all). */
class Shows extends Cell<RenderCall> {
  redraw: Redraw | null = null;
}

/** Shows `f(value)` in `holder`; the function returned shows another. */
function renderedEach(holder: ViewNode, f: any, value: any, spread: boolean): (f: any, value: any, spread: boolean) => void {
  const shown = new Shows(new RenderCall(f, value, spread), null, true);
  const draw = (): any => {
    const redraw = shown.redraw;
    return redraw === null ? rendered(shown.value) : redraw.draw(shown.value);
  };
  const place = insert(
    holder,
    memo<any>(
      (): any => {
        track(shown);
        try {
          return untracked<any>(draw);
        } catch (e) {
          failed(e);
          return undefined;
        }
      },
      null,
      true,
    ),
  );
  return (f: any, value: any, spread: boolean): void => {
    if (shown.redraw === null && mayRedraw(place)) shown.redraw = new Redraw(place);
    write<RenderCall>(shown, new RenderCall(f, value, spread));
  };
}

/** Shows `f(props)` in `holder`, the props reading the latest value; the
 * function returned gives them another. */
function renderedOnce(holder: ViewNode, f: any, first: any): (f: any, value: any, spread: boolean) => void {
  if (instanceClass(first) !== undefined) {
    const follower = follow(first);
    insert(holder, untracked<any>((): any => f(follower.object)));
    return (f: any, value: any, spread: boolean): void => follower.give(value);
  }
  const latest = new Cell<any>(first, null, true);
  const props: any = {};
  // (The properties of the first value, and those another adds.)
  const define = (value: any): void => {
    for (const key in value) {
      if (hasProp(props, key)) continue;
      Object.defineProperty(props, key, {
        get: (): any => {
          track(latest);
          const now: any = latest.value;
          return now === null || now === undefined ? undefined : now[key];
        },
        enumerable: true,
        configurable: true,
      });
    }
  };
  define(first);
  insert(holder, untracked<any>((): any => f(props)));
  return (f: any, value: any, spread: boolean): void => {
    define(value);
    write<any>(latest, value);
  };
}

/** How a value is rendered (`src/calls.rs`): it is the function's
 * arguments; into a span; once, with props reading the latest value. */
const SPREAD = 1;
const INLINE = 2;
const ONCE = 4;

/** The Rust components there are. */
const componentHosts: WeakMap<ViewNode, ComponentHost> = new WeakMap();

/** The component of node `id`, if it is there. */
function hostOf(id: number): ComponentHost | undefined {
  const node = nodeOf(id);
  return node === undefined ? undefined : componentHosts.get(node);
}

/** Runs `run` with the component of node `id`, if it is there. */
function onHost(id: number, run: (host: ComponentHost) => void): void {
  const host = hostOf(id);
  if (host !== undefined) guarded(host.owner, (): void => run(host));
}

setEventListener(
  (id: number, name: string): boolean => {
    const host = hostOf(id);
    return host !== undefined && host.listens(name);
  },
  (id: number, name: string, data: any): void => {
    onHost(id, (host: ComponentHost): void => inEventOf(id, (): void => host.event(name, data)));
  },
);

setRenderListeners(
  (id: number, name: string, slot: string, value: any, given: any, how: number): void => {
    // (Not [`onHost`], with a function more for each cell.)
    const host = hostOf(id);
    if (host === undefined) return;
    guarded(host.owner, (): void =>
      host.render(name, slot, value, (how & SPREAD) !== 0, (how & INLINE) !== 0, given, (how & ONCE) !== 0),
    );
  },
  (id: number, slot: string): void => {
    onHost(id, (host: ComponentHost): void => host.unrender(slot));
  },
  (id: number, placed: boolean): void => {
    onHost(id, (host: ComponentHost): void => {
      const children = host.children;
      if (children !== null) write<number>(children, placed ? SHOWN : GONE);
    });
  },
);

setTextsOf((node: ViewNode): Text[] => componentHosts.get(node)?.typed() ?? []);

// The rows of `<Each>`s the core asks for.
setRowsListener((ids: number[]): void => batch((): void => renderRows(ids)));

/** The props of a list a component with rows passes on. */
const ITEMS_PROPS: string[] = [
  "each",
  "children",
  "keyExtractor",
  "itemType",
  "estimatedItemSize",
  "stickyHeaderIndices",
  "initialScrollIndex",
  "initialScrollAtEnd",
  "onViewableItemsChange",
  "viewabilityConfig",
  "refreshing",
  "onRefresh",
  "onLoadMore",
  "loadMoreThreshold",
  "onLoadMoreAtStart",
  "loadMoreAtStartThreshold",
  "header",
  "footer",
  "empty",
];

/** The app's rows as a list, in the slot `slot` of a component. */
function itemsOf(props: any, slot: string): ViewNode {
  const given: any = {};
  for (const key of ITEMS_PROPS) {
    if (!hasProp(props, key)) continue;
    Object.defineProperty(given, key, { get: (): any => props[key], enumerable: true, configurable: true });
  }
  const made: any = list<any>(given);
  prop(made, "componentSlot", slot);
  return made;
}

export function rustComponent(name: string, props: any, makeRef?: (node: ViewNode) => unknown): ViewNode {
  const spec = specOf(name);
  const given: Set<string> = new Set<string>(Object.keys(props));
  const node = element("view");
  prop(node, "component", name);
  let anchor: ViewNode | undefined = undefined;
  const slots = spec.slots;
  for (const slot of slots) {
    if (!given.has(slot)) continue;
    const holder = element("view");
    prop(holder, "componentSlot", slot);
    insert(holder, memo<any>((): any => props[slot], null, true));
    insertBefore(node, holder, null);
    if (anchor === undefined) anchor = holder;
  }
  if (spec.items !== null) {
    const holder = itemsOf(props, spec.items);
    insertBefore(node, holder, null);
    if (anchor === undefined) anchor = holder;
  }
  const events = spec.events;
  // The events the app handles, a bit each (`event_bit`).
  let heard = 0;
  for (let i = 0; i < events.length; i++) {
    if (given.has(handlerName(events[i]))) heard |= 1 << Math.min(i, 15);
  }
  const handles = heard !== 0;
  // (The core tells other Rust components too what the app listens to.)
  if (handles) setListened(node.id, heard);
  const takesChildren: boolean = spec.children && given.has("children");
  const lazy: boolean = spec.lazy && takesChildren;
  // (Any may be asked to render: with a function in a prop's data, a table
  // column's `renderCell`, or one an object it is given holds, the node
  // views of an editor.)
  const host = new ComponentHost(node, name, spec, props);
  if (lazy) host.children = new Cell<number>(GONE, null, false);
  componentHosts.set(node, host);
  crossed(node);
  onCleanup((): void => {
    componentHosts.delete(node);
    host.dispose();
    if (handles) setListened(node.id, 0);
  });
  // One effect reads every prop and sends those that changed.
  const keys = spec.keys;
  const own = spec.own;
  const prev = host.sent;
  const elements = new Elements(node);
  renderEffect((): void => {
    // (What one update writes, the component sees at once.)
    // (A prop whose conversion fails holds back no other: its error comes
    // after them.)
    followProps(props);
    let failed: Error | undefined = undefined;
    beginProps();
    try {
      for (let i = 0; i < keys.length; i++) {
        const key = keys[i];
        if (!own[i] && takesElement(key)) {
          if (given.has(key) || hasProp(props, key)) elements.bind(key, (): any => props[key]);
          prev[i] = undefined;
          continue;
        }
        const value: any = props[key];
        if (i < prev.length && prev[i] === value) continue;
        if (own[i]) {
          try {
            host.send(i, value);
          } catch (e) {
            failed ??= e;
          }
        } else {
          host.send(i, value);
        }
        prev[i] = value;
      }
    } finally {
      endProps();
    }
    if (failed !== undefined) throw failed;
  });
  if (typeof props.ref === "function") {
    // (The ref of a component with methods: an object of its own, which
    // the set's module makes when the declarations name its type.)
    const methods: any[] = spec.methods;
    const target: any = methods.length === 0 ? node : makeRef !== undefined ? makeRef(node) : { node: node };
    untracked((): void => {
      // (Read, then called: a merged props object's `ref` is a property,
      // not a method.)
      const ref: any = props.ref;
      ref(target);
    });
  }
  if (takesChildren) {
    // (A memo: it runs again only when what the children's expression reads
    // changes, not each time what they show does.)
    const placed = host.children;
    insert(node, placed === null ? memo<any>((): any => props.children, null, true) : host.lazyChildren(placed), anchor);
  }
  return node;
}

/** A host element a UI set exports (`nsh/base`'s `Input`). */
export function hostComponent<P>(tag: string, children: boolean): (props: P) => any {
  return (p: P): any => {
    const props: any = p;
    const node = element(tag);
    spread(node, props);
    if (children && hasProp(props, "children")) {
      insert(node, (): any => props.children);
    }
    return node;
  };
}

// ----- module functions and classes of UI sets (`AlertDialog.show`, `Account`) -----
// Arguments and results cross as they are (`src/bridge.rs`, which reads and
// makes the values); errors are thrown by the native functions.

/** The id the next `new` of a class wraps (0: it makes an instance). */
let wrapping = 0;

/** The id a class's constructor wraps, if Rust made the instance (0: none). */
export function takeWrapped(): number {
  const w = wrapping;
  wrapping = 0;
  return w;
}

/** The objects of the classes, by name: made for an instance's id. */
const makers: Map<string, (id: number) => object> = new Map();
/** The objects of the instances, by id: one object each, while it lives. */
const objects: Map<number, WeakRef<object>> = new Map();

/** Registers class `name`: `make` makes an object for an id. */
export function registerClass(name: string, make: (id: number) => object): void {
  makers.set(name, (id: number): object => {
    wrapping = id;
    const o = make(id);
    wrapping = 0;
    classes.set(o, name);
    return o;
  });
}
/** The class of the objects of instances Rust made. */
const classes: WeakMap<object, string> = new WeakMap();

function instanceClass(o: any): string | undefined {
  return typeof o === "object" && o !== null ? classes.get(o) : undefined;
}

/** An object of `first`'s class that is the instance given last: what reads
 * it runs again when it is given another. */
class Follower {
  object: any;
  private shown: Cell<any>;
  constructor(object: any, first: any) {
    this.object = object;
    this.shown = new Cell<any>(first, null, false);
  }
  give(o: any): void {
    this.object.$instance = o.$instance;
    write<any>(this.shown, o);
  }
  track(): void {
    track(this.shown);
  }
}
const followers: WeakMap<object, Follower> = new WeakMap();
/** Whether there are any followers ([`classCall`]s look for one then). */
let following = false;
/** Whether the object being made only follows an instance. */
let borrowing = false;

function follow(first: any): Follower {
  const name = instanceClass(first);
  const make = name === undefined ? undefined : makers.get(name);
  if (make === undefined) throw new TypeError("not an instance of a class");
  borrowing = true;
  const object = make(first.$instance);
  borrowing = false;
  const follower = new Follower(object, first);
  followers.set(object, follower);
  following = true;
  return follower;
}

/** Makes `o` the object of instance `id`: what it holds of the instance. */
export function adopt(id: number, o: object): HeldValue {
  if (borrowing) return new HeldValue("none", 0);
  if (objects.size >= swept * 2 + 64) {
    for (const [k, r] of objects) if (r.deref() === undefined) objects.delete(k);
    swept = objects.size;
  }
  objects.set(id, new WeakRef<object>(o));
  return new HeldValue("instance", id);
}
/** How many objects were alive when the dead ones were last left out. */
let swept = 0;

/** `v[name](...args)`. (The standard library's methods are called by a name
 * known as the program compiles: those Rust calls.) */
function invoke(v: any, name: string, args: any[]): any {
  switch (name) {
    case "search":
      return v.search(args[0]);
    case "toString":
      return v.toString();
    case "toISOString":
      return v.toISOString();
  }
  switch (args.length) {
    case 0:
      return v[name]();
    case 1:
      return v[name](args[0]);
    case 2:
      return v[name](args[0], args[1]);
    default:
      return v[name](args[0], args[1], args[2]);
  }
}

/** The function that iterates async iterable `v` for Rust
 * (`JsHost::chunk_puller`), `null` when it is none: given `false`, a promise
 * of the next result, the iteration beginning with the first; given `true`,
 * it ends one that began and is not over. */
function chunksOf(v: any): any {
  if (typeof v !== "object" || v === null) return null;
  const own: any = v[Symbol.asyncIterator];
  if (own === undefined || own === null) return null;
  let iterator: any = null;
  let started = false;
  return async (end: any): Promise<any> => {
    if (end) {
      const left: any = iterator;
      iterator = null;
      try {
        if (left !== null && typeof left.return === "function") await left.return();
      } catch (e) {
        // The app is told why it ended.
      }
      return undefined;
    }
    if (!started) {
      started = true;
      iterator = v[Symbol.asyncIterator]();
    }
    try {
      const result: any = await iterator.next();
      // (No result at all is Rust's to refuse, and then to end.)
      if (result?.done) iterator = null;
      return result;
    } catch (e) {
      iterator = null;
      throw e;
    }
  };
}

setMakers({
  bytes: (): any => new Uint8Array(__adoptBytes(takeBytes())),
  date: (ms: number): any => new Date(ms),
  error: (cls: string, message: string, fields: any): any => {
    const e: Error = cls === "TypeError" ? new TypeError(message) : cls === "RangeError" ? new RangeError(message) : new Error(message);
    const out: any = e;
    for (const k in fields) out[k] = fields[k];
    return e;
  },
  // A Rust function (`Storage.on`'s unsubscribe).
  function: (id: number): any => {
    const f = new HeldValue("function", id);
    return (): void => callHeld(f);
  },
  // A signal Rust writes (an `Accessor<T>`): its reader and its writer,
  // which does not keep it.
  signal: (value: any): any => {
    const cell = new Cell<any>(value, null, true);
    const kept = new WeakRef<Cell<any>>(cell);
    const read = (): any => {
      track(cell);
      return cell.value;
    };
    const set = (next: any): boolean => {
      const c = kept.deref();
      if (c === undefined) return false;
      write(c, next);
      return true;
    };
    return [read, set];
  },
  instance: (cls: string, id: number): any => {
    const known = objects.get(id)?.deref();
    if (known !== undefined) return known;
    const make = makers.get(cls);
    if (make === undefined) throw new TypeError(`no class ${cls}`);
    return make(id);
  },
  blob: (handle: number, type: string, size: number, name: string | null, lastModified: number): any =>
    blobOf(handle, size, type, name, lastModified),
  crossed: (node: any): void => {
    crossed(node);
    named(node);
  },
  node: (id: number): any => nodeOf(id) ?? null,
  animated: (id: number, kept: number): any => AnimatedValue.wrap(id, new HeldValue("kept", kept)),
  cleanup: (f: () => void): void => undoWithOwner(f),
  iterate: (v: any): any => {
    if (Array.isArray(v)) return v;
    if (typeof v !== "object" || v === null || typeof v[Symbol.iterator] !== "function") return null;
    const out: any[] = [];
    for (const x of v) out.push(x);
    return out;
  },
  chunks: chunksOf,
  invoke: invoke,
  // A promise of what a test's stand-in answers, for an export that gives
  // its value at once.
  answer: (call: number): any => awaitReply<any>(call),
  // Tells Rust how promise `p` settles, as `id`.
  settle: (p: any, id: number): void => {
    const promise: Promise<any> = p;
    promise.then(
      (v: any): void => settled(id, true, v),
      (e: any): void => settled(id, false, e),
    );
  },
  then: (p: any): any => {
    const promise: Promise<any> = p;
    return (done: any, failed: any): any => promise.then(done, failed);
  },
  handled: (p: any): void => {
    const promise: Promise<any> = p;
    promise.catch((): void => {});
  },
});

setReplyListener((call: number, ok: boolean, value: any): void => {
  const r = replies.get(call);
  if (r === undefined) return;
  replies.delete(call);
  if (ok) r.resolve(value);
  else r.reject(value);
});

/** A promise of the core's answer to the call `run` makes. */
export function later<R>(run: () => any): Promise<R> {
  try {
    const call: any = run();
    // (A test's stand-in for it, in an array: `src/calls.rs`' `stand_in`.)
    if (typeof call !== "number") return Promise.resolve(call[0]);
    return awaitReply<R>(call);
  } catch (e) {
    return Promise.reject(e);
  }
}

/** A module function run in the call: its value, or what it throws. */
export function rustSync<R>(module: string, name: string, args: unknown[]): R {
  return moduleCall(module, name, args, false);
}

/** A module function the core runs, whose answer nothing waits for. */
export function rustOp(module: string, name: string, args: unknown[]): void {
  moduleCall(module, name, args, false);
}

/** A module function the core runs: a promise of its answer. */
export function rustAsync<R>(module: string, name: string, args: unknown[]): Promise<R> {
  return later<R>((): any => moduleCall(module, name, args, true));
}

/** A new instance of class `cls`: its id. */
export function classNew(cls: string, args: unknown[]): number {
  return classCall(cls, "", "new", undefined, args, false);
}

/** A class's member (`kind`: `method`, `get`, `set`, `static`) run in the call. */
export function classSync<R>(cls: string, name: string, kind: string, self: unknown, args: unknown[]): R {
  if (following && kind === "get") {
    const o: any = self;
    followers.get(o)?.track();
  }
  return classCall(cls, name, kind, self, args, false);
}

/** A class's `async` member: a promise of the core's answer. */
export function classAsync<R>(cls: string, name: string, kind: string, self: unknown, args: unknown[]): Promise<R> {
  return later<R>((): any => classCall(cls, name, kind, self, args, true));
}

/** Frees instance `id` (`dispose()`). */
export function classFree(id: number): void {
  objects.delete(id);
  classDispose(id);
}
