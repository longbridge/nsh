// `nsh:navigation`: `nsh/base`'s navigation and dialogs on ts-lite
// (`createNavStack`, `NavStack`, `NavPage`, `Dialog`), as nsh-js makes them
// natively (`nsh-js/src/navigation.rs`). A stack renders each route of its
// state with the app's function into a page (`<screen>`); pages stay
// mounted while their route is in the stack, and a page the user pops
// natively removes its route. A dialog is a `<modal>` holding the app's
// popup and, when styled, its backdrop. The desktops and the web show a
// page's `header` slot at its top (the core places it) and nothing else.
//
// The handlers of a page's and a dialog's native events are this module's:
// they keep the stack in step and call the app's props (`onDismiss`,
// `onBackPress`, `onOpen`, `onClose`, `onCancel`, `onOpenChange`).
import { ViewNode, bindProp, each, element, insert, prop } from "nsh:rt";
import {
  Cell,
  Computation,
  batch,
  computation,
  memo,
  onCleanup,
  provide,
  renderEffect,
  runNew,
  settle,
  track,
  untracked,
  userEffect,
  write,
} from "nsh-reactive";
import type {
  AndroidDialogHostProps,
  AndroidNavPageHostProps,
  ColorValue,
  DialogHostProps,
  Edges,
  IOSDialogHostProps,
  IOSNavPageHostProps,
  JSX,
  NavPageHostProps,
  StyleProp,
  ViewStyle,
} from "nsh:types";

type Accessor<T> = () => T;

// ----- the types (nsh-js's `navigation::TYPES`) -----

/** The routes of a `<NavStack>`: the app's values; each push is a page of its own, the same route pushed twice included. */
export interface NavStackState<R> {
  /** The routes, bottom to top (reactive). */
  routes: Accessor<readonly R[]>;
  /** Pushes a page. */
  push(route: R): void;
  /** Pops `count` pages (default 1; at least one stays). */
  pop(count?: number): void;
  /** Pops back to the first page. */
  popToRoot(): void;
  /** Replaces the top page. */
  replace(route: R): void;
  /** Replaces the pages with `routes`; a route that stays (the same value)
   * keeps its page and its state. */
  setRoutes(routes: R[]): void;
  /** Removes the topmost page of `route`, wherever it is. */
  remove(route: R): void;
}

export interface NavStackProps<R> {
  state: NavStackState<R>;
  /** Finds the stack in tests and `nsh test --trace`. */
  testID?: string;
  style?: StyleProp<ViewStyle>;
  class?: string;
  /** Renders a route; return a `<NavPage>` for header options. */
  children: (route: R, index: Accessor<number>) => JSX.Element;
  /** The routes changed: pushed, popped, replaced or set by the app, or a
   * page the user went back from (a back button, a swipe, the browser's
   * back). After the change is rendered; not for the routes the stack
   * starts with. */
  onChange?: (event: NavStackChangeEvent<R>) => void;
}

/** What a `<NavStack>`'s `onChange` gets. */
export interface NavStackChangeEvent<R> {
  /** The routes now, bottom to top. */
  routes: readonly R[];
}

// `StatusBar` is `nsh:types`' (the pages' and dialogs' host props use it).
export type { StatusBar, StatusBarForeground } from "nsh:types";

/** The colors of a page's system header (iOS and Android). */
export interface HeaderStyle {
  backgroundColor?: ColorValue;
  /** The title's. */
  color?: ColorValue;
  /** The back button's and the bar buttons'. */
  tintColor?: ColorValue;
}

