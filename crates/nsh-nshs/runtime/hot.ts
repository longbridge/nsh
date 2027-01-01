// `nsh:hot`: modules replaced while the app runs (development builds only),
// as nsh-js's `hot.rs` does. The app is compiled again with the new versions
// of its modules beside the old ones, and goes on in the new program: the
// code the JSX compiler generates (`src/jsx/hot.rs`) tells here what each
// version has.
//
// Components (top-level functions rendering JSX) are registered by module
// and name, and every version of one renders the one registered last. The
// mounted instances whose code changed render again; contexts, and the
// signals and navigators whose initializer's code is the same, stay. A
// `mount` call made again with the same component keeps what it mounted.
import { setHotFailed, uncaught } from "native:nsh";
import { Cell, batch, caughtFor, currentOwner, memo, setHotHooks, track, untracked, write } from "nsh-reactive";
import { live } from "nsh:dom";

class Component {
  sig: string;
  /** The function rendering it now. */
  render: any;
  /** Changes to render its instances again. */
  version: Cell<number> = new Cell<number>(0, null, false);
  constructor(sig: string, render: any) {
    this.sig = sig;
    this.render = render;
  }
}

/** What a `mount` call mounted. */
class Mounted {
  app: object;
  /** Made outside any module's run (after an `await`). */
  late: boolean;
  dispose: () => void;
  constructor(app: object, late: boolean, dispose: () => void) {
    this.app = app;
    this.late = late;
    this.dispose = dispose;
  }
}

/** A value made at the top level of a module, by its initializer's code. */
class Kept {
  sig: string;
  value: any;
  constructor(sig: string, value: any) {
    this.sig = sig;
    this.value = value;
  }
}

/** The default value of a context. */
class Default {
  read: () => unknown;
  set: (value: any) => void;
  constructor(read: () => unknown, set: (value: any) => void) {
    this.read = read;
    this.set = set;
  }
}

/** By `module:name`. */
const components: Map<string, Component> = new Map<string, Component>();
const kept: Map<string, Kept> = new Map<string, Kept>();
/** By function given to `mount`, its component. */
const names: WeakMap<object, string> = new WeakMap<object, string>();
const defaults: WeakMap<object, Default> = new WeakMap<object, Default>();
/** By module: what undoes what its top-level code did, and what it mounted. */
const undos: Map<string, (() => void)[]> = new Map<string, (() => void)[]>();
/** By module: what parks what its top-level code made ([`parkable`]), and
 * that of the versions before. */
const parks: Map<string, (() => boolean)[]> = new Map<string, (() => boolean)[]>();
let superseded: (() => boolean)[] = [];
const mounts: Map<string, Mounted[]> = new Map<string, Mounted[]>();
/** What the version before of the module running now mounted: its next
 * `mount` call of the same component keeps the first. */
let before: Mounted[] = [];
let current: string | null = null;
/** The module that ran last: the entry, once all did. */
let last = "";
let forced = false;
/** Components to render again once every module ran. */
let stale: Component[] = [];

function run(f: () => void): void {
  try {
    f();
  } catch (e) {
    uncaught(e);
  }
}

function unmount(all: Mounted[]): void {
  for (const m of all) run(m.dispose);
}

function same(a: object, b: object): boolean {
  if (a === b) return true;
  const name = names.get(a);
  return name !== undefined && name === names.get(b);
}

function mountsOf(module: string): Mounted[] {
  let all = mounts.get(module);
  if (all === undefined) {
    all = [];
    mounts.set(module, all);
  }
  return all;
}

setHotHooks({
  undo(undo: () => void): void {
    if (current === null) return;
    const all = undos.get(current);
    if (all === undefined) undos.set(current, [undo]);
    else all.push(undo);
  },
  made(park: () => boolean): void {
    if (current === null) return;
    const all = parks.get(current);
    if (all === undefined) parks.set(current, [park]);
    else all.push(park);
  },
  running(): boolean {
    return current !== null;
  },
  reuse(app: object, hasProps: boolean): (() => void) | null {
    if (current === null) {
      // A run the entry made before it ran again can still finish its
      // `await` and mount after the new run did.
      const all = mountsOf(last);
      const gone = all.filter((m: Mounted): boolean => m.late && same(m.app, app));
      mounts.set(last, all.filter((m: Mounted): boolean => !gone.includes(m)));
      unmount(gone);
      return null;
    }
    if (before.length > 0 && !hasProps && same(before[0].app, app)) {
      const m = before.shift()!;
      mountsOf(current).push(m);
      return m.dispose;
    }
    const gone = before;
    before = [];
    unmount(gone);
    return null;
  },
  mounted(app: object, dispose: () => void): void {
    mountsOf(current === null ? last : current).push(new Mounted(app, current === null, dispose));
  },
  context(key: object, read: () => unknown, set: (value: any) => void): void {
    defaults.set(key, new Default(read, set));
  },
});

