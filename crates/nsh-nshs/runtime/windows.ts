// `nsh:windows`: the app's windows (`nsh/desktop`'s `<Window>`,
// `Window.open`, `WindowRef`, `currentWindow()`, ...) and its displays, as
// nsh-js's `window.rs`. A window is a dialog root (a `modal` node) the
// platform shows in a window of its own, rendered from the app's one
// engine. Off the desktops there are none: `<Window>` renders its content
// in the app's one surface, `currentWindow()` is that surface and
// `windows()` lists it.
//
// The attributes, the options and the requests are the core's types: the
// host side (`src/desktop.rs`) decodes them from the values given it.
import {
  checkWindow,
  dropMainWindow,
  beginMainWindow,
  inlineRoot,
  openMainWindow,
  openWindow,
  displayList,
  setWindowAttributes,
  setWindowListener,
  windowRequest,
  windowsSupported,
} from "native:nsh-desktop";
import { uncaught } from "native:nsh";
import {
  Cell,
  batch,
  currentOwner,
  lookup,
  memo,
  onCleanup,
  provide,
  renderEffect,
  root,
  track,
  untracked,
  write,
} from "nsh-reactive";
import { ViewNode, closestToEvent, element, inEventOf, insert, live, prop, remove, rootNode, setHandler } from "nsh:dom";
import type {
  CloseReason,
  Display,
  DisplayId,
  TitleBarArea,
  WindowAttributes,
  WindowCloseCause,
  WindowComponent,
  WindowMode,
  WindowOptions,
  WindowPlacement,
  WindowProps,
  WindowRef,
  WindowState,
} from "nsh/desktop:decl.d.ts";
import type { Bounds, JSX, Point, Size } from "nsh:types";

/** The root surface's node. */
const ROOT = 1;

// ----- the displays -----

function displaysOf(list: any): Display[] {
  const out: Display[] = [];
  const items: any[] = list;
  for (const d of items) out.push(d);
  return out;
}

const displayCell: Cell<Display[]> = new Cell<Display[]>(displaysOf(displayList()), null, true);

/** The displays (reactive). */
export function displays(): Display[] {
  track(displayCell);
  return displayCell.value;
}

function displayWith(id: string | null): Display | null {
  if (id === null) return null;
  for (const d of displayCell.value) if (d.id === id) return d;
  return null;
}

// ----- the open windows -----

/** What the platform reported of a window, its display by id. */
class Reported {
  state: WindowState;
  display: string | null;
  /** All of it, to tell whether another is the same. */
  text: string;
  constructor(value: any, text: string) {
    this.text = text;
    const display: any = value.display;
    this.display = typeof display === "string" ? display : null;
    this.state = {
      mode: value.mode,
      minimized: value.minimized,
      visible: value.visible,
      focused: value.focused,
      bounds: value.bounds,
      contentBounds: value.contentBounds,
      placement: value.placement,
      display: displayWith(this.display),
      scaleFactor: value.scaleFactor,
    };
  }
  /** Its state, with the display as `displays()` gives it now. */
  current(): WindowState {
    return { ...this.state, display: displayWith(this.display) };
  }
}

function noTitleBar(): TitleBarArea {
  return { height: 0, left: 0, right: 0 };
}

/** A window of the app's own while it is open. */
class Own {
  node: ViewNode;
  ref: Handle;
  /** `null` until the platform reports. */
  state: Cell<WindowState | null> = new Cell<WindowState | null>(null, null, false);
  last: Reported | null = null;
  /** Its hidden title bar's area: zeros until the platform reports. */
  titleBar: Cell<TitleBarArea> = new Cell<TitleBarArea>(noTitleBar(), null, false);
  /** Disposes the reactive root its content renders in. */
  dispose: () => void;
  /** `<Window>`'s: closes it as the user did (the element hides its
   * content and tells the app); `null` for `Window.open`'s. */
  close: ((reason: WindowCloseCause) => void) | null;
  constructor(node: ViewNode, ref: Handle, dispose: () => void, close: ((reason: WindowCloseCause) => void) | null) {
    this.node = node;
    this.ref = ref;
    this.dispose = dispose;
    this.close = close;
  }
}

/** The windows of the app's own, oldest first. */
let list: Own[] = [];
/** Counts changes to the list: `windows()` reads it. */
const version: Cell<number> = new Cell<number>(0, null, false);
/** The window with the keyboard focus. */
const focused: Cell<WindowRef | null> = new Cell<WindowRef | null>(null, null, false);
/** The node of the implicit first window `mount` has not opened yet
 * (0: none). */
