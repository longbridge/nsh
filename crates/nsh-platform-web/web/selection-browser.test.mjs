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

// A text as the mounter draws it: an element of absolutely placed runs, one
// per line, each line's break (`_after`) after its last run. A browser
// hit-tests a point beside the runs to the element, before every run: a
// mouse drag past the end of a line selected back to the text's start, and a
// triple click selected one line (each run is a block of its own).
test('a drag beside a text\'s lines and a triple click select as on a page', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player, textCaretAt, paragraphRuns };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8"><style>
      body { margin:0; font:16px/20px sans-serif; }
      #root, #text { position:absolute; left:0; top:0; width:400px; height:200px; }
      .nsh-run { position:absolute; white-space:pre; user-select:text; }
      .nsh-rtl { direction:rtl; unicode-bidi:bidi-override; }
      #mixed { position:absolute; left:0; top:300px; width:400px; height:30px; }
    </style><div id="root"><div id="text" class="nsh-selectable"></div><div id="mixed" class="nsh-selectable"></div></div>
    <script type="module">
      import { Player, textCaretAt, paragraphRuns } from '${module}';
      try {
        const text = document.querySelector('#text');
        // Two paragraphs: the first wrapped onto two lines, the second one short line.
        const lines = [['Three jobs. Claude takes the', ' '], ['pricing page.', '\\n'], ['Done.', undefined]];
        const runs = lines.map(([s, after], i) => {
          const run = document.createElement('span');
          run.className = 'nsh-run';
          run.style.cssText = 'left:0;top:' + i * 30 + 'px';
          run.textContent = s;
          if (after) run._after = after;
          text.append(run);
          if (after) text.append(after);
          return run;
        });
        const box = (i) => runs[i].getBoundingClientRect();
        const mid = (i) => (box(i).top + box(i).bottom) / 2;
        const same = (got, node, offset, what) => {
          if (!got || got[0] !== node || got[1] !== offset) throw Error(what + ': ' + (got ? got[0].data + '@' + got[1] : got));
        };
        // The browser's own hit beside a line misses that line's end: older
        // Chromium answers the text's element before every run, newer ones the
        // end of another line's run.
        const hit = document.caretPositionFromPoint(box(1).right + 50, mid(1));
        if (hit.offsetNode === runs[1].firstChild && hit.offset === 'pricing page.'.length) throw Error('the browser hit line 2 itself');
        const first = (i) => runs[i].firstChild;
        // Past a line's end: its end; left of it: its start.
        same(textCaretAt(text, box(1).right + 50, mid(1)), first(1), 'pricing page.'.length, 'past the end of line 2');
        same(textCaretAt(text, box(2).right + 200, mid(2)), first(2), 'Done.'.length, 'past the end of the last line');
        same(textCaretAt(text, box(0).left - 5, mid(0)), first(0), 0, 'left of line 1');
        // Below every line: the last line; between two lines: the upper one's.
        same(textCaretAt(text, 399, 190), first(2), 'Done.'.length, 'below the last line');
        same(textCaretAt(text, 399, (box(0).bottom + box(1).top) / 2), first(0), 'Three jobs. Claude takes the'.length, 'between lines 1 and 2');
        // Over a line, in the gap above its glyphs: the character there.
        const at = textCaretAt(text, box(0).left + 1, box(0).top - 2);
        if (!at || at[0] !== first(0) || at[1] > 1) throw Error('over line 1: ' + (at && at[1]));
        // Two touching lines (line 1's bottom === line 2's top): on the
        // shared edge, [top, bottom) belongs to line 2, not line 1.
        const touching = document.createElement('div');
        touching.className = 'nsh-selectable';
        touching.style.cssText = 'position:absolute;left:0;top:350px;width:400px;height:52px;';
        const t1 = document.createElement('span');
        t1.className = 'nsh-run';
        t1.style.cssText = 'left:0;top:0;line-height:26px';
        t1.textContent = 'First long touching line of text here';
        const t2 = document.createElement('span');
        t2.className = 'nsh-run';
        t2.style.cssText = 'left:0;top:26px;line-height:26px';
        t2.textContent = 'Short tail';
        touching.append(t1, t2);
        document.querySelector('#root').append(touching);
        const tb1 = t1.getBoundingClientRect();
        const tb2 = t2.getBoundingClientRect();
        same(textCaretAt(touching, tb2.right + 80, tb1.bottom), t2.firstChild, 'Short tail'.length, 'shared edge of touching lines');
        same(textCaretAt(touching, tb2.right + 80, tb2.top + 1), t2.firstChild, 'Short tail'.length, 'just below shared edge');
        touching.remove();
        // A left-to-right line that starts with a right-to-left run (whose own
        // direction is not the line's): past its right edge is still its end,
        // left of it its start.
        const mixed = document.querySelector('#mixed');
        let left = 20;
        const mixedRuns = ['\u05d0\u05d1 ', 'abc'].map((s, i) => {
          const run = document.createElement('span');
          run.className = i ? 'nsh-run' : 'nsh-run nsh-rtl';
          run.style.cssText = 'top:0;left:' + left + 'px';
          run.textContent = s;
          mixed.append(run);
          left += run.getBoundingClientRect().width;
          return run;
        });
        const row = mixedRuns[1].getBoundingClientRect();
        const rowMiddle = (row.top + row.bottom) / 2;
        same(textCaretAt(mixed, row.right + 50, rowMiddle), mixedRuns[1].firstChild, 3, 'past the end of a mixed line');
        same(textCaretAt(mixed, 5, rowMiddle), mixedRuns[0].firstChild, 0, 'left of a mixed line');
        // A paragraph runs from the run after a hard break to the next hard break.
        const pair = (a, b, what) => {
          const [from, to] = paragraphRuns(runs[a]);
          if (from !== runs[a < 2 ? 0 : 2] || to !== runs[b]) throw Error(what);
        };
        pair(0, 1, 'paragraph of line 1');
        pair(1, 1, 'paragraph of line 2');
        pair(2, 2, 'paragraph of line 3');

        const player = Object.create(Player.prototype);
        player.root = document.querySelector('#root');
        // Copied as a copy gives it (selectedText): each line's break after it.
        const sel = getSelection();
        // A drag from "Claude" to past the end of the last line, as the
        // browser leaves it (its end at the text's start): mended to "Done.".
        const claude = 'Three jobs. '.length;
        sel.setBaseAndExtent(first(0), claude, first(0), 0);
        player.textDrag = { from: [box(0).left + 1, mid(0)], to: [box(2).right + 200, mid(2)] };
        if (!player.mendTextSelection()) throw Error('the drag past the end was not mended');
        if (player.selectedText() !== 'Claude takes the pricing page.\\nDone.') throw Error('the drag copies ' + JSON.stringify(player.selectedText()));
        // Mended already: the selectionchange that made sets nothing again (no loop).
        if (player.mendTextSelection()) throw Error('a mended selection was set again');
        // The same drag ending on a line keeps what the browser selected.
        sel.setBaseAndExtent(first(0), claude, first(1), 7);
        player.textDrag = { from: [box(0).left + 1, mid(0)], to: [box(1).left + 40, mid(1)] };
        player.mendTextSelection();
        if (player.selectedText() !== 'Claude takes the pricing') throw Error('a drag on a line copies ' + JSON.stringify(player.selectedText()));
        // A triple click on the wrapped paragraph's second line: the whole paragraph.
        if (!player.selectParagraph(first(1).parentElement)) throw Error('no paragraph selected');
        if (player.selectedText() !== 'Three jobs. Claude takes the pricing page.') throw Error('the triple click copies ' + JSON.stringify(player.selectedText()));
        document.body.dataset.result = 'passed';
      } catch (e) { document.body.dataset.result = 'failed: ' + e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

// A list recycles its cells, so in the DOM they stay where they were made,
// not in their rows' order, and the browser's selection and the copy of it
// follow the DOM: a drag over the rows of a list in a selectable view
// selected them out of order. They are put in order as a selection starts.
test('a list\'s recycled cells in a selectable view are selected and copied in their rows\' order', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player, KEYFRAMES };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8"><style>body { margin:0; font:16px/20px sans-serif; }</style>
    <script type="module">
      import { Player, KEYFRAMES } from '${module}';
      try {
        const style = document.createElement('style'); style.textContent = KEYFRAMES; document.head.append(style);
        const check = (ok, message) => { if (!ok) throw Error(message); };
        const view = (id, kind, className) => {
          const el = document.createElement('div');
          el.className = className; el._id = id; el._kind = kind; el._events = new Set();
          return el;
        };
        const selectable = { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', selectableView: true };
        // A selectable view around a scroll view of its own (or that scroll
        // view itself, \`own\`), or around a list in its parent's viewport:
        // a plain view whose props say its cells are read in screen order.
        const mount = ({ horizontal = false, page = false, own = false } = {}) => {
          const root = document.createElement('div');
          root.className = 'nsh-root';
          root.style.cssText = 'position:absolute;left:0;top:0;width:300px;height:200px;';
          const around = view(100, 'view', 'nsh-v');
          around.style.cssText = 'left:0;top:0;width:300px;height:200px;';
          const list = view(1, page ? 'view' : 'scroll', page ? 'nsh-v' : 'nsh-v nsh-scroll');
          list.style.cssText = 'left:0;top:0;width:300px;height:200px;';
          list._horizontal = horizontal;
          list._content = horizontal ? [2000, 200] : [300, 2000];
          around.append(list); root.append(around); document.body.append(root);
          const player = Object.create(Player.prototype);
          player.root = root;
          player.views = new Map([[1, list], [100, around]]); player.changedStacks = new Set(); player.removals = [];
          player.appearing = []; player.disappearing = [];
          player.apply([['vp', own ? 1 : 100, selectable]]);
          if (page) player.apply([['vp', 1, { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', screenOrder: 'vertical' }]]);
          // A cell as a text is drawn: its run in it.
          const cell = (id, text) => {
            const el = view(id, 'view', 'nsh-v nsh-selectable');
            const run = document.createElement('span');
            run.className = 'nsh-run'; run.textContent = text;
            el.append(run);
            player.views.set(id, el);
            return el;
          };
          const dom = () => [...list.children].filter((c) => c._id !== undefined || c._list).map((c) => (c._list ? c.firstElementChild : c)._id).join();
          return { root, list, area: own ? list : around, player, cell, dom, text: (id) => player.views.get(id).querySelector('.nsh-run').firstChild };
        };
        const copied = (player, target) => {
          let out = null;
          player.copyText({ target, preventDefault() {}, clipboardData: { setData: (type, s) => { out = s; } } });
          return out;
        };

        for (const mode of ['vertical', 'horizontal', 'page', 'own']) {
          const horizontal = mode === 'horizontal', page = mode === 'page';
          const { root, list, area, player, cell, dom, text } = mount({ horizontal, page, own: mode === 'own' });
          const frame = (row) => horizontal ? [row * 40, 0, 40, 200] : [0, row * 40, 300, 40];
          // Cells made for rows 0 to 3; rows 0 and 1 scrolled away and their
          // cells bound to rows 4 and 5; row 3's cell sticks.
          const rows = [[2, 4], [4, 5], [6, 2], [8, 3]];
          for (const [id, row] of rows) cell(id, 'row ' + row);
          player.apply(rows.flatMap(([id, row]) => [['i', 1, id, null], ['f', id, ...frame(row)]]));
          if (!page) player.apply([['sticky', 1, [[8, 120, 400]]]]);
          player.apply([['f', 4, ...frame(5)]]);
          // A scroll moves nothing: the cells are where they were made.
          check(dom() === '2,4,6,8', mode + ': dom order as the list scrolls: ' + dom());
          player.orderSelecting(area);
          check(dom() === '6,8,2,4', mode + ': dom order: ' + dom());
          check(page || list.querySelector('.nsh-track'), mode + ': no track');
          // A drag from row 2 to row 5, as the browser leaves it.
          const sel = getSelection();
          sel.setBaseAndExtent(text(6), 0, text(4), 'row 5'.length);
          const want = horizontal ? 'row 2\\trow 3\\trow 4\\trow 5' : 'row 2\\nrow 3\\nrow 4\\nrow 5';
          check(player.selectedText() === want, mode + ': selected ' + JSON.stringify(player.selectedText()));
          check(copied(player, list) === want, mode + ': copied ' + JSON.stringify(copied(player, list)));
          // A cell bound to another row while the selection reaches into
          // the list stays: a move would cut the selection's range.
          player.apply([['f', 6, ...frame(6)]]);
          player.orderSelecting(area);
          check(dom() === '6,8,2,4', mode + ': dom order under a selection: ' + dom());
          check(player.selectedText() === want, mode + ': selected after rebinding ' + JSON.stringify(player.selectedText()));
          // A selection starting in its place does not hold them.
          player.orderSelecting(area, true);
          check(dom() === '8,2,4,6', mode + ': dom order under a selection replaced: ' + dom());
          // A caret holds its cell only for a press that extends from it.
          sel.collapse(text(8), 1);
          player.apply([['f', 8, ...frame(7)]]);
          player.orderSelecting(area, false, { shiftKey: true, target: text(2) });
          check(dom() === '8,2,4,6' && sel.anchorNode === text(8) && sel.anchorOffset === 1, mode + ': a caret extended from moved: ' + dom());
          player.orderSelecting(area);
          check(dom() === '2,4,6,8', mode + ': dom order under a caret: ' + dom());
          sel.removeAllRanges();
          root.remove();
        }

        // Only the cells a scroll recycled move, whichever way it went:
        // the cells around them keep their places (and what a move costs).
        for (const back of [false, true]) {
          const { root, list, area, player, cell, dom } = mount();
          const ids = [2, 4, 6, 8, 10, 12];
          for (const id of ids) cell(id, 'row');
          player.apply(ids.flatMap((id, n) => [['i', 1, id, null], ['f', id, 0, (n + 2) * 40, 300, 40]]));
          const moved = [];
          for (const how of ['insertBefore', 'moveBefore']) {
            if (typeof list[how] !== 'function') continue;
            list[how] = function (child, ref) { moved.push(child._id); return Element.prototype[how].call(this, child, ref); };
          }
          // Rows 2 to 7 shown: scrolling on binds row 2's cell to row 8,
          // scrolling back row 7's cell to row 1.
          player.apply([back ? ['f', 12, 0, 1 * 40, 300, 40] : ['f', 2, 0, 8 * 40, 300, 40]]);
          player.orderSelecting(area);
          check(dom() === (back ? '12,2,4,6,8,10' : '4,6,8,10,12,2'), 'one cell recycled: dom order: ' + dom());
          check(moved.join() === (back ? '12' : '2'), 'one cell recycled' + (back ? ' scrolling back' : '') + ': moved ' + moved.join());
          root.remove();
        }

        // The cell pressed never moves, though it is the one out of place
        // (Firefox starts the selection at the content's start when it
        // does): the cells in order go around it.
        {
          const { root, list, area, player, cell, dom, text } = mount();
          const ids = [2, 4, 6, 8];
          for (const id of ids) cell(id, 'row');
          player.apply(ids.flatMap((id, n) => [['i', 1, id, null], ['f', id, 0, n * 40, 300, 40]]));
          const moved = [];
          for (const how of ['insertBefore', 'moveBefore']) {
            if (typeof list[how] !== 'function') continue;
            list[how] = function (child, ref) { moved.push(child._id); return Element.prototype[how].call(this, child, ref); };
          }
          // Row 0's cell bound to row 4: alone out of place.
          player.apply([['f', 2, 0, 4 * 40, 300, 40]]);
          player.orderSelecting(area, true, { shiftKey: false, target: text(2) });
          check(dom() === '4,6,8,2', 'a pressed cell: dom order: ' + dom());
          check(moved.join() === '8,6,4', 'a pressed cell: moved ' + moved.join());
          // A cell before it in the DOM whose row comes after its own
          // goes after it: rows 5, 2 (pressed), 6.
          moved.length = 0;
          player.apply([['f', 4, 0, 5 * 40, 300, 40], ['f', 6, 0, 2 * 40, 300, 40], ['f', 8, 0, 6 * 40, 300, 40], ['f', 2, 0, 7 * 40, 300, 40]]);
          player.orderSelecting(area, true, { shiftKey: false, target: text(6) });
          check(dom() === '6,4,8,2', 'a pressed cell before its row: dom order: ' + dom());
          check(moved.join() === '4', 'a pressed cell before its row: moved ' + moved.join());
          root.remove();
        }

        // A scroll view's content that overlaps paints in the DOM's order:
        // a view drawn over the texts before it stays after them.
        {
          const { root, area, player, cell, dom } = mount();
          cell(2, 'first paragraph'); cell(4, 'second paragraph'); cell(6, '');
          player.apply([['i', 1, 2, null], ['f', 2, 0, 8, 300, 40], ['i', 1, 4, null], ['f', 4, 0, 48, 300, 40],
            ['i', 1, 6, null], ['f', 6, 0, 0, 300, 30]]);
          player.orderSelecting(area);
          check(dom() === '2,4,6', 'overlapping content: dom order: ' + dom());
          const over = document.elementFromPoint(150, 20);
          check(over === player.views.get(6), 'overlapping content: the view over the text is under it');
          root.remove();
        }

        // A field in a cell keeps the focus as the cells are put in order,
        // where the browser moves a view whole (moveBefore) and where it
        // does not: the cells around the field's move then.
        for (const whole of [true, false]) {
          const { root, list, area, player, cell, dom } = mount();
          if (!whole) list.moveBefore = undefined;
          else if (typeof list.moveBefore !== 'function') { root.remove(); continue; }
          // Cells made for rows 0 to 3, the field in row 0's; rows 0 and 1
          // scrolled away and their cells bound to rows 4 and 5.
          const rows = [[2, 4], [4, 5], [6, 2], [8, 3]];
          for (const [id, row] of rows) cell(id, 'row ' + row);
          const field = document.createElement('input');
          player.views.get(2).append(field);
          player.apply([2, 4, 6, 8].flatMap((id, row) => [['i', 1, id, null], ['f', id, 0, row * 40, 300, 40]]));
          field.focus();
          check(document.activeElement === field, 'the field took no focus');
          let blurred = false;
          field.addEventListener('blur', () => { blurred = true; });
          player.apply(rows.slice(0, 2).map(([id, row]) => ['f', id, 0, row * 40, 300, 40]));
          player.orderSelecting(area);
          check(dom() === '6,8,2,4', 'a focused field (' + (whole ? 'moveBefore' : 'insertBefore') + '): dom order: ' + dom());
          check(document.activeElement === field && !blurred, 'a focused field (' + (whole ? 'moveBefore' : 'insertBefore') + '): it lost the focus');
          root.remove();
        }
        // Where the browser moves no view whole, a press on one cell with
        // the focus in another leaves the list: the cells would move around
        // the focused one, the pressed one among them.
        {
          const { root, list, area, player, cell, dom, text } = mount();
          list.moveBefore = undefined;
          const rows = [[2, 4], [4, 5], [6, 2], [8, 3]];
          for (const [id, row] of rows) cell(id, 'row ' + row);
          const field = document.createElement('input');
          player.views.get(2).append(field);
          player.apply([2, 4, 6, 8].flatMap((id, row) => [['i', 1, id, null], ['f', id, 0, row * 40, 300, 40]]));
          field.focus();
          player.apply(rows.slice(0, 2).map(([id, row]) => ['f', id, 0, row * 40, 300, 40]));
          player.orderSelecting(area, true, { shiftKey: false, target: text(6) });
          check(dom() === '2,4,6,8' && document.activeElement === field, 'a press beside a focused field: dom order: ' + dom());
          // On the focused cell itself they go around it.
          player.orderSelecting(area, true, { shiftKey: false, target: text(2) });
          check(dom() === '6,8,2,4' && document.activeElement === field, 'a press on the cell with the focus: dom order: ' + dom());
          root.remove();
        }
        document.body.dataset.result = 'passed';
      } catch (e) { document.body.dataset.result = 'failed: ' + e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

// The cells are put in order by the press that may start a selection, or by
// select all: a press that does not replace the selection there is (with
// Shift, on that selection, on a scroll bar) leaves the cells that
// selection reaches into, as a move would cut it.
test('a press in a selectable view puts its lists\' cells in order, but for a selection it keeps', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8">
    <style>body { margin:0; font:16px/20px sans-serif; } #app { width:300px; height:400px; }</style>
    <div id="app"></div>
    <script type="module">
      import { Player } from '${module}';
      const check = (ok, message) => { if (!ok) throw Error(message); };
      try {
        const p = new Player(document.querySelector('#app'), { history: false });
        p.size = [300, 400];
        p.wasm = new Proxy({}, { get: () => () => -1 });
        p.call = (f) => f(p.wasm);
        p.event = () => {};
        p.installInput();
        Object.assign(p.root, { _id: 1, _kind: 'root', _events: new Set(), _animation: {} }); p.views.set(1, p.root);
        // A selectable view (2) around a list (4), and a list beside it (20).
        p.apply([['c', 2, 'view'], ['c', 4, 'scroll'], ['c', 20, 'scroll'], ['i', 1, 2, null], ['i', 2, 4, null], ['i', 1, 20, null],
          ['f', 2, 0, 0, 300, 200], ['f', 4, 0, 0, 300, 200], ['f', 20, 0, 200, 300, 200],
          ['vp', 2, { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', selectableView: true }]]);
        // Each list's cells, made for rows 0 to 3: a text each, its run in it.
        const frame = (row) => [0, row * 40, 300, 40];
        const cells = (list, ids) => {
          p.apply(ids.flatMap((id, row) => [['c', id, 'view'], ['i', list, id, null], ['f', id, ...frame(row)]]));
          ids.forEach((id, row) => {
            const run = document.createElement('span');
            run.className = 'nsh-run'; run.textContent = 'row ' + row;
            p.view(id).classList.add('nsh-selectable');
            p.view(id).append(run);
          });
        };
        cells(4, [6, 8, 10, 12]); cells(20, [22, 24, 26, 28]);
        const dom = (list) => [...p.view(list).children].filter((c) => c._id !== undefined).map((c) => c._id).join();
        const bind = (id, row) => { p.apply([['f', id, ...frame(row)]]); p.view(id).querySelector('.nsh-run').textContent = 'row ' + row; };
        const text = (id) => p.view(id).querySelector('.nsh-run').firstChild;
        const press = (el, init = {}) => {
          const box = el.getBoundingClientRect();
          const at = { bubbles: true, cancelable: true, button: 0, buttons: 1, pointerType: 'mouse', isPrimary: true, clientX: box.left + 4, clientY: box.top + 8, ...init };
          el.dispatchEvent(new PointerEvent('pointerdown', at));
          el.dispatchEvent(new PointerEvent('pointerup', { ...at, buttons: 0 }));
        };
        const run = (id) => p.view(id).querySelector('.nsh-run');

        // Rows 0 and 1 scrolled away, their cells bound to rows 4 and 5.
        bind(6, 4); bind(8, 5); bind(22, 4); bind(24, 5);
        check(dom(4) === '6,8,10,12' && dom(20) === '22,24,26,28', 'a scroll moved cells: ' + dom(4) + ' ' + dom(20));
        // Another button's press starts no selection.
        press(run(10), { button: 2, buttons: 2 });
        check(dom(4) === '6,8,10,12', 'a secondary press moved cells: ' + dom(4));
        // Nor does a touch, which scrolls far more often than it selects.
        press(run(10), { pointerType: 'touch' });
        check(dom(4) === '6,8,10,12', 'a touch moved cells: ' + dom(4));
        // A press outside the selectable view orders nothing.
        press(run(26));
        check(dom(4) === '6,8,10,12' && dom(20) === '22,24,26,28', 'a press outside the area moved cells: ' + dom(4) + ' ' + dom(20));
        // A press in it: its list's cells in their rows' order, the one
        // pressed where it was.
        const moved = [];
        for (const how of ['insertBefore', 'moveBefore']) {
          if (typeof p.view(4)[how] !== 'function') continue;
          p.view(4)[how] = function (child, ref) { moved.push(child._id); return Element.prototype[how].call(this, child, ref); };
        }
        press(run(6));
        check(dom(4) === '10,12,6,8' && dom(20) === '22,24,26,28', 'a press in the area: ' + dom(4) + ' ' + dom(20));
        check(moved.join() === '12,10', 'a press in the area moved ' + moved.join());

        // Rows 2 and 3 selected, then row 4's cell bound to row 1.
        const sel = getSelection();
        sel.setBaseAndExtent(text(10), 0, text(12), 'row 3'.length);
        bind(6, 1);
        // With Shift the selection is extended: kept whole.
        press(run(8), { shiftKey: true });
        check(dom(4) === '10,12,6,8', 'a press with Shift moved cells under the selection: ' + dom(4));
        // On the selection the browser keeps it for the press.
        const on = run(10).getBoundingClientRect();
        press(run(10), { clientX: on.left + 10, clientY: (on.top + on.bottom) / 2 });
        check(dom(4) === '10,12,6,8', 'a press on the selection moved cells under it: ' + dom(4));
        // On the list's own scroll bar (where one takes room) it stays too:
        // beside row 0, away from the rows selected.
        const list = p.view(4);
        list.style.cssText += ';overflow-y:scroll;scrollbar-width:auto';
        const box = list.getBoundingClientRect();
        if (list.clientWidth < list.offsetWidth) {
          press(list, { clientX: box.right - 2, clientY: box.top + 20 });
          check(dom(4) === '10,12,6,8', 'a press on the scroll bar moved cells under the selection: ' + dom(4));
        }
        // Elsewhere a new selection starts in its place.
        press(run(8));
        check(dom(4) === '6,10,12,8', 'a press that starts a selection: ' + dom(4));

        // Select all with a selection that reaches into the list: all of
        // the view's texts, in their rows' order.
        sel.setBaseAndExtent(text(10), 0, text(12), 'row 3'.length);
        bind(8, 0);
        check(p.selectionKey({ key: 'a', ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, preventDefault() {} }), 'select all was not taken');
        check(dom(4) === '8,6,10,12', 'select all: ' + dom(4));
        check(p.selectedText() === 'row 0\\nrow 1\\nrow 2\\nrow 3', 'select all selected ' + JSON.stringify(p.selectedText()));
        document.body.dataset.result = 'passed';
      } catch (e) { document.body.dataset.result = 'failed: ' + e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

// A field's selectionColor is its selection's background (#6037's rule,
// the core computes the color into `--nsh-selection`); a field without one
// keeps the browser's highlight.
test('an input\'s selectionColor is its selection\'s background', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8">
    <style>body { margin:0; font:16px/20px sans-serif; } #app { width:300px; height:200px; }</style>
    <div id="app"></div>
    <script type="module">
      import { Player } from '${module}';
      const check = (ok, message) => { if (!ok) throw Error(message); };
      try {
        const p = new Player(document.querySelector('#app'), { history: false });
        p.size = [300, 200];
        p.wasm = new Proxy({}, { get: () => () => -1 });
        p.call = (f) => f(p.wasm);
        p.event = () => {};
        Object.assign(p.root, { _id: 1, _kind: 'root', _events: new Set(), _animation: {} }); p.views.set(1, p.root);
        p.apply([['c', 2, 'view'], ['c', 4, 'view'], ['i', 1, 2, null], ['i', 1, 4, null],
          ['f', 2, 0, 0, 300, 40], ['f', 4, 0, 60, 300, 40],
          ['css', 'nsh-sel1', 'color:#000000;--nsh-selection:rgba(37,99,235,0.200);'],
          ['in', 2, { multiline: false, selectionColor: true }, 'nsh-sel1'],
          ['in', 4, { multiline: false }, null]]);
        const background = (id) => getComputedStyle(p.view(id)._field, '::selection').backgroundColor;
        check(background(2) === 'rgba(37, 99, 235, 0.2)', 'the field with a color: ' + background(2));
        check(background(4) !== background(2), 'the field without one: ' + background(4));
        // Set off again: the browser's.
        p.apply([['in', 2, { multiline: false }, null]]);
        check(background(2) === background(4), 'the field set off: ' + background(2));
        document.body.dataset.result = 'passed';
      } catch (e) { document.body.dataset.result = 'failed: ' + e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

// Moving a real mouse drag beside a short second line (over the text's
// element rather than a run) used to snap the native selection back to the
// end of line 1 on every `mousemove` and re-mend it on `selectionchange`,
// making line 2 flicker. With `.nsh-mending`, the selection stays steady,
// reverse and cross-block drags keep working, and blur / pointercancel
// clean up `textDrag`.
test('a mouse drag beside a short second line does not flicker and cleans up on blur and cancel', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-drag-'));
  const profile = join(dir, 'profile');
  const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
  const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
  const pageUrl = pathToFileURL(join(dir, 'index.html')).href;
  await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8">
  <style>
    body { margin:0; font:16px/26px sans-serif; }
    #app { position:relative; width:900px; height:400px; }
  </style>
  <div id="app"></div>
  <script type="module">
    import { Player } from '${module}';
    const p = new Player(document.querySelector('#app'), { history: false });
    p.size = [900, 400];
    p.wasm = new Proxy({}, { get: () => () => -1 });
    p.call = (f) => f(p.wasm);
    p.event = () => {};
    window.beforeLens = [];
    document.addEventListener('selectionchange', () => {
      window.beforeLens.push((p.selectedText() ?? '').length);
    });
    p.installInput();
    Object.assign(p.root, { _id: 1, _kind: 'root', _events: new Set(), _animation: {} });
    p.views.set(1, p.root);
    p.apply([
      ['c', 2, 'view'], ['c', 4, 'view'], ['c', 6, 'view'],
      ['i', 1, 2, null], ['i', 2, 4, null], ['i', 2, 6, null],
      ['f', 2, 20, 20, 820, 260],
      ['f', 4, 0, 0, 780, 52],
      ['f', 6, 0, 80, 780, 52],
      ['vp', 2, { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', selectableView: true }],
    ]);
    const addBlock = (id, lines) => {
      const el = p.view(id);
      el.classList.add('nsh-selectable');
      let start = 0;
      return lines.map((text, i) => {
        const run = document.createElement('span');
        run.className = 'nsh-run';
        run.style.cssText = 'left:0;top:' + (i * 26) + 'px;line-height:26px;font-size:16px';
        run.textContent = text;
        run._start = start;
        run._run = i;
        start += text.length;
        el.append(run);
        return run;
      });
    };
    window.b1 = addBlock(4, [
      '要不要我顺手把 Tolo 的商业化定价方案（Free / Pro / Cloud / Team 四档权益切分表 + 国内外双轨定价建议）',
      '拉成一页可直接上会讨论的方案？',
    ]);
    window.b2 = addBlock(6, [
      'Second paragraph first line with enough words to be clearly wider than its tail',
      'Short tail.',
    ]);
    window.player = p;
    window.resetLog = () => { getSelection().removeAllRanges(); window.beforeLens.length = 0; };
    window.ready = true;
  </script>`);

  const proc = spawn(chromium, [
    '--headless', '--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu',
    '--no-first-run', '--no-default-browser-check', '--window-size=960,500',
    '--remote-debugging-port=0', '--user-data-dir=' + profile, pageUrl,
  ], { stdio: 'ignore' });
  const exit = new Promise((resolve) => proc.once('exit', resolve));
  let ws;
  try {
    const portFile = join(profile, 'DevToolsActivePort');
    for (let i = 0; i < 200 && !existsSync(portFile); i++) await new Promise((r) => setTimeout(r, 50));
    assert.ok(existsSync(portFile), 'DevToolsActivePort was not created');
    const port = readFileSync(portFile, 'utf8').split('\n')[0];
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
    const drag = async (pts) => {
      await evaluate('resetLog()');
      await new Promise((r) => setTimeout(r, 15));
      await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: pts[0][0], y: pts[0][1], button: 'left', buttons: 1, clickCount: 1 });
      await new Promise((r) => setTimeout(r, 15));
      for (const [x, y] of pts.slice(1)) {
        await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y, button: 'left', buttons: 1 });
        await new Promise((r) => setTimeout(r, 15));
      }
      const [ex, ey] = pts.at(-1);
      await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: ex, y: ey, button: 'left', buttons: 0, clickCount: 1 });
      await new Promise((r) => setTimeout(r, 20));
      return evaluate('({ lens: beforeLens.slice(), text: player.selectedText() ?? "", drag: player.textDrag, mending: player._mendingText !== null })');
    };

    await send('Runtime.enable');
    await send('Page.enable');
    await send('Page.bringToFront');
    for (let i = 0; i < 100 && !(await evaluate('window.ready === true')); i++) {
      await new Promise((r) => setTimeout(r, 50));
    }

    const boxes = await evaluate(`(() => {
      const box = (el) => { const r = el.getBoundingClientRect(); return { left: r.left, top: r.top, right: r.right, bottom: r.bottom }; };
      return {
        b1r0: box(b1[0]), b1r1: box(b1[1]), b2r0: box(b2[0]), b2r1: box(b2[1]),
        l1: b1[0].textContent.length, total1: b1[0].textContent.length + b1[1].textContent.length,
        l2_0: b2[0].textContent.length,
      };
    })()`);
    const mid = (r) => Math.round((r.top + r.bottom) / 2);

    // 1. Forward drag into the blank space right of the short second line and
    // along the touching boundary y === b1r0.bottom: never snaps back to line 1 (68).
    const fwd = await drag([
      [Math.round(boxes.b1r0.left + 2), mid(boxes.b1r0)],
      [Math.round(boxes.b1r1.left + 80), mid(boxes.b1r1)],
      [Math.round(boxes.b1r1.right + 40), mid(boxes.b1r1)],
      [Math.round(boxes.b1r1.right + 70), mid(boxes.b1r1)],
      [Math.round(boxes.b1r1.right + 100), mid(boxes.b1r1)],
      [Math.round(boxes.b1r1.right + 100), Math.round(boxes.b1r0.bottom)],
      [Math.round(boxes.b1r1.right + 105), Math.round(boxes.b1r0.bottom + 1)],
      [Math.round(boxes.b1r1.right + 110), Math.round(boxes.b1r0.bottom)],
    ]);
    assert.equal(fwd.text.length, boxes.total1, 'forward drag should select both lines');
    assert.equal(fwd.lens.includes(boxes.l1), false, 'selection snapped back to end of line 1: ' + JSON.stringify(fwd.lens));
    assert.equal(fwd.lens.filter((n) => n === boxes.total1).length, 1, 'selection re-fired while moving in blank: ' + JSON.stringify(fwd.lens));
    assert.equal(fwd.drag, null);
    assert.equal(fwd.mending, false);

    // 2. Drag into blank, back onto line 2, then back onto line 1: native
    // hit-testing resumes cleanly once the pointer returns over runs.
    const back = await drag([
      [Math.round(boxes.b1r0.left + 2), mid(boxes.b1r0)],
      [Math.round(boxes.b1r1.right + 80), mid(boxes.b1r1)],
      [Math.round(boxes.b1r1.left + 80), mid(boxes.b1r1)],
      [Math.round(boxes.b1r0.left + 120), mid(boxes.b1r0)],
    ]);
    assert.ok(back.text.length > 0 && back.text.length < boxes.l1, 'returning over line 1 should shrink selection: ' + back.text.length);
    assert.equal(back.lens.includes(boxes.l1), false, 'blank move snapped to line 1: ' + JSON.stringify(back.lens));

    // 3. Reverse drag starting from the blank right of line 2 up into line 1.
    const rev = await drag([
      [Math.round(boxes.b1r1.right + 80), mid(boxes.b1r1)],
      [Math.round(boxes.b1r1.right + 40), mid(boxes.b1r1)],
      [Math.round(boxes.b1r1.left + 80), mid(boxes.b1r1)],
      [Math.round(boxes.b1r0.left + 160), mid(boxes.b1r0)],
    ]);
    assert.ok(rev.text.endsWith('拉成一页可直接上会讨论的方案？'), 'reverse drag from blank should keep line 2 end: ' + JSON.stringify(rev.text));

    // 4. Cross-block drag from block 1 into the blank right of block 2's short tail.
    const cross = await drag([
      [Math.round(boxes.b1r0.left + 160), mid(boxes.b1r0)],
      [Math.round(boxes.b2r0.left + 80), mid(boxes.b2r0)],
      [Math.round(boxes.b2r1.right + 50), mid(boxes.b2r1)],
      [Math.round(boxes.b2r1.right + 90), mid(boxes.b2r1)],
      [Math.round(boxes.b2r1.right + 130), mid(boxes.b2r1)],
    ]);
    assert.ok(cross.text.endsWith('Short tail.'), 'cross-block drag should reach block 2 end: ' + JSON.stringify(cross.text));
    assert.equal(cross.lens.filter((n) => n === cross.text.length).length, 1, 'cross-block drag re-fired in blank: ' + JSON.stringify(cross.lens));

    // 5. Double-click word and triple-click paragraph still select cleanly.
    const wordX = Math.round(boxes.b2r0.left + 20);
    const wordY = mid(boxes.b2r0);
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: wordX, y: wordY, button: 'left', buttons: 1, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: wordX, y: wordY, button: 'left', buttons: 0, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: wordX, y: wordY, button: 'left', buttons: 1, clickCount: 2 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: wordX, y: wordY, button: 'left', buttons: 0, clickCount: 2 });
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(await evaluate('player.selectedText()'), 'Second');
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: wordX, y: wordY, button: 'left', buttons: 1, clickCount: 3 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: wordX, y: wordY, button: 'left', buttons: 0, clickCount: 3 });
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(
      await evaluate('player.selectedText()'),
      'Second paragraph first line with enough words to be clearly wider than its tailShort tail.',
    );

    // 6. Mid-drag window blur and pointercancel clean up textDrag and .nsh-mending.
    for (const trigger of ['window.dispatchEvent(new Event("blur"))', 'window.dispatchEvent(new PointerEvent("pointercancel", { pointerType: "mouse" }))']) {
      await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: Math.round(boxes.b1r0.left + 2), y: mid(boxes.b1r0), button: 'left', buttons: 1, clickCount: 1 });
      await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: Math.round(boxes.b1r1.right + 60), y: mid(boxes.b1r1), button: 'left', buttons: 1 });
      await new Promise((r) => setTimeout(r, 15));
      assert.deepEqual(
        await evaluate('({ drag: !!player.textDrag, mending: player.view(4).classList.contains("nsh-mending") })'),
        { drag: true, mending: true },
      );
      await evaluate(trigger);
      assert.deepEqual(
        await evaluate('({ drag: !!player.textDrag, mending: player.view(4).classList.contains("nsh-mending") })'),
        { drag: false, mending: false },
      );
      await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: Math.round(boxes.b1r1.right + 60), y: mid(boxes.b1r1), button: 'left', buttons: 0, clickCount: 1 });
    }
  } finally {
    ws?.close();
    proc.kill('SIGKILL');
    await exit;
    await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
});