export interface NavPageProps extends NavPageHostProps {
  /** Finds the page in tests and `nsh test --trace`. */
  testID?: string;
  ios?: IOSNavPageHostProps;
  android?: AndroidNavPageHostProps;
  /** The app's header on the desktops and the web, which have no system
   * header: placed at the top of the page, as wide as the page and as tall
   * as it lays out, with the content below it. NSH draws nothing else
   * there (no title, no back button); iOS and Android show their system
   * header instead. */
  header?: JSX.Element;
  /** iOS and Android: the system header's leading item. */
  headerLeft?: JSX.Element;
  /** iOS and Android: the system header's trailing item. */
  headerRight?: JSX.Element;
  /** iOS and Android: replaces the system header's title. */
  headerTitle?: JSX.Element;
  /** iOS and Android: the system header's colors. */
  headerStyle?: HeaderStyle;
  /** iOS and Android: the system header's colors as classes (`bg-*`,
   * `text-*` for the title, `tint-*` for the buttons); `headerStyle` wins
   * over them. */
  headerClass?: string;
  /** The user popped the page (back button, swipe); its route is gone. */
  onDismiss?: () => void;
  /** The user pressed back on the page (the header's back button, Android
   * back, Escape / Alt+Left / the mouse's back button on the desktops, the
   * browser's back), whether or not `popOnBack` let it pop. */
  onBackPress?: () => void;
  style?: StyleProp<ViewStyle>;
  class?: string;
  children?: JSX.Element;
}

/** What closed a dialog: Escape or the back button (`"cancel"`), a press
 * on its backdrop part, a sheet swiped down. */
export type DialogChangeReason = "cancel" | "backdropPress" | "swipe";

export interface DialogProps extends DialogHostProps {
  /** Finds the dialog in tests and `nsh test --trace`. */
  testID?: string;
  /** Shown while true (default). */
  open?: boolean;
  /** How it comes in and goes (default `"slide"`). */
  animation?: "slide" | "fade" | "none";
  /** What screen readers call it as the focus enters it: its title. */
  accessibilityLabel?: string;
  /** What screen readers read after its name: its message (an alert
   * dialog's "This can't be undone."). */
  accessibilityDescription?: string;
  /** What it is for screen readers (default `"dialog"`): `"alertdialog"`
   * for one that asks the user to confirm something or tells them
   * something urgent. */
  role?: "dialog" | "alertdialog";
  /** It finished appearing. */
  onOpen?: () => void;
  /** It went away: the user closed it, or the app removed it. */
  onClose?: () => void;
  /** The user tried to close it (Escape, back, a backdrop press, a swipe
   * down), whether or not a `closeOn*` flag let it close. */
  onCancel?: () => void;
  /** The user closed it (the `closeOn*` flag of what they did let it
   * close): it closes whatever `open` says, so keep `open` in sync (set it
   * to false here); while `open` stays true it stays closed, and it opens
   * again when `open` goes from false to true. */
  onOpenChange?: (event: { open: boolean; reason: DialogChangeReason }) => void;
  /** The popup's style: the view holding the children. The dialog itself
   * has no look: on the desktops and the web it is a transparent layer over
   * the window (`presentation` is ignored there). */
  style?: StyleProp<ViewStyle>;
  /** The popup's classes. */
  class?: string;
  /** The backdrop's style: with this or `backdropClass`, a view filling the
   * dialog behind the popup (none otherwise), whose presses are close
   * attempts (`"backdropPress"`, closing when `closeOnBackdropPress`). */
  backdropStyle?: StyleProp<ViewStyle>;
  /** The backdrop's classes (see `backdropStyle`). */
  backdropClass?: string;
  /** Finds the backdrop in tests and `nsh test --trace`. */
  backdropTestID?: string;
  children?: JSX.Element;
  ios?: IOSDialogHostProps;
  android?: AndroidDialogHostProps;
}

// ----- the state -----

/** A stack holds at most this many pages (nsh-js's `MAX_ARRAY_ITEMS`). */
const MAX_PAGES = 1 << 20;

/** One page of a stack: an object of its own around the route, so a route
 * pushed twice is two pages, and the user popping one removes that one.
 * (`any`: what `<NavStack>` reads of a state whatever its routes' type.) */
class Entry {
  route: any;
  /** What sends its page's `animation`. */
  animation: Computation | null = null;
  constructor(route: any) {
    this.route = route;
  }
}

/** A stack's pages, what `<NavStack>` renders (not generic: ts-lite does
 * not narrow to a generic class). */
class Pages {
  entries: Cell<Entry[]>;

  constructor(entries: Entry[]) {
    this.entries = new Cell<Entry[]>(entries, null, false);
  }

  /** The entries, tracked. */
  read(): Entry[] {
    track(this.entries);
    return this.entries.value;
  }