let opening = 0;
/** The context key of the current window. */
const current: object = {};

function changed(): void {
  write(version, version.value + 1);
}

/** The focus may have moved. */
function syncFocused(): void {
  let ref: WindowRef | null = null;
  for (const w of list) {
    const last = w.last;
    if (last !== null && last.state.focused) {
      ref = w.ref;
      break;
    }
  }
  write(focused, ref);
}

function byNode(id: number): Own | null {
  for (const w of list) if (w.node.id === id) return w;
  return null;
}

function byKey(key: string): Own | null {
  for (const w of list) if (w.ref.id === key) return w;
  return null;
}

/** Whether node `id` is a window that is open (off the desktops the app
 * root's ref is the app's one surface, which always is). */
function isOpen(id: number): boolean {
  return (id === ROOT && !windowsSupported()) || opening === id || byNode(id) !== null;
}

/** Closes window `id`: by the app (`close()`), or as the platform reports. */
function closeOwn(id: number, cause: WindowCloseCause): void {
  const w = byNode(id);
  if (w === null) return;
  const close = w.close;
  if (close !== null) {
    close(cause);
    return;
  }
  batch((): void => {
    unregister(w);
    remove(rootNode, w.node);
  });
}

/** Takes `w` out of the list: its state becomes `null`, its `close`
 * listeners run, the rest of its listeners and its content go. */
function unregister(w: Own): void {
  if (!list.includes(w)) return;
  list = list.filter((o: Own): boolean => o !== w);
  schemes.delete(w.node.id);
  batch((): void => {
    write(w.state, null);
    if (w.titleBar.value.height !== 0) write(w.titleBar, noTitleBar());
    changed();
    syncFocused();
  });
  fire(w.node.id, "close", undefined);
  listeners = listeners.filter((l: Listener): boolean => l.window !== w.node.id);
  w.dispose();
}

// ----- the windows' own color schemes -----

type Scheme = "light" | "dark";

/** The color scheme of its own of each window (`null`: the app's), by its
 * node: made as a window gets one, or something in it reads `colorScheme()`
 * once one has. */
const schemes: Map<number, Cell<Scheme | null>> = new Map<number, Cell<Scheme | null>>();
/** Whether a window has had one: until then `colorScheme()` and what else
 * follows it read the app's alone, and look for no window. */
export let schemesUsed = false;
/** Written as the first window gets one: what read the app's before runs
 * again, and reads its window's. */
export const firstScheme: Cell<boolean> = new Cell<boolean>(false, null, false);

/** Window `id` was given the color scheme `name`, as the host tells it:
 * `"app"` is the app's, and `""` none said. */
function setScheme(id: number, name: string): void {
  if (name === "") return;
  const own: Scheme | null = name === "light" ? "light" : name === "dark" ? "dark" : null;
  const cell = schemes.get(id);
  if (cell !== undefined) write(cell, own);
  else if (own !== null) schemes.set(id, new Cell<Scheme | null>(own, null, false));
  if (own !== null && !schemesUsed && windowsSupported()) {
    schemesUsed = true;
    write(firstScheme, true);
  }
}

/** The window whose color scheme the code running reads, as its node (0:
 * none of the app's): the one it renders in, or in a handler, which has no
 * owner, the one around the view whose event runs; the main one's outside
 * both. */
export function schemeWindow(): number {
  if (currentOwner() === null) {
    const id = closestToEvent((id: number): boolean => id === ROOT || byNode(id) !== null);
    if (id !== 0 && id !== ROOT) return id;
  } else {
    const ref: any = contextRef();
    if (ref !== null && ref !== surface) {
      // (The implicit window never opens when the app declares its own: its
      // ref is then the declared window's of that id.)
      return (byNode((ref as Handle).node) ?? byKey(ref.id))?.node.id ?? 0;
    }
    if (ref === null && inlineRoot()) return 0;
  }
  return byKey("main")?.node.id ?? 0;
}

/** The color scheme of its own of the window the code running is of
 * ([`schemeWindow`]; reactive), `null` when it follows the app's. */
export function ownScheme(): Scheme | null {
  if (!schemesUsed) return null;
  const id = schemeWindow();
  if (id === 0) {
    // Its window may open later, as the app's root renders before its own.
    track(version);
    return null;
  }
  let cell = schemes.get(id);
  if (cell === undefined) {
    cell = new Cell<Scheme | null>(null, null, false);
    schemes.set(id, cell);
  }
  track(cell);
  return cell.value;
}

