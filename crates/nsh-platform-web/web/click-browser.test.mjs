import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';

const chromium = [process.env.CHROME, 'chromium', 'chromium-browser', 'google-chrome',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'].filter(Boolean).find((name) => {
  try { execFileSync(name, ['--version'], { stdio: 'ignore' }); return true; } catch { return false; }
});

/** Runs `use` with the address of `html`, given the player's module URL, and a profile for Chrome. */
async function withPage(html, use) {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-click-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), html(module));
    return await use(pathToFileURL(join(dir, 'index.html')).href, join(dir, 'profile'));
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
}

const flags = ['--headless', '--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu', '--no-first-run', '--no-default-browser-check'];

/** Loads `html` in Chrome: its `data-result`. */
const result = (html) => withPage(html, (url, profile) => {
  const dom = execFileSync(chromium, [...flags, '--virtual-time-budget=1000', '--user-data-dir=' + profile, '--dump-dom', url],
    { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
  return dom.match(/data-result="([^"]*)"/)?.[1];
});

/** Loads `html` in Chrome, clicks the mouse where its `data-click` ("x,y") says and presses Enter when it has a
 * `data-enter`, until it has a `data-result`. */
const clicked = (html) => withPage(html, async (url, profile) => {
  const proc = spawn(chromium, [...flags, '--window-size=800,600', '--remote-debugging-pipe', '--user-data-dir=' + profile, 'about:blank'],
    { stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe'] });
  const pending = new Map();
  let nextId = 1, buf = Buffer.alloc(0);
  const fail = (message) => { for (const { reject } of pending.values()) reject(Error(message)); };
  const exit = new Promise((resolve) => proc.once('exit', resolve).once('error', resolve)).then(() => fail('chrome exited'));
  proc.stdio[3].on('error', () => {});
  proc.stdio[4].on('data', (chunk) => {
    buf = Buffer.concat([buf, chunk]);
    for (let i; (i = buf.indexOf(0)) >= 0; buf = buf.subarray(i + 1)) {
      const { id, result, error } = JSON.parse(buf.subarray(0, i).toString('utf8'));
      if (error) pending.get(id)?.reject(Error(error.message));
      else pending.get(id)?.resolve(result);
      pending.delete(id);
    }
  });
  const send = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
    pending.set(nextId, { resolve, reject });
    proc.stdio[3].write(JSON.stringify({ id: nextId++, method, params, sessionId }) + '\0');
  });
  try {
    let last;
    // Of its own rather than the first window's: on macOS that one never has the focus.
    const { targetId } = await send('Target.createTarget', { url });
    const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
    // A busy machine takes seconds to give a click to the frame of another origin.
    for (const end = Date.now() + 60000; Date.now() < end; await new Promise((r) => setTimeout(r, 20))) {
      const expression = `(() => { const { result = '', click = '', state = '', enter } = document.body?.dataset ?? {};
        delete document.body?.dataset.click; delete document.body?.dataset.enter;
        return [result, click, state, enter !== undefined]; })()`;
      const [result, click, state, enter] = (await send('Runtime.evaluate', { expression, returnByValue: true }, sessionId)).result.value;
      if (result) return result;
      last = state;
      const [x, y] = click.split(',').map(Number);
      for (const type of click ? ['mousePressed', 'mouseReleased'] : []) {
        await send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 }, sessionId);
      }
      for (const type of enter ? ['keyDown', 'keyUp'] : []) {
        await send('Input.dispatchKeyEvent',
          { type, key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: type === 'keyDown' ? '\r' : undefined }, sessionId);
      }
    }
    return 'no result: ' + last;
  } finally {
    proc.kill('SIGKILL');
    await exit;
  }
});

