// `nsh:components`: Rust components of UI sets (`nsh/base`'s `Button`) on
// ts-lite. A component is a `View` host whose `component` prop names its
// spec; filled slots are holders inside it (`componentSlot`), its value
// props are decoded in Rust by the spec (`setRustProp`), its events come
// as `onNativeEvent` on the host.
import { componentSpec, setRustProp, setListened, insertNode, moduleCall, setReplyListener } from "native:nsh";
import { ViewNode, element, insert, prop, spread } from "nsh:rt";
import { renderEffect, untracked } from "nsh-reactive";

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

export function rustComponent(name: string, props: any): ViewNode {
  const spec: any = specOf(name);
  const node = element("view");
  prop(node, "component", name);
  let anchor: ViewNode | undefined = undefined;
  const slots: string[] = spec.slots;
  for (const slot of slots) {
    if (props[slot] === undefined) continue;
    const holder = element("view");
    prop(holder, "componentSlot", slot);
    insert(holder, (): any => props[slot]);
    insertNode(node.id, holder.id, 0);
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
    const methods: string[] = spec.methods;
    const target: any = methods.length === 0 ? node : { node: node };
    untracked((): void => {
      props.ref(target);
    });
  }
  if (spec.children && props.children !== undefined) {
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
    if (children && props.children !== undefined) {
      insert(node, (): any => props.children);
    }
    return node;
  };
}

// ----- module functions of UI sets (`AlertDialog.show`, `TextView.parse`) -----
// Arguments and results cross as JSON: functions, class instances and nodes
// do not (docs/nsh-integration.md in the ts-lite repository).

/** The error a module function threw (`{ class, message, fields }`). */
function thrownError(t: any): Error {
  const message: string = typeof t.message === "string" ? t.message : String(t.message);
  const e: Error = t.class === "TypeError" ? new TypeError(message) : t.class === "RangeError" ? new RangeError(message) : new Error(message);
  const any: any = e;
  const fields: any = t.fields;
  if (fields !== undefined && fields !== null) for (const k in fields) any[k] = fields[k];
  return e;
}

/** The calls waiting for the core's answers, by number. */
const replies: Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }> = new Map();

setReplyListener((call: number, ok: boolean, json: string): void => {
  const r = replies.get(call);
  if (r === undefined) return;
  replies.delete(call);
  const v: any = JSON.parse(json);
  if (ok) r.resolve(v);
  else r.reject(thrownError(v));
});

function call(module: string, name: string, args: unknown[], wait: boolean): any {
  return JSON.parse(moduleCall(module, name, JSON.stringify(args), wait));
}

/** A module function run in the call: its value, or what it throws. */
export function rustSync<R>(module: string, name: string, args: unknown[]): R {
  const out: any = call(module, name, args, false);
  if (out.error !== undefined) throw thrownError(out.error);
  return out.ok;
}

/** A module function the core runs, whose answer nothing waits for. */
export function rustOp(module: string, name: string, args: unknown[]): void {
  const out: any = call(module, name, args, false);
  if (out.error !== undefined) throw thrownError(out.error);
}

/** A module function the core runs: a promise of its answer. */
export function rustAsync<R>(module: string, name: string, args: unknown[]): Promise<R> {
  return new Promise<R>((resolve: (v: R) => void, reject: (e: Error) => void): void => {
    const out: any = call(module, name, args, true);
    if (out.error !== undefined) {
      reject(thrownError(out.error));
      return;
    }
    replies.set(out.call, { resolve: (v: any): void => resolve(v), reject });
  });
}
