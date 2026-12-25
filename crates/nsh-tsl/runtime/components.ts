// `nsh:components`: Rust components of UI sets (`nsh/base`'s `Button`) on
// ts-lite. A component is a `View` host whose `component` prop names its
// spec; filled slots are holders inside it (`componentSlot`), its value
// props are decoded in Rust by the spec (`setRustProp`), its events come
// as `onNativeEvent` on the host.
import { callRustFunction, classCall, classDispose, componentCall, componentSpec, setRustProp, setListened, moduleCall, setCallbackListener, setReplyListener } from "native:nsh";
import { ViewNode, element, insert, insertBefore, prop, replies, spread } from "nsh:rt";
import { Cell, renderEffect, track, untracked, write } from "nsh-reactive";

const specs: Map<string, any> = new Map<string, any>();

function specOf(name: string): any {
  let spec = specs.get(name);
  if (spec === undefined) {
    const text = componentSpec(name);
    if (text === "") throw new Error(`no component ${name}`);
    spec = JSON.parse(text);
    specs.set(name, spec);
  }
  return spec;
}

function handlerName(event: string): string {
  return "on" + event.charAt(0).toUpperCase() + event.slice(1);
}

function json(v: any): string {
  if (v === undefined) return "";
  const s: any = JSON.stringify(v);
  return s === undefined ? "" : s;
}

/** Method `method` of the ref of component `name` on `node`, run by the
 * core in order with the UI (`void` methods). */
export function componentOp(name: string, method: string, node: ViewNode, args: unknown[]): void {
  const out: any = JSON.parse(componentCall(name, method, node.id, JSON.stringify(encode(args)), false));
  if (out.error !== undefined) throw thrownError(out.error);
}

/** Method `method` of the ref of component `name` on `node`: a promise of
 * its answer. */
export function componentAsync<R>(name: string, method: string, node: ViewNode, args: unknown[]): Promise<R> {
  return later<R>((): any => JSON.parse(componentCall(name, method, node.id, JSON.stringify(encode(args)), true)));
}

/** Whether `props` has `key`, without reading it (a getter's elements are
 * made each read). */
export function hasProp(props: any, key: string): boolean {
  return Object.keys(props).includes(key);
}