test('a click with no pointer presses the view it lands on; the click of a press and an alert button press nothing more', { skip: !chromium }, async () => {
  assert.equal(await result((module) => `<!doctype html><style>body { margin:0; } #app { width:300px; height:200px; }</style>
<div id="app"></div>
<script type="module">
  import { Player } from '${module}';
  const check = (ok, message) => { if (!ok) throw Error(message); };
  try {
    const p = new Player(document.querySelector('#app'), { history: false });
    p.size = [300, 200];
    p.wasm = new Proxy({}, { get: () => () => -1 });
    p.call = (f) => f(p.wasm);
    const heard = [];
    p.event = (id, kind) => heard.push(id + ' ' + kind);
    p.installInput();
    p.op_c(['c', 2, 'view']);
    p.root.append(p.view(2));
    p.op_f(['f', 2, 0, 0, 120, 40]);
    p.op_e(['e', 2, ['onPress']]);
    const button = p.view(2);

    // The browser's click() has no pointer (detail 0): it presses, once per call.
    button.click();
    check(heard.join() === '2 onPress', 'click(): ' + heard);
    heard.length = 0;
    button.click();
    button.click();
    check(heard.join() === '2 onPress,2 onPress', 'two click() calls: ' + heard);

    // The click that ends a pointer's press counts its clicks: the pointer pressed, the click adds nothing.
    heard.length = 0;
    button.dispatchEvent(new MouseEvent('click', { bubbles: true, detail: 1 }));
    check(heard.join() === '', 'the click of a press: ' + heard);

    // An alert's button answers its click() itself and takes the alert off the page before the click reaches
    // the root: the root, though it listens to presses, hears the answer only.
    p.op_e(['e', 1, ['onPress']]);
    p.dialog(7, 'Title', 'Message', ['OK'], ['default'], true, false);
    const ok = p.root.querySelector('[role="alertdialog"] button');
    check(ok, 'no alert button');
    heard.length = 0;
    ok.click();
    check(heard.join() === '1 onDialog', 'alert button: ' + heard);
    check(!p.root.querySelector('[role="alertdialog"]'), 'the alert stayed');
    document.body.dataset.result = 'passed';
  } catch (e) { document.body.dataset.result = 'failed: ' + e.message; }
</script>`), 'passed');
});

for (const [name, splits, expected] of [
  ['keeps the runs of its text', false, '10 onMouseEnter,the selection stays,10 onPress'],
  ['splits the run it is in', true, '10 onMouseEnter,10 onPress'],
]) {
  test(`a press with no move before it presses a link whose hover style ${name}`, { skip: !chromium }, async () => {
    assert.equal(await clicked((module) => `<!doctype html><style>body { margin:0; } #app { width:300px; height:200px; }
  .plain, .link, .hovered { font:16px/20px monospace; } .hovered { text-decoration:underline; }</style>
<div id="app"></div>
<script type="module">
  import { Player } from '${module}';
  const { dataset } = document.body;
  const p = new Player(document.querySelector('#app'), { history: false });
  p.size = [300, 200];
  p.wasm = new Proxy({}, { get: () => () => -1 });
  p.call = (f) => f(p.wasm);
  p.installInput();
  p.op_c(['c', 2, 'text']);
  p.root.append(p.view(2));
  p.op_f(['f', 2, 0, 0, 300, 20]);
  const draw = (runs) => p.op_t(['t', 2, 0, 0, 300, 20, runs, ['plain', 'link', 'hovered'], true, null, null, null,
    [[10, ['onPress', 'onMouseEnter', 'onMouseLeave'], 1]]]);
  const runs = (style) => [[0, 0, 'before ', 0, 0], [67, 0, 'link', style, 7, [[0, 4, 0]]], [106, 0, ' after', 0, 11]];
  // A link with no style of its own is in the run of the words around it.
  draw(${splits} ? [[0, 0, 'before link after', 0, 0, [[7, 11, 0]]]] : runs(1));
  const words = document.querySelector('.nsh-run').firstChild, link = document.querySelector('.nsh-link');
  const heard = [];
  p.event = (id, kind) => {
    heard.push(id + ' ' + kind);
    if (kind !== 'onMouseEnter') return;
    // The core draws the text again before the event returns.
    getSelection().setBaseAndExtent(words, 1, words, 4);
    draw(runs(2));
    if (!${splits}) heard.push('the selection ' + (getSelection().anchorNode === words ? 'stays' : 'is lost'));
  };
  // The browser sends the press to the link it found, in the page or not by then.
  link.addEventListener('pointerdown', () => addEventListener('pointerup', () => { dataset.result = heard.join(); }));
  const { x, y, width, height } = link.getBoundingClientRect();
  // Again until it lands: the browser drops what comes before the page's first frame.
  for (let tries = 0; !dataset.result; tries++) {
    if (tries % 25 === 0) dataset.click = [x + width / 2, y + height / 2];
    await new Promise((r) => setTimeout(r, 20));
  }
</script>`), expected);
  });
}

