// A component whose code loads the first time it renders. Where the load is
// lives in the app's own signals, so its arrival re-renders as any change.
export function createLazy(reactive, live, wake) {
  return function lazy(load, options) {
    if (typeof load !== "function") throw new TypeError("lazy: the loader is not a function");
    const loaded = reactive.signal(undefined), failed = reactive.signal(undefined);
    let loading;
    const settle = (state, value) => { if (live()) { state.set([value]); wake(); } };
    const start = () => loading ??= new Promise(resolve => resolve(load())).then(module => {
      const component = typeof module === "function" ? module : module?.default;
      if (typeof component !== "function") throw new TypeError("lazy: the loader gave no component (a function, or a module with a default export)");
      settle(loaded, component);
    }).catch(error => { loading = undefined; settle(failed, error); });
    const Lazy = props => {
      // A render after a failure (an error boundary's `reset`, the next
      // showing) loads again.
      reactive.untracked(() => { if (!loading && failed()) failed.set(undefined); });
      start();
      return reactive.computed(() => {
        const component = loaded();
        if (component) return reactive.untracked(() => component[0](props));
        const error = failed();
        if (error) throw error[0];
        const fallback = options?.fallback;
        return typeof fallback === "function" ? reactive.untracked(fallback) : undefined;
      });
    };
    Lazy.preload = () => start();
    return Lazy;
  };
}
