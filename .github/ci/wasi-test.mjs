// Runs a Rust test binary built for wasm32-wasip1 under Node's WASI, as cargo's
// runner (`CARGO_TARGET_WASM32_WASIP1_RUNNER="node .github/ci/wasi-test.mjs"`).
//
// nsh-platform-web compiles only for wasm32, so its unit tests cannot run on
// the host. They test what the runtime encodes for the page and never reach
// the page: the imports it declares (the player's functions) are stubs that
// return 0, there only so the module instantiates.
import { readFile } from "node:fs/promises";
import { WASI } from "node:wasi";

const [file, ...args] = process.argv.slice(2);
const wasi = new WASI({
  version: "preview1",
  args: [file, ...args],
  env: process.env,
  returnOnExit: true,
});
const module = await WebAssembly.compile(await readFile(file));
const imports = { wasi_snapshot_preview1: wasi.wasiImport };
for (const entry of WebAssembly.Module.imports(module)) {
  if (entry.module === "wasi_snapshot_preview1") continue;
  if (entry.kind !== "function") {
    throw new Error(`unsupported import ${entry.module}.${entry.name} (${entry.kind})`);
  }
  (imports[entry.module] ??= {})[entry.name] = () => 0;
}
process.exitCode = wasi.start(await WebAssembly.instantiate(module, imports));
