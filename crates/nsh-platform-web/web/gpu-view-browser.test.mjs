// GPU views on the web, end to end: the fixture app `tests/web/gpu-view` packaged for the web (its renderer clears a
// rounded box to its `color` prop) in a headless Chromium with WebGPU. What the page shows is read back from a
// screenshot: the renderer's color inside the box, the page's outside its rounded corner, the new color after a press
// changes the prop, and the renderer's `drawn` events reaching the app. A second renderer starts to animate while it
// renders a change, and gets the frames it asks for. Both use one download of the GPU side module; without WebGPU
// or its adapter the page loads the runtime that draws with WebGL 2, and without WebGL 2 either the views still mount
// but the page needs no such download. Each failed renderer reports one error; a new renderer can retry a failed
// download. A view larger than WebGL 2 can draw reports it and leaves the rest of the app as it is.
//
// Run: nsh package tests/web/gpu-view --target web -o <dir>, then
//   NSH_GPU_VIEW_SITE=<dir>/<the site> node --test crates/nsh-platform-web/web/gpu-view-browser.test.mjs
// Skipped without a site or a Chromium.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, statSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { extname, join, normalize } from 'node:path';
import test from 'node:test';

const chromium = [process.env.CHROME, 'chromium', 'chromium-browser', 'google-chrome',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'].filter(Boolean).find((name) => {
  // On Windows --version launches the browser instead of printing its version.
  if (process.platform === 'win32') return existsSync(name);
  try { execFileSync(name, ['--version'], { stdio: 'ignore' }); return true; } catch { return false; }
});
const site = process.env.NSH_GPU_VIEW_SITE;

const types = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm',
  '.json': 'application/json', '.css': 'text/css' };

