// The pictures shaders sample (`sample_content`, `sample_backdrop`), painted by the player in a browser over real
// layout and transforms.
//
// Run: node --test crates/nsh-platform-web/web/shader-picture-browser.test.mjs
// Skipped without a Chromium (`CHROME` names one).
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';

const chromium = [process.env.CHROME, 'chromium', 'chromium-browser', 'google-chrome',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'].filter(Boolean).find((name) => {
  try { execFileSync(name, ['--version'], { stdio: 'ignore' }); return true; } catch { return false; }
});

/** Runs `body` (it returns a JSON value) in a page with a player whose `root` is 400 points square, at the window's top left. */
async function inPage(body) {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-shader-picture-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player, measureDrawnText };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><style>
      body { margin: 0; } #root, #root * { box-sizing: border-box; }
      #root, #root div { position: absolute; } .nsh-run { position: absolute; white-space: pre; }
    </style><div id="root" style="left:0;top:0;width:400px;height:400px"></div>
    <script type="module">
      import { Player, measureDrawnText } from '${module}';
      const root = document.querySelector('#root');
      const player = Object.create(Player.prototype);
      Object.assign(player, { root, shaderViews: new Set(), metricsCache: new Map(), shaderDraws: () => true });
      /** A view in \`parent\`: its frame, more CSS and what it holds. */
      const add = (parent, [x, y, w, h], css = '', html = '') => {
        const el = document.createElement('div');
        el.style.cssText = 'left:' + x + 'px;top:' + y + 'px;width:' + w + 'px;height:' + h + 'px;' + css;
        el.innerHTML = html;
        el._frame = [x, y, w, h];
        parent.append(el);
        return el;
      };
      /** Makes \`el\` a shader's view that reads \`input\` (0 its children, 1 what is behind it). */
      const shader = (el, input) => {
        el._shaderVisible = true;
        el._shader = { layer: { role: input ? 0 : 1, overflow: 0 }, stale: input ? 2 : 1, reads: input ? 2 : 1, pictures: [], fresh: [] };
        player.shaderViews.add(el);
        return el;
      };
      const picture = (el, input) => {
        shader(el, input);
        player.paintInputs(el);
        return el._shader.pictures[input];
      };
      const data = (c) => c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
      /** The largest difference of a channel between two pictures. */
      const differ = (a, b) => {
        const p = data(a), q = data(b);
        if (p.length !== q.length) return 'sizes';
        let most = 0;
        for (let i = 0; i < p.length; i++) most = Math.max(most, Math.abs(p[i] - q[i]));
        return most;
      };
      const pixel = (c, x, y) => {
        const k = devicePixelRatio;
        return Array.from(c.getContext('2d').getImageData(Math.floor(x * k), Math.floor(y * k), 1, 1).data).join();
      };
      /** \`[left, top, right, bottom]\` in points of what a picture shows. */
      const ink = (c) => {
        const p = data(c);
        let l = Infinity, t = Infinity, r = 0, b = 0;
        for (let y = 0; y < c.height; y++) for (let x = 0; x < c.width; x++) {
          if (p[(y * c.width + x) * 4 + 3] < 64) continue;
          l = Math.min(l, x); r = Math.max(r, x + 1); t = Math.min(t, y); b = Math.max(b, y + 1);
        }
        return [l, t, r, b].map((v) => v / devicePixelRatio);
      };
      try {
        const got = await (async () => { ${body} })();
        document.body.dataset.result = encodeURIComponent(JSON.stringify(got));
      } catch (e) { document.body.dataset.result = encodeURIComponent(JSON.stringify('failed: ' + e.stack)); }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage', '--window-size=800,600',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=2000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 4 * 1024 * 1024 });
    const got = JSON.parse(decodeURIComponent(html.match(/data-result="([^"]*)"/)?.[1] ?? '%22no result%22'));
    assert.ok(typeof got !== 'string', got);
    return got;
  } finally { await rm(dir, { recursive: true, force: true }); }
}