  /** Keeps the first `count` pages (a pop at the root changes nothing). */
  keep(count: number): void {
    const current = this.entries.value;
    if (count >= current.length) return;
    // The transition is the last page's `animation` as it is now: its page
    // goes before the effects of this turn run.
    const last = current[current.length - 1].animation;
    if (last !== null) untracked((): void => settle(last));
    write(this.entries, current.slice(0, count));
  }

  /** Removes `entry` (the user popped its page natively). */
  removeEntry(entry: Entry): void {
    const at = this.entries.value.indexOf(entry);
    if (at >= 0) this.removeAt(at);
  }

  removeAt(at: number): void {
    const next = this.entries.value.slice();
    next.splice(at, 1);
    write(this.entries, next);
  }
}

/** `createNavStack`'s state. */
class NavState<R> extends Pages implements NavStackState<R> {
  routes: Accessor<readonly R[]>;

  constructor(routes: R[]) {
    const entries: Entry[] = [];
    for (const route of routes) entries.push(new Entry(route));
    super(entries);
    const cell = this.entries;
    this.routes = memo<readonly R[]>(
      (): readonly R[] => {
        track(cell);
        const out: R[] = [];
        for (const e of cell.value) {
          const route: R = e.route;
          out.push(route);
        }
        return out;
      },
      null,
      false,
    );
  }

  push(route: R): void {
    const current = this.entries.value;
    if (current.length >= MAX_PAGES) {
      throw new RangeError(`nsh: a navigation stack holds at most ${MAX_PAGES} screens`);
    }
    const next = current.slice();
    next.push(new Entry(route));
    write(this.entries, next);
  }

  pop(count?: number): void {
    const n = count === undefined ? 1 : count > 0 ? Math.floor(count) : 0;
    this.keep(Math.max(this.entries.value.length - n, 1));
  }

  popToRoot(): void {
    this.keep(1);
  }

  replace(route: R): void {
    const next = this.entries.value.slice();
    next.pop();
    next.push(new Entry(route));
    write(this.entries, next);
  }

  setRoutes(routes: R[]): void {
    // A route that stays keeps its page (its entry), in order: the first
    // unused entry of the same route.
    const old = this.entries.value;
    const used: boolean[] = [];
    for (let i = 0; i < old.length; i++) used.push(false);
    const next: Entry[] = [];
    for (const route of routes) {
      let kept: Entry | undefined = undefined;
      for (let i = 0; i < old.length; i++) {
        if (!used[i] && old[i].route === route) {
          used[i] = true;
          kept = old[i];
          break;
        }
      }
      next.push(kept === undefined ? new Entry(route) : kept);
    }
    write(this.entries, next);
  }

  remove(route: R): void {
    const current = this.entries.value;
    for (let i = current.length - 1; i >= 0; i--) {
      if (current[i].route === route) {
        this.removeAt(i);
        return;
      }
    }
  }
}

/** The state of a `<NavStack>`: its routes, starting with `routes`. */
export function createNavStack<R>(routes: R[]): NavStackState<R> {
  if (!Array.isArray(routes)) throw new TypeError("createNavStack: an array of routes");
  return new NavState<R>(routes);
}

// ----- insets -----

/** The context key of the insets of the page or dialog around (an
 * `Accessor<Edges>`), for `safeAreaInsets()`. */
export const insetsKey: object = {};

/** The insets a page or dialog reports (`onInsets`), zero until it does
 * (`safeArea` is not on ts-lite yet). */
class Insets {
  reported: Cell<Edges | null> = new Cell<Edges | null>(null, null, false);
  read: Accessor<Edges>;
  constructor() {
    const reported = this.reported;
    this.read = memo<Edges>(
      (): Edges => {
        track(reported);
        const r = reported.value;
        return r === null ? { top: 0, right: 0, bottom: 0, left: 0 } : r;
      },
      null,
      false,
    );
  }
  /** Listens to `node`'s insets. */
  listen(node: ViewNode): void {
    const reported = this.reported;
    prop(node, "onInsets", (e: Edges): void => {
      write(reported, { top: e.top, right: e.right, bottom: e.bottom, left: e.left });
    });
  }
}

/** `children` read once, with `insets` provided to what they render (as
 * `any`: see `screen`). */
function withInsets(insets: Insets, children: () => any): Accessor<any> {
  return memo<any>(
    (): any => {
      provide(insetsKey, insets.read);
      return untracked(children);
    },
    null,
    false,
  );
}

