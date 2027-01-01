// The page's first script, written by `nsh package --target web` as a file
// of its own (not inline), so a site served with a strict `script-src`
// ('self') starts. It requests the files of `#nsh-fetch` (JSON) while the
// page is parsed, before the runtime has loaded, and once: the page's
// script (`start.js`) takes these responses (`fetches`) and reports their
// errors (the empty `catch` only keeps a failure that happens before then
// from being logged as unhandled). They only start the downloads early:
// when this script did not run, the page's script requests each file.
// Not `<link rel=preload>`: WebKit does not hand a preload still in flight
// to the `fetch` of the same URL, which downloads the file again.
//
// The first is the runtime. Of an app with GPU views, a browser without WebGPU,
// or without an adapter the last time (`nsh-webgpu`), loads the other one
// (`data-webgl`): a guess, whose download the page's script can end
// (`runtimeEnd`). Without a last answer that script waits for the adapter's
// (`gpuAdapter`), asked for here in an async function: a page script that
// replaced `requestAdapter` must not stop this one.
const list = document.getElementById("nsh-fetch");
const paths = JSON.parse(list.textContent);
let gpuAdapter;
if (list.dataset.webgl) {
  let last;
  try { last = localStorage.getItem("nsh-webgpu"); } catch { /* Storage is off. */ }
  if (!navigator.gpu || last === "none") paths[0] = list.dataset.webgl;
  else if (!last) gpuAdapter = (async () => navigator.gpu.requestAdapter())().catch(() => null);
}
const runtimeEnd = new AbortController();
const fetches = new Map(paths.map((path, i) => {
  const url = new URL(path, document.baseURI).href;
  const response = fetch(url, i ? undefined : { signal: runtimeEnd.signal });
  response.catch(() => {});
  return [url, response];
}));
