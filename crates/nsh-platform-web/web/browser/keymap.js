// Rust parses shortcuts; the platform consumes matched keys synchronously.
// At a module's top level, unbinding waits for hot module replacement to run
// the module again (`hot.undoOnRerun`).
// Named actions (`load`, `bind(keystroke, action | null)`, `keystrokesFor`)
// are Rust's action keymap, as on native, which a page has only when the app
// uses them (`nsh_feature_keymap`); JS keeps the `onAction` handlers. The
// newest handler of the action a key runs gets `{ action, args, keystroke }`.
const ACTION_IDS = 0xf0000000;

export function createKeymap(invoke, reactive, dom, platform, wake, hot) {
  let next = 1, entries = [], handlers = [];
  const call = (op, args) => {
    try { const result = invoke(op, args); wake(); return result; }
    catch (error) { throw new TypeError(error.message); }
  };
  const actions = (op, a, b, c) => call(op, [a, b, c, !!platform.appleKeyboard]);
  const send = (list, named = handlers) => {
    const keys = named.length ? actions(455, named.map(h => h.name)) : [];
    return call(451, [[...keys.map((text, i) => [text, ACTION_IDS + i]), ...list.map(e => [e.text, e.id, e.when, e.repeat, e.passThrough, e.forFocus, e.overFocused])], !!platform.appleKeyboard]);
  };
  const undo = remove => {
    if (reactive.getOwner()) reactive.cleanup(remove);
    else hot?.undoOnRerun(remove);
  };
  dom.rootProp("onKeyCommand", id => {
    if (id >= ACTION_IDS) {
      const [action, args, keystroke] = actions(456, id - ACTION_IDS) ?? [];
      handlers.findLast(h => h.name === action)?.handler({ action, args, keystroke });
      return;
    }
    const entry = entries.find(entry => entry.id === id);
    if (entry) entry.handler({ keystroke: entry.text });
  });
  return {
    label(text) { return call(450, [String(text), !!platform.appleKeyboard]); },
    bind(first, handler, options) {
      if ((first === null || typeof first !== "object") && (typeof handler === "string" || handler === null)) {
        const context = options?.context;
        actions(453, String(first), handler, context == null ? undefined : String(context));
        if (handlers.length) send(entries);
        return undefined;
      }
      let pairs;
      if (first !== null && typeof first === "object") { pairs = Object.entries(first); options = handler; }
      else {
        if (first == null) throw new TypeError("keymap.bind: expected a keystroke or object of handlers");
        pairs = [[String(first), handler]];
      }
      if (options != null && typeof options !== "object") throw new TypeError("keymap.bind: options must be an object");
      const when = options?.when, repeat = !!options?.repeat, passThrough = !!options?.passThrough, forFocus = !!options?.forFocus, overFocused = options?.overFocused === "pointer" ? "pointer" : !!options?.overFocused;
      if (when !== undefined && when !== "always" && when !== "notEditing") throw new TypeError("keymap.bind: when must be always or notEditing");
      if (typeof options?.overFocused === "string" && overFocused !== "pointer") throw new TypeError("keymap.bind: overFocused must be a boolean or pointer");
      const added = pairs.map(([text, handler]) => {
        if (typeof handler !== "function") throw new TypeError(`keymap.bind: the handler of ${JSON.stringify(text)} is not a function`);
        if (next >= 0xffffffff) throw new RangeError("shortcut IDs exhausted");
        return { text, handler, id: next++, when, repeat, passThrough, forFocus, overFocused };
      });
      const updated = [...entries, ...added];
      send(updated); entries = updated;
      let removed = false;
      const unbind = () => {
        if (removed) return;
        const remaining = entries.filter(entry => !added.includes(entry));
        send(remaining); entries = remaining; removed = true;
        hot?.forgetUndo(unbind);
      };
      undo(unbind);
      return unbind;
    },
    load(table) {
      actions(452, typeof table === "string" ? table : String(JSON.stringify(table)));
      if (handlers.length) send(entries);
    },
    keystrokesFor(name) { return actions(454, String(name)); },
    onAction(name, handler) {
      if (typeof handler !== "function") throw new TypeError("keymap.onAction: the handler is not a function");
      const entry = { name: String(name), handler }, added = [...handlers, entry];
      send(entries, added); handlers = added;
      const remove = () => {
        const remaining = handlers.filter(h => h !== entry);
        if (remaining.length === handlers.length) return;
        send(entries, remaining); handlers = remaining;
        hot?.forgetUndo(remove);
      };
      undo(remove);
      return remove;
    },
  };
}
