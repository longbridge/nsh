import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';

let chromium;
try { execFileSync('chromium', ['--version'], { stdio: 'ignore' }); chromium = 'chromium'; } catch {}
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
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true }); }
});
