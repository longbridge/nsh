// `nsh/extensions`: activating the extension packages a run has, installing
// and removing them while it runs (`src/extensions.rs`; nsh-js's helpers are
// QuickJS's). What the app sees is in the module `nsh/extensions`; the
// module an extension's program begins with calls `loaded`.

import {
  activated,
  canInstall,
  failed,
  handedOver,
  isId,
  list,
  load,
  maxPackageBytes,
  queueInstall,
  requestInstall,
  requestUninstall,
  restored,
  setListeners,
  unavailable,
} from "native:nsh/extensions";
import { bytesOf } from "nsh:encoding";

/** An extension package installed for the app (`Extensions.list()`). */
export interface ExtensionInfo {
  /** Its id (`com.example.app.tools`). */
  readonly id: string;
  /** Its version string. */
  readonly version: string;
  /** Its build number. */
  readonly build: number;
  /** The API of the app it was built for (`"1.2"`, `nsh.json` `"extensions"`). */
  readonly api: string;
  /** `"running"`: loaded. `"trial"`: loaded for the first time; it is rolled
   * back if it fails before it proves it runs. `"incompatible"`: installed but
   * not loaded, built for another API of the app. `"failed"`: its activation
   * threw. */
  readonly state: "running" | "trial" | "incompatible" | "failed";
}

/** How one extension's activation went (`Extensions.activate`, `Extensions.install`). */
export interface ExtensionActivation {
  /** The extension's id. */
  readonly id: string;
  /** Whether its default export ran without throwing (or rejecting). */
  readonly ok: boolean;
  /** What it threw, when `ok` is false. */
  readonly error?: unknown;
}

/** The extension packages this run of the app has. */
export interface ExtensionsModule {
  /** The installed extensions, by id: those loaded and those that are not. */
  list(): ExtensionInfo[];
  /** Imports each loaded extension (`"running"` or `"trial"`) in id order and
   * calls its default export with `api`, the app's API for extensions, waiting
   * for the promise it returns. If `activate(api)` returns a cleanup function,
   * it is invoked on runtime upgrade or `uninstall`. Each runs in its own
   * `try`: one that throws or rejects is reported and fails its trial, the
   * others still run. Resolves with how each went; never rejects. The app
   * calls it once its registries exist; later calls resolve with the first
   * call's results. */
  activate(api: unknown): Promise<ExtensionActivation[]>;
  /** Verifies, installs, and activates a signed extension package from bytes
   * or a staged extension id without restarting the app. */
  install(source: Uint8Array | ArrayBuffer | string): Promise<ExtensionActivation>;
  /** Runs the extension's cleanup function, removes its installed files while
   * keeping rollback protection, and removes it from `Extensions.list()`. */
  uninstall(id: string): Promise<void>;
}

/** What an extension's default export is, once it is known to be a function. */
type Activate = any;
type Cleanup = (() => unknown) | null;

/** A version of an extension that runs. */
interface Active {
  activate: Activate;
  api: unknown;
  dispose: Cleanup;
}

interface Waiting<T> {
  resolve(value: T): void;
  reject(error: Error): void;
}

const active = new Map<string, Active>();
/** What waits for the host's answer, by the request's number. */
const requests = new Map<number, Waiting<string>>();
let loading: Waiting<Activate> | null = null;

let queue: Promise<void> = Promise.resolve();
/** Runs `run` after what was asked for before. */
function enqueue<T>(run: () => Promise<T>): Promise<T> {
  const result = queue.then(run);
  queue = result.then(() => {}, () => {});
  return result;
}

/** How many calls into extensions (activation, clean-up) are not done. */
let calling = 0;
async function call(run: () => any): Promise<unknown> {
  calling++;
  try {
    return await run();
  } finally {
    calling--;
  }
}

function coded(message: string, code: string): Error {
  const error: any = new Error(message);
  if (code !== "") error.code = code;
  return error;
}

setListeners(
  (request: number, message: string, code: string, id: string) => {
    const waiting = requests.get(request);
    requests.delete(request);
    if (message === "") waiting?.resolve(id);
    else waiting?.reject(coded(message, code));
  },
  (text: string) => {
    const waiting = loading;
    loading = null;
    // (An uncaught error's text: its name, message and stack.)
    const at = text.indexOf("\n    at ");
    const head = at < 0 ? text : text.slice(0, at);
    const error = new Error(head.startsWith("Error: ") ? head.slice(7) : head);
    if (at >= 0) error.stack = text;
    waiting?.reject(error);
  },
);

/** The modules of an extension ran, and its entry exports `activate`. */
export function loaded(activate: any): void {
  const waiting = loading;
  loading = null;
  handedOver();
  waiting?.resolve(activate);
}

/** What the newest version of extension `id` exports to activate it. */
async function activation(id: string): Promise<Activate> {
  const activate: Activate = await new Promise<Activate>((resolve, reject) => {
    loading = { resolve, reject };
    load(id);
  });
  if (typeof activate !== "function") throw new TypeError(`extension '${id}' has no default export to activate`);
  return activate;
}