test("a shader's content is the same picture whatever transforms are above it", { skip: !chromium }, async () => {
  const got = await inPage(`
    const content = '<div style="left:10.5px;top:20px;width:40px;height:30px;background:rgb(255,0,0);border-radius:6px"></div>'
      + '<div style="left:60px;top:10px;width:50px;height:60px;overflow:hidden;border:3px solid rgb(0,0,255)">'
      + '<div style="left:4px;top:30px;width:80px;height:80px;background:rgb(0,128,0)"></div></div>'
      + '<span class="nsh-run" style="left:10px;top:70px;font:20px Arial;color:#000">Hello</span>';
    const under = (css, self = '') => picture(add(add(root, [50, 50, 200, 200], css), [20, 30, 120, 100], self, content), 0);
    const plain = under('');
    // A scroll view between them, scrolled.
    const outer = add(root, [0, 0, 300, 300], 'transform:rotate(15deg);overflow:auto');
    add(outer, [0, 0, 10, 900]);
    outer.scrollTop = 40;
    const scrolled = picture(add(outer, [20, 80, 120, 100], '', content), 0);
    // An animation of the browser's changes no attribute.
    const moved = add(root, [50, 50, 200, 200]);
    const view = add(moved, [20, 30, 120, 100], '', content);
    picture(view, 0);
    moved.animate([{ transform: 'rotate(40deg)' }, { transform: 'rotate(40deg)' }], 100000);
    return {
      ink: ink(plain),
      rotated: differ(plain, under('transform:rotate(30deg)')),
      flipped: differ(plain, under('transform:rotate(180deg)')),
      scaled: differ(plain, under('scale:0.5')),
      tilted: differ(plain, under('transform:perspective(300px) rotateY(35deg) rotateX(20deg)')),
      itself: differ(plain, under('', 'rotate:30deg')),
      scrolled: differ(plain, scrolled),
      animated: differ(plain, picture(view, 0)),
    };
  `);
  const { ink, ...differences } = got;
  assert.deepEqual([ink[0], ink[1], ink[2]].map(Math.round), [10, 10, 110]);
  // Edges at a part of a pixel may round to another level.
  for (const [name, most] of Object.entries(differences)) assert.ok(most <= 2, `${name}: ${most}`);
});

test("a picture draws the transforms of the views in it", { skip: !chromium }, async () => {
  const got = await inPage(`
    const host = add(root, [50, 50, 200, 200]);
    // Upright: 60 by 20 at 20, 40; turned a quarter: 20 by 60 around the same center.
    const bar = add(host, [20, 40, 60, 20], 'background:rgb(255,0,0);transform:rotate(90deg)');
    // Its left end, turned to the top.
    add(bar, [0, 0, 10, 20], 'background:rgb(0,0,255)');
    const half = add(host, [100, 100, 80, 80], 'background:rgb(0,128,0);transform-origin:0 0;scale:0.5;translate:10px 0');
    add(half, [40, 40, 40, 40], 'background:rgb(255,255,0)');
    // The back of a card.
    add(host, [0, 150, 40, 40], 'background:rgb(255,0,255);backface-visibility:hidden;transform:rotateY(180deg)');
    const c = picture(host, 0);
    return [[50, 75], [50, 25], [25, 50], [115, 105], [135, 125], [160, 150], [20, 170]].map(([x, y]) => pixel(c, x, y));
  `);
  assert.deepEqual(got, ['255,0,0,255', '0,0,255,255', '0,0,0,0', '0,128,0,255', '255,255,0,255', '0,0,0,0', '0,0,0,0']);
});

test("a backdrop is what is behind its view, under a transform too", { skip: !chromium }, async () => {
  const got = await inPage(`
    add(root, [100, 100, 50, 50], 'background:rgb(255,0,0)');
    add(root, [150, 100, 50, 50], 'background:rgb(0,0,255)');
    const at = (c, ...points) => points.map(([x, y]) => pixel(c, x, y));
    const plain = add(root, [100, 100, 100, 50]);
    const upright = at(picture(plain, 1), [25, 25], [75, 25]);
    plain.remove();
    // 200 by 100 in a parent at half size: over the same two squares.
    const scaled = add(add(root, [100, 100, 200, 100], 'transform-origin:0 0;transform:scale(0.5)'), [0, 0, 200, 100]);
    const half = at(picture(scaled, 1), [50, 50], [150, 50], [90, 50]);
    scaled.parentElement.remove();
    // Turned half around its center, its left is on the blue one.
    const turned = add(root, [100, 100, 100, 50], 'transform:rotate(180deg)');
    const around = at(picture(turned, 1), [25, 25], [75, 25]);
    turned.remove();
    // The whole surface scaled, as in a scaled page.
    root.style.transform = 'scale(0.5)';
    const whole = at(picture(add(root, [100, 100, 100, 50]), 1), [25, 25], [75, 25]);
    return { upright, half, around, whole };
  `);
  const [red, blue] = ['255,0,0,255', '0,0,255,255'];
  assert.deepEqual(got, { upright: [red, blue], half: [red, blue, red], around: [blue, red], whole: [red, blue] });
});