/** The node whose window the handlers of the app's own keys and menus are
 * of, which no window has: the focused one's. */
export function actingWindow(): number {
  const id = focusedNode();
  return id === 0 ? ROOT : id;
}

/** Runs `f`, the handler of a key bound in window `id` (0: in any). */
export function inWindowOf(id: number, f: () => void): void {
  inEventOf(id === 0 ? actingWindow() : id, f);
}

// ----- listeners -----

/** A listener of a window (`WindowRef.on`, `<Window>`'s event props). */
class Listener {
  window: number;
  event: string;
  f: any;
  constructor(window: number, event: string, f: any) {
    this.window = window;
    this.event = event;
    this.f = f;
  }
}

let listeners: Listener[] = [];
const EVENTS: string[] = ["closePress", "close", "focusChange", "modeChange", "boundsChange", "displayChange"];

function addListener(window: number, event: string, f: any): () => void {
  const l = new Listener(window, event, f);
  listeners.push(l);
  return (): void => {
    listeners = listeners.filter((o: Listener): boolean => o !== l);
  };
}

/** Calls the listeners of `event` of window `window` with `payload`. */
function fire(window: number, event: string, payload: any): void {
  for (const l of listeners.slice()) {
    if (l.window !== window || l.event !== event) continue;
    const f: any = l.f;
    try {
      batch((): void => {
        untracked((): void => {
          if (payload === undefined) f();
          else f(payload);
        });
      });
    } catch (e) {
      uncaught(e);
    }
  }
}

function sameBounds(a: Bounds, b: Bounds): boolean {
  return (
    a.origin.x === b.origin.x &&
    a.origin.y === b.origin.y &&
    a.size.width === b.size.width &&
    a.size.height === b.size.height
  );
}

/** Runs the listeners of what changed between two states of a window. */
function stateChanged(window: number, old: Reported, next: Reported): void {
  const a = old.state;
  const b = next.state;
  if (a.focused !== b.focused) fire(window, "focusChange", { focused: b.focused });
  if (a.mode !== b.mode || a.minimized !== b.minimized) {
    fire(window, "modeChange", { mode: b.mode, minimized: b.minimized });
  }
  if (!sameBounds(a.bounds, b.bounds)) fire(window, "boundsChange", { bounds: b.bounds });
  if (old.display !== next.display) {
    const display = displayWith(next.display);
    if (display !== null) fire(window, "displayChange", { display: display });
  }
}

setWindowListener((what: string, id: number, value: any): void => {
  if (what === "displays") {
    batch((): void => {
      write(displayCell, displaysOf(value));
      // The windows' states name their displays: those change too.
      for (const w of list) {
        const last = w.last;
        if (last !== null) write(w.state, last.current());
      }
    });
    return;
  }
  if (what === "closePress") {
    const reason: CloseReason = value;
    fire(id, "closePress", { reason: reason });
    return;
  }
  if (what === "closed") {
    const cause: WindowCloseCause = value;
    if (id !== ROOT) closeOwn(id, cause);
    return;
  }
  const w = byNode(id);
  if (w === null) return;
  if (what === "titleBar") {
    const area = w.titleBar.value;
    if (area.height === value.height && area.left === value.left && area.right === value.right) return;
    write(w.titleBar, { height: value.height, left: value.left, right: value.right });
    return;
  }
  // (Reported as it was: its readers do not run again.)
  const text = JSON.stringify(value);
  const old = w.last;
  if (old !== null && old.text === text) return;
  const next = new Reported(value, text);
  w.last = next;
  batch((): void => {
    write(w.state, next.state);
    syncFocused();
  });
  if (old !== null) stateChanged(id, old, next);
});

// ----- handles -----

/** A `WindowRef`. */
class Handle implements WindowRef {
  readonly id: string;
  readonly main: boolean;
  readonly parent: WindowRef | null;
  /** Its node. */
  readonly node: number;
  constructor(id: string, node: number, parent: WindowRef | null) {
    this.id = id;
    // `"main"` is the first window's conventional id, with no privilege.
    this.main = id === "main";
    this.parent = parent;
    this.node = node;
  }

  state(): WindowState | null {
    return stateOf(byNode(this.node));
  }

  titleBar(): TitleBarArea {
    return titleBarOf(byNode(this.node));
  }

