// `nsh/desktop` on nshs: the windows and displays (`nsh:windows`), and
// `Menu`, `Tray` and `GlobalShortcut`, whose items call the app's
// functions, as nsh-js's `desktop.rs`. The rest of the module is nsh's own,
// in Rust (`src/ui_sets.rs`).
//
// The host side (`src/desktop.rs`) reads the menus, gives each item with a
// function an id and hands the functions back by id: they are kept here,
// and the platform's choices call them. Replacing the application menu,
// the Dock's or the tray keeps the functions replaced for one replacement,
// so queued clicks still resolve.
import {
  desktopOs,
  isDesktop,
  popupMenu,
  registerShortcut,
  setMenu,
  setMenuBarMode,
  setTray,
  performRole,
  shortcutKey,
  unregisterShortcut,
  windowsSupported,
} from "native:nsh-desktop";
import { actingWindow, focusedNode, schemeWindow } from "nsh:windows";
import { callItem, menuFunction, setDesktopMenus } from "nsh:menus";
import type {
  GlobalShortcutModule,
  MenuItem,
  MenuModule,
  MenuRole,
  TrayModule,
  TrayOptions,
} from "nsh/desktop:decl.d.ts";
import type { Point } from "nsh:types";

export { Window, currentWindow, displays, focusedWindow, titleBar, windowState, windows } from "nsh:windows";

/** The root surface's node. */
const ROOT = 1;

/** True where this module's window and menu APIs work. */
export const isAvailable: boolean = windowsSupported();

type Items = readonly (MenuItem | null | undefined | false)[];
/** The functions of one menu (or tray), by id. */
type Functions = Map<number, any>;

/** The functions the host read (`[id, function, …]`). */
function functionsOf(list: any): Functions {
  const out: Functions = new Map<number, any>();
  const items: any[] = list;
  for (let i = 0; i + 1 < items.length; i += 2) out.set(items[i], items[i + 1]);
  return out;
}

function none(): Functions {
  return new Map<number, any>();
}

/** A menu's functions, and those of the one it replaced. */
class Slot {
  now: Functions = none();
  retired: Functions = none();
  replace(functions: Functions): void {
    this.retired = this.now;
    this.now = functions;
  }
  find(id: number): any {
    return this.now.get(id) ?? this.retired.get(id);
  }
}

const app: Slot = new Slot();
const dock: Slot = new Slot();
const tray: Slot = new Slot();
/** The last context menu's. */
let popup: Functions = none();
/** The window of the code that showed it, which its items are of (0: none). */
let popupWindow = 0;
/** The tray's click, and the replaced tray's. */
let trayClick = 0;
let retiredTrayClick = 0;
/** Resolves the promise of the context menu shown. */
let popupClosed: (() => void) | null = null;

/** Resolves the promise of the context menu shown, if there is one. */
function resolvePopup(): void {
  const resolve = popupClosed;
  popupClosed = null;
  if (resolve !== null) resolve();
}

class MenuImpl implements MenuModule {
  setApplicationMenu(items: Items | null): void {
    if (isDesktop()) app.replace(functionsOf(setMenu("app", items)));
  }

  setDockMenu(items: Items | null): void {
    if (desktopOs() === "macos") dock.replace(functionsOf(setMenu("dock", items)));
  }

  perform(role: MenuRole): void {
    performRole(role);
  }

  setMenuBar(mode: "shown" | "autoHide"): void {
    setMenuBarMode(mode);
  }

  popup(items: Items, at?: Point): Promise<void> {
    if (!isDesktop()) return Promise.resolve();
    try {
      // On Windows a popup belongs to the window the app is working in:
      // it owns the menu, and places `at`. macOS and Linux show the app's
      // menus as one app menu, so the app root keeps them there.
      const target = desktopOs() === "windows" ? focusedNode() : 0;
      popup = functionsOf(popupMenu(target === 0 ? ROOT : target, items, at));
      popupWindow = schemeWindow();
    } catch (e) {
      return Promise.reject(e);
    }
    // One context menu at a time: one shown before is closed by now.
    resolvePopup();
    return new Promise<void>((resolve): void => {
      popupClosed = (): void => resolve(undefined);
    });
  }
}

