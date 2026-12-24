// `nsh/desktop` on ts-lite, what is implemented: the main window (the app's
// root surface: `currentWindow()`, `windows()`, `focusedWindow()`,
// `windowState()`, `titleBar()`), `Window` as its content, `Menu`, `Tray`
// and part of `Application`. The rest of the module is nsh's declarations
// (src/stubs.rs); see docs/nsh-integration.md in the ts-lite repository.
//
// Arguments cross to the host (`native:nsh-desktop`, src/desktop.rs) as
// JSON, decoded there with the core's decoders. The menus' functions stay
// here, keyed by the ids their items carry; the platform's choices come
// back through the desktop listener.
import { Cell, batch, currentOwner, onCleanup, track, untracked, write } from "nsh-reactive";
import {
  application,
  isDesktop,
  mainWindowNode,
  popupMenu,
  request,
  setAttributes,
  setDesktopListener,
  setMenu,
  setTray,
  titleBarJson,
  windowStateJson,
  windowsSupported,
} from "native:nsh-desktop";
// The declarations' types (the module imports this one's values back).
import type {
  ApplicationModule,
  ApplicationSecondInstance,
  CloseReason,
  DisplayId,
  MenuItem,
  MenuModule,
  MenuRole,
  QuitRequestOptions,
  TitleBarArea,
  TrayClickEvent,
  TrayModule,
  TrayOptions,
  WindowAttributes,
  WindowComponent,
  WindowMode,
  WindowOptions,
  WindowPlacement,
  WindowProps,
  WindowRef,
  WindowState,
} from "nsh/desktop:decl.d.ts";
import type { Bounds, JSX, Point, Size } from "nsh:types";

/** The main window's node: the app's root surface. */
const ROOT = 1;

const warned: Set<string> = new Set<string>();

function notYet(name: string): void {
  if (warned.has(name)) return;
  warned.add(name);
  console.warn(`nsh/desktop: ${name} is not supported on ts-lite yet`);
}

function json(v: any): string {
  if (v === undefined || v === null) return "";
  const s: any = JSON.stringify(v);
  return s === undefined ? "" : s;
}

/** Runs `f` as an event's handler: untracked, its writes batched. */
function handle(f: () => void): void {
  batch((): void => {
    untracked((): void => f());
  });
}

/** True where this module's window and menu APIs work. */
export const isAvailable: boolean = windowsSupported();

// ----- the main window -----

/** A window's state as the host gives it: rectangles flat, as
 * `[x, y, width, height]` (ts-lite's `JSON.parse` refuses `Bounds`, whose
 * `size` it takes for a getter; docs/nsh-integration.md). */
interface StateJson {
  mode: WindowMode;
  minimized: boolean;
  visible: boolean;
  focused: boolean;
  bounds: number[];
  contentBounds: number[];
  placementMode: WindowMode;
  placementBounds: number[];
  scaleFactor: number;
}

function rect(r: number[]): Bounds {
  return { origin: { x: r[0], y: r[1] }, size: { width: r[2], height: r[3] } };
}

/** The state `json` (`"null"`: none). */
function parseState(json: string): WindowState | null {
  if (json === "" || json === "null") return null;
  const s: StateJson = JSON.parse(json);
  return stateOf(s);
}

function stateOf(s: StateJson): WindowState {
  return {
    mode: s.mode,
    minimized: s.minimized,
    visible: s.visible,
    focused: s.focused,
    bounds: rect(s.bounds),
    contentBounds: rect(s.contentBounds),
    placement: { mode: s.placementMode, bounds: rect(s.placementBounds) },
    // The displays are not there yet.
    display: null,
    scaleFactor: s.scaleFactor,
  };
}

/** A window's event as the host reports it (`"window"`). */
interface WindowEventJson {
  type: "closePress" | "close";
  reason?: CloseReason;
}

/** The root's menu event: a choice (`id`), a global shortcut's
 * registration, or a context menu closed; a tray click's `bounds` flat. */
interface MenuEventJson {
  id?: number;
  closed?: boolean;
  registered?: boolean;
  bounds?: number[];
}

/** A listener of a window (`WindowRef.on`). */
class WindowListener {
  id: number;
  event: string;
  /** Called through `any`: `on`'s overloads give it as each declares it. */
  f: any;
  constructor(id: number, event: string, f: any) {
    this.id = id;
    this.event = event;
    this.f = f;
  }
}

