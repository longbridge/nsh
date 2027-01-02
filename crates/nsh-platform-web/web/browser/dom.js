// The JSX facade delegates node ownership, value reconciliation, prop
// decoding and layout operations to Rust.
const PLATFORM_PROPS = new Set(["ios", "android", "macos", "windows", "desktop", "web"]);
// What makes a scroll view's content container when set.
const CONTENT_PROPS = new Set(["contentStyle", "contentClass"]);
// The props whose value is an element (`ELEMENT_PROPS` in nsh-js' `dom.rs`).
// A function may give one (a development bundle's component is its hot
// proxy's memo): followed as a bound prop. Reading one builds the element
// (`tooltip={<Tooltip>…</Tooltip>}` is a getter in a props object), so what
// reads a whole props object in one effect (a component's props, a list's, a
// spread) leaves these to effects of their own (`bindElement`): read with
// the others, the element would be built again each time any of them
// changed, and a `Tooltip` on screen would go with the one replaced.
export const FOLLOWED = new Set(["tooltip", "dragPreview"]);

export function createDom(invoke, values, reactive, live, wake) {
  const handlers = new WeakMap(), owners = new WeakMap(), heldProps = new WeakMap(), platformKeys = new WeakMap();
  const ownedNodes = new Map();
  let touches, measure, hot, platform, base;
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
    if (live() && !values.closed) { invoke(307, [id]); values.nodes.delete(id); wake(); }
  });
  values.releaseNode = id => {
    const target = values.nodes.get(id)?.deref();
    values.nodes.delete(id);
    if (target) {
      finalizers.unregister(target);
      handlers.delete(target);
      heldProps.delete(target);
      owners.delete(target);
      platformKeys.delete(target);
    }
  };
  const node = (id, text = false) => {
    const existing = values.nodes.get(id)?.deref();
    if (existing) return existing;
    const value = Object.create(prototype);
    values.nodeIds.set(value, id);
    const owner = reactive.getOwner();
    owners.set(value, owner);
    values.nodes.set(id, new WeakRef(value));
    if (id !== 1) {
      finalizers.register(value, id, value);
      if (owner && typeof reactive.cleanup === "function") {
        // Nodes created under a reactive owner (including a re-running
        // renderEffect/memo) are marked disposed on cleanup and released once
        // detached and the outermost call unwinds; caching and re-inserting
        // such a node across batches is therefore rejected as a released node.
        const key = values.accessorKey ? values.accessorKey(owner[0], owner[1]) : `${owner[0]}:${owner[1]}`;
        let list = ownedNodes.get(key);
        if (!list) {
          list = [];
          ownedNodes.set(key, list);
          reactive.cleanup(() => {
            ownedNodes.delete(key);
            if (live() && !values.closed && list.length) { invoke(317, [list]); wake(); }
          });
        }
        list.push(id);
      }
    }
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
  const inputs = new WeakSet();
  const element = tag => {
    const node = call(300, [tag]);
    if (tag === "input") inputs.add(node);
    return node;
  };
  const ref = (target, node, name) => {
    if (values.signals.has(target)) { target.set(node); return true; }
    if (values.memos.has(target)) throw new TypeError("a ref cannot be a memo, which is read-only");
    if (typeof target === "function") { reactive.untracked(() => target(node)); return true; }
    if (typeof name === "string") throw new TypeError(`ref={${name}}: binding cannot be assigned and is neither a signal nor a function`);
    return false;
  };
  // `bound`: the running effect sets it alone, and sets it again when what
  // it reads changes.
  const prop = (node, name, value, bound = false) => {
    if (name === "children") return;
    // A write of a name a platform prop set: the platform prop sets it
    // again even when unchanged (`platformProps` marks its own writes fresh).
    const shadowed = platformKeys.get(node);
    if (shadowed?.has(name)) shadowed.set(name, true);
    if (touches?.isProp(name)) { touches.set(node,name,value,owners.get(node)); return; }
    if (name === "panActivation") touches?.gate(node,value);
    if (name === "ref") { ref(value, node); return; }
    // A `tooltip` or `dragPreview` given by a function (in a development
    // bundle an app's component is its hot proxy's memo) follows what it
    // gives, as QuickJS' renderer does (`followed` in nsh-js' `dom.rs`).
    if (FOLLOWED.has(name) && typeof value === "function") { bindProp(node, name, value); return; }
    if (/^on[A-Z]/.test(name)) {
      let events = handlers.get(node);
      if (!events) handlers.set(node, events = new Map());
      if (typeof value === "function") events.set(name, value); else events.delete(name);
      call(305, [node, name, typeof value === "function"]);
      return;
    }
    // The browser keeps its own selection menu.
    if (name === "contextMenu") return;
    if (PLATFORM_PROPS.has(name)) { platformProps(node, name, value); return; }
    // Rust sets an input's bound text again after a write that changes
    // nothing, for which no effect runs (`Dom::edited` in `dom.rs`).
    call(303, bound && name === "value" ? [node, name, value, true] : [node, name, value]);
    hold(node, name, value);
  };
  const hold = (node, name, value) => {
    let held = heldProps.get(node);
    if (!held) heldProps.set(node, held = new Map());
    if (value === undefined || value === null) held.delete(name); else held.set(name, value);
  };
  // Whether a binding or a spread gives a scroll view's content prop that has
  // no value as undefined, which sets nothing, as in QuickJS' renderer
  // (`bind_prop_run`, `spread_props` in nsh-js' `dom.rs`): set, it would put
  // the children in a content container, which lays them out differently.
  const unset = (node, name, value) => value === undefined && CONTENT_PROPS.has(name) && !heldProps.get(node)?.has(name);
  // The props of this platform's object (`web`, and `desktop` in the
  // desktop idiom) are set as the element's own, those its previous object
  // had and this one has not unset; the other platforms' are ignored, as
  // QuickJS' renderer does (`platform_props` in nsh-js' `dom.rs`). An
  // unchanged key is set again only when it is a followed `tooltip`
  // function (or `dragPreview`) or a base prop of the same name wrote over it.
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
      if (same && keys.get(full) === false && !(FOLLOWED.has(key) && typeof value === "function")) return;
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
  const insertInto = (parent, value, before = null, clear = false) => {
    let previous = [];
    const show = value => { previous = call(308, [parent, value, previous, before]); };
    if (clear && typeof reactive.cleanup === "function") {
      reactive.cleanup(() => { if (live() && previous.length) show(null); });
    }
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
  const insert = (parent, value, before = null) => insertInto(parent, value, before, false);
  const append = (parent, child) => {
    if (values.nodeIds.has(child)) call(302, [parent, child, null]);
    else insert(parent, child);
  };
  const propLayers = new WeakMap();
  const dynamicLower = new WeakSet();
  const TOP_ONLY_SLOT = 0x7fff;
  const setLayeredProp = (node, name, value, layer, bound = false) => {
    if (name === "ref" || name === "children") return false;
    if (FOLLOWED.has(name) && typeof value === "function") {
      if (layer < 0 && !dynamicLower.has(node) && !propLayers.get(node)?.has(name)) return false;
      bindProp(node, name, value, layer);
      return true;
    }
    const topOnly = layer < 0;
    if (value === undefined) {
      if (!topOnly) {
        let map = propLayers.get(node);
        if (!map) {
          map = new Map();
          propLayers.set(node, map);
        }
        if (!map.has(name)) map.set(name, []);
      }
      return unsetLayeredProp(node, name, layer);
    }
    let map = propLayers.get(node);
    if (topOnly) {
      if (!dynamicLower.has(node) && (!map || !map.has(name))) return false;
      if (!map) {
        map = new Map();
        propLayers.set(node, map);
      }
    } else if (!map) {
      map = new Map();
      propLayers.set(node, map);
    }
    const slot = topOnly ? TOP_ONLY_SLOT : layer;
    let stack = map.get(name);
    if (!stack) {
      stack = [];
      map.set(name, stack);
    }
    const hadTop = stack.length > 0;
    const oldWinner = hadTop ? stack[stack.length - 1].value : undefined;
    const owner = bound && name === "value" && inputs.has(node) ? reactive.getOwner() : null;
    let idx = stack.findIndex(e => e.layer === slot);
    if (idx >= 0) {
      stack[idx].value = value;
      stack[idx].owner = owner;
    } else {
      let at = stack.length;
      while (at > 0 && stack[at - 1].layer > slot) at--;
      stack.splice(at, 0, { layer: slot, value, owner });
    }
    if (stack[stack.length - 1].layer === slot) {
      if (!hadTop || oldWinner !== value || owner !== null || (FOLLOWED.has(name) && typeof value === "function")) {
        prop(node, name, value, bound);
      }
    }
    return true;
  };
  const unsetLayeredProp = (node, name, layer) => {
    if (name === "ref" || name === "children") return false;
    const map = propLayers.get(node);
    if (!map) return false;
    const stack = map.get(name);
    if (!stack) return layer >= 0 || dynamicLower.has(node);
    const slot = layer < 0 ? TOP_ONLY_SLOT : layer;
    const idx = stack.findIndex(e => e.layer === slot);
    if (idx < 0) return true;
    const wasTop = idx === stack.length - 1;
    const removed = stack[idx].value;
    stack.splice(idx, 1);
    if (wasTop) {
      const nextEntry = stack.length > 0 ? stack[stack.length - 1] : null;
      const next = nextEntry ? nextEntry.value : undefined;
      if (nextEntry?.owner) {
        reactive.runWithOwner(nextEntry.owner, () => prop(node, name, next, true));
      } else if (removed !== next || (FOLLOWED.has(name) && typeof next === "function")) {
        prop(node, name, next);
      }
    }
    return true;
  };
  const rtProp = (node, name, value, layer) => {
    if (typeof layer === "number" && setLayeredProp(node, name, value, layer)) return;
    prop(node, name, value);
  };
  const bindProp = (node, name, read, layer) => {
    if (typeof layer === "number") {
      reactive.renderEffect(() => {
        const value = read();
        if (!setLayeredProp(node, name, value, layer, true) && !unset(node, name, value)) {
          prop(node, name, value, true);
        }
      });
      return;
    }
    reactive.renderEffect(() => {
      const value = read();
      if (!unset(node, name, value)) prop(node, name, value, true);
    });
  };
  // A static subtree the compiler packed, `[tag, props, ...children]` (a
  // child a nested array or raw text), made node by node as `element`,
  // `prop`, `text` and `append` make it: QuickJS' renderer sends each
  // instance as one op instead (`template` in nsh-js' `dom.rs`).
  const template = desc => ({ desc });
  const make = desc => {
    if (typeof desc === "string") return call(301, [desc]);
    const node = call(300, [desc[0]]);
    const props = desc[1];
    if (props) for (const name of Object.keys(props)) prop(node, name, props[name]);
    const children = desc.slice(2).map(make);
    for (const child of children) append(node, child);
    return node;
  };
  const clone = t => make(t.desc);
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
    let gone = false;
    reactive.cleanup(() => { gone = true; call(312, [id]); });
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
      // Reading the items may let the rows go: in a list's cell, the row read brings the list up to date,
      // which may dispose the cell while this runs. No one takes what this gives then.
      if (gone) return [];
      return reactive.untracked(() => call(311, [id, items, factory, key]));
    });
  };
  // The object a spread's source gives: itself, or what a function (a spread
  // that changes, `{...props()}`) returns. What is no object (`{...undefined}`,
  // `{...(on && props)}`) gives none.
  const object = value => typeof value === "object" && value !== null ? value : undefined;
  const given = source => object(typeof source === "function" ? source() : source);
  // The same for merged props, which call a function for each prop that is read.
  const givenOne = source => object(typeof source === "function" ? reactive.sharedReads(source) : source);
  // The source whose `name` the merged props have: the last that has one.
  const sourceOf = (sources, name) => {
    for (let i = sources.length - 1; i >= 0; i--) {
      const source = givenOne(sources[i]);
      if (source !== undefined && name in source) return source;
    }
  };
  // Props read from `sources` on every access. What is assigned to them goes
  // over what the sources give, which stay as they are: a component's
  // `ref={props.x}` assigns the element to an `x` no one passed, as to the
  // copy nsh-js makes (`merge_copy`).
  const merge = (...sources) => {
    const assigned = Object.create(null);
    const props = new Proxy(assigned, {
      get: (_, name) => sourceOf(sources, name)?.[name],
      // `"children" in props` (components with a children slot) asks the
      // sources, not the target.
      has: (_, name) => sourceOf(sources, name) !== undefined,
      ownKeys: () => [...new Set(sources.flatMap(source => Reflect.ownKeys(givenOne(source) ?? {})))],
      getOwnPropertyDescriptor(_, name) {
        const source = sourceOf(sources, name);
        const property = source && Object.getOwnPropertyDescriptor(source, name);
        return property && { ...property, configurable: true };
      },
      set(_, name, value, receiver) {
        const source = sourceOf(sources, name);
        const property = source && Object.getOwnPropertyDescriptor(source, name);
        // Its setter takes the value; a getter alone refuses it.
        if (property && !("value" in property)) return Reflect.set(source, name, value);
        if (sources.at(-1) !== assigned) sources.push(assigned);
        // An object made from the props takes the value itself.
        return Reflect.set(assigned, name, value, receiver === props ? assigned : receiver);
      },
    });
    return props;
  };
  // Has element prop `name` of `node` follow `props`' in an effect of its own,
  // which owns the element it reads: once (`bound` has the names the calling
  // effect did so for), the first time `props` have it (they may gain it
  // later: `{...props()}`). The new effect is the view's owner's, not the
  // calling one's: that one runs again for the other props, which must leave
  // the element as it is.
  const bindElement = (bound, node, name, props, read = () => props[name], layer) => {
    if (bound.has(name) || !(name in props)) return;
    bound.add(name);
    if (typeof layer === "number") {
      reactive.runWithOwner(owners.get(node), () => {
        let had = false;
        let last;
        reactive.renderEffect(() => {
          const obj = read();
          if (obj !== undefined && name in obj) {
            const val = obj[name];
            if (!setLayeredProp(node, name, val, layer, true)) {
              if (!had || last !== val || (FOLLOWED.has(name) && typeof val === "function")) prop(node, name, val, true);
            }
            had = true;
            last = val;
          } else {
            if (!unsetLayeredProp(node, name, layer)) {
              if (had && last !== undefined) prop(node, name, undefined, true);
            }
            had = false;
            last = undefined;
          }
        });
      });
      return;
    }
    reactive.runWithOwner(owners.get(node), () => bindProp(node, name, read));
  };
  // A function's props are read in the effect, which follows what it reads.
  // `skip` has as keys the attributes written after the spread (the compiler
  // passes them), which win over it: they are left out, or a run after theirs
  // would set the spread's values over them.
  const spread = (node, source, skip = {}, layer) => {
    const layered = typeof layer === "number";
    const fallbacks = typeof layer === "object" && layer !== null ? layer : null;
    if (layered && layer >= 0) dynamicLower.add(node);
    let keys = [];
    const prev = fallbacks ? new Map() : null;
    const bound = new Set();
    // An element is left to an effect of its own. Not one a function gives as
    // a plain value: that is of this call of it, as the handlers beside it
    // are, and the effect would call it again.
    const apart = (props, key) => FOLLOWED.has(key) && (typeof source !== "function" || bound.has(key) || Object.getOwnPropertyDescriptor(props, key)?.get !== undefined);
    reactive.renderEffect(() => {
      const props = given(source) ?? {};
      const next = Object.keys(props).filter(key => !Object.hasOwn(skip ?? {}, key));
      // The effect of an element that is gone reads that it is.
      for (const key of keys) {
        if (!next.includes(key) && !bound.has(key)) {
          if (layered && unsetLayeredProp(node, key, layer)) continue;
          if (fallbacks && Object.hasOwn(fallbacks, key)) {
            const old = prev.get(key);
            prev.delete(key);
            if (old !== undefined && old !== fallbacks[key] && !unset(node, key, fallbacks[key])) {
              prop(node, key, fallbacks[key]);
            }
          } else {
            prev?.delete(key);
            if (!unset(node, key, undefined)) prop(node, key, undefined);
          }
        }
      }
      for (const key of next) {
        // `children` builds the content, which the element's own children render.
        if (key === "children") continue;
        // An input's text is followed by itself: set with the other props, it
        // would go over what the user types whenever one of them changed.
        if (key === "value" && inputs.has(node)) bindProp(node, key, () => props[key], layered ? layer : undefined);
        else if (apart(props, key)) {
          if (layered) bindElement(bound, node, key, props, () => given(source), layer);
          else bindElement(bound, node, key, props, () => given(source)?.[key]);
        } else if (layered) {
          const value = props[key];
          if (!setLayeredProp(node, key, value, layer) && !unset(node, key, value)) prop(node, key, value);
        } else if (fallbacks && Object.hasOwn(fallbacks, key)) {
          const val = props[key];
          const old = prev.get(key);
          prev.set(key, val);
          if (val === undefined) {
            if (old !== undefined && old !== fallbacks[key] && !unset(node, key, fallbacks[key])) {
              prop(node, key, fallbacks[key]);
            }
          } else {
            prop(node, key, val);
          }
        } else {
          const value = props[key];
          if (!unset(node, key, value)) prop(node, key, value);
        }
      }
      keys = next;
    });
  };
  let dispose;
  return {
    setMeasure(value) { measure = value; },
    setTouches(value) { touches = value; },
    setPlatform(value) { platform = value; },
    setHot(value) { hot = value; },
    // What `import.meta.url` resolves against: the page's base as the
    // player started (`player.baseURL`), not the realm's document's.
    setBase(value) { base = value; },
    rootProp: (name, value) => prop(root, name, value),
    rootCommand: name => call(314, [values.nodeIds.get(root), name]),
    listen(node, name, value) {
      let events = handlers.get(node);
      if (!events) handlers.set(node, events = new Map());
      if (typeof value === "function") events.set(name, value); else events.delete(name);
      call(309, [node, name, typeof value === "function"]);
    },
    takesElement: name => FOLLOWED.has(name),
    bindElement,
    rt: { element, text: value => call(301, [String(value)]),
      prop: rtProp, bindProp, insert, append, component, cond, each, merge, spread,
      metaUrl: path => new URL(path, base ?? document.baseURI).href,
      ref, template, clone,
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
      reactive.root(release => { stop = release; dispose = unmount; insertInto(root, component(App, input), null, true); });
      hot?.rendered(App, unmount);
      return unmount;
    },
    event(id, name, payload) {
      if (name === "onTouch" && touches) return touches.dispatch(payload);
      const target = values.nodes.get(id)?.deref();
      const handler = target && handlers.get(target)?.get(name);
      if (handler) reactive.batch(() => reactive.listen(owners.get(target), () => handler(payload)));
    },
    dispose() { const stop = dispose; dispose = null; stop?.(); },
  };
}