// ----- props -----

/** The props of `props` but `skip` onto `node`, following them. A key goes
 * once it has had a value: ts-lite gives the fields an object literal
 * leaves out `undefined`, which would reset (and warn of) every prop the
 * element's props type declares. */
function spreadExcept(node: ViewNode, props: any, skip: string[]): void {
  const sent: Set<string> = new Set<string>();
  renderEffect((): void => {
    for (const k in props) {
      if (skip.indexOf(k) >= 0) continue;
      const value: any = props[k];
      if (value === undefined && !sent.has(k)) continue;
      sent.add(k);
      prop(node, k, value);
    }
  });
}

// ----- the stack -----

/** What sends the `animation` of each page. */
const animations: Map<number, Computation> = new Map<number, Computation>();

/** The callbacks telling the stacks that the user popped a page, by page. */
const popped: Map<number, () => void> = new Map<number, () => void>();

/** `<NavStack>`'s props as ts-lite types them: it does not infer the type
 * arguments of a generic component yet (`NavStack<R>`), so the routes are
 * `any` (`children` gets an `any` route). */
export interface NavStackAnyProps {
  /** A `NavStackState` (`createNavStack`'s). */
  state: object;
  /** Finds the stack in tests and `nsh test --trace`. */
  testID?: string;
  style?: StyleProp<ViewStyle>;
  class?: string;
  /** Renders a route; return a `<NavPage>` for header options. */
  children: (route: any, index: Accessor<number>) => JSX.Element;
  /** The routes changed (see `NavStackProps.onChange`). */
  onChange?: (event: NavStackChangeEvent<any>) => void;
}

/** A native navigation stack: UINavigationController on iOS (swipe back,
 * native header), a stack with a toolbar and predictive back on Android.
 * Pages stay mounted (with their state) while they are in the stack. */
export function NavStack(props: NavStackAnyProps): JSX.Element {
  const node = element("stack");
  spreadExcept(node, props, ["state", "children", "onChange"]);
  const s = props.state;
  if (!(s instanceof Pages)) throw new TypeError("NavStack: `state` is not createNavStack's");
  const state = s;
  // `onChange({ routes })` after each change, not for the first routes.
  let first = true;
  userEffect((): void => {
    const entries = state.read();
    if (first) {
      first = false;
      return;
    }
    // Untracked: a handler that changes is no change of the routes.
    untracked((): void => {
      const onChange = props.onChange;
      if (onChange === undefined) return;
      const routes: any[] = [];
      for (const e of entries) routes.push(e.route);
      onChange({ routes: routes });
    });
  });
  const rows = each<Entry>(
    (): readonly Entry[] => state.read(),
    (item: () => Entry, index: () => number): JSX.Element => {
      const entry = untracked(item);
      const rendered = untracked((): JSX.Element => props.children(entry.route, index));
      const pop = (): void => state.removeEntry(entry);
      // An accessor (a component rendering another) may render another
      // page later.
      if (typeof rendered === "function") {
        const accessor = rendered;
        return memo<JSX.Element>(
          (): JSX.Element => {
            let r: JSX.Element = accessor();
            while (typeof r === "function") r = r();
            const inner = r;
            return untracked((): JSX.Element => pageFor(inner, pop, entry));
          },
          null,
          false,
        );
      }
      return pageFor(rendered, pop, entry);
    },
  );
  insert(node, rows);
  return node;
}

/** The page for what a route rendered: itself when it is one (alone in a
 * list included), else a page around it; told about native pops (`pop`). */
function pageFor(rendered: JSX.Element, pop: () => void, entry: Entry): JSX.Element {
  let page: ViewNode | undefined = undefined;
  if (rendered instanceof ViewNode && rendered.tag === "screen") {
    page = rendered;
  } else if (Array.isArray(rendered) && rendered.length === 1) {
    // A context provider or a fragment around the `<NavPage>`.
    const only: JSX.Element = rendered[0];
    if (only instanceof ViewNode && only.tag === "screen") page = only;
  }
  const node = page === undefined ? screen({ children: rendered }) : page;
  const id = node.id;
  popped.set(id, pop);
  entry.animation = animations.get(id) ?? null;
  onCleanup((): void => {
    popped.delete(id);
  });
  return node;
}