const EVENTS: string[] = ["closePress", "close", "focusChange", "modeChange", "boundsChange", "displayChange"];

/** Nothing: called with a property of an event's object. A listener called
 * through `any` has its argument checked against its parameter's type,
 * which ts-lite can do only for an object type the program reads a
 * property of somewhere; a listener that ignores its event would not run
 * otherwise (docs/nsh-integration.md). */
function read(property: any): void {}

/** The app's one window, its root surface (`"main"`). */
class MainWindow implements WindowRef {
  readonly id: string = "main";
  readonly main: boolean = true;
  readonly parent: WindowRef | null = null;
  /** What the platform reported last (the environment's). */
  readonly stateCell: Cell<WindowState | null>;
  readonly titleBarCell: Cell<TitleBarArea>;
  listeners: WindowListener[] = [];
  next: number = 0;

  constructor() {
    const state = parseState(windowStateJson());
    const area: TitleBarArea = JSON.parse(titleBarJson());
    this.stateCell = new Cell<WindowState | null>(state, null, false);
    this.titleBarCell = new Cell<TitleBarArea>(area, null, false);
  }

  state(): WindowState | null {
    track(this.stateCell);
    return isAvailable ? this.stateCell.value : null;
  }

  titleBar(): TitleBarArea {
    track(this.titleBarCell);
    return isAvailable ? this.titleBarCell.value : { height: 0, left: 0, right: 0 };
  }

  set(attributes: Partial<WindowAttributes>): void {
    if (!isAvailable) return;
    setAttributes(mainWindowNode(), json(attributes));
  }

  show(): void {
    this.ask("show", "");
  }

  hide(): void {
    this.ask("hide", "");
  }

  focus(): void {
    this.ask("focus", "");
  }

  close(): void {
    this.ask("close", "");
  }

  minimize(): void {
    this.ask("minimize", "");
  }

  restore(): void {
    this.ask("restore", "");
  }

  setMode(mode: WindowMode): void {
    this.ask("setMode", json(mode));
  }

  setBounds(bounds: { origin?: Partial<Point>; size?: Partial<Size>; animated?: boolean }): void {
    this.ask("setBounds", json(bounds));
  }

  setPlacement(placement: WindowPlacement): void {
    this.ask("setPlacement", json(placement));
  }

  center(options?: { display?: DisplayId }): void {
    this.ask("center", json(options === undefined ? {} : options));
  }

  requestAttention(options?: { critical?: boolean }): void {
    this.ask("requestAttention", json(options === undefined ? {} : options));
  }

  // Its overloads' events and listeners, checked by name.
  on(event: any, listener: any): () => void {
    const name: string = event;
    if (EVENTS.indexOf(name) < 0) {
      throw new TypeError(
        'WindowRef.on: the event is "closePress", "close", "focusChange", "modeChange", "boundsChange" or "displayChange"',
      );
    }
    if (typeof listener !== "function") throw new TypeError("WindowRef.on: the listener is a function");
    if (name === "displayChange") notYet('WindowRef.on("displayChange")');
    this.next += 1;
    const id = this.next;
    this.listeners.push(new WindowListener(id, name, listener));
    const stop = (): void => {
      this.listeners = this.listeners.filter((l: WindowListener): boolean => l.id !== id);
    };
    // A listener registered while a component renders goes with it.
    if (currentOwner() !== null) onCleanup(stop);
    return stop;
  }

  /** Request `name` of the window. */
  ask(name: string, argument: string): void {
    if (!isAvailable) return;
    request(mainWindowNode(), name, argument);
  }

  /** Calls the listeners of `event` with `payload`. */
  fire(event: string, payload: any): void {
    for (const l of this.listeners.slice()) {
      if (l.event !== event) continue;
      const f: any = l.f;
      handle((): void => {
        f(payload);
      });
    }
  }

  /** The user asked to close it. */
  closePressed(reason: CloseReason): void {
    const e: { reason: CloseReason } = { reason: reason };
    read(e.reason);
    this.fire("closePress", e);
  }

