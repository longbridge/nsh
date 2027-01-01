import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';

const chromium = [process.env.CHROME, 'chromium', 'chromium-browser', 'google-chrome',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'].filter(Boolean).find((name) => {
  try { execFileSync(name, ['--version'], { stdio: 'ignore' }); return true; } catch { return false; }
});

/** The port `proc` picked, from its profile once it is up: a browser not in the disk cache takes over 10 s on CI. */
async function devToolsPort(proc, profile, timeout = 60000) {
  let failed;
  proc.once('error', (e) => { failed = e.message; });
  proc.once('exit', (code, signal) => { failed = `exited with ${signal ?? code} as it started`; });
  const file = join(profile, 'DevToolsActivePort');
  for (const end = Date.now() + timeout; ;) {
    const lines = existsSync(file) ? readFileSync(file, 'utf8').split('\n') : [];
    if (lines.length > 1) return lines[0];
    if (failed) throw Error(`${chromium} ${failed}`);
    if (Date.now() > end) throw Error(`${chromium} did not start in ${timeout / 1000} s`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

test('Tab wraps around inside the newest modal', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-modal-tab-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><body>
    <script type="module">
      import { Player } from '${module}';
      try {
        const root=document.createElement('div'), screen=document.createElement('div'), modal=document.createElement('div');
        const stop=(parent, name)=>{ const el=document.createElement('div'); el.tabIndex=0; el.id=name; el.textContent=name; parent.append(el); return el; };
        stop(screen,'behind'); const first=stop(modal,'first'), second=stop(modal,'second');
        modal._kind='modal'; root.append(screen, modal); document.body.append(root);
        const player=Object.create(Player.prototype); player.root=root;
        first.focus();
        if (player.trapTab(false, first)) throw Error('Tab inside the modal was taken');
        second.focus();
        if (!player.trapTab(false, second) || document.activeElement!==first) throw Error('Tab did not wrap: '+document.activeElement.id);
        if (!player.trapTab(true, first) || document.activeElement!==second) throw Error('Shift+Tab did not wrap: '+document.activeElement.id);
        document.getElementById('behind').focus();
        if (!player.trapTab(false, document.activeElement) || document.activeElement!==first) throw Error('focus behind not pulled in');
        modal.remove();
        if (player.trapTab(false, document.activeElement)) throw Error('trapped without a modal');
        document.body.dataset.result='passed';
      } catch(e) { document.body.dataset.result='failed: '+e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

test("Tab goes through a shown overlay's content right after the view it follows", { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-overlay-tab-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><body>
    <script type="module">
      import { Player } from '${module}';
      try {
        const div=(parent)=>{ const el=document.createElement('div'); parent.append(el); return el; };
        const stop=(parent, name)=>{ const el=div(parent); el.tabIndex=0; el.id=name; el.textContent=name; return el; };
        const root=div(document.body), screen=div(root);
        // A popover's trigger between two buttons; its content at the end of the root.
        const before=stop(screen,'before'), trigger=stop(screen,'trigger'), after=stop(screen,'after');
        const overlay=div(root), first=stop(overlay,'first'), second=stop(overlay,'second');
        overlay._tabAfter=6;
        const player=Object.create(Player.prototype);
        player.root=root; player.views=new Map([[6, trigger]]); player.tabAfters=new Set([overlay]);
        const tab=(from, back, moved, to)=>{
          from.focus();
          const took=player.overlayTab(back, document.activeElement);
          const where=(back ? 'Shift+Tab' : 'Tab')+' from '+from.id;
          if (took!==moved) throw Error(where+(moved ? ' was left to the browser' : ' was taken'));
          if (moved && document.activeElement!==to) throw Error(where+' went to '+document.activeElement.id);
        };
        tab(trigger, false, true, first);
        // Where the DOM's order is the same, the browser moves the focus.
        tab(before, false, false);
        tab(first, false, false);
        tab(second, true, false);
        tab(second, false, true, after);
        tab(first, true, true, trigger);
        tab(after, true, true, second);
        tab(trigger, true, false);
        // Out of the page from its last stop: past the overlay, until the
        // browser has moved the focus.
        tab(after, false, false);
        if (!overlay.inert) throw Error('the overlay is not passed over');
        await new Promise((resolve)=>setTimeout(resolve));
        if (overlay.inert) throw Error('the overlay stays inert');
        // In a modal, the focus wraps around in the same order.
        const modal=div(root), top=stop(modal,'top'), opener=stop(modal,'opener'), bottom=stop(modal,'bottom');
        const popup=div(modal), item=stop(popup,'item');
        modal._kind='modal'; popup._tabAfter=7; player.views.set(7, opener); player.tabAfters.add(popup);
        tab(opener, false, true, item);
        tab(bottom, false, true, top);
        tab(top, true, true, bottom);
        tab(item, true, true, opener);
        tab(item, false, true, bottom);
        tab(before, false, true, top);
        modal.remove();
        // After a list: past its rows, not between it and them (#8760).
        const list=div(screen); screen.insertBefore(list, after); player.views.set(8, list);
        const one=stop(list,'one'), two=stop(list,'two');
        overlay._tabAfter=8; overlay._tabAfterList=true;
        tab(trigger, false, false);
        tab(one, false, false);
        tab(two, false, true, first);
        tab(first, true, true, two);
        tab(second, false, true, after);
        overlay.remove();
        tab(trigger, false, false);
        document.body.dataset.result='passed';
      } catch(e) { document.body.dataset.result='failed: '+e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

test('Tab keeps the tree order where zIndex moved a view after its sibling (#6276)', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-restack-tab-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><body>
    <script type="module">
      import { Player } from '${module}';
      try {
        const views=new Map();
        const div=(parent, id)=>{ const el=document.createElement('div'); parent.append(el); views.set(id, el); return el; };
        const stop=(parent, id, name)=>{ const el=div(parent, id); el.tabIndex=0; el.id=name; el.textContent=name; return el; };
        const root=div(document.body, 1), start=stop(root, 2, 'start'), row=div(root, 3);
        const left=div(row, 4), rail=stop(left, 5, 'rail'), right=div(row, 6), page=stop(right, 7, 'page');
        const player=Object.create(Player.prototype); player.root=root; player.view=(id)=>views.get(id);
        player.topModal=()=>null;
        player.op_tord(['tord', [1, 2, 3, 4, 5, 6, 7]]);
        if (player.restacked) throw Error('restacked in tree order');
        rail.focus();
        if (player.overlayTab(false, rail)) throw Error('Tab taken while the DOM is in tree order');
        // The left column raised: the DOM puts it after its sibling.
        row.append(left);
        player.op_tord(['tord', [1, 2, 3, 4, 5, 6, 7]]);
        if (!player.restacked) throw Error('restack not seen');
        start.focus();
        if (!player.overlayTab(false, start) || document.activeElement!==rail) throw Error('Tab after start: '+document.activeElement.id);
        rail.focus();
        if (!player.overlayTab(false, rail) || document.activeElement!==page) throw Error('Tab after rail: '+document.activeElement.id);
        if (!player.overlayTab(true, page) || document.activeElement!==rail) throw Error('Shift+Tab after page: '+document.activeElement.id);
        if (!player.overlayTab(true, rail) || document.activeElement!==start) throw Error('Shift+Tab after rail: '+document.activeElement.id);
        // Out of the page from the last stop: past rail, which the DOM puts after page.
        page.focus();
        if (player.overlayTab(false, page) || !rail.inert) throw Error('Tab from the last stop did not pass rail');
        document.body.dataset.result='passed';
      } catch(e) { document.body.dataset.result='failed: '+e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

test('Tab reaches a sticky cell in its place in the tree, not where its track is (#8566)', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-sticky-tab-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><body>
    <script type="module">
      import { Player } from '${module}';
      try {
        // The rows as the core has them: cells 4 and 7 are headers. The
        // DOM has the cells in the order they were made, and the footer
        // before them; the browser reads it so (no reading-flow).
        for (const [label, dom, cells] of [
          ['top', [8, 5, 4, 6, 7], [[4, 0, 80], [7, 120, 1e9]]],
          ['bottom', [8, 5, 4, 6, 7], [[4, 0, -80], [7, 120, 40]]],
          ['only the headers moved', [5, 6, 4, 8, 7], [[4, 0, 80], [7, 120, 1e9]]],
        ]) {
          const views=new Map();
          const make=(id, parent)=>{ const el=document.createElement('div'); el._id=id; el.id='v'+id; views.set(id, el); parent?.append(el); return el; };
          const root=make(1, document.body), before=make(2, root), list=make(3, root);
          before.tabIndex=0; before.textContent='before';
          list._kind='scroll'; list._content=[300, 200];
          for (const id of dom) { const el=make(id, list); el.tabIndex=0; el.textContent=el.id; el._frame=[0, (id-4)*40, 300, 40]; }
          const player=Object.create(Player.prototype); player.root=root; player.views=views; player.topModal=()=>null;
          player.op_sticky(['sticky', 3, cells]);
          if (list.querySelectorAll('.nsh-track').length!==2) throw Error(label+': no tracks');
          player.op_tord(['tord', [1, 2, 3, 4, 5, 6, 7, 8]]);
          if (!player.restacked) throw Error(label+': restack not seen');
          const order=[2, 4, 5, 6, 7, 8], went=[];
          const tab=(back, from, to)=>{
            views.get(from).focus();
            // Where the DOM's next stop is the right one, the browser moves.
            if (!player.overlayTab(back, views.get(from))) {
              const stops=[...root.querySelectorAll('[tabindex]')];
              stops[stops.indexOf(views.get(from))+(back?-1:1)]?.focus();
            }
            if (document.activeElement!==views.get(to)) went.push((back?'Shift+Tab ':'Tab ')+from+' to '+document.activeElement.id);
          };
          for (let i=1;i<order.length;i++) { tab(false, order[i-1], order[i]); tab(true, order[i], order[i-1]); }
          if (went.length) throw Error(label+': '+went.join(', '));
          // Inserted anew after its siblings (its zIndex changed), a cell
          // is out of its track, which has no place without it.
          if (label==='top') {
            for (const id of [4, 5, 6, 7, 8]) { const el=views.get(id); (el.parentNode===el._track?el._track:el).remove(); }
            for (const id of [4, 5, 6, 7, 8]) list.append(views.get(id)._track ?? views.get(id));
            player.op_tord(['tord', [1, 2, 3, 4, 5, 6, 7, 8]]);
            if (player.restacked) throw Error('restacked in tree order');
            player.op_i(['i', 3, 4, null]);
            player.op_tord(['tord', [1, 2, 3, 4, 5, 6, 7, 8]]);
            if (!player.restacked) throw Error('a cell out of its track: restack not seen');
            tab(false, 2, 4); tab(false, 4, 5); tab(true, 4, 2);
            if (went.length) throw Error('a cell out of its track: '+went.join(', '));
          }
          root.remove();
        }
        document.body.dataset.result='passed';
      } catch(e) { document.body.dataset.result='failed: '+e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

test('a link with an href and focusable={false} is skipped by Tab and Shift+Tab, remains clickable, and returns when re-enabled', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-link-focus-browser-'));
  const profile = join(dir, 'profile');
  const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
  const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
  const pageUrl = pathToFileURL(join(dir, 'index.html')).href;
  await writeFile(join(dir, 'index.html'), `<!doctype html><style>body { margin:0; } #app { width:300px; height:200px; }</style>
  <div id="app"></div>
  <script type="module">
    import { Player } from '${module}';
    const p = new Player(document.querySelector('#app'), { history: false });
    p.size = [300, 200];
    p.wasm = new Proxy({}, { get: () => () => -1 });
    p.call = (f) => f(p.wasm);
    window.heard = [];
    p.event = (id, kind) => window.heard.push([id, kind]);
    p.installInput();
    p.op_c(['c', 2, 'view']);
    p.op_c(['c', 3, 'view']);
    p.op_c(['c', 4, 'view']);
    p.view(2).textContent = 'Before';
    p.view(3).textContent = 'Docs';
    p.view(4).textContent = 'After';
    p.root.append(p.view(2), p.view(3), p.view(4));
    p.op_f(['f', 2, 0, 0, 120, 32]);
    p.op_f(['f', 3, 0, 40, 120, 32]);
    p.op_f(['f', 4, 0, 80, 120, 32]);
    p.op_e(['e', 2, ['onPress']]);
    p.op_e(['e', 3, ['onPress']]);
    p.op_e(['e', 4, ['onPress']]);
    p.op_vp(['vp', 2, {}]);
    p.op_vp(['vp', 3, { role: 'link', href: 'https://example.com/docs' }]);
    p.op_vp(['vp', 4, {}]);
    window.player = p;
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
    const port = await devToolsPort(proc, profile);
    let target;
    for (let i = 0; i < 100 && !target; i++) {
      const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      target = targets.find((t) => t.type === 'page' && t.url === pageUrl);
      if (!target) await new Promise((r) => setTimeout(r, 50));
    }
    assert.ok(target, 'test page target not found');
    ws = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
    let next = 0;
    const waiting = new Map();
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      if (d.id && waiting.has(d.id)) {
        const { resolve, reject } = waiting.get(d.id);
        waiting.delete(d.id);
        if (d.error) reject(Error(d.error.message));
        else resolve(d.result);
      }
    };
    const send = (method, params = {}) => new Promise((resolve, reject) => {
      const id = ++next;
      waiting.set(id, { resolve, reject });
      ws.send(JSON.stringify({ id, method, params }));
    });
    const evaluate = async (expression) => {
      const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
      if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description ?? 'evaluate failed');
      return r.result.value;
    };
    const pressKey = async (key, code, windowsVirtualKeyCode, modifiers = 0) => {
      await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', key, code, windowsVirtualKeyCode, modifiers });
      await send('Input.dispatchKeyEvent', { type: 'keyUp', key, code, windowsVirtualKeyCode, modifiers });
    };
    const activeId = () => evaluate('document.activeElement?._id ?? null');

    await send('Runtime.enable');
    await send('Page.enable');
    await send('Page.bringToFront');
    for (let i = 0; i < 100 && !(await evaluate('window.ready === true')); i++) {
      await new Promise((r) => setTimeout(r, 50));
    }
    assert.deepEqual(
      await evaluate('({ tag: player.view(3).localName, href: player.view(3).getAttribute("href"), tabIndex: player.view(3).tabIndex })'),
      { tag: 'a', href: 'https://example.com/docs', tabIndex: 0 },
    );

    // Baseline: Tab and Shift+Tab visit the link between the two buttons.
    await evaluate('player.view(2).focus()');
    assert.equal(await activeId(), 2);
    await pressKey('Tab', 'Tab', 9);
    assert.equal(await activeId(), 3, 'Tab reaches enabled link');
    await pressKey('Tab', 'Tab', 9);
    assert.equal(await activeId(), 4, 'Tab leaves enabled link');
    await pressKey('Tab', 'Tab', 9, 8);
    assert.equal(await activeId(), 3, 'Shift+Tab reaches enabled link');
    await pressKey('Tab', 'Tab', 9, 8);
    assert.equal(await activeId(), 2, 'Shift+Tab returns to first button');

    // Disabling focus while focused blurs the link and removes it from Tab order.
    await evaluate('player.view(3).focus()');
    assert.equal(await activeId(), 3);
    const disabledState = await evaluate(`(() => {
      player.op_vp(['vp', 3, { role: 'link', href: 'https://example.com/docs', focusable: false }]);
      const el = player.view(3);
      return { attr: el.getAttribute('tabindex'), tabIndex: el.tabIndex, active: document.activeElement?._id ?? null };
    })()`);
    assert.deepEqual(disabledState, { attr: '-1', tabIndex: -1, active: null });

    await evaluate('player.view(2).focus()');
    await pressKey('Tab', 'Tab', 9);
    assert.equal(await activeId(), 4, 'Tab skips focusable={false} link');
    await pressKey('Tab', 'Tab', 9, 8);
    assert.equal(await activeId(), 2, 'Shift+Tab skips focusable={false} link');

    // Mouse click still presses the link without navigating away.
    const box = await evaluate(`(() => {
      window.heard.length = 0;
      const r = player.view(3).getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    })()`);
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: box.x, y: box.y });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: box.x, y: box.y, button: 'left', buttons: 1, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: box.x, y: box.y, button: 'left', buttons: 0, clickCount: 1 });
    assert.deepEqual(await evaluate('window.heard'), [[3, 'onPress']]);
    assert.equal(await evaluate('location.href'), pageUrl);

    // Re-enabling focus restores Tab, Shift+Tab, and Enter activation.
    const reenabled = await evaluate(`(() => {
      player.op_vp(['vp', 3, { role: 'link', href: 'https://example.com/docs' }]);
      return player.view(3).tabIndex;
    })()`);
    assert.equal(reenabled, 0);
    await evaluate('player.view(2).focus()');
    await pressKey('Tab', 'Tab', 9);
    assert.equal(await activeId(), 3, 'Tab reaches re-enabled link');
    await evaluate('window.heard.length = 0');
    await pressKey('Enter', 'Enter', 13);
    assert.deepEqual(await evaluate('window.heard'), [[3, 'onPress']]);
    await pressKey('Tab', 'Tab', 9);
    assert.equal(await activeId(), 4, 'Tab leaves re-enabled link');
    await pressKey('Tab', 'Tab', 9, 8);
    assert.equal(await activeId(), 3, 'Shift+Tab reaches re-enabled link');

    // Screen-reader focus (a11yFocus) stays on a focusable=false link across prop updates.
    const a11yBefore = await evaluate(`(() => {
      player.op_vp(['vp', 3, { role: 'link', href: 'https://example.com/docs', focusable: false }]);
      player.op_cmd([0, 3, 'a11yFocus']);
      return { active: document.activeElement?._id ?? null, tabIndex: player.view(3).tabIndex };
    })()`);
    assert.deepEqual(a11yBefore, { active: 3, tabIndex: -1 });
    const a11yAfter = await evaluate(`(() => {
      player.op_vp(['vp', 3, { role: 'link', href: 'https://example.com/docs', focusable: false, label: 'Docs updated' }]);
      const el = player.view(3);
      return {
        active: document.activeElement?._id ?? null,
        tabIndex: el.tabIndex,
        label: el.getAttribute('aria-label'),
      };
    })()`);
    assert.deepEqual(a11yAfter, { active: 3, tabIndex: -1, label: 'Docs updated' });
    await evaluate('player.view(2).focus()');
    await pressKey('Tab', 'Tab', 9);
    assert.equal(await activeId(), 4, 'Tab still skips focusable={false} link after a11yFocus');
  } finally {
    ws?.close();
    proc.kill();
    await exit;
    await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
});

test('Shift+Tab leaves the page past the scroll views a zIndex put before the first stop', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-restack-exit-browser-'));
  const profile = join(dir, 'profile');
  const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
  const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
  const pageUrl = pathToFileURL(join(dir, 'index.html')).href;
  // `before` is raised: the DOM puts it after the scroll view (one in another) that follows it in the tree.
  await writeFile(join(dir, 'index.html'), `<!doctype html><style>body { margin:0; } #app { width:300px; height:400px; }</style>
  <div id="app"></div>
  <script type="module">
    import { Player } from '${module}';
    const p = new Player(document.querySelector('#app'), { history: false });
    p.size = [300, 400];
    p.wasm = new Proxy({}, { get: () => () => -1 });
    p.call = (f) => f(p.wasm);
    p.event = () => {};
    p.installInput();
    const make = (id, kind, parent, name, y, h) => {
      p.op_c(['c', id, kind]);
      const el = p.view(id);
      p.view(parent).append(el);
      p.op_f(['f', id, 0, y, 300, h]);
      if (name) { el.tabIndex = 0; el.id = name; }
      return el;
    };
    p.root._id = 1; p.views.set(1, p.root);
    for (const [id, parent] of [[3, 1], [5, 3]]) {
      make(id, 'scroll', parent, null, 40, 200);
      p.op_sc(['sc', id, false, true, false, false]);
      p.op_scs(['scs', id, 300, 1000]);
    }
    make(4, 'view', 3, 'outer', 0, 40);
    make(6, 'view', 5, 'inner', 0, 40);
    make(2, 'view', 1, 'before', 0, 40);
    make(7, 'view', 1, 'after', 300, 40);
    // Two that only hold text, which the browser stops at too: one before
    // the first stop in the tree, reached as always, and one after it.
    if (location.hash) for (const id of [8, 9]) {
      const el = make(id, 'scroll', 1, null, 240, 50);
      p.op_sc(['sc', id, false, true, false, false]);
      p.op_scs(['scs', id, 300, 1000]);
      el.id = id === 8 ? 'first' : 'text';
      if (id === 8) p.root.prepend(el);
      else p.view(2).before(el);
    }
    p.op_tord(['tord', location.hash ? [1, 8, 2, 3, 4, 5, 6, 9, 7] : [1, 2, 3, 4, 5, 6, 7]]);
    window.player = p;
    window.ready = p.restacked;
  </script>`);
  const proc = spawn(chromium, [
    '--headless', '--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu',
    '--no-first-run', '--no-default-browser-check', '--window-size=640,480',
    '--remote-debugging-port=0', '--user-data-dir=' + profile, pageUrl,
  ], { stdio: 'ignore' });
  const exit = new Promise((resolve) => proc.once('exit', resolve));
  let ws;
  try {
    const port = await devToolsPort(proc, profile);
    let target;
    for (let i = 0; i < 100 && !target; i++) {
      const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      target = targets.find((t) => t.type === 'page' && t.url === pageUrl);
      if (!target) await new Promise((r) => setTimeout(r, 50));
    }
    assert.ok(target, 'test page target not found');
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
    // The stops the key goes to from `from`, until it leaves the page.
    const walk = async (from, back) => {
      await evaluate(`document.getElementById('${from}').focus()`);
      const stops = [];
      while (stops.length < 8 && stops.at(-1) !== 'body') {
        for (const type of ['rawKeyDown', 'keyUp']) {
          await send('Input.dispatchKeyEvent', { type, key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9, modifiers: back ? 8 : 0 });
        }
        stops.push(await evaluate(`new Promise((done) => setTimeout(() => {
          const el = document.activeElement;
          done(el === document.body ? 'body' : el.id || el.className);
        }))`));
      }
      return stops;
    };
    await send('Page.bringToFront');
    for (let i = 0; i < 100 && !(await evaluate('window.ready === true')); i++) await new Promise((r) => setTimeout(r, 50));
    assert.deepEqual(await walk('after', true), ['inner', 'outer', 'before', 'body']);
    assert.equal(await evaluate('document.querySelectorAll("[inert]").length'), 0, 'what was passed over is back');
    await evaluate('window.ready = false; location.hash = "texts"; location.reload()');
    for (let i = 0; i < 100 && !(await evaluate('location.hash === "#texts" && window.ready === true').catch(() => false)); i++) await new Promise((r) => setTimeout(r, 50));
    assert.deepEqual(await walk('after', true), ['inner', 'outer', 'before', 'first', 'body'], 'past one that only holds text');
    assert.equal(await evaluate('document.querySelectorAll("[inert]").length'), 0, 'it is back too');
  } finally {
    ws?.close();
    proc.kill();
    await exit;
    await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
});

test('Tab and Shift+Tab move out of a view with an active IME proxy', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-ime-tab-browser-'));
  const profile = join(dir, 'profile');
  const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
  const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
  const pageUrl = pathToFileURL(join(dir, 'index.html')).href;
  await writeFile(join(dir, 'index.html'), `<!doctype html><style>body { margin:0; } #app { width:300px; height:400px; }</style>
  <div id="app"></div>
  <script type="module">
    import { Player } from '${module}';
    try {
    const events = [];
    const p = new Player(document.querySelector('#app'), { history: false });
    p.size = [300, 400];
    p.wasm = new Proxy({}, { get: () => () => -1 });
    p.call = (f) => f(p.wasm);
    p.event = (id, name) => events.push([id, name]);
    p.installInput();
    p.root._id = 1; p.views.set(1, p.root);
    const make = (id, parent, name, y, textInput = false) => {
      p.op_c(['c', id, 'view']);
      const el = p.view(id);
      p.view(parent).append(el);
      p.op_f(['f', id, 0, y, 200, 30]);
      el.id = name;
      el._props = { focusable: true };
      p.updateFocusable(el);
      if (textInput) {
        el._events = new Set(['onTextInput', 'onFocus', 'onBlur']);
        p.updateTextInput(el);
      }
      return el;
    };
    const prev = make(2, 1, 'prev', 0);
    const editor = make(3, 1, 'editor', 40, true);
    const next = make(4, 1, 'next', 80);

    // Overlay following editor via tabAfter: overlayTab must unwrap the proxy.
    const overlay = document.createElement('div');
    overlay.id = 'overlay';
    overlay._tabAfter = 3;
    const item = document.createElement('div');
    item.id = 'overlay-item';
    item.tabIndex = 0;
    item.textContent = 'item';
    overlay.append(item);
    p.root.append(overlay);
    p.tabAfters = new Set([overlay]);
    editor.focus();
    const overlayMoved = p.overlayTab(false, document.activeElement) && document.activeElement === item;
    overlay.remove();
    p.tabAfters.clear();

    window.player = p;
    window.events = events;
    window.overlayMoved = overlayMoved;
    window.openModal = () => {
      const modal = document.createElement('div');
      modal._id = 10;
      modal._kind = 'modal';
      p.views.set(10, modal);
      p.root.append(modal);
      make(11, 10, 'm-first', 0);
      make(12, 10, 'm-editor', 40, true);
      make(13, 10, 'm-last', 80);
    };
    window.openSingleStopModal = () => {
      const modal = document.createElement('div');
      modal._id = 20;
      modal._kind = 'modal';
      p.views.set(20, modal);
      p.root.append(modal);
      make(21, 20, 'm-only', 0, true);
    };
    } catch (e) { window.initError = e.stack || String(e); }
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
    const port = await devToolsPort(proc, profile);
    let target;
    for (let i = 0; i < 100 && !target; i++) {
      const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      target = targets.find((t) => t.type === 'page' && t.url === pageUrl);
      if (!target) await new Promise((r) => setTimeout(r, 50));
    }
    assert.ok(target, 'test page target not found');
    ws = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
    let nextId = 0;
    const waiting = new Map();
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      waiting.get(d.id)?.(d);
      waiting.delete(d.id);
    };
    const send = async (method, params = {}) => {
      const id = ++nextId;
      const d = await new Promise((resolve) => { waiting.set(id, resolve); ws.send(JSON.stringify({ id, method, params })); });
      if (d.error) throw Error(d.error.message);
      return d.result;
    };
    const evaluate = async (expression) => {
      const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
      if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description ?? 'evaluate failed');
      return r.result.value;
    };
    const pressTab = async (back) => {
      for (const type of ['rawKeyDown', 'keyUp']) {
        await send('Input.dispatchKeyEvent', { type, key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9, modifiers: back ? 8 : 0 });
      }
      return evaluate(`new Promise((done) => setTimeout(() => {
        const el = document.activeElement;
        done(el?._imeOwner ? el._imeOwner.id + ':proxy' : (el === document.body ? 'body' : el.id || el.className));
      }))`);
    };
    await send('Page.bringToFront');
    for (let i = 0; i < 100 && !(await evaluate('window.ready === true')); i++) await new Promise((r) => setTimeout(r, 50));
    assert.equal(await evaluate('window.initError ?? null'), null, 'page init failed');
    assert.equal(await evaluate('window.overlayMoved'), true, 'overlayTab follows tabAfter from IME proxy');

    // Plain page: Shift+Tab leaves the editor instead of bouncing back to its proxy.
    await evaluate('window.events.length = 0; document.getElementById("editor").focus()');
    assert.equal(await evaluate('document.activeElement?._imeOwner?.id'), 'editor');
    assert.equal(await pressTab(true), 'prev', 'Shift+Tab leaves onTextInput view');
    assert.deepEqual(await evaluate('window.events'), [[3, 'onFocus'], [3, 'onBlur'], [2, 'onFocus']], 'clean focus/blur sequence on Shift+Tab');
    assert.equal(await pressTab(false), 'editor:proxy', 'Tab enters onTextInput view');
    assert.equal(await pressTab(false), 'next', 'Tab leaves onTextInput view');

    // Modal: Tab advances to the next stop instead of wrapping back to first, and Shift+Tab moves back.
    await evaluate('window.openModal(); document.getElementById("m-editor").focus()');
    assert.equal(await evaluate('document.activeElement?._imeOwner?.id'), 'm-editor');
    assert.equal(await pressTab(false), 'm-last', 'Tab from modal IME proxy advances to next stop');
    assert.equal(await pressTab(false), 'm-first', 'Tab from modal last wraps to first');
    assert.equal(await pressTab(false), 'm-editor:proxy', 'Tab enters modal IME proxy');
    assert.equal(await pressTab(true), 'm-first', 'Shift+Tab from modal IME proxy moves to previous stop');
    assert.equal(await pressTab(true), 'm-last', 'Shift+Tab from modal first wraps to last');

    // Single-stop modal: wrapping to the same IME owner keeps the proxy focused without blurring.
    await evaluate('window.openSingleStopModal(); document.getElementById("m-only").focus(); window.events.length = 0');
    assert.equal(await pressTab(false), 'm-only:proxy', 'Tab in single-stop modal stays on IME proxy');
    assert.equal(await pressTab(true), 'm-only:proxy', 'Shift+Tab in single-stop modal stays on IME proxy');
    assert.deepEqual(await evaluate('window.events'), [], 'no spurious blur/focus bounce in single-stop modal');
  } finally {
    ws?.close();
    proc.kill();
    await exit;
    await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
});