/** Serves `root` on a free port. */
async function serve(root, failFirstGpu = false) {
  const server = createServer((req, res) => {
    let path = normalize(decodeURIComponent(new URL(req.url, 'http://x').pathname)).replace(/^(\.\.[/\\])+/, '');
    if (failFirstGpu && GPU.test(req.url)) {
      failFirstGpu = false;
      res.writeHead(503);
      res.end();
      return;
    }
    let file = join(root, path);
    if (existsSync(file) && statSync(file).isDirectory()) file = join(file, 'index.html');
    if (!existsSync(file)) { res.writeHead(404); res.end(); return; }
    res.writeHead(200, { 'content-type': types[extname(file)] ?? 'application/octet-stream' });
    res.end(readFileSync(file));
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  return server;
}

/** The debugging port can be up before the first page appears in the list of targets. */
async function devToolsPage(proc, profile, timeout = 60000) {
  let failed;
  proc.once('error', (e) => { failed = e.message; });
  proc.once('exit', (code, signal) => { failed = `exited with ${signal ?? code} as it started`; });
  const file = join(profile, 'DevToolsActivePort');
  for (const end = Date.now() + timeout; ;) {
    let lines = [];
    try {
      lines = readFileSync(file, 'utf8').split('\n');
    } catch (err) {
      // On Windows Chromium can still have the file locked while writing it.
      if (err.code !== 'ENOENT' && err.code !== 'EBUSY') throw err;
    }
    if (lines.length > 1) {
      const targets = await (await fetch(`http://127.0.0.1:${lines[0]}/json/list`)).json();
      const page = targets.find((t) => t.type === 'page');
      if (page) return page.webSocketDebuggerUrl;
    }
    if (failed) throw Error(`${chromium} ${failed}`);
    if (Date.now() > end) throw Error(`${chromium} did not start in ${timeout / 1000} s`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

/** A headless Chromium on `url`, driven over the DevTools protocol. */
async function withPage(url, fn, setup) {
  const profile = mkdtempSync(join(tmpdir(), 'nsh-gpu-view-'));
  const proc = spawn(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage', '--enable-unsafe-webgpu',
    process.platform === 'win32' ? '--use-angle=d3d11' : '--enable-features=Vulkan',
    '--window-size=800,600', '--remote-debugging-port=0',
    '--user-data-dir=' + profile, 'about:blank'], { stdio: 'ignore' });
  try {
    const ws = new WebSocket(await devToolsPage(proc, profile));
    await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
    let next = 0;
    const waiting = new Map();
    const logs = [];
    const requests = [];
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      if (d.id && waiting.has(d.id)) { waiting.get(d.id)(d); waiting.delete(d.id); }
      else if (d.method === 'Runtime.consoleAPICalled') logs.push(d.params.args.map((a) => a.value ?? a.description).join(' '));
      else if (d.method === 'Network.requestWillBeSent') requests.push(d.params.request.url);
      else if (d.method === 'Runtime.exceptionThrown') logs.push(d.params.exceptionDetails.exception?.description);
    };
    const send = (method, params = {}) => new Promise((r) => {
      const id = ++next;
      waiting.set(id, r);
      ws.send(JSON.stringify({ id, method, params }));
    });
    await send('Runtime.enable');
    await send('Network.enable');
    await send('Page.enable');
    if (setup) await send('Page.addScriptToEvaluateOnNewDocument', { source: setup });
    await send('Page.navigate', { url });
    const evaluate = async (expression) => {
      const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
      if (r.result.exceptionDetails) throw Error(r.result.exceptionDetails.exception?.description ?? 'evaluate');
      return r.result.result.value;
    };
    const until = async (expression, what, timeout = 20000) => {
      const end = Date.now() + timeout;
      for (;;) {
        const value = await evaluate(expression);
        if (value) return value;
        if (Date.now() > end) throw Error(`timed out waiting for ${what}; console:\n${logs.join('\n')}`);
        await new Promise((r) => setTimeout(r, 100));
      }
    };
    // What the page shows at (x, y) CSS px, composited (a WebGPU canvas's texture is gone once presented).
    const pixel = async (x, y) => {
      const shot = await send('Page.captureScreenshot', { format: 'png', clip: { x, y, width: 1, height: 1, scale: 1 } });
      return evaluate(`(async () => { const img = new Image(); img.src = 'data:image/png;base64,${shot.result.data}';
        await img.decode(); const c = new OffscreenCanvas(1, 1).getContext('2d'); c.drawImage(img, 0, 0);
        return Array.from(c.getImageData(0, 0, 1, 1).data); })()`);
    };
    const click = async (x, y) => {
      for (const type of ['mousePressed', 'mouseReleased']) {
        await send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 });
      }
    };
    const press = async (id) => {
      const [x, y] = await until(`(() => {
        const r = document.querySelector('[data-testid=${id}]')?.getBoundingClientRect();
        return r?.width ? [r.x + r.width / 2, r.y + r.height / 2] : null;
      })()`, id);
      await click(x, y);
    };
    return await fn({ evaluate, until, pixel, click, press, logs, requests });
  } finally {
    proc.kill();
  }
}

const options = { skip: (!chromium || !site) && 'needs NSH_GPU_VIEW_SITE (a packaged tests/web/gpu-view) and a Chromium' };
const near = (pixel, rgb) => rgb.every((c, i) => Math.abs(pixel[i] - c) <= 8);
const GPU = /\/nsh-gpu\.[^/]+\.wasm$/;
const NO_WEBGPU = "Object.defineProperty(navigator, 'gpu', { value: undefined });";
const NO_ADAPTER = 'GPU.prototype.requestAdapter = async () => null;';
const NO_WEBGL = `const { getContext } = HTMLCanvasElement.prototype;
  HTMLCanvasElement.prototype.getContext = function (id, ...rest) {
    return id === 'webgl2' ? null : getContext.call(this, id, ...rest);
  };`;
// The views of 200 px are larger than this, those of 60 px are not.
const SMALL_WEBGL = `const { getParameter } = WebGL2RenderingContext.prototype;
  WebGL2RenderingContext.prototype.getParameter = function (name) {
    return name === this.MAX_TEXTURE_SIZE ? 150 : getParameter.call(this, name);
  };`;

/** The runtimes of the packaged page: the usual one, and the one that draws with WebGL 2. */
function runtimes() {
  const html = readFileSync(join(site, 'index.html'), 'utf8');
  const app = JSON.parse(/id="nsh-app">(.*?)<\/script>/s.exec(html)[1]);
  return { webgpu: app.wasm, webgl: app.webgl.wasm };
}

for (const [how, setup] of [['WebGPU'], ['WebGL 2 without WebGPU', NO_WEBGPU], ['WebGL 2 without a WebGPU adapter', NO_ADAPTER]]) {
  test(`a GPU view draws its renderer's frames with ${how} in its rounded box, again when a prop changes`,
    options, async () => {
      const server = await serve(site);
      try {
        await withPage(`http://127.0.0.1:${server.address().port}/`, async ({ evaluate, until, pixel, click, logs, requests }) => {
          if (!setup) assert.ok(await until('!!navigator.gpu', 'navigator.gpu'), 'this Chromium has no WebGPU');
          await until("document.querySelector('[data-testid=fill] > canvas.nsh-gpu')", 'the GPU view\'s canvas');
          const box = await evaluate(`(() => { const r = document.querySelector('[data-testid=fill]').getBoundingClientRect();
            return { x: r.left, y: r.top, w: r.width, h: r.height }; })()`);
          assert.equal(box.w, 200);
          assert.equal(box.h, 100);
          // The renderer's event comes back to the app.
          await until("document.querySelector('[data-testid=drawn]')?.textContent === '#ff0000'", 'drawn #ff0000');
          const center = [box.x + box.w / 2, box.y + box.h / 2];
          let shown;
          for (let i = 0; i < 50 && !near(shown = await pixel(...center), [255, 0, 0]); i++) await new Promise((r) => setTimeout(r, 100));
          assert.ok(near(shown, [255, 0, 0]), `center ${shown}; console:\n${logs.join('\n')}`);
          // Its corner is rounded: the page's white shows there.
          assert.ok(near(await pixel(box.x + 1, box.y + 1), [255, 255, 255]), 'the corner is not rounded');
          // A press changes the prop: a new frame in the new color.
          await click(...center);
          await until("document.querySelector('[data-testid=drawn]')?.textContent === '#00ff00'", 'drawn #00ff00');
          for (let i = 0; i < 50 && !near(shown = await pixel(...center), [0, 255, 0]); i++) await new Promise((r) => setTimeout(r, 100));
          assert.ok(near(shown, [0, 255, 0]), `center after the press ${shown}`);
          // A pipeline's square is at the top left of its view, the rest of it clear.
          await until("document.querySelector('[data-testid=corner-drawn]')?.textContent === 'drawn'", 'the square');
          const corner = await evaluate(`(() => { const r = document.querySelector('[data-testid=corner]').getBoundingClientRect();
            return { x: r.left, y: r.top }; })()`);
          for (let i = 0; i < 50 && !near(shown = await pixel(corner.x + 15, corner.y + 10), [0, 0, 255]); i++) await new Promise((r) => setTimeout(r, 100));
          assert.ok(near(shown, [0, 0, 255]), `the square ${shown}`);
          for (const [x, y] of [[45, 10], [15, 30], [45, 30]]) {
            assert.ok(near(shown = await pixel(corner.x + x, corner.y + y), [255, 255, 255]), `around the square ${shown}`);
          }
          assert.equal(await evaluate("document.querySelectorAll('canvas.nsh-gpu').length"), 5);
          // A renderer that WebGL 2 cannot run says so.
          const storage = "document.querySelector('[data-testid=storage]')?.textContent";
          if (setup) await until(`${storage} === 'The GPU renderer cannot draw with WebGL 2'`, 'the unsupported renderer');
          else assert.equal(await evaluate(storage), 'none');
          // Only the runtime this browser needs is downloaded.
          const { webgpu, webgl } = runtimes();
          const loaded = (name) => requests.filter((r) => r.endsWith(name)).length;
          assert.equal(loaded(webgl), setup ? 1 : 0);
          if (setup !== NO_ADAPTER) assert.equal(loaded(webgpu), setup ? 0 : 1);
          assert.equal(requests.filter((r) => GPU.test(r)).length, 1, 'both views share one GPU module');
          // The next visit knows the adapter's answer: it requests that runtime alone.
          assert.equal(await evaluate("localStorage.getItem('nsh-webgpu')"), setup === NO_WEBGPU ? null : setup ? 'none' : 'yes');
          requests.length = 0;
          await evaluate('window.left = true; location.reload()');
          await until("!window.left && document.querySelector('[data-testid=drawn]')?.textContent === '#ff0000'", 'a frame after a reload');
          assert.equal(loaded(webgl), setup ? 1 : 0);
          assert.equal(loaded(webgpu), setup ? 0 : 1);
        }, setup);
      } finally {
        server.close();
      }
    });
}

for (const { reason, setup, download, missing } of [
  { reason: 'no WebGPU nor WebGL 2', missing: true, setup: NO_WEBGPU + NO_WEBGL },
  { reason: 'a rejected device request', setup: `
    window.deviceRequests = 0;
    GPUAdapter.prototype.requestDevice = async () => { window.deviceRequests++; throw Error("device refused"); };` },
  { reason: 'a failed GPU module download', download: true },
]) {
  test(`GPU views report ${reason} once per renderer, even when a prop changes`, options, async () => {
    const server = await serve(site, download);
    try {
      await withPage(`http://127.0.0.1:${server.address().port}/`, async ({ evaluate, until, press, logs, requests }) => {
        const text = (id) => `document.querySelector('[data-testid=${id}]')?.textContent`;
        const failures = `${text('failures')}?.split(', ').sort()`;
        const message = download ? 'Could not load the WebGPU module' : 'No GPU device is available';
        const expected = [`fill: ${message}`, `settle: ${message}`];
        await until(`${failures}?.length >= 2`, 'an error from each renderer');
        assert.deepEqual(await evaluate(failures), expected);

        // Only the new renderer can draw after a retry. A failed device stays unavailable.
        await press('add');
        if (download) {
          await until(`${text('later')} === '#ff0000'`, 'a frame after retrying the download');
        } else {
          expected.push(`later: ${message}`);
          await until(`${failures}?.length >= 3`, 'an error from the later renderer');
        }
        await press('fill');
        await until(`${text('add')}.includes('#00ff00')`, 'a color change');
        if (download) await until(`${text('later')} === '#00ff00'`, 'the new color after retrying');
        await evaluate('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))))');
        assert.deepEqual(await evaluate(failures), expected.sort());
        assert.equal(await evaluate(text('drawn')), 'none');
        assert.equal(await evaluate(text('settle')), 'none');
        if (missing) {
          assert.equal(await evaluate('!!navigator.gpu'), false);
          assert.equal(logs.filter(line => line?.includes('navigator.gpu')).length, 1);
          assert.equal(await evaluate("document.querySelector('[data-testid=fill]').getBoundingClientRect().width"), 200);
          assert.equal(await evaluate("document.querySelector('canvas.nsh-gpu')"), null);
          assert.deepEqual(requests.filter((r) => GPU.test(r)), []);
        } else {
          assert.equal(requests.filter((r) => GPU.test(r)).length, download ? 2 : 1);
          if (!download) assert.equal(await evaluate('window.deviceRequests'), 1);
        }
      }, setup);
    } finally {
      server.close();
    }
  });
}

test('a renderer that starts to animate while it renders a change gets its next frames',
  options, async () => {
    const server = await serve(site);
    try {
      await withPage(`http://127.0.0.1:${server.address().port}/`, async ({ until, press }) => {
        const settled = (color) => until(
          `document.querySelector('[data-testid=settle]')?.textContent === '${color} 0'`, `${color} to settle`);
        await settled('#ff0000');
        // At rest, a press changes the prop: only its render makes the renderer animate.
        await press('fill');
        await settled('#00ff00');
      });
    } finally {
      server.close();
    }
  });

test('a GPU view larger than WebGL 2 can draw reports it once, and draws again at a size it can', options, async () => {
  const server = await serve(site);
  try {
    await withPage(`http://127.0.0.1:${server.address().port}/`, async ({ evaluate, until, pixel, press, logs }) => {
      const text = (id) => `document.querySelector('[data-testid=${id}]')?.textContent`;
      const failures = `${text('failures')}?.split(', ').sort()`;
      const message = 'The GPU view is larger than WebGL 2 can draw';
      const shows = async (rgb, what) => {
        const [x, y] = await evaluate(`(() => { const r = document.querySelector('[data-testid=widened]').getBoundingClientRect();
          return [r.left + 30, r.top + 20]; })()`);
        let shown;
        for (let i = 0; i < 50 && !near(shown = await pixel(x, y), rgb); i++) await new Promise((r) => setTimeout(r, 100));
        assert.ok(near(shown, rgb), `${what}: ${shown}; console:\n${logs.join('\n')}`);
      };
      // Too large from the start: each says so, and the smaller ones draw.
      await until(`${failures}?.length >= 2`, 'an error from each view that is too large');
      await until(`${text('corner-drawn')} === 'drawn'`, 'the square');
      await shows([255, 0, 0], 'the narrow view');
      // Too large after a frame: none of it is left, rather than a part of the new one.
      await press('widen');
      await until(`${text('widen')} === '${message}'`, 'an error from the widened view');
      await shows([255, 255, 255], 'the widened view');
      // The app goes on, and the view draws again once narrow.
      await press('fill');
      await until(`${text('add')}.includes('#00ff00')`, 'a color change');
      await press('widen');
      await shows([0, 255, 0], 'the view narrow again');
      assert.equal(await evaluate(text('widen')), message);
      assert.deepEqual(await evaluate(failures), [`fill: ${message}`, `settle: ${message}`]);
      assert.equal(await evaluate(text('drawn')), 'none');
    }, NO_WEBGPU + SMALL_WEBGL);
  } finally {
    server.close();
  }
});