/** Sends page `node` its `animation`, by a computation a pop brings up to
 * date before the page goes ([`Pages.keep`]). */
function followAnimation(node: ViewNode, props: any): void {
  let last: any = undefined;
  const send = computation((): void => {
    const value: any = props.animation;
    if (value === last) return;
    last = value;
    prop(node, "animation", value);
  }, false);
  runNew(send);
  const id = node.id;
  animations.set(id, send);
  onCleanup((): void => {
    animations.delete(id);
  });
}

/** One page of a `<NavStack>`: its `header` (desktops, the web) and the
 * system header's options (iOS, Android). */
export function NavPage(props: NavPageProps): JSX.Element {
  return screen(props);
}

/** `<NavPage>`'s page. */
function screen(props: NavPageProps): ViewNode {
  const node = element("screen");
  spreadExcept(node, props, [
    "children",
    "header",
    "headerLeft",
    "headerRight",
    "headerTitle",
    "animation",
    "onDismiss",
    "onBackPress",
    "onInsets",
  ]);
  followAnimation(node, props);
  const insets = new Insets();
  insets.listen(node);
  // A native pop tells the stack, then the app.
  prop(node, "onDismiss", (): void => {
    const pop = popped.get(node.id);
    if (pop !== undefined) {
      popped.delete(node.id);
      pop();
    }
    const own = props.onDismiss;
    if (own !== undefined) own();
  });
  // Only when the app listens: the event mask tells the platform whether
  // a back press goes to JS at all.
  if (untracked((): boolean => props.onBackPress !== undefined)) {
    prop(node, "onBackPress", (): void => {
      const own = props.onBackPress;
      if (own !== undefined) own();
    });
  }
  // The header's slots, then the content with the page's insets. Read as
  // `any`: merged props (a spread) are read by name, and ts-lite cannot
  // check an element (its type holds functions) read so.
  const p: any = props;
  const left = headerItem("left", (): any => p.headerLeft);
  const right = headerItem("right", (): any => p.headerRight);
  const title = headerItem("title", (): any => p.headerTitle);
  const header = headerItem("header", (): any => p.header);
  const content = withInsets(insets, (): any => p.children);
  insert(node, (): any => [left(), right(), title(), header(), content()]);
  return node;
}

/** A header slot: an item holding the app's content, while it has some. */
function headerItem(slot: string, content: () => any): Accessor<ViewNode | null> {
  return memo<ViewNode | null>(
    (): ViewNode | null => {
      const c = content();
      if (c === null || c === undefined || c === false) return null;
      return untracked((): ViewNode => {
        const item = element("headeritem");
        prop(item, "headerSlot", slot);
        insert(item, c);
        return item;
      });
    },
    null,
    false,
  );
}

// ----- dialogs -----

/** Whether a dialog was closed by the user while `open` stayed true
 * (`closed`, which the dialog's run resets without writing what it
 * reads), and `tick`, which runs it again. */
class DialogState {
  closed: boolean = false;
  tick: Cell<number> = new Cell<number>(0, null, false);
}

/** A modal surface over everything else, in its own native window layer
 * (`presentation` picks its form on iOS). It owns no look: `class` and
 * `style` style the popup, `backdropClass` and `backdropStyle` a backdrop
 * behind it. */
export function Dialog(props: DialogProps): JSX.Element {
  // Whether `open` lets the dialog show, changing only when that does: the
  // dialog follows the value, not each run of the expression giving it.
  const open = memo<boolean>((): boolean => props.open !== false, null, false);
  const state = new DialogState();
  return memo<ViewNode | null>(
    (): ViewNode | null => {
      // Tracked: a close by the user runs this again.
      track(state.tick);
      if (!open()) {
        // The app followed (or closed it itself): the next `open` shows it.
        state.closed = false;
        return null;
      }
      if (state.closed) return null;
      return untracked((): ViewNode => modal(props, state));
    },
    null,
    false,
  );
}

/** Whether the app styles a backdrop (`backdropClass` or `backdropStyle`). */
function hasBackdrop(props: DialogProps): boolean {
  return (
    (props.backdropClass !== undefined && props.backdropClass !== null) ||
    (props.backdropStyle !== undefined && props.backdropStyle !== null)
  );
}