/** Activates extension `id` with `activate`. */
async function start(id: string, activate: Activate, api: unknown): Promise<void> {
  const cleanup: any = await call(() => activate(api));
  const dispose: Cleanup = typeof cleanup === "function" ? () => cleanup() : null;
  active.set(id, { activate, api, dispose });
}

function text(error: unknown): string {
  if (!(error instanceof Error)) return String(error);
  const stack = error.stack ?? "";
  // (The stack begins with the error itself.)
  return stack.startsWith(`${error}`) ? stack : `${error}\n${stack}`;
}

async function dispose(id: string, of: Active): Promise<void> {
  const cleanup = of.dispose;
  if (cleanup === null) return;
  of.dispose = null;
  try {
    await call(cleanup);
  } catch (error) {
    console.error(`extension ${id} cleanup threw: ${text(error)}`);
  }
}

async function activateAll(api: unknown, ids: string[]): Promise<ExtensionActivation[]> {
  const results: ExtensionActivation[] = [];
  for (const id of ids) {
    try {
      await start(id, await activation(id), api);
      results.push({ id, ok: true });
    } catch (error) {
      failed(id, text(error), false);
      results.push({ id, ok: false, error });
    }
  }
  return results;
}

/** Waits for the host's answer to `request`. */
function answer(request: number): Promise<string> {
  return new Promise<string>((resolve, reject) => {
    requests.set(request, { resolve, reject });
  });
}

async function installNow(request: number, api: unknown): Promise<ExtensionActivation> {
  const verified = answer(request);
  requestInstall(request);
  const id = await verified;
  const before = active.get(id);
  // The new version's modules run before the one running is touched.
  let activate: Activate;
  try {
    activate = await activation(id);
  } catch (error) {
    failed(id, text(error), before !== undefined);
    return { id, ok: false, error };
  }
  if (before !== undefined) await dispose(id, before);
  try {
    await start(id, activate, api);
    activated(id);
    return { id, ok: true };
  } catch (error) {
    // The host goes back to the version before's files first, then it is
    // activated again.
    failed(id, text(error), false);
    if (before !== undefined) {
      try {
        await start(id, before.activate, before.api);
        restored(id);
      } catch (again) {
        active.delete(id);
        console.error(`extension ${id} cleanup threw: ${text(again)}`);
      }
    }
    return { id, ok: false, error };
  }
}

async function uninstallNow(id: string): Promise<void> {
  const before = active.get(id);
  if (before !== undefined) await dispose(id, before);
  await answer(requestUninstall(id));
  active.delete(id);
}

/** What the first `activate` was given and gave: a module that runs again (a
 * development update) activates nothing twice. */
let given: { api: unknown; results: Promise<ExtensionActivation[]> } | null = null;

const REENTRANT = "cannot be called re-entrantly during extension activation or cleanup";

export const Extensions: ExtensionsModule = {
  list(): ExtensionInfo[] {
    return JSON.parse(list()) as ExtensionInfo[];
  },
  activate(api: unknown): Promise<ExtensionActivation[]> {
    if (given !== null) return given.results;
    const ids = Extensions.list()
      .filter((e) => e.state === "running" || e.state === "trial")
      .map((e) => e.id);
    const results = enqueue(() => activateAll(api, ids));
    given = { api, results };
    return results;
  },
  install(source: Uint8Array | ArrayBuffer | string): Promise<ExtensionActivation> {
    const reject = (error: Error) => Promise.reject<ExtensionActivation>(error);
    if (calling > 0) return reject(new Error(`Extensions.install ${REENTRANT}`));
    let id = "";
    let bytes = new Uint8Array(0);
    if (typeof source === "string") {
      if (!isId(source)) return reject(new TypeError(`${JSON.stringify(source)} is no extension id`));
      id = source;
    } else if (source instanceof Uint8Array || source instanceof ArrayBuffer) {
      bytes = source instanceof Uint8Array ? source : new Uint8Array(source);
      if (bytes.length === 0) return reject(new TypeError("Extensions.install: package bytes are empty"));
      if (bytes.length > maxPackageBytes()) {
        return reject(new Error(`Extensions.install: package size ${bytes.length} exceeds limit of ${maxPackageBytes()} bytes`));
      }
    } else {
      return reject(new TypeError("Extensions.install expects a Uint8Array, ArrayBuffer, or extension id"));
    }
    if (!canInstall()) {
      return reject(coded("this host does not support runtime extension installation", unavailable()));
    }
    if (given === null) return reject(new Error("Extensions.install: call Extensions.activate(api) first"));
    const request = queueInstall(id, bytesOf(bytes));
    const api = given.api;
    return enqueue(() => installNow(request, api));
  },
  uninstall(id: string): Promise<void> {
    if (calling > 0) return Promise.reject<void>(new Error(`Extensions.uninstall ${REENTRANT}`));
    if (typeof (id as any) !== "string") {
      return Promise.reject<void>(new TypeError("Extensions.uninstall expects an extension id string"));
    }
    if (!isId(id)) return Promise.reject<void>(new TypeError(`${JSON.stringify(id)} is no extension id`));
    if (!canInstall()) {
      return Promise.reject<void>(coded("this host does not support runtime extension removal", unavailable()));
    }
    return enqueue(() => uninstallNow(id));
  },
};
