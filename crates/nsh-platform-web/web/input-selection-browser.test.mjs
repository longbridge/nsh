import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';

// The first Chromium-based browser found (`CHROME` names one).
const candidates = [
  process.env.CHROME,
  'chromium',
  'chromium-browser',
  'google-chrome',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/Applications/Chromium.app/Contents/MacOS/Chromium',
].filter(Boolean);
let chromium;
for (const candidate of candidates) {
  try {
    execFileSync(candidate, ['--version'], { stdio: 'ignore' });
    chromium = candidate;
    break;
  } catch {}
}

// A click in a selected text drops the selection only after its `pointerup`,
// and a key held moves the caret before its `keyup`: a `Combobox` took the
// text typed next for one typed over the selection.
test('a field reports where its caret is before the text typed there', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-input-selection-browser-'));
  const profile = join(dir, 'profile');
  const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
  const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
  const pageUrl = pathToFileURL(join(dir, 'index.html')).href;
  await writeFile(join(dir, 'index.html'), `<!doctype html><body style="margin:0"><script type="module">
    import { Player } from '${module}';
    const player = Object.create(Player.prototype);
    window.measured = 0;
    player.caretMoved = () => { measured++; };
    player.views = new Map(); player.call = () => {}; player.setState = () => {};
    window.heard = [];
    player.event = (id, kind, data) => {
      if (kind === 'onSelectionChange') heard.push([data.start, data.end]);
      if (kind === 'onCompositionChange') heard.push(data.composing ? 'composing' : 'composed');
      if (kind === 'onChangeText') heard.push(data.text);
    };
    const el = document.createElement('div');
    el._id = 1; el._events = new Set(['onSelectionChange', 'onCompositionChange']); el._config = {}; el._count = 0;
    const field = el._field = document.createElement('input');
    field.style.cssText = 'position:absolute; left:0; top:0; width:300px; height:40px; font:20px monospace';
    el.append(field); document.body.append(el);
    player.views.set(1, el);
    player.wireInput(el, field);
    // The text selected and reported, as a combobox does on focus.
    window.start = async () => {
      field.blur(); field.value = field._known = 'Rust'; el._selection = null; heard.length = 0;
      field.focus(); field.setSelectionRange(0, 4);
      await new Promise((r) => setTimeout(r, 50));
    };
    window.field = field; window.player = player;
    window.ready = true;
  </script>`);
  const proc = spawn(chromium, [
    '--headless', '--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu',
    '--no-first-run', '--no-default-browser-check', '--window-size=640,480',
    '--remote-debugging-port=0', '--user-data-dir=' + profile, pageUrl,
  ], { stdio: 'ignore' });
  const exit = new Promise((resolve) => proc.once('exit', resolve));
  let ws;
  try {
    const wait = async (what, done) => {
      for (const end = Date.now() + 30000; ; await new Promise((r) => setTimeout(r, 50))) {
        const value = await done();
        if (value) return value;
        if (Date.now() > end) throw Error('timed out: ' + what);
      }
    };
    const portFile = join(profile, 'DevToolsActivePort');
    const port = await wait('the browser', () => existsSync(portFile) && readFileSync(portFile, 'utf8').split('\n')[0]);
    const target = await wait('the page', async () =>
      (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.type === 'page' && t.url === pageUrl));
    ws = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
    let next = 0;
    const waiting = new Map();
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      waiting.get(d.id)?.(d);
      waiting.delete(d.id);
    };
    const send = async (method, params = {}) => {
      const id = ++next;
      const d = await new Promise((resolve) => { waiting.set(id, resolve); ws.send(JSON.stringify({ id, method, params })); });
      if (d.error) throw Error(d.error.message);
      return d.result;
    };
    const evaluate = async (expression) => {
      const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
      if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description ?? 'evaluate failed');
      return r.result.value;
    };
    const key = (type, name, code, more = {}) =>
      send('Input.dispatchKeyEvent', { type, key: name, code: name, windowsVirtualKeyCode: code, ...more });
    await send('Page.bringToFront');
    await wait('the script', () => evaluate('window.ready === true'));

    // A click past the end of the selected text, then a letter.
    await evaluate('start()');
    for (const type of ['mousePressed', 'mouseReleased']) {
      await send('Input.dispatchMouseEvent', { type, x: 200, y: 20, button: 'left', clickCount: 1 });
    }
    await key('keyDown', 'y', 89, { text: 'y' });
    assert.deepEqual(await evaluate('heard'), [[0, 4], [4, 4], 'Rusty'], 'after a click');
    await key('keyUp', 'y', 89);

    // A letter typed before the key that moved the caret is up.
    await evaluate('start()');
    await key('rawKeyDown', 'ArrowRight', 39);
    await key('keyDown', 'y', 89, { text: 'y' });
    assert.deepEqual(await evaluate('heard'), [[0, 4], [4, 4], 'Rusty'], 'with the arrow held');
    await key('keyUp', 'y', 89);
    await key('keyUp', 'ArrowRight', 39);

    // A key held types its letters without a report for each, and nothing
    // measures the caret before an edit.
    await evaluate('start()');
    await key('rawKeyDown', 'ArrowRight', 39);
    await key('keyUp', 'ArrowRight', 39);
    await evaluate('heard.length = 0; measured = 0');
    for (const autoRepeat of [false, true, true]) await key('keyDown', 'y', 89, { text: 'y', autoRepeat });
    assert.deepEqual(await evaluate('heard'), ['Rusty', 'Rustyy', 'Rustyyy'], 'a key held');
    assert.equal(await evaluate('measured'), 0, 'the caret measured before an edit');
    await key('keyUp', 'y', 89);

    // The text just typed selected, and left at its end by a key still held.
    await evaluate('heard.length = 0; field.setSelectionRange(0, 7); new Promise((r) => setTimeout(r, 50))');
    await key('rawKeyDown', 'ArrowRight', 39);
    await key('keyDown', 'y', 89, { text: 'y' });
    assert.deepEqual(await evaluate('heard'), [[0, 7], [7, 7], 'Rustyyyy'], 'back where the last edit was');
    await key('keyUp', 'y', 89);
    await key('keyUp', 'ArrowRight', 39);

    // The same text selected again after a paste that no key-up followed.
    await evaluate('start()');
    await send('Input.insertText', { text: 'Rusty' });
    await evaluate(`(async () => {
      heard.length = 0; field.value = field._known = 'Rust'; field.setSelectionRange(0, 4);
      await new Promise((r) => setTimeout(r, 50));
    })()`);
    await send('Input.insertText', { text: 'Rusty' });
    assert.deepEqual(await evaluate('heard'), [[0, 4], 'Rusty'], 'selected again');

    // The app's new text selected as the one before it was.
    await evaluate('start()');
    await evaluate(`(async () => {
      field.blur(); heard.length = 0; player.op_iv(['iv', 1, 'Ruby', field._count]);
      field.focus(); field.setSelectionRange(0, 4);
      await new Promise((r) => setTimeout(r, 50));
    })()`);
    assert.deepEqual(await evaluate('heard'), [[0, 4]], 'the text the app set');

    // An input method's text.
    await evaluate('start()');
    await key('rawKeyDown', 'ArrowRight', 39);
    await send('Input.imeSetComposition', { text: 'n', selectionStart: 1, selectionEnd: 1 });
    assert.deepEqual((await evaluate('heard')).slice(0, 3), [[0, 4], [4, 4], 'composing'], 'composing');
  } finally {
    ws?.close();
    proc.kill();
    await exit;
    await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
});