test("backdrops share a painting as their content scrolls, those under a transform paint their own", { skip: !chromium }, async () => {
  const got = await inPage(`
    const list = add(root, [0, 0, 400, 400], 'overflow:auto');
    for (let i = 0; i < 20; i++) add(list, [0, i * 50, 400, 50], 'background:rgb(' + i * 10 + ',0,0)');
    const views = [add(root, [10, 100, 40, 40]), add(root, [60, 100, 40, 40]), add(root, [110, 100, 40, 40], 'transform:rotate(180deg)')];
    const seen = [];
    let paints = 0;
    const paintHost = player.paintHost;
    player.paintHost = function (...args) { paints++; return paintHost.apply(this, args); };
    for (const top of [0, 100, 230]) {
      list.scrollTop = top;
      for (const el of views) shader(el, 1);
      paints = 0;
      player.shareBackdrops();
      const shared = views.map((el) => !(el._shader.stale & 2));
      for (const el of views) if (el._shader.stale) player.paintInputs(el);
      seen.push([shared, paints, ...views.map((el) => pixel(el._shader.pictures[1], 20, 35))]);
    }
    return seen;
  `);
  const row = (i) => `${i * 10},0,0,255`;
  assert.deepEqual(got, [
    [[true, true, false], 2, row(2), row(2), row(2)],
    [[true, true, false], 2, row(4), row(4), row(4)],
    [[true, true, false], 2, row(7), row(7), row(6)],
  ]);
});

test("a picture draws text in the DOM's font, letter spacing and figures", { skip: !chromium }, async () => {
  const got = await inPage(`
    const run = (text, css) => {
      const host = add(root, [0, 0, 380, 80], '', '<span class="nsh-run" style="left:10px;top:10px;font:40px Arial;color:#000;' + css + '"></span>');
      host.firstChild.textContent = text;
      const c = picture(host, 0);
      const width = host.firstChild.getBoundingClientRect().width;
      host.remove();
      return { ink: ink(c), width };
    };
    // Arial's figures are tabular already: a font whose are not stands in where the machine has one.
    const own = ['-apple-system', 'Segoe UI', 'Roboto', 'Inter'].find((f) => measureDrawnText('40px ' + f, 'normal', '1') !== measureDrawnText('40px ' + f, 'tabular-nums', '1'));
    const font = own ? 'font-family:' + own + ';' : '';
    return {
      figures: Boolean(own),
      plain: run('H88', font), tabular: run('H88', font + 'font-variant-numeric:tabular-nums'),
      ones: run('1111', font + 'font-variant-numeric:tabular-nums'),
      feature: run('1111', font + 'font-feature-settings:"tnum" 1'),
      tight: run('HHHH', ''), spaced: run('HHHH', 'letter-spacing:10px'),
      both: run('H1H1H', font + 'letter-spacing:10px;font-variant-numeric:tabular-nums'),
      bold: run('HHHH', 'font-weight:700;font-variant-numeric:tabular-nums'), heavy: run('HHHH', 'font-weight:700'),
    };
  `);
  const near = (a, b, by, name) => assert.ok(Math.abs(a - b) <= by, `${name}: ${a}, ${b}`);
  const inked = ({ ink }) => ink[2] - ink[0];
  // The same height and place as without a numeric variant, which leaves the browser's `font` empty.
  near(got.tabular.ink[1], got.plain.ink[1], 1, 'top');
  near(got.tabular.ink[3], got.plain.ink[3], 1, 'bottom');
  assert.deepEqual(got.bold.ink, got.heavy.ink);
  // The run fills its box, but for the sides of its first and last glyphs.
  for (const name of ['tabular', 'ones', 'feature']) near(inked(got[name]), got[name].width, 16, name);
  near(inked(got.spaced), inked(got.tight) + 30, 1, 'letter spacing');
  near(inked(got.both), got.both.width - 10, 10, 'both');
});

test('a picture is taken after the shaders in it drew their frame, once', { skip: !chromium }, async () => {
  const got = await inPage(`
    const outer = add(root, [0, 0, 100, 100]);
    const inner = add(outer, [0, 0, 100, 100]);
    inner._shaderCanvas = document.createElement('canvas');
    inner._shaderCanvas.width = inner._shaderCanvas.height = 100;
    inner._shaderCanvas._shaderOutput = true;
    inner.append(inner._shaderCanvas);
    let color = 'rgb(255,0,0)';
    const drawn = [];
    player.renderShader = (el) => {
      drawn.push(el === outer ? 'outer ' + pixel(outer._shader.pictures[0], 50, 50) : 'inner');
      if (el === inner) {
        const g = inner._shaderCanvas.getContext('2d');
        g.fillStyle = color;
        g.fillRect(0, 0, 100, 100);
      }
      return true;
    };
    player.fitSharedCanvas = () => {};
    let pictures = 0;
    const paintHost = player.paintHost;
    player.paintHost = function (...args) { pictures++; return paintHost.apply(this, args); };
    // Mounted first, as a parent is.
    shader(outer, 0);
    shader(inner, 0);
    for (const c of ['rgb(255,0,0)', 'rgb(0,128,0)']) {
      color = c;
      inner._shader.stale = 0;
      inner._shader.dirty = true;
      outer._shader.stale = 1;
      player.shaderFrame(0);
    }
    return { drawn, pictures };
  `);
  assert.deepEqual(got, { drawn: ['inner', 'outer 255,0,0,255', 'inner', 'outer 0,128,0,255'], pictures: 2 });
});