  set(attributes: Partial<WindowAttributes>): void {
    if (isOpen(this.node)) setScheme(this.node, setWindowAttributes(this.node, attributes, "WindowRef.set"));
  }

  show(): void {
    this.ask("show", undefined);
  }

  hide(): void {
    this.ask("hide", undefined);
  }

  focus(): void {
    this.ask("focus", undefined);
  }

  close(): void {
    closeOwn(this.node, "close");
  }

  minimize(): void {
    this.ask("minimize", undefined);
  }

  restore(): void {
    this.ask("restore", undefined);
  }

  setMode(mode: WindowMode): void {
    this.ask("setMode", mode);
  }

  setBounds(bounds: { origin?: Partial<Point>; size?: Partial<Size>; animated?: boolean }): void {
    this.ask("setBounds", bounds);
  }

  setPlacement(placement: WindowPlacement): void {
    this.ask("setPlacement", placement);
  }

  center(options?: { display?: DisplayId }): void {
    this.ask("center", options);
  }

  requestAttention(options?: { critical?: boolean }): void {
    this.ask("requestAttention", options);
  }

  // Its overloads' events and listeners, checked by name.
  on(event: any, listener: any): () => void {
    const name: string = typeof event === "string" ? event : "";
    if (!EVENTS.includes(name)) {
      throw new TypeError(
        'WindowRef.on: the event is "closePress", "close", "focusChange", "modeChange", "boundsChange" or "displayChange"',
      );
    }
    if (typeof listener !== "function") throw new TypeError("WindowRef.on: the listener is a function");
    const stop = addListener(this.node, name, listener);
    // A listener registered while a component renders goes with it.
    onCleanup(stop);
    return stop;
  }

  /** Request `name` of the window (its argument checked in any case). */
  private ask(name: string, argument: any): void {
    windowRequest(this.node, name, argument, isOpen(this.node));
  }
}

function stateOf(w: Own | null): WindowState | null {
  if (w === null) {
    // Closed: `windows()` changed when it did.
    track(version);
    return null;
  }
  track(w.state);
  return w.state.value;
}

function titleBarOf(w: Own | null): TitleBarArea {
  if (w === null) {
    track(version);
    return noTitleBar();
  }
  track(w.titleBar);
  return w.titleBar.value;
}

/** The host surface's ref, even when a separate window is `"main"`. */
const surface: Handle = new Handle("main", ROOT, null);

/** The app root's ref: the open `"main"` window, else the host surface. */
function mainRef(): WindowRef {
  const w = byKey("main");
  return w === null ? surface : w.ref;
}

/** The ref in the context of the code running, if any. */
function contextRef(): WindowRef | null {
  const found = lookup(current);
  if (!found.found) return null;
  const ref: any = found.value;
  return ref as WindowRef;
}

/** The window the calling component renders in. */
export function currentWindow(): WindowRef {
  if (currentOwner() === null) {
    throw new TypeError(
      "currentWindow() reads the window a component renders in: call it while rendering and keep the WindowRef it returns",
    );
  }
  return contextRef() ?? (inlineRoot() ? surface : mainRef());
}

/** The app's windows in opening order (reactive). */
export function windows(): WindowRef[] {
  track(version);
  const out: WindowRef[] = [];
  // Off the desktops the app's one surface is its main window.
  if (!windowsSupported()) out.push(mainRef());
  for (const w of list) out.push(w.ref);
  return out;
}

/** The window with the keyboard focus, or `null` (reactive). */
export function focusedWindow(): WindowRef | null {
  track(focused);
  return focused.value;
}

/** The node of the focused window (0: none): where Windows shows a popup
 * menu. */
export function focusedNode(): number {
  for (const w of list) {
    const last = w.last;
    if (last !== null && last.state.focused) return w.node.id;
  }
  return 0;
}

/** The window `windowState()` and `titleBar()` read: the one the code
 * renders in, or the open `"main"` one outside a render. */
function readWindow(): Own | null {
  if (currentOwner() === null) return byKey("main");
  const ref = contextRef();
  if (ref === null) return inlineRoot() ? null : byKey("main");
  return byKey(ref.id);
}

/** The current window's state (reactive). */
export function windowState(): WindowState | null {
  return windowsSupported() ? stateOf(readWindow()) : null;
}

/** The current window's hidden title bar area (reactive). */
export function titleBar(): TitleBarArea {
  return windowsSupported() ? titleBarOf(readWindow()) : noTitleBar();
}

/** The node of the `<Window>` or `Window.open` window the code renders in
 * (0: none, as at the app root; -1: one that is the app's one surface, off
 * the desktops): `keymap.bind`'s default scope. */