test('a page of a web view may take the whole screen and write the clipboard, not read it', { skip: !chromium }, async () => {
  assert.equal(await result((module) => `<!doctype html><style>body { margin:0; }</style>
<div id="app"></div>
<script type="module">
  import { Player } from '${module}';
  const p = new Player(document.querySelector('#app'), { history: false });
  addEventListener('message', (e) => { document.body.dataset.result = e.data; });
  p.op_c(['c', 2, 'web']);
  p.root.append(p.view(2));
  const page = '<script>const may = (name) => name + " " + document.featurePolicy.allowsFeature(name);'
    + 'parent.postMessage([document.fullscreenEnabled, may("clipboard-write"), may("clipboard-read")].join(), "*")</' + 'script>';
  p.op_web(['web', 2, null, page, null, null, null, true, true]);
</script>`), 'true,clipboard-write true,clipboard-read false');
});

for (const dialogs of ['container', 'viewport']) {
  test(`an alert takes the whole screen back from a web view's page (dialogs: ${dialogs})`, { skip: !chromium }, async () => {
    assert.equal(await clicked((module) => `<!doctype html><style>body { margin:0; } #app { width:300px; height:200px; }</style>
<div id="app"></div>
<script type="module">
  import { Player } from '${module}';
  const { dataset } = document.body;
  const until = async (state, ready) => {
    dataset.state = state;
    while (!ready()) await new Promise((r) => setTimeout(r, 20));
  };
  const p = new Player(document.querySelector('#app'), { history: false, dialogs: '${dialogs}' });
  p.size = [300, 200];
  p.wasm = new Proxy({}, { get: () => () => -1 });
  p.call = (f) => f(p.wasm);
  const heard = [];
  p.event = (id, kind, value) => { if (kind === 'onDialog') heard.push(value.index); };
  p.installInput();
  p.op_c(['c', 2, 'web']);
  p.root.append(p.view(2));
  p.op_f(['f', 2, 0, 0, 300, 200]);
  let loaded = false;
  addEventListener('message', () => { loaded = true; });
  p.op_web(['web', 2, null, '<script>onclick = () => document.documentElement.requestFullscreen();'
    + 'parent.postMessage(0, "*")</' + 'script>', null, null, null, true, true]);
  await until('the page loads', () => loaded);
  // Again until it lands: the browser may still send a click to what was there before.
  const click = async (state, at, ready) => {
    let tries = 0;
    await until(state, () => {
      if (ready()) return true;
      if (tries++ % 25 === 0) dataset.click = at();
    });
    delete dataset.click;
  };
  await click('the page has the whole screen', () => '150,100', () => document.fullscreenElement?.tagName === 'IFRAME');
  // Not cancelable: a click of the ones above may still come, and lands beside it.
  p.dialog(7, 'Title', 'Message', ['Cancel', 'OK'], ['cancel', 'default'], false, false);
  const ok = [...p.root.querySelectorAll('[role="alertdialog"] button')].at(-1);
  const middle = () => { const box = ok.getBoundingClientRect(); return [box.x + box.width / 2, box.y + box.height / 2]; };
  await until('the alert is over the page', () => document.elementFromPoint(...middle()) === ok);
  await until('the alert has the focus', () => document.activeElement === ok);
  await click('the alert is answered', () => middle().join(), () => heard.length);
  dataset.result = heard.join() + (document.fullscreenElement ? ', still full screen' : '');
</script>`), '1');
  });
}

