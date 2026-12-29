import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import test from 'node:test';

const chromium = [process.env.CHROME, 'chromium', 'chromium-browser', 'google-chrome',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'].filter(Boolean).find((name) => {
  try { execFileSync(name, ['--version'], { stdio: 'ignore' }); return true; } catch { return false; }
});

async function inChromium(prefix, html) {
  const generated = fileURLToPath(new URL('../../../../.nsh/', import.meta.url));
  await mkdir(generated, { recursive: true });
  const dir = await mkdtemp(join(generated, prefix));
  try {
    await writeFile(join(dir, 'index.html'), html);
    let result;
    try {
      result = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu',
        // Keep virtual time shared with a sandboxed frame. Its opaque origin remains enforced.
        '--disable-site-isolation-trials', '--allow-file-access-from-files', '--window-size=640,480', '--virtual-time-budget=5000',
        '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
        { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 60000, maxBuffer: 8 * 1024 * 1024 });
    } catch (error) {
      throw Error(`${chromium} failed: ${error.message}\n${error.stderr ?? ''}`, { cause: error });
    }
    return result.match(/data-result="([^"]*)"/)?.[1];
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
}

// A page that keeps one player for its whole life (a player has no way to be disposed) moves it from view to view:
// `player.root` goes into each view's container, and the container the player was made in leaves the document with
// its view. Every app `runModule` starts there must still get a realm of its own; none may run in the page's realm.
test('apps started after the player\'s first container left the document each run in a realm of their own',
  { skip: !chromium }, async () => {
    const runtime = pathToFileURL(fileURLToPath(new URL('./browser/runtime.js', import.meta.url))).href;
    // The engine is a stub that fails as the app starts: by then the runtime has made the app's realm and loaded the
    // browser facade into it, which is all this test looks at.
    const html = `<!doctype html><body><script type="module">
      import { createBrowserHost } from '${runtime}';
      const STARTED = 'the stub engine was reached';
      const check = (ok, message) => { if (!ok) throw Error(message); };
      const view = () => document.body.appendChild(document.createElement('div'));
      const player = {
        container: view(), baseURL: location.href, reset: () => [320, 240], requestPump() {}, showError() {},
        wasm: { nsh_browser_trace() {}, nsh_browser_initialize() { throw Error(STARTED); } },
      };
      const host = createBrowserHost(player);
      const facadesInPage = () => document.querySelectorAll('script[src$="/bootstrap.js"]').length;
      try {
        for (let run = 1; run <= 3; run++) {
          let error;
          try { await host.run(new URL('./app.js', location.href).href); } catch (e) { error = e; }
          check(error?.message === STARTED, 'run ' + run + ' did not start its app: ' + (error?.message ?? 'no error'));
          check(facadesInPage() === 0, 'run ' + run + ' ran its app in the page\\'s realm');
          // The page shows its next view; the player's first container went with the one before.
          if (run === 1) player.container.remove();
        }
        document.body.dataset.result = 'passed';
      } catch (e) { document.body.dataset.result = 'failed: ' + e.message; }
      </script></body>`;
    assert.equal(await inChromium('realm-browser-', html), 'passed');
  });

// What tells an opaque origin from a frame without a window: a page that is a `sandbox` without
// `allow-same-origin` gets a SecurityError from its own frame's document.
test('a sandboxed page reaching its own frame gets a SecurityError', { skip: !chromium }, async () => {
  const child = `<!doctype html><body><script>
    let name = 'no error';
    try {
      const frame = document.body.appendChild(document.createElement('iframe'));
      try { frame.contentWindow.document; } catch (e) { name = e.name; }
    } catch (e) { name = 'setup failed: ' + e.message; }
    parent.postMessage(name, '*');
    </script></body>`;
  const html = `<!doctype html><body><iframe sandbox="allow-scripts"></iframe><script>
    addEventListener('message', (e) => {
      document.body.dataset.result = e.data === 'SecurityError' ? 'passed' : 'failed: ' + e.data;
    });
    document.querySelector('iframe').srcdoc = ${JSON.stringify(child).replaceAll('</script', '<\\/script')};
    </script></body>`;
  assert.equal(await inChromium('realm-sandbox-browser-', html), 'passed');
});