export function currentWindowNode(): number {
  if (currentOwner() === null) return 0;
  const ref = contextRef();
  if (ref === null || ref === implicitRef) return 0;
  if (!windowsSupported()) return -1;
  const w = byKey(ref.id);
  return w === null ? 0 : w.node.id;
}

/** The node of the window the focus is in where `keymap.bind` binds the keys
 * of a view with the focus (0: none): the one the code renders in, else the
 * one around the view, or the component, whose event runs. Such keys are of
 * that window on the desktops, which keeps its focus while another one has
 * the keyboard. */
export function focusWindow(): number {
  if (!windowsSupported()) return 0;
  if (currentOwner() === null) return closestToEvent((id: number): boolean => id === ROOT || byNode(id) !== null);
  const ref = contextRef();
  if (ref === null) return 0;
  const w = byKey(ref.id);
  return w === null || w.ref !== ref ? 0 : w.node.id;
}

/** What waits for the implicit first window, which renders now, to open. */
let firstWaits: ((id: number) => void)[] = [];

/** Calls `f` with the implicit first window's node once it opens, when the
 * code running renders in it and it has not. */
export function whenFirstWindowOpens(f: (id: number) => void): void {
  if (opening !== 0 && currentOwner() !== null && contextRef() === implicitRef) firstWaits.push(f);
}

// ----- opening -----

/** Makes the dialog root of the window [`checkWindow`] checked, and lists
 * it. */
function openNode(key: string, dispose: () => void, close: ((reason: WindowCloseCause) => void) | null): Own {
  const node = element("modal");
  const id = node.id;
  const [parentKey, scheme] = openWindow(id);
  setScheme(id, scheme);
  const parent = parentKey === "" ? null : byKey(parentKey);
  const ref = new Handle(key, id, parent === null ? null : parent.ref);
  // The platforms that close windows themselves report it so.
  setHandler(node, "onDismiss", (): void => closeOwn(id, "closePress"));
  const w = new Own(node, ref, dispose, close);
  list.push(w);
  changed();
  return w;
}

/** `Window.open(Component, options)`. */
function openComponent(component: () => JSX.Element, options: WindowOptions): WindowRef {
  if (typeof component !== "function") throw new TypeError("Window.open: the first argument is a component");
  if (typeof options !== "object" || options === null) throw new TypeError("Window.open: options with an id");
  const open = byKey(options.id);
  if (open !== null) {
    // Opening an open window brings it forward, as apps expect.
    open.ref.focus();
    return open.ref;
  }
  const key = checkWindow("Window.open", options, list.length);
  return batch((): WindowRef =>
    root((dispose: () => void): WindowRef => {
      const w = openNode(key, dispose, null);
      try {
        provide(current, w.ref);
        const c: any = component;
        insert(
          w.node,
          untracked((): any => c({})),
        );
        insert(rootNode, w.node);
      } catch (e) {
        unregister(w);
        throw e;
      }
      return w.ref;
    }),
  );
}

/** The app's `<Window>`s made since `mount` began. */
let declared = 0;

/** Whether a `<Window>`'s `open` (or `defaultOpen`) lets it open. */
function lets(props: any): boolean {
  const open: any = props.open;
  if (open === undefined || open === null) return props.defaultOpen !== false;
  return !!open;
}

/** `<Window>`: a window of the app's own while it is open: `open` is not
 * false and the user did not close it. A scene wherever it is declared: a
 * top-level one belongs to the app root, a nested one to the window around
 * it (it closes with it). */