test('Enter answers an alert over the host of a sandboxed iframe, and the field under it has the focus again', { skip: !chromium }, async () => {
  assert.equal(await clicked((module) => {
    const app = `<!doctype html><style>body { margin:0; } #app { width:300px; height:200px; }</style>
<div id="app"></div>
<script type="module">
  import { Player } from '${module}';
  const pause = () => new Promise((r) => setTimeout(r, 200));
  const until = async (state, ready) => {
    parent.postMessage({ state }, '*');
    while (!ready()) await new Promise((r) => setTimeout(r, 20));
  };
  const p = new Player(document.querySelector('#app'), { history: false, dialogs: 'viewport' });
  p.size = [300, 200];
  p.wasm = new Proxy({}, { get: () => () => -1 });
  p.call = (f) => f(p.wasm);
  const heard = [];
  p.event = (id, kind, value) => { if (kind === 'onDialog') heard.push(value.index); };
  p.installInput();
  Object.assign(p.root, { _id: 1, _kind: 'root', _events: new Set(), _animation: {} });
  p.views.set(1, p.root);
  p.apply([['c', 2, 'input'], ['in', 2, { multiline: false, editable: true }, null], ['i', 1, 2, null], ['f', 2, 0, 0, 200, 30]]);
  const field = p.view(2)._field;
  let left = 0;
  field.addEventListener('blur', () => { left++; });
  let errors = 0;
  addEventListener('error', () => { errors++; });
  let tries = 0;
  await until('the field has the focus', () => {
    if (document.activeElement === field) return true;
    if (tries++ % 25 === 0) parent.postMessage({ click: '100,15' }, '*');
  });
  // As an app with an animation: it lays out whatever the host is at.
  let odd = 0;
  setInterval(() => { p.root.style.paddingTop = (odd ^= 1) + 'px'; document.body.offsetWidth; }, 2);
  // Not cancelable: a click of the ones above may still come.
  p.dialog(7, 'Title', 'Message', ['Cancel', 'OK'], ['cancel', 'default'], false, false);
  await until('the host lifts the frame', () => p.frameScale);
  // What the host does to the focus arrives after its answer.
  await pause();
  await until('the alert has the focus', () => document.activeElement.textContent === 'OK');
  let pressed = false;
  addEventListener('keydown', () => { pressed = true; }, true);
  parent.postMessage({ enter: true }, '*');
  await until('Enter reaches the app', () => pressed);
  await pause();
  await until('the field has the focus again', () => document.activeElement === field);
  // As the browser does when the user goes to another window.
  dispatchEvent(new FocusEvent('blur'));
  // To the alert: the app does not hear what the host does to the focus.
  parent.postMessage({ result: heard.join() + ', left ' + left + ', errors ' + errors }, '*');
</script>`;
    return `<!doctype html><body style="margin:0"><iframe sandbox="allow-scripts" style="width:300px;height:200px;border:0"></iframe>
<script type="module">
  import { hostPlayerFrame } from '${module}';
  const frame = document.querySelector('iframe');
  // The app sees the frame as it is before it is lifted and after it is put back, however short that is.
  const settle = () => {
    frame.offsetWidth;
    for (const end = performance.now() + 100; performance.now() < end;);
  };
  const { showPopover, hidePopover } = frame;
  frame.showPopover = () => { settle(); showPopover.call(frame); };
  frame.hidePopover = () => { hidePopover.call(frame); settle(); };
  hostPlayerFrame(frame);
  addEventListener('message', (e) => {
    if (e.source === frame.contentWindow && !e.data.type) Object.assign(document.body.dataset, e.data);
  });
  frame.srcdoc = ${JSON.stringify(app).replaceAll('</script', '<\\/script')};
</script>`;
  }), '1, left 1, errors 0');
});
