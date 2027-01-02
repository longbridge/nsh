// `nsh:menus`: the menus elements hold (`contextMenu`, a screen's
// `ios.headerLeftItems` / `ios.headerRightItems`). The host reads the items
// (`src/desktop.rs`) and gives the ids of their functions, which the
// element keeps (`ViewNode.menus`): they are collected with it.
import { uncaught } from "native:nsh";
import { liveMenus, setMenuListener, setMenuReleaseListener, setNodeMenu } from "native:nsh-desktop";
import { batch, untracked } from "nsh-reactive";
import { inEventOf } from "nsh:dom";

/** The functions of one menu (or header button) of an element, by id. */
export class MenuFunctions {
  /** The host's number of a header menu the platform may present after it
   * was replaced (0: none), kept while the platform has it. */
  lifetime: number;
  functions: Map<number, any> = new Map<number, any>();
  /** `list`: the lifetime, then `id, function, …`. */
  constructor(list: any) {
    const items: any[] = list;
    this.lifetime = items[0];
    for (let i = 1; i + 1 < items.length; i += 2) this.functions.set(items[i], items[i + 1]);
  }
}

/** What holds menus: an element. */
export interface MenuOwner {
  id: number;
  menus: Map<string, MenuFunctions[]> | null;
}

/** The elements with menus, by id; not kept alive by it. */
const owners: Map<number, WeakRef<MenuOwner>> = new Map<number, WeakRef<MenuOwner>>();

/** Sets `name` (`contextMenu`, `headerLeftItems` or `headerRightItems`) of
 * `node` to `value`. */
export function setMenuProp(node: MenuOwner, name: string, value: any): void {
  const lists: any[] = setNodeMenu(node.id, name, value);
  const next: MenuFunctions[] = [];
  for (const l of lists) next.push(new MenuFunctions(l));
  let menus = node.menus;
  if (menus === null) {
    if (next.length === 0) return;
    menus = new Map<string, MenuFunctions[]>();
    node.menus = menus;
    owners.set(node.id, new WeakRef<MenuOwner>(node));
  }
  // The platform may still present an earlier header menu.
  const old = menus.get(name);
  if (old !== undefined && old.length > 0) {
    const live = liveMenus(node.id);
    for (const m of old) if (m.lifetime !== 0 && live.includes(m.lifetime)) next.push(m);
  }
  menus.set(name, next);
}

/** The platform let go of a header menu of screen `id`: its functions go. */
setMenuReleaseListener((id: number): void => {
  const node = owners.get(id)?.deref();
  const menus = node === undefined ? null : node.menus;
  if (menus === null) return;
  const live = liveMenus(id);
  for (const [name, list] of menus) {
    menus.set(
      name,
      list.filter((m: MenuFunctions): boolean => m.lifetime === 0 || live.includes(m.lifetime)),
    );
  }
});

/** Element `id` is gone. */
export function forgetMenus(id: number): void {
  owners.delete(id);
}

/** The function of the element's menu item `id`, and the element. */
export function menuFunction(id: number): { f: any; view: number } | null {
  for (const [view, ref] of owners) {
    const node = ref.deref();
    if (node === undefined) continue;
    const menus = node.menus;
    if (menus === null) continue;
    for (const list of menus.values()) {
      for (const m of list) {
        const f: any = m.functions.get(id);
        if (f !== undefined) return { f, view };
      }
    }
  }
  return null;
}

/** Calls the function of a menu item, with the tray's click where it is
 * one. It is of the window `view` is in, as a handler of the view's is. */
export function callItem(f: any, view: number, click?: any): void {
  if (typeof f !== "function") return;
  try {
    batch((): void => {
      untracked((): void => {
        inEventOf(view, (): void => {
          if (click === undefined) f();
          else f(click);
        });
      });
    });
  } catch (e) {
    uncaught(e);
  }
}

/** What `nsh/desktop` does with the root's menu events, once the app uses
 * it: its menus' functions, and the elements'. */
let desktop: ((event: any) => void) | null = null;

export function setDesktopMenus(handler: (event: any) => void): void {
  desktop = handler;
}

/** The root's menu event: a choice (`id`), or what only `nsh/desktop`'s
 * menus and shortcuts report. */
setMenuListener((event: any): void => {
  if (desktop !== null) desktop(event);
  else if (typeof event.id === "number" && event.id !== 0 && event.closed !== true) {
    const item = menuFunction(event.id);
    if (item !== null) callItem(item.f, item.view);
  }
});