function windowComponent(): WindowComponent {
  const component = (props: WindowProps): JSX.Element => {
    // The app root declares the app's windows, open or not: `mount` makes
    // no implicit first window for a root that does.
    declared += 1;
    const p: any = props;
    // (The scene follows the value, not each run of the expression.)
    const open = memo<boolean>((): boolean => lets(p), null, false);
    if (!windowsSupported()) {
      // (What renders in it is told so: `keymap.bind`'s scope.)
      const view = (): JSX.Element =>
        memo<JSX.Element>(
          (): JSX.Element => {
            provide(current, surface);
            return memo<JSX.Element>((): JSX.Element => props.children, null, true);
          },
          null,
          false,
        );
      return live(memo<JSX.Element>((): JSX.Element => (open() ? view() : undefined), null, true));
    }
    // Closed by the user while `open` stayed true, until the app follows.
    let closed = false;
    const tick = new Cell<number>(0, null, false);
    const close = (reason: WindowCloseCause): void => {
      batch((): void => {
        closed = true;
        write(tick, tick.value + 1);
        const f: any = p.onOpenChange;
        if (typeof f === "function") f({ open: false, reason: reason });
      });
    };
    return live(
      memo<JSX.Element>(
        (): JSX.Element => {
          track(tick);
          if (!open()) {
            // The app followed (or closed it itself): the next `open`
            // opens it.
            closed = false;
            return undefined;
          }
          if (closed) return undefined;
          const w = untracked((): Own | null => openElement(props, close));
          if (w === null) return undefined;
          onCleanup((): void => unregister(w));
          return w.node;
        },
        null,
        true,
      ),
    );
  };
  component.open = (content: () => JSX.Element, options: WindowOptions): WindowRef => openComponent(content, options);
  component.get = (id: string): WindowRef | null => {
    if (typeof id !== "string") throw new TypeError("Window.get: the id is a string");
    // Tracked: a window opening or closing changes the answer.
    track(version);
    const w = byKey(id);
    return w === null ? null : w.ref;
  };
  return component;
}

export const Window: WindowComponent = windowComponent();

const EVENT_PROPS: string[][] = [
  ["onFocusChange", "focusChange"],
  ["onModeChange", "modeChange"],
  ["onBoundsChange", "boundsChange"],
  ["onDisplayChange", "displayChange"],
  ["onClosePress", "closePress"],
];

/** Opens `<Window>`'s dialog root (`null`: its id is open already). */
function openElement(props: WindowProps, close: (reason: WindowCloseCause) => void): Own | null {
  const p: any = props;
  const key = checkWindow("<Window>", props, list.length);
  if (byKey(key) !== null) {
    console.warn(`<Window>: a window with id "${key}" is open already; one window per id`);
    return null;
  }
  // The window's content lives in a root of its own: closing the window
  // disposes its signals, effects and bindings, and the app root's stay.
  return root((dispose: () => void): Own | null => {
    const w = openNode(key, dispose, close);
    const id = w.node.id;
    try {
      provide(current, w.ref);
      const target: any = p.ref;
      if (typeof target === "function") target(w.ref);
      for (const pair of EVENT_PROPS) {
        const name = pair[0];
        addListener(id, pair[1], (event: any): void => {
          const f: any = p[name];
          if (typeof f === "function") f(event);
        });
      }
      // The attributes follow the props (the core sends what changed).
      renderEffect((): void => {
        try {
          setScheme(id, setWindowAttributes(id, props, "<Window>"));
        } catch (e) {
          const message: any = (e as Error).message;
          console.warn(message);
        }
      });
      insert(w.node, (): any => p.children);
    } catch (e) {
      unregister(w);
      throw e;
    }
    return w;
  });
}

// ----- the implicit first window -----

/** The ref of the implicit first window: not one `keymap.bind` scopes to
 * (a released app's root bindings stay app-wide). */
let implicitRef: WindowRef | null = null;

/** Renders the app's root content (`render`) into the app root. A desktop
 * app that declares no window of its own renders in an implicit first one,
 * `"main"`, opened around its content with what the app set and asked of it
 * meanwhile (`currentWindow()` in the root is it); one that declares
 * `<Window>`s keeps its node as their home, unopened. */
export function mountRoot(render: () => any): void {
  if (!windowsSupported() || inlineRoot()) {
    insert(rootNode, untracked(render));
    return;
  }
  const node = element("modal");
  const id = node.id;
  const ref = new Handle("main", id, null);
  implicitRef = ref;
  opening = id;
  firstWaits = [];
  beginMainWindow(id);
  provide(current, ref);
  declared = 0;
  insert(rootNode, node);
  try {
    insert(node, untracked(render));
  } catch (e) {
    opening = 0;
    schemes.delete(id);
    dropMainWindow();
    remove(rootNode, node);
    throw e;
  }
  opening = 0;
  if (declared > 0) {
    schemes.delete(id);
    dropMainWindow();
    // A home is not shown: it appears at once, without a dialog's motion.
    prop(node, "animation", "none");
    return;
  }
  openMainWindow(id);
  const w = new Own(node, ref, (): void => {}, null);
  list.push(w);
  // Unmounted (closed, hot reloaded or disposed): out of the list.
  onCleanup((): void => unregister(w));
  changed();
  const waits = firstWaits;
  firstWaits = [];
  for (const f of waits) f(id);
}
