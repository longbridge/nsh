// The web packager has already checked the shipped packages. Load each
// through the app's chunk loader, which prepares its fonts and Wasm parts.
export function createExtensions(shipped, load) {
  const installed = Array.from(shipped, info => ({ ...info, state: "running" }));
  let activation;
  async function activate(api) {
    const results = [];
    for (const info of installed) {
      const { id } = info;
      try {
        const module = await load(`ext/${id}.js`);
        if (typeof module.default !== "function") throw new TypeError(`extension '${id}' has no default export to activate`);
        await module.default(api);
        results.push({ id, ok: true });
      } catch (error) {
        info.state = "failed";
        console.error(`[nsh] extension ${id} failed to activate:`, error);
        results.push({ id, ok: false, error });
      }
    }
    return results;
  }
  function checkId(id) {
    if (typeof id !== "string" || !id || id.startsWith(".") || /[\/\\:?#%\p{Cc}]/u.test(id)) {
      throw new TypeError("Expected an extension id");
    }
  }
  function unavailable() {
    const error = new Error("A web app runs only the extensions it ships");
    error.code = "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM";
    throw error;
  }
  return {
    list: () => installed.map(info => ({ ...info })),
    activate: api => activation ??= Promise.resolve().then(() => activate(api)),
    async install(source) {
      if (typeof source === "string") checkId(source);
      else if (!(source instanceof Uint8Array || source instanceof ArrayBuffer) || !source.byteLength) {
        throw new TypeError("Expected package bytes or an extension id");
      }
      unavailable();
    },
    async uninstall(id) {
      checkId(id);
      unavailable();
    },
  };
}