/** Whether the dialog would slide its popup itself (nsh-js: it has a
 * backdrop, it slides, and its style has no `translate` of its own); the
 * layer then fades. */
function slidesPopup(props: DialogProps): boolean {
  if (!hasBackdrop(props)) return false;
  const animation = props.animation;
  if (animation !== undefined && animation !== null && animation !== "slide") return false;
  const style: any = props.style;
  if (style === undefined || style === null) return true;
  return style.translate === undefined || style.translate === null;
}

/** The dialog's `<modal>`, with its backdrop and popup. */
function modal(props: DialogProps, state: DialogState): ViewNode {
  const node = element("modal");
  spreadExcept(node, props, [
    "children",
    "open",
    "animation",
    "role",
    "class",
    "style",
    "backdropClass",
    "backdropStyle",
    "backdropTestID",
    "onInsets",
    "onOpen",
    "onClose",
    "onCancel",
    "onOpenChange",
  ]);
  if (slidesPopup(props)) {
    prop(node, "animation", "fade");
  } else {
    bindProp(node, "animation", (): any => props.animation);
  }
  // A dialog for screen readers unless the app says otherwise.
  bindProp(node, "role", (): any => (props.role === undefined ? "dialog" : props.role));
  const insets = new Insets();
  insets.listen(node);
  prop(node, "onShow", (): void => {
    const f = props.onOpen;
    if (f !== undefined) f();
  });
  prop(node, "onDismiss", (): void => {
    const f = props.onClose;
    if (f !== undefined) f();
  });
  prop(node, "onRequestClose", (e: any): void => {
    const reason: any = e === undefined || e === null ? undefined : e.reason;
    const why: DialogChangeReason =
      reason === "backdropPress" ? "backdropPress" : reason === "swipe" ? "swipe" : "cancel";
    closeAttempt(props, state, why);
  });
  const shown = memo<boolean>((): boolean => hasBackdrop(props), null, false);
  const backdrop = memo<ViewNode | null>(
    (): ViewNode | null => (shown() ? untracked((): ViewNode => backdropPart(props, state)) : null),
    null,
    false,
  );
  const popup = element("view");
  bindProp(popup, "class", (): any => props.class);
  bindProp(popup, "style", (): any => props.style);
  insert(popup, withInsets(insets, (): JSX.Element => props.children));
  insert(node, (): JSX.Element => [backdrop(), popup]);
  return node;
}

/** The backdrop: a view filling the dialog behind the popup, with the
 * app's `backdropClass` and `backdropStyle`; a press on it is a close
 * attempt (`"backdropPress"`). */
function backdropPart(props: DialogProps, state: DialogState): ViewNode {
  const view = element("view");
  bindProp(view, "class", (): any => {
    const own = props.backdropClass;
    return `absolute inset-0 ${typeof own === "string" ? own : ""}`;
  });
  bindProp(view, "style", (): any => props.backdropStyle);
  bindProp(view, "testID", (): any => props.backdropTestID);
  prop(view, "onPress", (): void => closeAttempt(props, state, "backdropPress"));
  // Its presses are the pointer's: no stop of Tab, nothing for assistive
  // technologies (they close the dialog with Escape or its own controls).
  prop(view, "focusable", false);
  prop(view, "accessibilityElementsHidden", true);
  return view;
}

/** The user tried to close a dialog: `onCancel`, then, when the `closeOn*`
 * flag of what they did lets it close, `onOpenChange({ open: false,
 * reason })` and the dialog closes. */
function closeAttempt(props: DialogProps, state: DialogState, reason: DialogChangeReason): void {
  const onCancel = props.onCancel;
  if (onCancel !== undefined) onCancel();
  const closes =
    reason === "backdropPress"
      ? props.closeOnBackdropPress
      : reason === "swipe"
        ? props.closeOnSwipe
        : props.closeOnEscape;
  if (closes === false || state.closed) return;
  batch((): void => {
    const onOpenChange = props.onOpenChange;
    if (onOpenChange !== undefined) onOpenChange({ open: false, reason: reason });
    // Closed whether or not the app keeps `open` in sync.
    state.closed = true;
    write(state.tick, state.tick.value + 1);
  });
}
