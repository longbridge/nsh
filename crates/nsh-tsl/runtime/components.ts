// `nsh:components`: Rust components of UI sets (`nsh/base`'s `Button`) on
// ts-lite. A component is a `View` host whose `component` prop names its
// spec; filled slots are holders inside it (`componentSlot`), its value
// props are decoded in Rust by the spec (`setRustProp`), its events come
// as `onNativeEvent` on the host.
import { componentSpec, setRustProp, setListened, insertNode } from "native:nsh";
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

/** A value of a UI set that ts-lite does not provide yet. */
export function missingValue(name: string): any {
  return (...args: any[]): any => {
    throw new Error(`${name} is not supported on ts-lite yet`);
  };
}

export function rustComponent(name: string, props: any): any {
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