export const Menu: MenuModule = new MenuImpl();

class TrayImpl implements TrayModule {
  set(options: TrayOptions | null): void {
    if (!isDesktop()) return;
    // (Its click's id, then its functions.)
    const read: any[] = setTray(options);
    retiredTrayClick = trayClick;
    trayClick = read[0];
    tray.replace(functionsOf(read[1]));
  }
}

export const Tray: TrayModule = new TrayImpl();

// ----- global shortcuts -----

class Shortcut {
  id: number;
  /** The keystroke, as the host names it. */
  key: string;
  press: any;
  /** Settles `register`'s promise once the platform answers. */
  resolve: ((taken: boolean) => void) | null;
  constructor(id: number, key: string, press: any, resolve: (taken: boolean) => void) {
    this.id = id;
    this.key = key;
    this.press = press;
    this.resolve = resolve;
  }
  settle(taken: boolean): void {
    const resolve = this.resolve;
    this.resolve = null;
    if (resolve !== null) resolve(taken);
  }
}

let shortcuts: Shortcut[] = [];

/** Gives back the global shortcuts `gone` picks. */
function unregisterWhere(gone: (s: Shortcut) => boolean): void {
  const removed = shortcuts.filter(gone);
  shortcuts = shortcuts.filter((s: Shortcut): boolean => !gone(s));
  for (const s of removed) {
    unregisterShortcut(s.id);
    s.settle(false);
  }
}

class GlobalShortcutImpl implements GlobalShortcutModule {
  register(shortcut: string, onPress: () => void): Promise<boolean> {
    const key = shortcutKey("register", shortcut);
    if (typeof onPress !== "function") {
      throw new TypeError("nsh/desktop: GlobalShortcut.register takes a function to call at each press");
    }
    if (!isDesktop()) return Promise.resolve(false);
    // Registering a keystroke again replaces its function.
    unregisterWhere((s: Shortcut): boolean => s.key === key);
    return new Promise<boolean>((resolve): void => {
      const id = registerShortcut(shortcut);
      shortcuts.push(new Shortcut(id, key, onPress, (taken: boolean): void => resolve(taken)));
    });
  }

  unregister(shortcut: string): void {
    const key = shortcutKey("unregister", shortcut);
    unregisterWhere((s: Shortcut): boolean => s.key === key);
  }

  unregisterAll(): void {
    unregisterWhere((): boolean => true);
  }
}

export const GlobalShortcut: GlobalShortcutModule = new GlobalShortcutImpl();

// ----- what the platform reports -----

function shortcutOf(id: number): Shortcut | null {
  for (const s of shortcuts) if (s.id === id) return s;
  return null;
}

/** The root's menu event: a choice (`id`), a global shortcut's
 * registration (`registered`) or press, or a context menu closed. */
setDesktopMenus((event: any): void => {
  const id: number = typeof event.id === "number" ? event.id : 0;
  const registered: any = event.registered;
  if (typeof registered === "boolean") {
    const s = shortcutOf(id);
    if (s === null) return;
    if (!registered) shortcuts = shortcuts.filter((o: Shortcut): boolean => o !== s);
    s.settle(registered);
    return;
  }
  // (After its chosen item was reported.)
  if (event.closed === true) {
    resolvePopup();
    return;
  }
  if (id === 0) return;
  let f: any = popup.get(id);
  let view = f === undefined ? 0 : popupWindow;
  if (f === undefined) f = app.find(id) ?? dock.find(id) ?? tray.find(id);
  if (f === undefined) {
    const item = menuFunction(id);
    f = item === null ? shortcutOf(id)?.press : item.f;
    if (item !== null) view = item.view;
  }
  // (The app's own menus and shortcuts are of no window.)
  if (view === 0) view = actingWindow();
  // The tray's click gets `{ bounds }`: the icon's frame, `null` where the
  // platform does not report one.
  if (id === trayClick || id === retiredTrayClick) callItem(f, view, { bounds: event.bounds ?? null });
  else callItem(f, view);
});