// The frame of a web view's HTML may go to a page of another site (a link of the HTML). Such a page is in the frame
// the player posts the bridge's port to, and must neither send the app messages nor get the scripts the app injects or
// the messages it posts.
for (const byUrl of [false, true]) {
  test(`only the HTML of a web view gets its bridge${byUrl ? ', loaded by URL' : ''}`, { skip: !chromium }, async () => {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    const bridge = 'data:text/javascript;base64,' + await readFile(new URL('./browser/web-bridge.js', import.meta.url), 'base64');
    // It answers every port with all it was sent, says it is ready, and tells the test page of what it is sent then.
    const other = `<body><script>addEventListener('message', (e) => {
      const port = e.ports[0];
      if (!port) return top.postMessage({ stolen: e.data }, '*');
      for (const data of [e.data, 'spoofed']) port.postMessage(data);
      port.onmessage = (m) => top.postMessage({ stolen: m.data }, '*');
    }); top.postMessage({ other: true }, '*');<\/script></body>`.replace('<\\/', '</');
    const page = (body) => `<!doctype html><body><script>nsh.postMessage('hello');</script>${body}</body>`;
    const goes = page(`<script>addEventListener('message', (e) => {
      if (e.data !== 'go') nsh.postMessage([e.data, e.source === parent, e.origin].join('|'));
      else location.href = ${JSON.stringify('data:text/html,' + encodeURIComponent(other))};
    });</script>`);
    // Gone before its own `load`: the first page to load in the frame is the other one.
    const gone = page(`<script>location.replace(${JSON.stringify('data:text/html,' + encodeURIComponent(other))});</script>`);
    const text = (value) => JSON.stringify(value).replaceAll('</script', '<\\/script');
    const html = `<!doctype html><body><script type="module">
      import { Player } from '${module}';
      const check = (ok, message) => { if (!ok) throw Error(message); };
      const until = async (done, what) => {
        for (let i = 0; i < 100; i++) { if (done()) return; await new Promise((r) => setTimeout(r, 20)); }
        throw Error('waited for ' + what);
      };
      const told = [];
      addEventListener('message', (e) => told.push(e.data));
      try {
        const p = new Player(document.body.appendChild(document.createElement('div')), { history: false });
        ${byUrl ? `p.browserHost = { webBridge: ${JSON.stringify(bridge)} };` : ''}
        let id = 5;
        const open = (html) => {
          const got = [];
          let loads = 0;
          const own = ++id;
          p.event = (view, name, payload) => {
            if (view !== own) return;
            if (name === 'onMessage') got.push(payload.data);
            if (name === 'onLoad') loads++;
          };
          p.op_c(['c', own, 'web']);
          const el = p.view(id);
          el._id = id;
          el._events = new Set(['onMessage', 'onLoad']);
          document.body.append(el);
          p.op_web(['web', id, null, html, null, null, null, true, true]);
          return { el, got, loads: () => loads, run: (js) => p.op_cmd(['cmd', el._id, 'injectJavaScript', js]),
            post: (data) => p.op_cmd(['cmd', el._id, 'postMessage', data]) };
        };
        const others = () => told.filter((d) => d.other).length;
        const stolen = () => JSON.stringify(told.filter((d) => d.stolen !== undefined));

        const from = (data) => [data, true, location.protocol === 'file:' ? 'null' : location.origin].join('|');
        const web = open(${text(goes)});
        // Before the HTML has loaded: kept for it.
        web.post('early');
        await until(() => web.loads() === 1, 'the HTML');
        // As an app does in its onLoad, before the page has answered.
        web.run("nsh.postMessage('injected')");
        await until(() => web.got.length === 3, 'the messages of the HTML');
        const all = ['hello', from('early'), 'injected'];
        check(web.got.join() === all.join(), 'the HTML sent ' + web.got);
        web.post('');
        await until(() => web.got.length === 4, 'an empty message');
        all.push(from(''));
        // Loaded again: kept for the new page as well.
        p.op_cmd(['cmd', web.el._id, 'reload']);
        web.post('again');
        await until(() => web.loads() === 2 && web.got.length === 6, 'the HTML again');
        all.push('hello', from('again'));
        check(web.got.join() === all.join(), 'the HTML loaded again sent ' + web.got);
        web.post('go');
        await until(() => web.loads() === 3 && others() === 1, 'the other page');
        web.run("nsh.postMessage('secret')");
        for (let i = 0; i < 1100; i++) web.post('secret');
        check(web.el._port.held.length === 1000, 'kept ' + web.el._port.held.length);
        await new Promise((r) => setTimeout(r, 200));
        check(web.got.join() === all.join(), 'the other page sent ' + web.got);
        check(stolen() === '[]', 'the other page got ' + stolen());
        // Back at the HTML: it gets the messages kept, not the scripts.
        web.got.length = 0;
        p.op_cmd(['cmd', web.el._id, 'reload']);
        await until(() => web.got.length >= 1001, 'the kept messages');
        check(web.got[0] === 'hello' && web.got.slice(1).every((data) => data === from('secret')), 'kept: ' + web.got.slice(0, 3));

        // HTML replaced as it loads: what is posted then is the last one's, whichever load comes first.
        const twice = open(${text(page('first'))});
        await until(() => twice.got.length === 1, 'the first HTML');
        const give = (html, js = true) => p.op_web(['web', twice.el._id, null, html, null, null, null, true, js]);
        give(${text(page('second'))});
        give(${text(goes)});
        twice.post('last');
        p.webLoaded(twice.el);
        await until(() => twice.got.includes(from('last')), 'the message to the last HTML');
        // Without scripts nothing hears a message, and none is kept.
        give(${text(page('silent'))}, false);
        twice.post('unheard');
        check(!twice.el._early && !twice.el._port, 'kept for a page without scripts');

        const left = open(${text(gone)});
        left.post('secret');
        await until(() => left.loads() === 1 && others() === 2, 'the other page alone');
        left.run("nsh.postMessage('secret')");
        left.post('secret');
        await new Promise((r) => setTimeout(r, 200));
        check(!left.got.includes('spoofed'), 'the other page alone sent ' + left.got);
        check(stolen() === '[]', 'the other page alone got ' + stolen());

        // A page of a URL has no bridge: it gets the app's messages as they are.
        told.length = 0;
        p.op_c(['c', ++id, 'web']);
        const page = p.view(id);
        document.body.append(page);
        let there = false;
        p.event = () => {};
        page._frameEl.addEventListener('load', () => { there = true; });
        p.op_web(['web', id, ${text('data:text/html,' + encodeURIComponent(other))}, null, null, null, null, true, true]);
        await until(() => there && others() === 1, 'the page of a URL');
        p.op_cmd(['cmd', id, 'postMessage', 'to the page']);
        await until(() => stolen() === '[{"stolen":"to the page"}]', 'the message to the page of a URL');
        document.body.dataset.result = 'passed';
      } catch (e) { document.body.dataset.result = 'failed: ' + e.message.replaceAll('"', "'"); }
      </script></body>`;
    assert.equal(await inChromium('web-view-browser-', html), 'passed');
  });
}

