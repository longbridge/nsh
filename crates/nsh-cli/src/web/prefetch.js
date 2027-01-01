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
// The first is the runtime. A browser without WebGPU loads the other one of
// an app with GPU views (`data-webgl`); a guess, so the page's script can
// end this download (`runtimeEnd`), also once the module compiles from it.
// One with WebGPU is asked for its adapter here (`gpuAdapter`), as early as
// the page can: the page's script waits for the answer.
const list = document.getElementById("nsh-fetch");
const paths = JSON.parse(list.textContent);
if (!navigator.gpu && list.dataset.webgl) paths[0] = list.dataset.webgl;
const gpuAdapter = list.dataset.webgl ? navigator.gpu?.requestAdapter().catch(() => null) : undefined;
const runtimeEnd = new AbortController();
const fetches = new Map(paths.map((path, i) => {
  const url = new URL(path, document.baseURI).href;
  const response = fetch(url, i ? undefined : { signal: runtimeEnd.signal });
  response.catch(() => {});
  return [url, response];
}));