  /** The platform reported state `next`: the listeners of what changed. */
  report(next: WindowState | null): void {
    const old = this.stateCell.value;
    handle((): void => {
      write(this.stateCell, next);
    });
    if (old === null || next === null) return;
    if (old.focused !== next.focused) {
      const e: { focused: boolean } = { focused: next.focused };
      read(e.focused);
      this.fire("focusChange", e);
    }
    if (old.mode !== next.mode || old.minimized !== next.minimized) {
      const e: { mode: WindowMode; minimized: boolean } = { mode: next.mode, minimized: next.minimized };
      read(e.mode);
      this.fire("modeChange", e);
    }
    if (!sameBounds(old.bounds, next.bounds)) {
      const e: { bounds: Bounds } = { bounds: next.bounds };
      read(e.bounds);
      this.fire("boundsChange", e);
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

const mainWindow: MainWindow = new MainWindow();

/** The window the calling component renders in: the main window (one window). */
export function currentWindow(): WindowRef {
  return mainWindow;
}

/** The app's open windows: the main window. */
export function windows(): WindowRef[] {
  return [mainWindow];
}

/** The window with the keyboard focus, or `null` (reactive). */
export function focusedWindow(): WindowRef | null {
  const state = mainWindow.state();
  return state !== null && state.focused ? mainWindow : null;
}

/** The main window's state (reactive). */
export function windowState(): WindowState | null {
  return mainWindow.state();
}

/** The main window's hidden title bar area (reactive). */
export function titleBar(): TitleBarArea {
  return mainWindow.titleBar();
}

/** `<Window>`: its content, in the app's one window (one window). */
function windowComponent(): WindowComponent {
  const component = (props: WindowProps): JSX.Element => props.children;
  component.open = (content: () => JSX.Element, options: WindowOptions): WindowRef => {
    throw new Error("Window.open: windows of the app's own are not supported on ts-lite yet");
  };
  component.get = (id: string): WindowRef | null => (id === "main" ? mainWindow : null);
  return component;
}

export const Window: WindowComponent = windowComponent();

// ----- menus -----

/** A menu item as the host reads it: `onSelect` is the id `select`. */
interface ItemJson {
  type?: string;
  label?: string;
  role?: string;
  shortcut?: string;
  when?: string;
  disabled?: boolean;
  checked?: boolean;
  select?: number;
  icon?: any;
  symbol?: string;
  destructive?: boolean;
  submenu?: ItemJson[];
  inline?: boolean;
}

/** The functions of one menu (or tray), by id. */
type Functions = Map<number, any>;

let nextId = 0;

/** The application menu's functions, and the replaced menu's (for choices
 * already on their way). */
let appFunctions: Functions = new Map<number, any>();
let retiredApp: Functions = new Map<number, any>();
/** The last context menu's. */
let popupFunctions: Functions = new Map<number, any>();
/** The tray's (its menu's and its click's), and the replaced tray's. */
let trayFunctions: Functions = new Map<number, any>();
let retiredTray: Functions = new Map<number, any>();
/** The tray's click (its id, its function), and the replaced tray's: typed,
 * as a listener's event cannot be checked through `any` (see `read`). */
let trayClick = 0;
let trayOnClick: ((event: TrayClickEvent) => void) | undefined = undefined;
let retiredTrayClick = 0;
let retiredTrayOnClick: ((event: TrayClickEvent) => void) | undefined = undefined;
/** Resolves the promise of the context menu shown. */
let popupClosed: (() => void) | null = null;

function keep(functions: Functions, f: any): number {
  nextId += 1;
  functions.set(nextId, f);
  return nextId;
}

/** `items` as the host reads them, their functions kept in `functions`. */
function itemsJson(items: readonly (MenuItem | null | undefined | false)[], functions: Functions): ItemJson[] {
  const out: ItemJson[] = [];
  for (const item of items) {
    // `null`, `undefined` and `false` are left out (`cond && { … }`).
    if (item === null || item === undefined || item === false) continue;
    // Its fields read by name: the item is one of the union's shapes.
    const it: any = item;
    out.push(itemJson(it, functions));
  }
  return out;
}

function itemJson(it: any, functions: Functions): ItemJson {
  if (it.type === "separator") return { type: "separator" };
  const select: any = it.onSelect;
  const sub: any = it.submenu;
  return {
    label: it.label,
    role: it.role,
    shortcut: it.shortcut,
    when: it.when,
    disabled: it.disabled,
    checked: it.checked,
    select: typeof select === "function" ? keep(functions, select) : undefined,
    icon: it.icon,
    symbol: it.symbol,
    destructive: it.destructive,
    submenu: sub === undefined || sub === null ? undefined : itemsJson(sub, functions),
    inline: it.inline,
  };
}

/** Closes the promise of the context menu shown, if there is one. */
function resolvePopup(): void {
  const resolve = popupClosed;
  popupClosed = null;
  if (resolve !== null) resolve();
}

class MenuImpl implements MenuModule {
  setApplicationMenu(items: readonly (MenuItem | null | undefined | false)[] | null): void {
    if (!isDesktop()) return;
    const functions: Functions = new Map<number, any>();
    const list: ItemJson[] | null = items === null ? null : itemsJson(items, functions);
    setMenu(json(list));
    retiredApp = appFunctions;
    appFunctions = functions;
  }

  setDockMenu(items: readonly (MenuItem | null | undefined | false)[] | null): void {
    notYet("Menu.setDockMenu");
  }

  perform(role: MenuRole): void {
    notYet("Menu.perform");
  }

  setMenuBar(mode: "shown" | "autoHide"): void {
    notYet("Menu.setMenuBar");
  }

  popup(items: readonly (MenuItem | null | undefined | false)[], at?: Point): Promise<void> {
    if (!isDesktop()) return Promise.resolve();
    const functions: Functions = new Map<number, any>();
    try {
      popupMenu(json(itemsJson(items, functions)), json(at));
    } catch (e) {
      return Promise.reject(e);
    }
    popupFunctions = functions;
    // One context menu at a time: one shown before is closed by now.
    resolvePopup();
    return new Promise<void>((resolve: (value: undefined) => void): void => {
      popupClosed = (): void => resolve(undefined);
    });
  }
}

export const Menu: MenuModule = new MenuImpl();

// ----- the tray -----

/** The tray's options as the host reads them. */
interface TrayJson {
  icon?: any;
  tooltip?: string;
  title?: any;
  titlePlacement?: string;
  menu?: ItemJson[];
  click?: number;
}

class TrayImpl implements TrayModule {
  set(options: TrayOptions | null): void {
    if (!isDesktop()) return;
    if (options === null) {
      setTray("");
      this.keep(new Map<number, any>(), 0, undefined);
      return;
    }
    const functions: Functions = new Map<number, any>();
    const menu = options.menu;
    const onClick = options.onClick;
    let click = 0;
    if (onClick !== undefined) {
      nextId += 1;
      click = nextId;
    }
    const tray: TrayJson = {
      icon: options.icon,
      tooltip: options.tooltip,
      title: options.title,
      titlePlacement: options.titlePlacement,
      menu: menu === undefined ? undefined : itemsJson(menu, functions),
      click: click,
    };
    setTray(json(tray));
    this.keep(functions, click, onClick);
  }

  /** Keeps the new tray's functions, and the replaced tray's for choices
   * already on their way. */
  keep(functions: Functions, click: number, onClick: ((event: TrayClickEvent) => void) | undefined): void {
    retiredTray = trayFunctions;
    retiredTrayClick = trayClick;
    retiredTrayOnClick = trayOnClick;
    trayFunctions = functions;
    trayClick = click;
    trayOnClick = onClick;
  }
}

export const Tray: TrayModule = new TrayImpl();

/** The root's menu event: a choice (`id`), or a context menu closed. */
function menuEvent(e: MenuEventJson): void {
  if (e.closed === true) {
    resolvePopup();
    return;
  }
  const id = e.id === undefined ? 0 : e.id;
  if (id === 0) return;
  // The tray's click gets `{ bounds }`: the icon's frame, `null` where the
  // platform does not report one.
  const onClick = id === trayClick ? trayOnClick : id === retiredTrayClick ? retiredTrayOnClick : undefined;
  if (onClick !== undefined) {
    const event: TrayClickEvent = { bounds: e.bounds === undefined ? null : rect(e.bounds) };
    handle((): void => {
      onClick(event);
    });
    return;
  }
  let f: any = undefined;
  for (const functions of [appFunctions, retiredApp, popupFunctions, trayFunctions, retiredTray]) {
    if (functions.has(id)) {
      f = functions.get(id);
      break;
    }
  }
  if (f === undefined) return;
  handle((): void => {
    f();
  });
}

// ----- the application -----

class ApplicationImpl implements ApplicationModule {
  launch(): ApplicationSecondInstance {
    notYet("Application.launch");
    return { args: [], cwd: "" };
  }

  quit(): void {
    application("quit", "");
  }

  setQuitMode(quitMode: "platform" | "lastWindowClosed" | "explicit"): void {
    application("setQuitMode", json(quitMode));
  }

  setQuitRequestOptions(options: QuitRequestOptions): void {
    application("setQuitRequestOptions", json(options));
  }

  cancelQuitRequest(): void {
    application("cancelQuitRequest", "");
  }

  restart(): void {
    application("restart", "");
  }

  // As under `nsh run`: the login item is not reached from ts-lite yet.
  launchAtLogin(): Promise<boolean> {
    return Promise.resolve(false);
  }

  setLaunchAtLogin(enabled: boolean): Promise<void> {
    const error: any = new Error("Application.setLaunchAtLogin: not available on ts-lite yet");
    error.code = "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM";
    return Promise.reject(error);
  }

  // Its overloads' events and listeners: `quit`, `quitRequest` and
  // `reopen` are heard; the others are not reported on ts-lite yet.
  on(event: any, listener: any): () => void {
    const name: string = event;
    if (name !== "quit" && name !== "quitRequest" && name !== "reopen") {
      notYet(`Application.on("${name}")`);
      return (): void => {};
    }
    const f: () => any = listener;
    let list: Array<() => any> | undefined = appListeners.get(name);
    if (list === undefined) {
      list = [];
      appListeners.set(name, list);
    }
    list.push(f);
    if (list.length === 1) appListening(name, true);
    let listening = true;
    return (): void => {
      if (!listening) return;
      listening = false;
      const l: Array<() => any> = appListeners.get(name)!;
      const i = l.indexOf(f);
      if (i >= 0) l.splice(i, 1);
      if (l.length === 0) appListening(name, false);
    };
  }
}

/** `Application.on`'s listeners by event, oldest first. */
const appListeners: Map<string, Array<() => any>> = new Map<string, Array<() => any>>();

/** Tells the host whether anything listens to `name`: the engine runs the
 * quit listeners as the app quits; the platform's quit requests come to
 * the app while it listens to them. */
function appListening(name: string, on: boolean): void {
  if (name === "quit") application("listenQuit", on ? "true" : "false");
  else if (name === "quitRequest") application("listenQuitRequest", on ? "true" : "false");
}

/** `Application`'s event `name`: each listener runs, oldest first. */
function appEvent(name: string): void {
  const list: Array<() => any> | undefined = appListeners.get(name);
  if (list === undefined) return;
  for (const f of list.slice()) {
    try {
      handle((): void => {
        f();
      });
    } catch (e) {
      console.error(`an Application "${name}" listener failed: ${String(e)}`);
    }
  }
}

/** The app quits: each quit listener runs; the engine waits for the
 * promises they return (200 ms at most, as nsh's). */
function appQuit(): void {
  const list: Array<() => any> | undefined = appListeners.get("quit");
  if (list === undefined || list.length === 0) return;
  const waits: Array<Promise<void>> = [];
  for (const f of list.slice()) {
    try {
      const result: any = untracked((): any => f());
      waits.push(
        Promise.resolve(result).then(
          (): void => {},
          (e: any): void => {
            console.error(`an Application "quit" listener failed: ${String(e)}`);
          },
        ),
      );
    } catch (e) {
      console.error(`an Application "quit" listener failed: ${String(e)}`);
    }
  }
  application("quitPending", "true");
  Promise.all(waits).then((): void => {
    application("quitPending", "false");
  });
}

export const Application: ApplicationModule = new ApplicationImpl();

// ----- what the host reports -----

setDesktopListener((what: string, id: number, payload: string): void => {
  if (what === "menu") {
    const menu: MenuEventJson = payload === "" || payload === "null" ? {} : JSON.parse(payload);
    menuEvent(menu);
    return;
  }
  if (what === "app") {
    const e: { type: string } = JSON.parse(payload);
    appEvent(e.type);
    return;
  }
  if (what === "quit") {
    appQuit();
    return;
  }
  // (The root's: the environment's state and title bar; the implicit
  // window's: its events.)
  if (id !== ROOT && id !== mainWindowNode()) return;
  if (what === "state") {
    mainWindow.report(parseState(payload));
    return;
  }
  if (what === "titleBar") {
    const area: TitleBarArea = JSON.parse(payload);
    handle((): void => {
      write(mainWindow.titleBarCell, area);
    });
    return;
  }
  // A window's event.
  const e: WindowEventJson = JSON.parse(payload);
  if (e.type === "closePress") {
    mainWindow.closePressed(e.reason === undefined ? "closeButton" : e.reason);
  } else if (e.type === "close") {
    mainWindow.fire("close", undefined);
  }
});