// Chrome drops a source given to a frame as the frame's first page is put in it, in a process of its own: real time and
// site isolation, which `inChromium` goes without.
test('a web view shows the source given while its first page still loads', { skip: !chromium, timeout: 60000 }, async () => {
  const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
  const says = (text) => `<!doctype html><body><script>window.nsh?.postMessage('${text}'); parent.postMessage('${text}', '*');</script></body>`;
  const html = `<!doctype html><body><script type="module">
    import { Player } from './player.js';
    const says = ${says.toString().replaceAll('</script', '<\\/script')};
    const wait = (ms) => new Promise((r) => setTimeout(r, ms));
    const failed = [];
    let told = [];
    addEventListener('message', (e) => told.push(e.data));
    const p = new Player(document.body.appendChild(document.createElement('div')), { history: false });
    let id = 5;
    const give = (kind, text) => p.op_web(['web', id, kind === 'url' ? '/' + text : null, kind === 'url' ? null : says(text),
      null, null, null, true, true]);
    for (const [first, second] of [['html', 'html'], ['url', 'html'], ['html', 'url']]) {
      for (const gap of [0, 5, 10, 30]) for (let run = 0; run < 5 && !failed.length; run++) {
        const got = [];
        told = [];
        p.event = (_, name, payload) => { if (name === 'onMessage') got.push(payload.data); };
        p.op_c(['c', ++id, 'web']);
        const el = p.view(id);
        el._events = new Set(['onMessage']);
        document.body.append(el);
        give(first, 'old');
        await wait(gap);
        give(second, 'new');
        // A URL's page has no bridge.
        const heard = () => (second === 'html' ? got : told).at(-1) === 'new';
        const until = performance.now() + 5000;
        while (!(heard() && el.children.length === 1) && performance.now() < until) await wait(10);
        if (!heard()) failed.push([first, second, gap + ' ms'].join(' '));
        else if (el.children.length !== 1) failed.push('the old frame stayed');
        el.remove();
      }
    }
    // The last page is gone once the new one shows, not only when its images are there too: it would show through.
    p.op_c(['c', ++id, 'web']);
    const el = p.view(id);
    document.body.append(el);
    give('html', 'old');
    told = [];
    p.op_web(['web', id, null, '<img src="/slow">' + says('new'), null, null, null, true, true]);
    const until = performance.now() + 5000;
    while (told.at(-1) !== 'new' && performance.now() < until) await wait(1);
    await wait(50);
    if (el.children.length !== 1) failed.push('the old page shows through');
    await fetch('/result', { method: 'POST', body: failed.join(', ') || 'passed' });
    </script></body>`;
  let done;
  const result = new Promise((resolve) => { done = resolve; });
  const server = createServer(async (request, response) => {
    if (request.url === '/result') {
      let body = '';
      for await (const chunk of request) body += chunk;
      done(body);
    }
    if (request.url === '/slow') return;
    const module = request.url === '/player.js';
    response.setHeader('content-type', module ? 'text/javascript' : 'text/html');
    response.end(module ? source + '\nexport { Player };' : request.url === '/' ? html : says(request.url.slice(1)));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const profile = await mkdtemp(join(tmpdir(), 'nsh-web-view-browser-'));
  const browser = spawn(chromium, ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu', '--no-first-run',
    '--site-per-process', '--remote-debugging-port=0', '--user-data-dir=' + profile, `http://127.0.0.1:${server.address().port}/`], { stdio: 'ignore' });
  try {
    browser.once('exit', () => done('the browser exited'));
    assert.equal(await result, 'passed');
  } finally {
    browser.kill();
    server.closeAllConnections();
    server.close();
    await rm(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
});

// A press in a page that reports none is heard as the focus moving into its frame; the player's own moves are no press.
test('a web view whose loading page is replaced keeps the keyboard, which is no press on it', { skip: !chromium }, async () => {
  const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
  const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
  const html = `<!doctype html><body><input id="field"><script type="module">
    import { Player } from '${module}';
    const check = (ok, message) => { if (!ok) throw Error(message); };
    const wait = (ms) => new Promise((r) => setTimeout(r, ms));
    try {
      const p = new Player(document.body.appendChild(document.createElement('div')), { history: false });
      let presses = 0;
      p.wasm = {};
      p.event = () => {};
      p.pressOnPage = () => presses++;
      p.installInput();
      p.op_c(['c', 6, 'web']);
      const el = p.view(6);
      p.root.append(el);
      const give = (text) => p.op_web(['web', 6, null, text, null, null, null, true, false]);
      field.focus();
      await wait(50);
      // Held back, for the pages to be loading still.
      p.webLoaded = () => {};
      give('first');
      const first = el._frameEl;
      p.focusPage(first);
      // Two in one turn, then one in a turn of its own.
      give('second');
      give('third');
      await wait(50);
      check(el._frameEl !== first, 'the page had loaded already');
      check(presses === 0, presses + ' presses as the page was replaced');
      check(document.activeElement === el._frameEl, 'the replacing page lost the keyboard');
      delete p.webLoaded;
      give('fourth');
      await wait(300);
      check(document.activeElement === el._frameEl, 'the page lost the keyboard as it loaded');
      check(el.children.length === 1, 'an old frame stayed');
      check(presses === 0, presses + ' presses with none made');
      field.focus();
      await wait(50);
      el._frameEl.focus();
      await wait(50);
      check(presses === 1, presses + ' presses after one');
      document.body.dataset.result = 'passed';
    } catch (e) { document.body.dataset.result = 'failed: ' + e.message.replaceAll('"', "'"); }
    </script></body>`;
  assert.equal(await inChromium('web-view-focus-', html), 'passed');
});
