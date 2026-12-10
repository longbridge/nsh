// The JSX facade delegates node ownership, value reconciliation, prop
// decoding and layout operations to Rust.
const PLATFORM_PROPS = new Set(["ios", "android", "macos", "windows", "desktop", "web"]);

export function createDom(invoke, values, reactive, live, wake) {
  const handlers = new WeakMap(), owners = new WeakMap(), heldProps = new WeakMap(), platformKeys = new WeakMap();
  let touches, measure, hot, platform, base, reduceMotion;
  const prototype = Object.create(null);
  for (const name of ["focus", "blur", "clearSelection", "selectAll", "scrollTo", "zoomTo", "scrollToIndex", "scrollToEnd", "reveal", "reload", "goBack", "goForward", "stopLoading", "injectJavaScript", "postMessage", "insertText", "commitComposition", "sendInput", "load", "seek"]) {
    prototype[name] = function (argument) { const id = values.nodeIds.get(this); if (id === undefined) throw new TypeError("nsh: not a node"); return call(314, [id, name, argument]); };
  }
  // A page's web view is an iframe whose document the app may not read:
  // `evaluate` rejects here, as `WebView.evaluateAvailable()` says.
  prototype.evaluate = async function (script, options) {
    if (typeof script !== "string") throw new TypeError("evaluate expects a script string");
    if (options !== undefined && (options === null || typeof options !== "object")) throw new TypeError("evaluate's options must be an object");
    if (!values.nodeIds.has(this)) throw new TypeError("nsh: not a node");
    const error = new Error("web views evaluate no scripts here");
    error.code = "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM";
    throw error;
  };
  prototype.setSelection = function (start, end = start) { return call(314, [values.nodeIds.get(this), "setSelection", { start: Number(start), end: Number(end) }]); };
  prototype.command = function (name, args) { return call(314, [values.nodeIds.get(this), "native", { name, args }]); };
  // A layout animation of this node's change whose `update` phase is
  // `transition` (an empty phase when it is not an object), as nsh-js sends it.
  prototype.animateLayout = function (transition) { const id = values.nodeIds.get(this); if (id === undefined) throw new TypeError("nsh: not a node"); return call(314, [id, "layoutAnimation", { update: Object(transition) === transition ? transition : {} }]); };
  prototype.scrollToOffset = function (options) { return this.scrollTo({ x: options?.offset, y: options?.offset, animated: options?.animated }); };
  prototype.measure = function () { return measure(this); };
  prototype.measureScrollPosition = function () { return measure(this, "scrollPosition"); };
  const finalizers = new FinalizationRegistry(id => {
    if (live()) { invoke(307, [id]); values.nodes.delete(id); wake(); }
  });
  const node = (id, text = false) => {
    const existing = values.nodes.get(id)?.deref();
    if (existing) return existing;
    const value = Object.create(prototype);
    values.nodeIds.set(value, id);
    owners.set(value, reactive.getOwner());
    values.nodes.set(id, new WeakRef(value));
    if (id !== 1) finalizers.register(value, id);
    return value;
  };
  values.makeNode = node;
  const root = node(1);
  const call = (op, args) => {
    if (!live()) throw new Error("the app was disposed");
    const result = invoke(op, args);
    wake();
    return result;
  };
  const ref = (target, node, name) => {
    if (values.signals.has(target)) { target.set(node); return true; }
    if (values.memos.has(target)) throw new TypeError("a ref cannot be a memo, which is read-only");
    if (typeof target === "function") { reactive.untracked(() => target(node)); return true; }
    if (typeof name === "string") throw new TypeError(`ref={${name}}: binding cannot be assigned and is neither a signal nor a function`);
    return false;
  };
  const prop = (node, name, value) => {
    if (name === "children") return;
    // A write of a name a platform prop set: the platform prop sets it
    // again even when unchanged (`platformProps` marks its own writes fresh).
    const shadowed = platformKeys.get(node);
    if (shadowed?.has(name)) shadowed.set(name, true);
    if (touches?.isProp(name)) { touches.set(node,name,value,owners.get(node)); return; }
    if (name === "panActivation") touches?.gate(node,value);
    if (name === "ref") { ref(value, node); return; }
    // A `tooltip` given by a function (in a development bundle an app's
    // component is its hot proxy's memo) follows what it gives, as QuickJS'
    // renderer does (`followed` in nsh-js' `dom.rs`).
    if (name === "tooltip" && typeof value === "function") { bindProp(node, name, value); return; }
    if (/^on[A-Z]/.test(name)) {
      let events = handlers.get(node);
      if (!events) handlers.set(node, events = new Map());
      if (typeof value === "function") events.set(name, value); else events.delete(name);
      call(305, [node, name, typeof value === "function"]);
      return;
    }
    // The browser's selection menu cannot take the app's items.
    if (name === "selectionMenu") return;
    if (PLATFORM_PROPS.has(name)) { platformProps(node, name, value); return; }
    call(303, [node, name, value]);
    hold(node, name, value);
  };
  const hold = (node, name, value) => {
    let held = heldProps.get(node);
    if (!held) heldProps.set(node, held = new Map());
    if (value === undefined || value === null) held.delete(name); else held.set(name, value);
  };
  // The props of this platform's object (`web`, and `desktop` in the
  // desktop idiom) are set as the element's own, those its previous object
  // had and this one has not unset; the other platforms' are ignored, as
  // QuickJS' renderer does (`platform_props` in nsh-js' `dom.rs`). An
  // unchanged key is set again only when it is a followed `tooltip`
  // function or a base prop of the same name wrote over it.
  const platformProps = (node, name, value) => {
    const previous = heldProps.get(node)?.get(name);
    hold(node, name, value);
    if (!(name === "desktop" ? platform?.desktop : name === platform?.os)) return;
    let keys = platformKeys.get(node);
    if (!keys) platformKeys.set(node, keys = new Map());
    const old = previous !== null && typeof previous === "object" ? previous : {};
    const set = (key, value) => {
      const full = name === "windows" ? `windows.${key}` : key;
      const same = Object.hasOwn(old, key) && old[key] === value;
      if (same && keys.get(full) === false && !(key === "tooltip" && typeof value === "function")) return;
      prop(node, full, value);
      if (value === undefined) keys.delete(full); else keys.set(full, false);
    };
    const next = value !== null && typeof value === "object" ? value : {};
    for (const key of Object.keys(old)) if (!Object.hasOwn(next, key)) set(key, undefined);
    for (const key of Object.keys(next)) set(key, next[key]);
  };
  const dynamic = (value, depth = 0) => typeof value === "function" || (depth < 64 && Array.isArray(value) && value.some(item => dynamic(item, depth + 1)));
  // Array results may be mutated in place and re-notified via `signal(arr, { equals: false })`,
  // so an item memo must not suppress updates by array identity.
  const itemEquals = (a, b) => !Array.isArray(a) && Object.is(a, b);
  // The memos a list's rows own (`own`): read as they are, with no memo
  // of their own.
  const owned = new WeakSet();
  const memoize = (value, depth = 0) => {
    if (typeof value === "function") return owned.has(value) ? value : itemMemo(value);
    if (depth < 64 && Array.isArray(value) && dynamic(value, depth)) {
      return value.map(item => memoize(item, depth + 1));
    }
    return value;
  };
  const itemMemo = fn => reactive.computed(() => memoize(fn()), { equals: itemEquals });
  // What a row renders, each function of it given a memo the row owns.
  const own = (value, depth = 0) => {
    if (typeof value === "function") {
      if (owned.has(value)) return value;
      const memo = itemMemo(value);
      owned.add(memo);
      return memo;
    }
    if (depth < 64 && Array.isArray(value) && dynamic(value, depth)) {
      return value.map(item => own(item, depth + 1));
    }
    return value;
  };
  // As QuickJS's insert (Solid's insertExpression): a returned function gets
  // an effect of its own and each function of an array a memo of its own;
  // tracked by the outer effect, what they read would make the components again.
  const insert = (parent, value, before = null) => {
    let previous = [];
    const show = value => { previous = call(308, [parent, value, previous, before]); };
    const run = value => {
      if (typeof value === "function") {
        value = value();
        if (typeof value === "function") { reactive.renderEffect(() => run(value)); return; }
      }
      if (Array.isArray(value) && dynamic(value)) { const items = memoize(value); reactive.renderEffect(() => show(items)); }
      else show(value);
    };
    reactive.renderEffect(() => run(value));
  };
  const append = (parent, child) => {
    if (values.nodeIds.has(child)) call(302, [parent, child, null]);
    else insert(parent, child);
  };
  const bindProp = (node, name, read) => reactive.renderEffect(() => prop(node, name, read()));
  const component = (Component, props) => reactive.untracked(() => Component(props));
  const cond = (when, then, otherwise) => {
    const condition = reactive.computed(() => Boolean(when()));
    return reactive.computed(() => {
      const render = condition() ? then : otherwise;
      return typeof render === "function" ? reactive.untracked(render) : undefined;
    });
  };
  const each = (source, render, key) => {
    const id = call(310, []);
    reactive.cleanup(() => call(312, [id]));
    // A function a row renders (an `<If>` whose branch is an expression)
    // gets a memo under the row's root, as QuickJS' rows do
    // (`own_row_output` in nsh-js' `dom.rs`): called by the list's memo,
    // the nodes it makes would be made again whenever a row came or went.
    // The list's parent reads the memo as it is (`owned`).
    const factory = (value, position) => {
      const item = reactive.signal(value), index = reactive.signal(position);
      return reactive.root(dispose => {
        try { return { item, index, dispose, output: own(render(item, index)) }; }
        catch (error) { dispose(); throw error; }
      });
    };
    return reactive.computed(() => {
      const items = source();
      return reactive.untracked(() => call(311, [id, items, factory, key]));
    });
  };
  const merge = (...sources) => new Proxy(Object.create(null), {
    get(_, name) {
      for (let i = sources.length - 1; i >= 0; i--) {
        const source = typeof sources[i] === "function" ? sources[i]() : sources[i];
        if (source && name in source) return source[name];
      }
    },
    // `"children" in props` (components with a children slot) asks the
    // sources, not the empty target.
    has(_, name) {
      return sources.some(source => {
        const value = typeof source === "function" ? source() : source;
        return value != null && name in value;
      });
    },
    ownKeys() { return [...new Set(sources.flatMap(source => Reflect.ownKeys((typeof source === "function" ? source() : source) ?? {})))]; },
    getOwnPropertyDescriptor(_, name) { return { enumerable: true, configurable: true }; },
  });
  const spread = (node, props) => {
    let keys = [];
    reactive.renderEffect(() => {
      const next = Object.keys(props);
      for (const key of keys) if (!next.includes(key)) prop(node, key, undefined);
      for (const key of next) prop(node, key, props[key]);
      keys = next;
    });
  };
  // `<Presence>`, as nsh-js's (`dom/presence.rs`, whose module docs say
  // how): its children as an array the parent's insert reconciles, a
  // removed one kept in its place, in its ending look, until the core says
  // its transitions ran (`transitionTime`, 315), a new one in its starting
  // look for its first frame. Phases go to the core through 316, which
  // sends nothing for raw text and says so: text comes and goes at once.
  const PRESENT = 0, STARTING = 1, ENDING = 2, ENDING_OUT_OF_FLOW = 3;
  const FIRST_FRAME_MS = 50;
  const setPhase = (node, phase) => call(316, [node, phase]);
  // The nodes `value` renders as, read tracked, as nsh-js's `resolve`.
  const nodesOf = (value, out = [], depth = 0) => {
    if (depth > 64) throw new TypeError("nsh: children nested too deeply");
    if (value === undefined || value === null || typeof value === "boolean") return out;
    if (values.nodeIds.has(value)) out.push(value);
    else if (typeof value === "function") nodesOf(value(), out, depth + 1);
    else if (Array.isArray(value)) for (const item of value) nodesOf(item, out, depth + 1);
    else out.push(call(301, [String(value)]));
    return out;
  };
  // A global timer (`requestAnimationFrame`, `setTimeout`), or `fn` now
  // where the realm has none.
  const later = (name, fn, ms) => {
    const timer = globalThis[name];
    if (typeof timer === "function") timer(fn, ms); else fn();
  };
  const presence = props => {
    props = props !== null && typeof props === "object" ? props : {};
    const owner = reactive.getOwner();
    const version = reactive.signal(0);
    // Its children in a memo of their own (Solid's `children()`): the
    // memo below runs again when an exit ends, which must not make them again.
    const children = !("when" in props) && "children" in props ? reactive.computed(() => memoize(props.children)) : undefined;
    let shown = [], rendered = false, generation = 0, content = null, disposed = false;
    const release = () => { const c = content; content = null; c?.dispose(); };
    reactive.cleanup(() => { disposed = true; shown = []; release(); });
    // `when`'s children, rendered once under a root of their own while
    // they show or leave: truthy again on their way out takes them back.
    const render = () => {
      content ??= reactive.runWithOwner(owner, () => reactive.root(dispose => ({ dispose, value: reactive.computed(() => memoize(props.children)) })));
      return content.value;
    };
    const enter = (child, g) => {
      if (disposed || child.phase !== STARTING || child.generation !== g || !shown.includes(child)) return;
      child.phase = PRESENT;
      setPhase(child.node, PRESENT);
    };
    const end = (child, g) => {
      if (disposed || child.phase !== ENDING || child.generation !== g) return;
      const i = shown.indexOf(child);
      if (i < 0) return;
      shown.splice(i, 1);
      // Its phase goes with it: inserted again later, it is a new child.
      setPhase(child.node, PRESENT);
      version.set(version() + 1);
    };
    const waitExit = (child, g) => {
      const after = ms => {
        ms = Number(ms);
        later("setTimeout", () => end(child, g), Number.isFinite(ms) && ms > 0 ? ms : 0);
      };
      Promise.resolve(measure(child.node, "transitionTime")).then(after, () => after(0));
    };
    return reactive.computed(() => {
      version();
      if (disposed) return [];
      const outOfFlow = Boolean(props.outOfFlow);
      let hidden = false, value;
      if ("when" in props) {
        if (props.when) value = render(); else hidden = true;
      } else value = children;
      const nodes = nodesOf(value);
      const reduced = Boolean(reduceMotion && reactive.untracked(reduceMotion));
      const before = shown, old = before.slice(), next = [], starts = [], exits = [];
      for (const node of nodes) {
        const i = old.findIndex(c => c?.node === node);
        if (i >= 0) {
          const child = old[i];
          old[i] = null;
          // Back before it went: its transitions run back.
          if (child.phase === ENDING) { child.phase = PRESENT; setPhase(node, PRESENT); }
          next.push(child);
          continue;
        }
        const child = { node, phase: PRESENT, generation: 0 };
        if (rendered && !reduced && setPhase(node, STARTING)) {
          child.phase = STARTING;
          child.generation = ++generation;
          starts.push(child);
        }
        next.push(child);
      }
      // The children that left, each after the one it followed (or first).
      let at = 0;
      old.forEach((child, i) => {
        if (!child) {
          const p = next.findIndex(c => c.node === before[i].node);
          if (p >= 0) at = p + 1;
          return;
        }
        if (child.phase !== ENDING) {
          if (reduced || !setPhase(child.node, outOfFlow ? ENDING_OUT_OF_FLOW : ENDING)) return;
          child.phase = ENDING;
          child.generation = ++generation;
          exits.push(child);
        }
        next.splice(at++, 0, child);
      });
      rendered = true;
      shown = next;
      // `when` falsy and nothing left to show: their root goes.
      if (hidden && !shown.length) release();
      for (const child of starts) {
        const g = child.generation, run = () => enter(child, g);
        later("requestAnimationFrame", run);
        later("setTimeout", run, FIRST_FRAME_MS);
      }
      for (const child of exits) waitExit(child, child.generation);
      return shown.map(c => c.node);
    });
  };
  let dispose;
  return {
    setMeasure(value) { measure = value; },
    setTouches(value) { touches = value; },
    setPlatform(value) { platform = value; },
    setReduceMotion(value) { reduceMotion = value; },
    Presence: presence,
    setHot(value) { hot = value; },
    // What `import.meta.url` resolves against: the page's base as the
    // player started (`player.baseURL`), not the realm's document's.
    setBase(value) { base = value; },
    rootProp: (name, value) => prop(root, name, value),
    listen(node, name, value) {
      let events = handlers.get(node);
      if (!events) handlers.set(node, events = new Map());
      if (typeof value === "function") events.set(name, value); else events.delete(name);
      call(309, [node, name, typeof value === "function"]);
    },
    rt: { element: tag => call(300, [tag]), text: value => call(301, [String(value)]),
      prop, bindProp, insert, append, component, cond, each, merge, spread,
      metaUrl: path => new URL(path, base ?? document.baseURI).href,
      ref,
    },
    mount(App, props) {
      // A hot update running the module again keeps what it mounted.
      const kept = hot?.reuse(App, props);
      if (kept) return kept;
      dispose?.();
      let stop;
      // Undoes this mount only: hot updates undo a module's earlier mounts
      // after it mounted anew.
      const unmount = () => {
        const release = stop;
        stop = null;
        if (dispose === unmount) dispose = null;
        release?.();
      };
      const input = props !== null && (typeof props === "object" || typeof props === "function") ? props : {};
      reactive.root(release => { stop = release; dispose = unmount; insert(root, component(App, input)); });
      hot?.rendered(App, unmount);
      return unmount;
    },
    event(id, name, payload) {
      if (name === "onTouch" && touches) return touches.dispatch(payload);
      const target = values.nodes.get(id)?.deref();
      const handler = target && handlers.get(target)?.get(name);
      if (handler) reactive.batch(() => reactive.runWithOwner(owners.get(target), () => reactive.untracked(() => reactive.protect(() => handler(payload)))));
    },
    dispose() { const stop = dispose; dispose = null; stop?.(); },
  };
}
