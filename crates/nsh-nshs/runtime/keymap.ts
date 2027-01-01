// `nsh:keymap`: `keymap` of `nsh`, the app's keyboard shortcuts. As on
// nsh-js, the host (`native:nsh-keymap`, src/keymap.rs) parses the
// keystrokes with the core's parser, keeps the action keymap and sends the
// surface's whole table to the core; the handlers stay here, by the ids the
// host gives, and run when the root's `onKeyCommand` reports a binding. An
// effect that runs again gets the ids it had.
import {
  action as actionOf,
  bind as bindKeys,
  bindAction,
  keystrokesFor as keystrokesOf,
  label as labelOf,
  load as loadTable,
  offAction,
  onAction as onActionId,
  scopeTo,
  unbind,
} from "native:nsh-keymap";
import { currentOwner, undoWithOwner } from "nsh-reactive";
import { setRootHandler } from "nsh:rt";
import { currentWindowNode, focusWindow, whenFirstWindowOpens } from "nsh:windows";
// The declarations' types (the module imports `nsh:impl`, which imports
// this one: types only).
import type { ActionEvent, KeyBindingOptions, Keymap, KeymapSection } from "nsh:decl.d.ts";

type KeyHandler = (e: { keystroke: string }) => void;

/** A binding's handler, with its keystroke as written. */
class Binding {
  keystroke: string;
  handler: KeyHandler;
  constructor(keystroke: string, handler: KeyHandler) {
    this.keystroke = keystroke;
    this.handler = handler;
  }
}

/** An `onAction` handler. */
class ActionHandler {
  id: number;
  name: string;
  handler: (e: ActionEvent) => void;
  constructor(id: number, name: string, handler: (e: ActionEvent) => void) {
    this.id = id;
    this.name = name;
    this.handler = handler;
  }
}

const bindings: Map<number, Binding> = new Map<number, Binding>();
/** The owners that made a binding, by the numbers the host knows them by (as
 * strings: nshs compiles `WeakMap` again for each kind of value, at every
 * start, and the runtime already has one of strings). */
const makers: WeakMap<object, string> = new WeakMap<object, string>();
let lastMaker = 0;
/** Oldest first. */
let actionHandlers: ActionHandler[] = [];
let listening = false;

/** Listens to the root's `onKeyCommand` while a binding or an action
 * handler is there. */
function listen(): void {
  const wanted = bindings.size > 0 || actionHandlers.length > 0;
  if (wanted === listening) return;
  listening = wanted;
  setRootHandler("onKeyCommand", wanted ? onKeyCommand : undefined);
}

/** The root's `onKeyCommand(id)`: runs the binding's handler with
 * `{ keystroke }` (as written), or the newest handler of the action the
 * key runs with `{ action, args, keystroke }`. */
function onKeyCommand(id: number): void {
  const binding = bindings.get(id);
  if (binding !== undefined) {
    binding.handler({ keystroke: binding.keystroke });
    return;
  }
  const json = actionOf(id);
  // A binding removed since the platform matched it.
  if (json === "") return;
  const event: ActionEvent = JSON.parse(json);
  for (let i = actionHandlers.length - 1; i >= 0; i--) {
    const h = actionHandlers[i];
    if (h.name === event.action) {
      h.handler(event);
      return;
    }
  }
}

/** Who makes a binding now: the current owner, which makes it again each time
 * it runs. Without one (an event handler, a module's top level) nobody makes
 * it again: each call is another. */
function maker(): number {
  const owner = currentOwner();
  const known = owner !== null ? makers.get(owner) : undefined;
  if (known !== undefined) return Number(known);
  lastMaker += 1;
  if (owner !== null) makers.set(owner, String(lastMaker));
  return lastMaker;
}

function optionsJson(options: any): string {
  if (options === undefined || options === null) return "";
  if (typeof options !== "object") throw new TypeError("keymap.bind: options must be an object");
  return JSON.stringify(options);
}

function nothing(): void {}

// `bind` is the object literal's method, typed by `Keymap` (on nshs an
// overloaded function or class method is not taken for `Keymap.bind` yet).
function bindAny(first: any, second: any, third: any): (() => void) | null {
  // `bind(keystroke, action | null, { context })`: a binding of the action
  // keymap.
  if (typeof first !== "object" && (typeof second === "string" || second === null)) {
    let context: any = null;
    if (third !== undefined && third !== null && third.context !== undefined) context = third.context;
    bindAction(String(first), JSON.stringify(second), JSON.stringify(context));
    return null;
  }
  const keys: string[] = [];
  const handlers: KeyHandler[] = [];
  let options: any = third;
  if (typeof first === "object" && first !== null) {
    for (const key of Object.keys(first)) {
      keys.push(key);
      handlers.push(first[key]);
    }
    options = second;
  } else if (typeof first === "string") {
    keys.push(first);
    handlers.push(second);
  } else {
    throw new TypeError('keymap.bind: expected a keystroke ("mod+k") or an object of keystrokes and handlers');
  }
  const json = optionsJson(options);
  for (let i = 0; i < keys.length; i++) {
    if (typeof handlers[i] !== "function") {
      throw new TypeError(`keymap.bind: the handler of ${JSON.stringify(keys[i])} is not a function`);
    }
  }
  const focus = options !== undefined && options !== null && !!options.forFocus && (options.scope === undefined || options.scope === null);
  const ids = bindKeys(keys, json, focus ? focusWindow() : currentWindowNode(), maker());
  // (Bound as the implicit first window renders, before it is one: the keys
  // of a focus are of that window once it opens.)
  if (focus) whenFirstWindowOpens((id: number): void => scopeTo(ids, id));
  for (let i = 0; i < ids.length; i++) bindings.set(ids[i], new Binding(keys[i], handlers[i]));
  listen();
  let done = false;
  const remove = (): void => {
    if (done) return;
    done = true;
    for (const id of ids) bindings.delete(id);
    unbind(ids);
    listen();
  };
  undoWithOwner(remove);
  return remove;
}

function load(table: string | KeymapSection[]): void {
  loadTable(typeof table === "string" ? table : JSON.stringify(table));
}

function onAction(name: string, handler: (e: ActionEvent) => void): () => void {
  if (typeof handler !== "function") throw new TypeError("keymap.onAction: the handler is not a function");
  const id = onActionId(name);
  actionHandlers.push(new ActionHandler(id, name, handler));
  listen();
  let done = false;
  const remove = (): void => {
    if (done) return;
    done = true;
    actionHandlers = actionHandlers.filter((h: ActionHandler): boolean => h.id !== id);
    offAction(id);
    listen();
  };
  undoWithOwner(remove);
  return remove;
}

function keystrokesFor(name: string): string[] {
  return JSON.parse(keystrokesOf(name));
}

function label(keystroke: string): string {
  return labelOf(keystroke);
}

/** The app's keyboard shortcuts: `keymap.bind("mod+k", openSearch)`. */
export const keymap: Keymap = {
  bind(first, second, third) {
    const remove = bindAny(first, second, third);
    // (Every branch gives a function, as the overloads' merged signature
    // asks: `bind(keystroke, action)` gives one doing nothing where nsh-js
    // gives `undefined`.)
    return remove !== null ? remove : nothing;
  },
  load: load,
  onAction: onAction,
  keystrokesFor: keystrokesFor,
  label: label,
};