/** Module `id` runs; `again`: for what it imports, its code being what it
 * was. */
export function begin(id: string, again: boolean): void {
  current = id;
  last = id;
  forced = again;
  before = mounts.get(id) ?? [];
  mounts.set(id, []);
  const undo = undos.get(id);
  undos.delete(id);
  if (undo !== undefined) for (const f of undo) run(f);
  const old = parks.get(id);
  parks.delete(id);
  if (old !== undefined) superseded.push(...old);
}

/** Module `id` ran. */
export function end(id: string): void {
  current = null;
  forced = false;
  const gone = before;
  before = [];
  unmount(gone);
}

/** Every module of an update ran, or one threw. */
export function finish(): void {
  if (current !== null) end(current);
  const again = stale;
  stale = [];
  if (again.length > 0) {
    batch((): void => {
      for (const c of again) write(c.version, c.version.value + 1);
    });
  }
  // What the versions before made and nothing follows, now that the stale
  // components follow the new ones, is parked. (One that parks may be all
  // that followed another, made before it.)
  superseded.reverse();
  let before = -1;
  while (superseded.length !== before) {
    before = superseded.length;
    superseded = superseded.filter((park: () => boolean): boolean => !park());
  }
  superseded.reverse();
}
setHotFailed(finish);

function register(name: string, sig: string, render: any): void {
  const c = components.get(name);
  if (c === undefined) {
    components.set(name, new Component(sig, render));
    return;
  }
  if (forced || (c.sig !== sig && !(c.sig === "" && c.render === render))) stale.push(c);
  c.sig = sig;
  c.render = render;
}

/** Component `name`, rendered before its module registers it. */
function early(name: string, own: any): Component {
  const c = new Component("", own);
  components.set(name, c);
  return c;
}

/** What component `name` renders, `own` being this version's function. */
function rendered(name: string, own: any, call: (render: any) => any): any {
  const c = components.get(name) ?? early(name, own);
  return live(
    memo<any>(
      (): any => {
        track(c.version);
        return untracked((): any => {
          // A component that throws reports the error and renders nothing,
          // ready for the fix.
          try {
            return call(c.render);
          } catch (e) {
            if (!caughtFor(currentOwner(), e)) uncaught(e);
            return undefined;
          }
        });
      },
      null,
      true,
    ),
  );
}

/** Function `used` of a module is component `name`, which `render`
 * renders. */
export function component(name: string, sig: string, used: any, render: any): void {
  names.set(used as object, name);
  register(name, sig, render);
}

/** The body of the function component `name` is used as. */
export function render<P, R>(name: string, own: (props: P) => R, props: P): R {
  const mine: any = own;
  return rendered(name, mine, (f: any): any => (f === mine ? own(props) : f(props))) as R;
}

export function bare<R>(name: string, own: () => R): R {
  const mine: any = own;
  return rendered(name, mine, (f: any): any => (f === mine ? own() : f({}))) as R;
}

/** The function component `name` is used as, `own` being the variable's
 * initializer. */
export function made<P, R>(name: string, sig: string, own: (props: P) => R): (props: P) => R {
  const used = (props: P): R => render<P, R>(name, own, props);
  component(name, sig, used, own);
  return used;
}

export function madeBare<R>(name: string, sig: string, own: () => R): () => R {
  const used = (): R => bare<R>(name, own);
  component(name, sig, used, own);
  return used;
}

/** What `mount` is given for a function written in the call. */
export function mounted(name: string, sig: string, own: (props: any) => unknown): (props: any) => unknown {
  const used = (props: any): unknown => render<any, unknown>(name, own, props);
  component(name, sig, used, own);
  return used;
}

/** The value first made as `name`, unless its type is another now. */
function valueOf<T>(name: string, sig: string, value: T): T {
  const was = kept.get(name);
  if (was !== undefined && was.sig === sig) {
    try {
      return was.value as T;
    } catch (e) {
      // Made of a type the module declares otherwise now.
    }
  }
  kept.set(name, new Kept(sig, value));
  return value;
}

/** Context `name`: the first one made, with the new one's default. */
export function context<T>(name: string, value: T): T {
  const first = valueOf<T>(name, "", value);
  const mine = defaults.get((value as any).key as object);
  const its = defaults.get((first as any).key as object);
  if (mine !== undefined && its !== undefined && mine !== its) its.set(mine.read());
  return first;
}

export function keep<T>(name: string, sig: string, value: T): T {
  return valueOf<T>(name, sig, value);
}
