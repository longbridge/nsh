// GPU views on the web, end to end: the fixture app `tests/web/gpu-view` packaged for the web (its renderer clears a
// rounded box to its `color` prop) in a headless Chromium with WebGPU. What the page shows is read back from a
// screenshot: the renderer's color inside the box, the page's outside its rounded corner, the new color after a press
// changes the prop, and the renderer's `drawn` events reaching the app. A second renderer starts to animate while it
// renders a change, and gets the frames it asks for. Both use one download of the GPU side module; without WebGPU
// the views still mount but the page needs no such download.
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
async function serve(root) {
  const server = createServer((req, res) => {
    let path = normalize(decodeURIComponent(new URL(req.url, 'http://x').pathname)).replace(/^(\.\.[/\\])+/, '');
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
    const lines = existsSync(file) ? readFileSync(file, 'utf8').split('\n') : [];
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
async function withPage(url, fn, { webgpu = true } = {}) {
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
    if (!webgpu) await send('Page.addScriptToEvaluateOnNewDocument', {
      source: "Object.defineProperty(navigator, 'gpu', { value: undefined })",
    });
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
    return await fn({ evaluate, until, pixel, click, logs, requests });
  } finally {
    proc.kill();
  }
}

const near = (pixel, rgb) => rgb.every((c, i) => Math.abs(pixel[i] - c) <= 8);
const GPU = /\/nsh-gpu\.[^/]+\.wasm$/;

test('a GPU view draws its renderer\'s frames into a WebGPU canvas in its rounded box, again when a prop changes',
  { skip: (!chromium || !site) && 'needs NSH_GPU_VIEW_SITE (a packaged tests/web/gpu-view) and a Chromium' }, async () => {
    const server = await serve(site);
    try {
      await withPage(`http://127.0.0.1:${server.address().port}/`, async ({ evaluate, until, pixel, click, logs, requests }) => {
        assert.ok(await until('!!navigator.gpu', 'navigator.gpu'), 'this Chromium has no WebGPU');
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
        assert.equal(await evaluate("document.querySelectorAll('canvas.nsh-gpu').length"), 2);
        assert.equal(requests.filter((r) => GPU.test(r)).length, 1, 'both views share one GPU module');
      });
    } finally {
      server.close();
    }
  });

test('without WebGPU the views keep their layout without downloading the GPU module',
  { skip: (!chromium || !site) && 'needs NSH_GPU_VIEW_SITE (a packaged tests/web/gpu-view) and a Chromium' }, async () => {
    const server = await serve(site);
    try {
      await withPage(`http://127.0.0.1:${server.address().port}/`, async ({ evaluate, until, requests }) => {
        await until("document.querySelector('[data-testid=settle]')?.textContent === 'none'", 'the text after both views');
        assert.equal(await evaluate('!!navigator.gpu'), false);
        assert.equal(await evaluate("document.querySelector('[data-testid=fill]').getBoundingClientRect().width"), 200);
        assert.equal(await evaluate("document.querySelector('canvas.nsh-gpu')"), null);
        assert.deepEqual(requests.filter((r) => GPU.test(r)), []);
      }, { webgpu: false });
    } finally {
      server.close();
    }
  });

test('a renderer that starts to animate while it renders a change gets its next frames',
  { skip: (!chromium || !site) && 'needs NSH_GPU_VIEW_SITE (a packaged tests/web/gpu-view) and a Chromium' }, async () => {
    const server = await serve(site);
    try {
      await withPage(`http://127.0.0.1:${server.address().port}/`, async ({ evaluate, until, click }) => {
        const settled = (color) => until(
          `document.querySelector('[data-testid=settle]')?.textContent === '${color} 0'`, `${color} to settle`);
        await settled('#ff0000');
        // At rest, a press changes the prop: only its render makes the renderer animate.
        const [x, y] = await evaluate(`(() => { const r = document.querySelector('[data-testid=fill]').getBoundingClientRect();
          return [r.left + r.width / 2, r.top + r.height / 2]; })()`);
        await click(x, y);
        await settled('#00ff00');
      });
    } finally {
      server.close();
    }
  });
