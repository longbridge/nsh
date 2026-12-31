// Rust parses shortcuts; the platform consumes matched keys synchronously.
// At a module's top level, unbinding waits for hot module replacement to run
// the module again (`hot.undoOnRerun`).
// Named actions (`load`, `bind(keystroke, action | null)`, `keystrokesFor`)
// are Rust's action keymap, as on native, which a page has only when the app
// uses them (`nsh_feature_keymap`); JS keeps the `onAction` handlers. The
// newest handler of the action a key runs gets `{ action, args, keystroke }`.
// From `1 << 31` the ids are Rust's own shortcuts, which JS never hears.
const ACTION_IDS = 1 << 30;

export function createKeymap(invoke, reactive, dom, platform, wake, hot) {
  let next = 1, entries = [], handlers = [];
  // The entries undone in this turn, by id. An effect that runs again undoes
  // its bindings, then makes them anew: one the same owner makes again gets
  // its id back, so that a key matched before runs it. No other gets that id.
  let undone = [];
  const idOf = identity => {
    const at = identity ? undone.findIndex(entry => entry.identity === identity) : -1;
    return at < 0 ? next++ : undone.splice(at, 1)[0].id;
  };
  // `name`: the function an error is of. `made`: Rust has this app's action keymap.
  let made = false;
  const call = (name, op, args) => {
    try { const result = invoke(op, args); wake(); return result; }
    catch (error) { throw new TypeError(`keymap.${name}: ${error.message}`); }
  };
  const label = (name, text) => call(name, 450, [String(text), !!platform.appleKeyboard]);
  const actions = (name, op, a, b, c) => {
    const result = call(name, op, [a, b, c, !!platform.appleKeyboard, made]);
    made = true;
    return result;
  };
  // The whole table: the keys of the actions `named` handles (Rust knows
  // them, by `id - ACTION_IDS`), then the entries of `list`.
  const send = (name, list, named = handlers) => {
    const rows = list.map(e => [e.text, e.id, e.when, e.repeat, e.passThrough, e.forFocus, e.overFocused]);
    if (named.length) actions(name, 455, named.map(h => h.name), rows);
    else call(name, 451, [rows, !!platform.appleKeyboard]);
  };
  const undo = remove => {
    if (reactive.getOwner()) reactive.cleanup(remove);
    else hot?.undoOnRerun(remove);
  };
  dom.rootProp("onKeyCommand", id => {
    if (id >= ACTION_IDS) {
      const [action, args, keystroke] = actions("onAction", 456, id - ACTION_IDS) ?? [];
      handlers.findLast(h => h.name === action)?.handler({ action, args, keystroke });
      return;
    }
    const entry = entries.find(entry => entry.id === id);
    if (entry) entry.handler({ keystroke: entry.text });
  });
  return {
    label(text) { return label("label", text); },
    bind(first, handler, options) {
      if ((first === null || typeof first !== "object") && (typeof handler === "string" || handler === null)) {
        const context = options?.context;
        actions("bind", 453, String(first), handler, context == null ? undefined : String(context));
        // Without the gate the call above does nothing: a mistyped keystroke is still an error.
        label("bind", first);
        if (handlers.length) send("bind", entries);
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
      const owner = reactive.getOwner();
      const added = pairs.map(([text, handler]) => {
        if (typeof handler !== "function") throw new TypeError(`keymap.bind: the handler of ${JSON.stringify(text)} is not a function`);
        if (next >= 0xffffffff) throw new RangeError("shortcut IDs exhausted");
        const identity = owner && JSON.stringify([owner, text, when, repeat, passThrough, forFocus, overFocused]);
        return { text, handler, id: idOf(identity), identity, when, repeat, passThrough, forFocus, overFocused };
      });
      const updated = [...entries, ...added];
      send("bind", updated); entries = updated;
      let removed = false;
      const unbind = () => {
        if (removed) return;
        const remaining = entries.filter(entry => !added.includes(entry));
        send("bind", remaining); entries = remaining; removed = true;
        if (!undone.length) queueMicrotask(() => { undone = []; });
        undone = [...undone, ...added].sort((a, b) => a.id - b.id);
        hot?.forgetUndo(unbind);
      };
      undo(unbind);
      return unbind;
    },
    load(table) {
      actions("load", 452, typeof table === "string" ? table : String(JSON.stringify(table)));
      if (handlers.length) send("load", entries);
    },
    keystrokesFor(name) { return actions("keystrokesFor", 454, String(name)); },
    onAction(name, handler) {
      if (typeof handler !== "function") throw new TypeError("keymap.onAction: the handler is not a function");
      const entry = { name: String(name), handler }, added = [...handlers, entry];
      send("onAction", entries, added); handlers = added;
      const remove = () => {
        const remaining = handlers.filter(h => h !== entry);
        if (remaining.length === handlers.length) return;
        send("onAction", entries, remaining); handlers = remaining;
        hot?.forgetUndo(remove);
      };
      undo(remove);
      return remove;
    },
  };
}