export function rustComponent(name: string, props: any, makeRef?: (node: ViewNode) => unknown): ViewNode {
  const spec: any = specOf(name);
  const node = element("view");
  prop(node, "component", name);
  let anchor: ViewNode | undefined = undefined;
  const slots: string[] = spec.slots;
  for (const slot of slots) {
    if (!hasProp(props, slot)) continue;
    const holder = element("view");
    prop(holder, "componentSlot", slot);
    insert(holder, (): any => props[slot]);
    insertBefore(node, holder, null);
    if (anchor === undefined) anchor = holder;
  }
  // Events: the handlers the app passes, called with the event's data.
  const events: string[] = spec.events;
  let handles = false;
  for (const e of events) {
    if (typeof props[handlerName(e)] === "function") handles = true;
  }
  if (handles) {
    setListened(node.id, true);
    prop(node, "onNativeEvent", (event: any): void => {
      const handler: any = props[handlerName(event.name)];
      if (typeof handler === "function") handler(event.data);
    });
  }
  // One effect reads every prop and sends those that changed.
  const keys: any[] = spec.keys;
  const prev: any[] = [];
  renderEffect((): void => {
    for (let i = 0; i < keys.length; i++) {
      const key: string = keys[i][0];
      const decoded: boolean = keys[i][1];
      const value: any = props[key];
      if (i < prev.length && prev[i] === value) continue;
      if (decoded) {
        setRustProp(node.id, name, key, json(value));
      } else if (value !== undefined || i < prev.length) {
        prop(node, key, value);
      }
      prev[i] = value;
    }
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
  if (spec.children && hasProp(props, "children")) {
    insert(node, (): any => props.children, anchor);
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
// Arguments and results cross as JSON; class instances as `{ $instance, $class }`,
// blobs whose bytes stay in Rust as `{ $blob }`, Rust functions as `{ $function }` and functions as `{ $callback }`
// handles (docs/nsh-integration.md in the ts-lite repository). Nodes do not
// cross.

/** The error a module function threw (`{ class, message, fields }`). */
function thrownError(t: any): Error {
  const message: string = typeof t.message === "string" ? t.message : String(t.message);
  const e: Error = t.class === "TypeError" ? new TypeError(message) : t.class === "RangeError" ? new RangeError(message) : new Error(message);
  const any: any = e;
  const fields: any = t.fields;
  if (fields !== undefined && fields !== null) for (const k in fields) any[k] = fields[k];
  return e;
}

/** The id the next `new` of a class wraps (0: it makes an instance). */
let wrapping = 0;

/** The id a class's constructor wraps, if a result made it (0: none). */
export function takeWrapped(): number {
  const w = wrapping;
  wrapping = 0;
  return w;
}

/** The objects of the classes, by name: made for an instance's id. */
const makers: Map<string, (id: number) => object> = new Map();
/** The objects of the instances, by id: one object each. */
const objects: Map<number, object> = new Map();

/** Registers class `name`: `make` makes an object for an id. */
export function registerClass(name: string, make: (id: number) => object): void {
  makers.set(name, (id: number): object => {
    wrapping = id;
    const o = make(id);
    wrapping = 0;
    return o;
  });
}

/** Keeps `o` as the object of instance `id`. */
export function adopt(id: number, o: object): void {
  objects.set(id, o);
}

/** A result's value: instances' handles made objects. */
function revive(v: any): any {
  if (typeof v !== "object" || v === null) return v;
  if (Array.isArray(v)) {
    const out: any[] = [];
    const n: number = v.length;
    for (let i = 0; i < n; i++) out.push(revive(v[i]));
    return out;
  }
  const sid: any = v.$signal;
  if (typeof sid === "number") {
    // A signal Rust writes (an `Accessor<T>`): its reader.
    const cell = new Cell<any>(revive(v.value), null, true);
    cells.set(sid, cell);
    return (): any => {
      track(cell);
      return cell.value;
    };
  }
  const fid: any = v.$function;
  if (typeof fid === "number") {
    // A Rust function (`Storage.on`'s unsubscribe).
    const handle: number = fid;
    return (): void => callRustFunction(handle);
  }
  const blob: any = v.$blob;
  if (typeof blob === "number") {
    // A blob whose bytes stay in Rust (a picked file): a `Blob` or `File`.
    const size: number = v.size;
    const type: string = v.type;
    const name: any = v.name;
    const lastModified: any = v.lastModified;
    return __nshNativeBlob(blob, size, type, typeof name === "string" ? name : null, typeof lastModified === "number" ? lastModified : 0);
  }
  const id: any = v.$instance;
  if (typeof id === "number") {
    const known = objects.get(id);
    if (known !== undefined) return known;
    const make = makers.get(String(v.$class));
    if (make === undefined) return v;
    const o = make(id);
    objects.set(id, o);
    return o;
  }
  // (A new object: `v` could be any, and ts-lite would take every object that
  // becomes `any` to be written to here.)
  const out: any = {};
  for (const k in v) out[k] = revive(v[k]);
  return out;
}

/** The signals Rust writes, by id. */
const cells: Map<number, Cell<any>> = new Map();

/** The functions Rust holds, by id. */
const callbacks: Map<number, any> = new Map();
let lastCallback = 0;

/** Function `f` as an argument: a handle Rust calls it by. */
export function cb(f: any): unknown {
  if (f === null || f === undefined) return f;
  lastCallback++;
  callbacks.set(lastCallback, f);
  return { $callback: lastCallback };
}

/** Argument `a` as it crosses: a function as a handle (`cb`). */
function fnArg(a: any): any {
  if (typeof a !== "function") return a;
  // A UI set's class (`StarterKit` in `extensions`): its name, which Rust
  // reads as the class's.
  const name: any = a.name;
  if (typeof name === "string" && makers.has(name)) return { $class: name, name: name };
  return cb(a);
}

/** Whether `a` holds a function (in arrays and objects). */
function holdsFunction(a: any, depth: number): boolean {
  if (typeof a === "function") return true;
  // (A view crosses by its id: `ViewNode.toJSON`.)
  if (depth > 16 || typeof a !== "object" || a === null || a instanceof ViewNode) return false;
  if (Array.isArray(a)) {
    const n: number = a.length;
    for (let i = 0; i < n; i++) if (holdsFunction(a[i], depth + 1)) return true;
    return false;
  }
  for (const k of Object.keys(a)) if (holdsFunction(a[k], depth + 1)) return true;
  return false;
}

/** `a` with its functions (in arrays and objects) as handles. */
function encodeValue(a: any, depth: number): any {
  if (!holdsFunction(a, depth)) return a;
  if (typeof a === "function") return fnArg(a);
  if (Array.isArray(a)) {
    const out: any[] = [];
    const n: number = a.length;
    for (let i = 0; i < n; i++) out.push(encodeValue(a[i], depth + 1));
    return out;
  }
  const out: any = {};
  for (const k of Object.keys(a)) out[k] = encodeValue(a[k], depth + 1);
  return out;
}

/** A call's arguments as they cross (functions as handles, in arrays and
 * objects too). */
function encode(args: unknown[]): unknown[] {
  const out: unknown[] = [];
  for (const a of args) out.push(encodeValue(a, 0));
  return out;
}

/** `f(...args)` of a function held as `any` (no spread through `any` on
 * ts-lite). */
function callAny(f: any, args: any[]): unknown {
  switch (args.length) {
    case 0:
      return f();
    case 1:
      return f(args[0]);
    case 2:
      return f(args[0], args[1]);
    case 3:
      return f(args[0], args[1], args[2]);
    case 4:
      return f(args[0], args[1], args[2], args[3]);
    default:
      return f(args[0], args[1], args[2], args[3], args[4]);
  }
}

setCallbackListener((id: number, json: string): string => {
  if (id < 0) {
    // A signal's writer.
    const cell = cells.get(-id);
    if (json === "") {
      cells.delete(-id);
      return "";
    }
    if (cell === undefined) return JSON.stringify({ ok: false });
    const args: any[] = revive(JSON.parse(json));
    write(cell, args[0]);
    return JSON.stringify({ ok: true });
  }
  if (json === "") {
    callbacks.delete(id);
    return "";
  }
  const f = callbacks.get(id);
  if (f === undefined) return JSON.stringify({ error: { message: "the function was let go" } });
  try {
    const args: any[] = revive(JSON.parse(json));
    const r: unknown = callAny(f, args);
    return JSON.stringify({ ok: r === undefined ? null : r });
  } catch (e) {
    return JSON.stringify({ error: { message: e instanceof Error ? e.message : String(e) } });
  }
});

setReplyListener((call: number, ok: boolean, json: string): void => {
  const r = replies.get(call);
  if (r === undefined) return;
  replies.delete(call);
  const v: any = JSON.parse(json);
  if (ok) r.resolve(revive(v));
  else r.reject(thrownError(v));
});

/** A call's answer (`{ ok }`, `{ error }`, `{ call }`) as its value. */
function sync(out: any): any {
  if (out.error !== undefined) throw thrownError(out.error);
  return revive(out.ok);
}

/** A call's answer as a promise of the core's answer. */
function later<R>(run: () => any): Promise<R> {
  return new Promise<R>((resolve, reject): void => {
    const out: any = run();
    if (out.error !== undefined) {
      reject(thrownError(out.error));
      return;
    }
    replies.set(out.call, { resolve: (v: any): void => resolve(v), reject });
  });
}

function call(module: string, name: string, args: unknown[], wait: boolean): any {
  return JSON.parse(moduleCall(module, name, JSON.stringify(encode(args)), wait));
}

/** A module function run in the call: its value, or what it throws. */
export function rustSync<R>(module: string, name: string, args: unknown[]): R {
  return sync(call(module, name, args, false));
}

/** A module function the core runs, whose answer nothing waits for. */
export function rustOp(module: string, name: string, args: unknown[]): void {
  const out: any = call(module, name, args, false);
  if (out.error !== undefined) throw thrownError(out.error);
}

/** A module function the core runs: a promise of its answer. */
export function rustAsync<R>(module: string, name: string, args: unknown[]): Promise<R> {
  return later<R>((): any => call(module, name, args, true));
}

function member(cls: string, name: string, kind: string, self: number, args: unknown[], wait: boolean): any {
  return JSON.parse(classCall(cls, name, kind, self, JSON.stringify(encode(args)), wait));
}

/** A new instance of class `cls`: its id. */
export function classNew(cls: string, args: unknown[]): number {
  const out: any = member(cls, "", "new", 0, args, false);
  if (out.error !== undefined) throw thrownError(out.error);
  return out.ok.$instance;
}

/** A class's member (`kind`: `method`, `get`, `set`, `static`) run in the call. */
export function classSync<R>(cls: string, name: string, kind: string, self: number, args: unknown[]): R {
  return sync(member(cls, name, kind, self, args, false));
}

/** A class's `async` member: a promise of the core's answer. */
export function classAsync<R>(cls: string, name: string, kind: string, self: number, args: unknown[]): Promise<R> {
  return later<R>((): any => member(cls, name, kind, self, args, true));
}

/** Frees instance `id` (`dispose()`). */
export function classFree(id: number): void {
  objects.delete(id);
  const why = classDispose(id);
  if (why !== "") throw new TypeError(why);
}
