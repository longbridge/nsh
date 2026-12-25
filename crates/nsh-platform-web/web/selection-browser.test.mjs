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
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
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
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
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
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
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
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

test('an attachment-only formula block copies alone and between paragraphs', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8">
    <style>
      body { margin:0; font:16px/20px sans-serif; }
      .nsh-root, .nsh-root div, .nsh-root canvas { position:absolute; }
      .nsh-run { position:absolute; white-space:pre; }
      .nsh-area, .nsh-area * { user-select:text; -webkit-user-select:text; }
    </style>
    <div id="app" class="nsh-root nsh-desktop" style="left:0;top:0;width:300px;height:200px"></div>
    <script type="module">
      import { Player } from '${module}';
      const check = (ok, message) => { if (!ok) throw Error(message); };
      try {
        const events = [];
        const p = new Player(document.querySelector('#app'), { history: false });
        p.size = [300, 200];
        p.wasm = new Proxy({}, { get: () => () => -1 });
        p.call = (f) => f(p.wasm);
        p.event = (id, name, payload) => events.push({ id, name, payload });
        Object.assign(p.root, { _id: 1, _kind: 'root', _events: new Set(), _animation: {} });
        p.views.set(1, p.root);
        p.apply([
          ['c', 2, 'view'], ['c', 3, 'view'], ['c', 4, 'view'], ['c', 5, 'view'], ['c', 6, 'view'], ['c', 7, 'view'], ['c', 8, 'view'],
          ['i', 1, 2, null], ['f', 2, 0, 0, 300, 200],
          ['vp', 2, { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', selectableView: true }],
          ['e', 2, ['onSelectionChange']],
          ['i', 2, 3, null], ['f', 3, 0, 0, 300, 20],
          ['t', 3, 0, 0, 300, 20, [[0, 0, 'First paragraph.', 0, 0, null]], [''], true, null, '#000'],
          ['i', 2, 4, null], ['f', 4, 0, 40, 300, 48],
          ['i', 4, 5, null], ['f', 5, 100, 4, 100, 40],
          ['i', 5, 6, null], ['f', 6, 0, 0, 100, 40],
          ['i', 6, 7, null], ['f', 7, 0, 0, 100, 40],
          ['t', 5, 0, 0, 100, 40, [], [''], true, null, '#000', [], [], [[0, '$$\\nx^2 + 1\\n$$', 0, 0]]],
          ['i', 2, 8, null], ['f', 8, 0, 110, 300, 20],
          ['t', 8, 0, 0, 300, 20, [[0, 0, 'Second paragraph.', 0, 0, null]], [''], true, null, '#000'],
        ]);
        const canvas = document.createElement('canvas');
        canvas.width = 100; canvas.height = 40;
        canvas.style.cssText = 'left:0;top:0;width:100px;height:40px';
        p.view(7).append(canvas);

        const copy = () => {
          let out = null;
          p.copyText({ target: p.view(2), preventDefault() {}, clipboardData: { setData: (_, s) => { out = s; } } });
          return out;
        };
        const sel = getSelection();

        // 1. Drag across the centered formula block margins (formula alone)
        // starting with no browser selection range (rangeCount === 0).
        sel.removeAllRanges();
        check(sel.rangeCount === 0, 'expected empty selection before margin drag');
        p.textDrag = { from: [10, 64], to: [290, 64], synthetic: false };
        check(p.mendTextSelection(), 'formula block margin drag was not mended');
        check(p.selectedText() === '$$\\nx^2 + 1\\n$$', 'formula alone selectedText: ' + JSON.stringify(p.selectedText()));
        check(copy() === '$$\\nx^2 + 1\\n$$', 'formula alone copyText: ' + JSON.stringify(copy()));
        p.areaSelectionChanged();
        const aloneEv = events.at(-1);
        check(aloneEv?.payload.text === '$$\\nx^2 + 1\\n$$', 'formula alone event text: ' + JSON.stringify(aloneEv));
        check(aloneEv?.payload.bounds?.size?.width === 100 && aloneEv?.payload.bounds?.size?.height === 40, 'formula alone bounds: ' + JSON.stringify(aloneEv?.payload.bounds));
        check(aloneEv?.payload.start === 'First paragraph.\\n\\n'.length, 'formula alone start: ' + aloneEv?.payload.start);

        // 1b. Drag starting on the center of canvas left past the formula,
        // again with rangeCount === 0 as Chrome leaves it on a press on canvas.
        check(document.elementFromPoint(150, 64) === canvas, 'center hit was not canvas');
        sel.removeAllRanges();
        check(sel.rangeCount === 0, 'expected empty selection before canvas drag');
        p.textDrag = { from: [150, 64], to: [10, 64], synthetic: false };
        check(p.mendTextSelection(), 'center-on-canvas drag was not mended');
        check(p.selectedText() === '$$\\nx^2 + 1\\n$$', 'center drag selectedText: ' + JSON.stringify(p.selectedText()));
        check(copy() === '$$\\nx^2 + 1\\n$$', 'center drag copyText: ' + JSON.stringify(copy()));

        // 2. Drag from Paragraph 1 to Paragraph 2 across the formula block.
        const r1 = p.view(3).querySelector('.nsh-run').firstChild;
        const r2 = p.view(8).querySelector('.nsh-run').firstChild;
        sel.setBaseAndExtent(r1, 0, r2, 'Second paragraph.'.length);
        const want = 'First paragraph.\\n\\n$$\\nx^2 + 1\\n$$\\n\\nSecond paragraph.';
        check(p.selectedText() === want, 'across selectedText: ' + JSON.stringify(p.selectedText()));
        check(copy() === want, 'across copyText: ' + JSON.stringify(copy()));

        // 3. Select all inside the selectable view.
        sel.selectAllChildren(p.view(2));
        check(copy() === want, 'selectAll copyText: ' + JSON.stringify(copy()));

        document.body.dataset.result = 'passed';
      } catch (e) { document.body.dataset.result = 'failed: ' + e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

async function devToolsPort(proc, profile, timeout = 20000) {
  let failed;
  proc.once('error', (e) => { failed = e.message; });
  proc.once('exit', (code, signal) => { failed = `exited with ${signal ?? code} as it started`; });
  const file = join(profile, 'DevToolsActivePort');
  for (const end = Date.now() + timeout; ;) {
    const lines = existsSync(file) ? readFileSync(file, 'utf8').split('\n') : [];
    if (lines.length > 1 && lines[0]) return lines[0];
    if (failed) throw Error(`${chromium} ${failed}`);
    if (Date.now() > end) throw Error(`${chromium} did not start in ${timeout / 1000} s`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

test('real mouse drags on and beside a formula canvas select and copy in Chromium', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-cdp-'));
  const profile = join(dir, 'profile');
  let proc;
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8">
    <style>
      body { margin:0; font:16px/20px sans-serif; }
      .nsh-root, .nsh-root div, .nsh-root canvas { position:absolute; }
      .nsh-run { position:absolute; white-space:pre; }
      .nsh-area, .nsh-area * { user-select:text; -webkit-user-select:text; }
    </style>
    <div id="app" class="nsh-root nsh-desktop" style="left:0;top:0;width:300px;height:200px"></div>
    <script type="module">
      import { Player } from '${module}';
      const events = [];
      const p = new Player(document.querySelector('#app'), { history: false });
      p.size = [300, 200];
      p.wasm = new Proxy({}, { get: () => () => -1 });
      p.call = (f) => f(p.wasm);
      p.event = (id, name, payload) => events.push({ id, name, payload });
      p.installInput();
      Object.assign(p.root, { _id: 1, _kind: 'root', _events: new Set(), _animation: {} });
      p.views.set(1, p.root);
      p.apply([
        ['c', 2, 'view'], ['c', 3, 'view'], ['c', 4, 'scroll'], ['c', 5, 'view'], ['c', 6, 'view'], ['c', 7, 'view'], ['c', 8, 'view'], ['c', 9, 'view'],
        ['i', 1, 2, null], ['f', 2, 0, 0, 300, 200],
        ['vp', 2, { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', selectableView: true }],
        ['e', 2, ['onSelectionChange']],
        ['i', 2, 3, null], ['f', 3, 0, 0, 300, 20],
        ['t', 3, 0, 0, 300, 20, [[0, 0, 'First paragraph.', 0, 0, null]], [''], true, null, '#000'],
        ['i', 2, 4, null], ['f', 4, 0, 40, 300, 48],
        ['i', 4, 5, null], ['f', 5, 0, 0, 300, 48],
        ['i', 5, 6, null], ['f', 6, 100, 4, 100, 40],
        ['i', 6, 7, null], ['f', 7, 0, 0, 100, 40],
        ['i', 7, 8, null], ['f', 8, 0, 0, 100, 40],
        ['t', 6, 0, 0, 100, 40, [], [''], true, null, '#000', [], [], [[0, '$$\\nx^2 + 1\\n$$', 0, 0, 0]]],
        ['i', 2, 9, null], ['f', 9, 0, 110, 300, 20],
        ['t', 9, 0, 0, 300, 20, [[0, 0, 'Second paragraph.', 0, 0, null]], [''], true, null, '#000'],
      ]);
      const canvas = document.createElement('canvas');
      canvas.width = 100; canvas.height = 40;
      canvas.style.cssText = 'left:0;top:0;width:100px;height:40px';
      p.view(8).append(canvas);
      window.__test = {
        p,
        events,
        reset() { getSelection()?.removeAllRanges(); events.length = 0; p.areaSelectionChanged(); events.length = 0; },
        state() {
          const sel = getSelection();
          return {
            rangeCount: sel?.rangeCount ?? 0,
            selected: p.selectedText(),
            last: events.filter((e) => e.name === 'onSelectionChange').at(-1)?.payload ?? null,
          };
        },
      };
    </script>`);
    proc = spawn(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--window-size=400,300',
      '--remote-debugging-port=0', '--user-data-dir=' + profile, pathToFileURL(join(dir, 'index.html')).href],
      { stdio: 'ignore' });
    const port = await devToolsPort(proc, profile);
    const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    const ws = new WebSocket(targets.find((t) => t.type === 'page').webSocketDebuggerUrl);
    await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
    let next = 0;
    const waiting = new Map();
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      if (d.id && waiting.has(d.id)) { waiting.get(d.id)(d); waiting.delete(d.id); }
    };
    const send = (method, params = {}) => new Promise((r) => {
      const id = ++next;
      waiting.set(id, r);
      ws.send(JSON.stringify({ id, method, params }));
    });
    await send('Runtime.enable');
    const evalJs = async (expression) => {
      const r = await send('Runtime.evaluate', { expression, returnByValue: true });
      if (r.result.exceptionDetails) throw Error(r.result.exceptionDetails.exception?.description ?? 'evaluate');
      return r.result.result.value;
    };
    for (let i = 0; i < 50; i++) {
      if (await evalJs('Boolean(window.__test)')) break;
      await new Promise((r) => setTimeout(r, 50));
    }
    const drag = async (from, to) => {
      await evalJs('window.__test.reset()');
      await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: from[0], y: from[1], button: 'none', buttons: 0 });
      await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: from[0], y: from[1], button: 'left', buttons: 1, clickCount: 1 });
      const steps = 8;
      for (let i = 1; i <= steps; i++) {
        const x = from[0] + ((to[0] - from[0]) * i) / steps;
        const y = from[1] + ((to[1] - from[1]) * i) / steps;
        await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y, button: 'left', buttons: 1 });
      }
      await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: to[0], y: to[1], button: 'left', buttons: 0, clickCount: 1 });
      await new Promise((r) => setTimeout(r, 50));
      return evalJs('window.__test.state()');
    };

    const formula = '$$\nx^2 + 1\n$$';

    // 1. Real drag starting directly on the formula canvas to its left margin.
    const onCanvas = await drag([150, 64], [10, 64]);
    assert.equal(onCanvas.rangeCount, 1, JSON.stringify(onCanvas));
    assert.equal(onCanvas.selected, formula, JSON.stringify(onCanvas));
    assert.equal(onCanvas.last?.text, formula, JSON.stringify(onCanvas));
    assert.equal(onCanvas.last?.dragging, false, JSON.stringify(onCanvas));

    // 2. Real drag across the formula from left margin to right margin.
    const margins = await drag([10, 64], [290, 64]);
    assert.equal(margins.rangeCount, 1, JSON.stringify(margins));
    assert.equal(margins.selected, formula, JSON.stringify(margins));
    assert.equal(margins.last?.text, formula, JSON.stringify(margins));

    // 3. Real drag from the formula canvas up into the first paragraph.
    const up = await drag([150, 64], [0, 10]);
    assert.equal(up.selected, 'First paragraph.\n\n' + formula, JSON.stringify(up));

    // 4. Real drag from the formula canvas down into the second paragraph.
    const down = await drag([150, 64], [200, 120]);
    assert.equal(down.selected, formula + '\n\nSecond paragraph.', JSON.stringify(down));

    // 5. Single click on the canvas selects nothing.
    await evalJs('window.__test.reset()');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 150, y: 64, button: 'none', buttons: 0 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: 150, y: 64, button: 'left', buttons: 1, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: 150, y: 64, button: 'left', buttons: 0, clickCount: 1 });
    await new Promise((r) => setTimeout(r, 50));
    const click = await evalJs('window.__test.state()');
    assert.equal(click.selected, null, JSON.stringify(click));

    ws.close();
  } finally {
    proc?.kill();
    await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
});

test('two texts inside an inline view of an outer text still copy', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8">
    <style>
      body { margin:0; font:16px/20px sans-serif; }
      .nsh-root, .nsh-root div { position:absolute; }
      .nsh-run { position:absolute; white-space:pre; }
      .nsh-area, .nsh-area * { user-select:text; -webkit-user-select:text; }
    </style>
    <div id="app" class="nsh-root nsh-desktop" style="left:0;top:0;width:300px;height:200px"></div>
    <script type="module">
      import { Player } from '${module}';
      const check = (ok, message) => { if (!ok) throw Error(message); };
      try {
        const p = new Player(document.querySelector('#app'), { history: false });
        p.size = [300, 200];
        p.wasm = new Proxy({}, { get: () => () => -1 });
        p.call = (f) => f(p.wasm);
        p.event = () => {};
        Object.assign(p.root, { _id: 1, _kind: 'root', _events: new Set(), _animation: {} });
        p.views.set(1, p.root);
        p.apply([
          ['c', 2, 'view'], ['c', 3, 'view'], ['c', 4, 'view'], ['c', 5, 'view'],
          ['i', 1, 2, null], ['f', 2, 0, 0, 300, 200],
          ['t', 2, 0, 0, 300, 200, [[0, 0, 'outer', 0, 0, null]], [''], true, null, '#000'],
          ['i', 2, 3, null], ['f', 3, 0, 30, 200, 80],
          ['i', 3, 4, null], ['f', 4, 0, 0, 200, 20],
          ['t', 4, 0, 0, 200, 20, [[0, 0, 'nested one', 0, 0, null]], [''], true, null, '#000'],
          ['i', 3, 5, null], ['f', 5, 0, 40, 200, 20],
          ['t', 5, 0, 0, 200, 20, [[0, 0, 'nested two', 0, 0, null]], [''], true, null, '#000'],
        ]);
        const sel = getSelection();
        const n1 = p.view(4).querySelector('.nsh-run').firstChild;
        const n2 = p.view(5).querySelector('.nsh-run').firstChild;
        sel.setBaseAndExtent(n1, 0, n2, 'nested two'.length);
        // Make the inline view inside an area so block gaps join with a blank line.
        p.view(2).classList.add('nsh-area');
        const got = p.selectedText();
        check(got === 'nested one\\n\\nnested two', 'got ' + JSON.stringify(got));
        document.body.dataset.result = 'passed';
      } catch (e) { document.body.dataset.result = 'failed: ' + e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

test('three attachments on separate lines copy the exact two selected in Chromium', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-browser-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8">
    <style>
      body { margin:0; font:16px/20px sans-serif; }
      .nsh-root, .nsh-root div { position:absolute; }
      .nsh-run { position:absolute; white-space:pre; }
      .nsh-area, .nsh-area * { user-select:text; -webkit-user-select:text; }
    </style>
    <div id="app" class="nsh-root nsh-desktop" style="left:0;top:0;width:300px;height:200px"></div>
    <script type="module">
      import { Player } from '${module}';
      const check = (ok, message) => { if (!ok) throw Error(message); };
      try {
        const p = new Player(document.querySelector('#app'), { history: false });
        p.size = [300, 200];
        p.wasm = new Proxy({}, { get: () => () => -1 });
        p.call = (f) => f(p.wasm);
        p.event = () => {};
        Object.assign(p.root, { _id: 1, _kind: 'root', _events: new Set(), _animation: {} });
        p.views.set(1, p.root);
        p.apply([
          ['c', 2, 'view'], ['c', 3, 'view'], ['c', 4, 'view'], ['c', 5, 'view'], ['c', 6, 'view'],
          ['i', 1, 2, null], ['f', 2, 0, 0, 300, 200],
          ['vp', 2, { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', selectableView: true }],
          ['i', 2, 3, null], ['f', 3, 0, 0, 100, 120],
          ['i', 3, 4, null], ['f', 4, 0, 0, 100, 20],
          ['i', 3, 5, null], ['f', 5, 0, 30, 100, 20],
          ['i', 3, 6, null], ['f', 6, 0, 60, 100, 20],
          ['t', 3, 0, 0, 100, 120, [], [''], true, null, '#000', [], [], [[0, 'one', 0, 0, 0], [2, 'two', 0, 0, 1], [4, 'three', 0, 0, 2]]],
        ]);
        const sel = getSelection();
        const r = document.createRange();
        r.setStartBefore(p.view(4));
        r.setEndAfter(p.view(5));
        sel.removeAllRanges();
        sel.addRange(r);
    const got = p.selectedText();
        check(got === 'onetwo', 'got ' + JSON.stringify(got));
        document.body.dataset.result = 'passed';
      } catch (e) { document.body.dataset.result = 'failed: ' + e.message; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});

test('dragging across or from a formula keeps its start when the scroll view scrolls', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-scroll-cdp-'));
  const profile = join(dir, 'profile');
  let proc;
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8">
    <style>
      body { margin:0; font:16px/20px sans-serif; }
      .nsh-root, .nsh-root div, .nsh-root canvas { position:absolute; }
      .nsh-run { position:absolute; white-space:pre; }
      .nsh-scroll { overflow:auto; }
      .nsh-area, .nsh-area * { user-select:text; -webkit-user-select:text; }
    </style>
    <div id="app" class="nsh-root nsh-desktop" style="left:0;top:0;width:400px;height:400px"></div>
    <script type="module">
      import { Player } from '${module}';
      const p = new Player(document.querySelector('#app'), { history: false });
      p.size = [400, 400];
      p.wasm = new Proxy({}, { get: () => () => -1 });
      p.call = (f) => f(p.wasm);
      p.event = () => {};
      p.installInput();
      Object.assign(p.root, { _id: 1, _kind: 'root', _events: new Set(), _animation: {} });
      p.views.set(1, p.root);
      const ops = [
        ['c', 2, 'scroll'], ['i', 1, 2, null], ['f', 2, 0, 0, 400, 400],
        ['c', 3, 'view'], ['i', 2, 3, null], ['f', 3, 0, 0, 400, 2600],
        ['vp', 3, { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', selectableView: true }],
      ];
      let y = 10;
      let id = 10;
      const paraIds = [];
      for (let i = 1; i <= 60; i++) {
        const pid = id++;
        paraIds.push(pid);
        const text = 'Paragraph ' + i + ' sample text for scrolling selection checks across formulas.';
        ops.push(['c', pid, 'view'], ['i', 3, pid, null], ['f', pid, 10, y, 360, 20]);
        ops.push(['t', pid, 0, 0, 360, 20, [[0, 0, text, 0, 0, null]], [''], true, null, '#000']);
        y += 36;
        if (i === 3) {
          const s = id++, w = id++, t = id++, a1 = id++, a2 = id++;
          ops.push(['c', s, 'scroll'], ['i', 3, s, null], ['f', s, 0, y, 400, 48]);
          ops.push(['c', w, 'view'], ['i', s, w, null], ['f', w, 0, 0, 400, 48]);
          ops.push(['c', t, 'view'], ['i', w, t, null], ['f', t, 150, 4, 100, 40]);
          ops.push(['c', a1, 'view'], ['i', t, a1, null], ['f', a1, 0, 0, 100, 40]);
          ops.push(['c', a2, 'view'], ['i', a1, a2, null], ['f', a2, 0, 0, 100, 40]);
          ops.push(['t', t, 0, 0, 100, 40, [], [''], true, null, '#000', [], [], [[0, '$$\\nx^2 + 1\\n$$', 0, 0, 0]]]);
          y += 64;
        }
      }
      p.apply(ops);
      const canvasHost = p.view(paraIds[2] + 5);
      const canvas = document.createElement('canvas');
      canvas.width = 100; canvas.height = 40;
      canvas.style.cssText = 'left:0;top:0;width:100px;height:40px';
      canvasHost.append(canvas);
      const scroller = p.view(2);
      scroller.style.height = '400px';
      scroller.style.width = '400px';
      scroller.style.overflow = 'auto';
      p.view(3).style.height = (y + 40) + 'px';
      window.__test = {
        p,
        scroller,
        canvas,
        paraRect(i) {
          const r = p.view(paraIds[i - 1]).getBoundingClientRect();
          return { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
        },
        canvasRect() {
          const r = canvas.getBoundingClientRect();
          return { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
        },
        reset() {
          scroller.scrollTop = 0;
          getSelection()?.removeAllRanges();
          p.clearTextDrag();
        },
        hit(x, y) {
          const el = document.elementFromPoint(x, y);
          return el ? el.className + ':' + el.tagName : null;
        },
        state() {
          const text = p.selectedText() ?? '';
          return { scrollTop: scroller.scrollTop, len: text.length, start: text.slice(0, 32), end: text.slice(-40), hasFormula: text.includes('$$\\nx^2 + 1\\n$$') };
        },
      };
    </script>`);
    proc = spawn(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--window-size=420,420',
      '--remote-debugging-port=0', '--user-data-dir=' + profile, pathToFileURL(join(dir, 'index.html')).href],
      { stdio: 'ignore' });
    const port = await devToolsPort(proc, profile);
    const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    const ws = new WebSocket(targets.find((t) => t.type === 'page').webSocketDebuggerUrl);
    await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
    let next = 0;
    const waiting = new Map();
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      if (d.id && waiting.has(d.id)) { waiting.get(d.id)(d); waiting.delete(d.id); }
    };
    const send = (method, params = {}) => new Promise((r) => {
      const id = ++next;
      waiting.set(id, r);
      ws.send(JSON.stringify({ id, method, params }));
    });
    await send('Runtime.enable');
    const evalJs = async (expression) => {
      const r = await send('Runtime.evaluate', { expression, returnByValue: true });
      if (r.result.exceptionDetails) throw Error(r.result.exceptionDetails.exception?.description ?? 'evaluate');
      return r.result.result.value;
    };
    for (let i = 0; i < 50; i++) {
      if (await evalJs('Boolean(window.__test)')) break;
      await new Promise((r) => setTimeout(r, 50));
    }

    const waitTick = () => new Promise((r) => setTimeout(r, 40));

    // 1. Drag from Paragraph 1 across the formula block, then scroll down
    // while holding the mouse button (both scrollTop steps and wheel).
    await evalJs('window.__test.reset()');
    const p1 = await evalJs('window.__test.paraRect(1)');
    const cBox = await evalJs('window.__test.canvasRect()');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: p1.left + 4, y: p1.top + 10, button: 'none', buttons: 0 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: p1.left + 4, y: p1.top + 10, button: 'left', buttons: 1, clickCount: 1 });
    await waitTick();
    // Pass over the empty horizontal space beside the formula first.
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 30, y: cBox.top + 20, button: 'left', buttons: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 200, y: cBox.top + 20, button: 'left', buttons: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 200, y: 380, button: 'left', buttons: 1 });
    await waitTick();

    let prevLen = 0;
    for (const targetTop of [20, 250, 490, 720, 950]) {
      await evalJs(`window.__test.scroller.scrollTop = ${targetTop}`);
      await waitTick();
      const s = await evalJs('window.__test.state()');
      assert.ok(s.start.startsWith('Paragraph 1 '), `lost anchor at scrollTop=${targetTop}: ${JSON.stringify(s)}`);
      assert.ok(s.hasFormula, `lost formula at scrollTop=${targetTop}: ${JSON.stringify(s)}`);
      assert.ok(s.len > prevLen, `selection did not grow at scrollTop=${targetTop}: ${s.len} <= ${prevLen} (${JSON.stringify(s)})`);
      prevLen = s.len;
    }
    // Also dispatch a wheel event while still holding the mouse button down.
    await send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 200, y: 300, deltaX: 0, deltaY: 200, buttons: 1 });
    await waitTick();
    const afterWheel = await evalJs('window.__test.state()');
    assert.ok(afterWheel.start.startsWith('Paragraph 1 '), JSON.stringify(afterWheel));
    assert.ok(afterWheel.len >= prevLen, JSON.stringify({ afterWheel, prevLen }));
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: 200, y: 380, button: 'left', buttons: 0, clickCount: 1 });
    await waitTick();
    const final1 = await evalJs('window.__test.state()');
    assert.ok(final1.start.startsWith('Paragraph 1 '), JSON.stringify(final1));
    assert.ok(final1.hasFormula, JSON.stringify(final1));

    // 2. Drag starting directly on the formula canvas, scroll formula out of
    // view, move onto a lower paragraph, and release.
    await evalJs('window.__test.reset()');
    const c2 = await evalJs('window.__test.canvasRect()');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: c2.left + 50, y: c2.top + 20, button: 'none', buttons: 0 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: c2.left + 50, y: c2.top + 20, button: 'left', buttons: 1, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: c2.left + 50, y: c2.top + 30, button: 'left', buttons: 1 });
    await evalJs('window.__test.scroller.scrollTop = 600');
    await waitTick();
    const targetP = await evalJs('window.__test.paraRect(25)');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: targetP.left + 120, y: targetP.top + 10, button: 'left', buttons: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: targetP.left + 120, y: targetP.top + 10, button: 'left', buttons: 0, clickCount: 1 });
    await waitTick();
    const final2 = await evalJs('window.__test.state()');
    assert.ok(final2.start.startsWith('$$\nx^2 + 1\n$$'), JSON.stringify(final2));
    assert.ok(final2.end.includes('Paragraph 25') || (await evalJs('window.__test.p.selectedText()')).includes('Paragraph 25'), JSON.stringify(final2));

    // 3. Drag starting on the formula canvas, scroll down, and release in the
    // blank vertical gap between two lower paragraphs.
    await evalJs('window.__test.reset()');
    const c3 = await evalJs('window.__test.canvasRect()');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: c3.left + 50, y: c3.top + 20, button: 'none', buttons: 0 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: c3.left + 50, y: c3.top + 20, button: 'left', buttons: 1, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: c3.left + 50, y: c3.top + 30, button: 'left', buttons: 1 });
    await evalJs('window.__test.scroller.scrollTop = 600');
    await waitTick();
    const p22 = await evalJs('window.__test.paraRect(22)');
    const gapY = p22.bottom + 8;
    const hitClass = await evalJs(`window.__test.hit(200, ${gapY})`);
    assert.ok(hitClass && !hitClass.includes('nsh-run'), `expected gap, got ${hitClass}`);
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 200, y: gapY, button: 'left', buttons: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: 200, y: gapY, button: 'left', buttons: 0, clickCount: 1 });
    await waitTick();
    const final3 = await evalJs('window.__test.state()');
    assert.ok(final3.len > 0, `expected non-empty selection on gap release: ${JSON.stringify(final3)}`);
    assert.ok(final3.start.startsWith('$$\nx^2 + 1\n$$'), JSON.stringify(final3));

    ws.close();
  } finally {
    proc?.kill();
    await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
});

test('double-click drag left and unmoved press during scroll match browser behavior', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-dblclick-cdp-'));
  const profile = join(dir, 'profile');
  let proc;
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8">
    <style>
      body { margin:0; font:16px/20px sans-serif; }
      .nsh-root, .nsh-root div { position:absolute; }
      .nsh-run { position:absolute; white-space:pre; }
      .nsh-scroll { overflow:auto; }
      .nsh-area, .nsh-area * { user-select:text; -webkit-user-select:text; }
    </style>
    <div id="app" class="nsh-root nsh-desktop" style="left:0;top:0;width:400px;height:300px"></div>
    <script type="module">
      import { Player } from '${module}';
      const p = new Player(document.querySelector('#app'), { history: false });
      p.size = [400, 300];
      p.wasm = new Proxy({}, { get: () => () => -1 });
      p.call = (f) => f(p.wasm);
      p.event = () => {};
      p.installInput();
      Object.assign(p.root, { _id: 1, _kind: 'root', _events: new Set(), _animation: {} });
      p.views.set(1, p.root);
      const lines = [
        'alpha beta gamma',
        'echo foxtrot golf hotel india',
        'Paragraph three filler text for scroll checks.',
        'Paragraph four filler text for scroll checks.',
        'Paragraph five filler text for scroll checks.',
        'Paragraph six filler text for scroll checks.',
        'Paragraph seven filler text for scroll checks.',
        'Paragraph eight filler text for scroll checks.',
        'Paragraph nine filler text for scroll checks.',
        'Paragraph ten filler text for scroll checks.',
        'Paragraph eleven filler text for scroll checks.',
        'Paragraph twelve filler text for scroll checks.',
      ];
      const ops = [
        ['c', 2, 'scroll'], ['i', 1, 2, null], ['f', 2, 0, 0, 400, 300],
        ['c', 3, 'view'], ['i', 2, 3, null], ['f', 3, 0, 0, 400, lines.length * 36 + 100],
        ['vp', 3, { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', selectableView: true }],
      ];
      lines.forEach((text, i) => {
        const pid = 10 + i;
        ops.push(['c', pid, 'view'], ['i', 3, pid, null], ['f', pid, 10, 10 + i * 36, 360, 20]);
        ops.push(['t', pid, 0, 0, 360, 20, [[0, 0, text, 0, 0, null]], [''], true, null, '#000']);
      });
      p.apply(ops);
      const scroller = p.view(2);
      scroller.style.height = '300px';
      scroller.style.width = '400px';
      scroller.style.overflow = 'auto';
      p.view(3).style.height = (lines.length * 36 + 100) + 'px';
      window.__test = {
        scroller,
        wordCenter(lineIdx, word) {
          const run = p.view(10 + lineIdx).querySelector('.nsh-run');
          const node = run.firstChild;
          const idx = node.data.indexOf(word);
          const range = document.createRange();
          range.setStart(node, idx);
          range.setEnd(node, idx + word.length);
          const r = range.getBoundingClientRect();
          return { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2, left: r.left, right: r.right };
        },
        lineStart(lineIdx) {
          const r = p.view(10 + lineIdx).querySelector('.nsh-run').getBoundingClientRect();
          return { x: r.left + 1, y: (r.top + r.bottom) / 2 };
        },
        selectLines(a, b) {
          const r1 = p.view(10 + a).querySelector('.nsh-run').firstChild;
          const r2 = p.view(10 + b).querySelector('.nsh-run').firstChild;
          getSelection()?.setBaseAndExtent(r1, 0, r2, r2.data.length);
        },
        reset() {
          scroller.scrollTop = 0;
          getSelection()?.removeAllRanges();
          p.clearTextDrag();
        },
        selected() { return p.selectedText() ?? ''; },
      };
    </script>`);
    proc = spawn(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--window-size=420,340',
      '--remote-debugging-port=0', '--user-data-dir=' + profile, pathToFileURL(join(dir, 'index.html')).href],
      { stdio: 'ignore' });
    const port = await devToolsPort(proc, profile);
    const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    const ws = new WebSocket(targets.find((t) => t.type === 'page').webSocketDebuggerUrl);
    await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
    let next = 0;
    const waiting = new Map();
    ws.onmessage = (m) => {
      const d = JSON.parse(m.data);
      if (d.id && waiting.has(d.id)) { waiting.get(d.id)(d); waiting.delete(d.id); }
    };
    const send = (method, params = {}) => new Promise((r) => {
      const id = ++next;
      waiting.set(id, r);
      ws.send(JSON.stringify({ id, method, params }));
    });
    await send('Runtime.enable');
    const evalJs = async (expression) => {
      const r = await send('Runtime.evaluate', { expression, returnByValue: true });
      if (r.result.exceptionDetails) throw Error(r.result.exceptionDetails.exception?.description ?? 'evaluate');
      return r.result.result.value;
    };
    for (let i = 0; i < 50; i++) {
      if (await evalJs('Boolean(window.__test)')) break;
      await new Promise((r) => setTimeout(r, 50));
    }
    const waitTick = () => new Promise((r) => setTimeout(r, 40));

    // 1. Double-click "gamma" and drag left: keeps "gamma".
    await evalJs('window.__test.reset()');
    const gamma = await evalJs('window.__test.wordCenter(0, "gamma")');
    const start0 = await evalJs('window.__test.lineStart(0)');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: gamma.x, y: gamma.y, button: 'none', buttons: 0 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: gamma.x, y: gamma.y, button: 'left', buttons: 1, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: gamma.x, y: gamma.y, button: 'left', buttons: 0, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: gamma.x, y: gamma.y, button: 'left', buttons: 1, clickCount: 2 });
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: start0.x, y: start0.y, button: 'left', buttons: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: start0.x, y: start0.y, button: 'left', buttons: 0, clickCount: 2 });
    await waitTick();
    assert.equal(await evalJs('window.__test.selected()'), 'alpha beta gamma');

    // 2. Double-click "india" and drag left: keeps "india".
    await evalJs('window.__test.reset()');
    const india = await evalJs('window.__test.wordCenter(1, "india")');
    const start1 = await evalJs('window.__test.lineStart(1)');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: india.x, y: india.y, button: 'none', buttons: 0 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: india.x, y: india.y, button: 'left', buttons: 1, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: india.x, y: india.y, button: 'left', buttons: 0, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: india.x, y: india.y, button: 'left', buttons: 1, clickCount: 2 });
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: start1.x, y: start1.y, button: 'left', buttons: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: start1.x, y: start1.y, button: 'left', buttons: 0, clickCount: 2 });
    await waitTick();
    assert.equal(await evalJs('window.__test.selected()'), 'echo foxtrot golf hotel india');

    // 3. Single press without moving while content scrolls 36 px selects nothing.
    await evalJs('window.__test.reset()');
    const p0 = await evalJs('window.__test.wordCenter(0, "beta")');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: p0.x, y: p0.y, button: 'none', buttons: 0 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: p0.x, y: p0.y, button: 'left', buttons: 1, clickCount: 1 });
    await evalJs('window.__test.scroller.scrollTop = 36');
    await waitTick();
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: p0.x, y: p0.y, button: 'left', buttons: 0, clickCount: 1 });
    await waitTick();
    assert.equal(await evalJs('window.__test.selected()'), '');

    // 4. Double-click "gamma" without moving while content scrolls 72 px keeps "gamma".
    await evalJs('window.__test.reset()');
    const g2 = await evalJs('window.__test.wordCenter(0, "gamma")');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: g2.x, y: g2.y, button: 'none', buttons: 0 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: g2.x, y: g2.y, button: 'left', buttons: 1, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: g2.x, y: g2.y, button: 'left', buttons: 0, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: g2.x, y: g2.y, button: 'left', buttons: 1, clickCount: 2 });
    await evalJs('window.__test.scroller.scrollTop = 72');
    await waitTick();
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: g2.x, y: g2.y, button: 'left', buttons: 0, clickCount: 2 });
    await waitTick();
    assert.equal(await evalJs('window.__test.selected()'), 'gamma');

    // 5. With an existing multi-paragraph selection active, pressing inside it
    // while content scrolls does not snap the end across paragraphs; releasing
    // and dragging from a new word starts a fresh selection there.
    await evalJs('window.__test.reset(); window.__test.selectLines(0, 2);');
    await evalJs('window.__test.scroller.scrollTop = 36');
    await waitTick();
    const golf = await evalJs('window.__test.wordCenter(1, "golf")');
    const hotel = await evalJs('window.__test.wordCenter(1, "hotel")');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: golf.left, y: golf.y, button: 'none', buttons: 0 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: golf.left, y: golf.y, button: 'left', buttons: 1, clickCount: 1 });
    await evalJs('window.__test.scroller.scrollTop = 72');
    await waitTick();
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: golf.left, y: golf.y, button: 'left', buttons: 0, clickCount: 1 });
    await waitTick();
    assert.equal(await evalJs('window.__test.selected()'), '');
    const golf2 = await evalJs('window.__test.wordCenter(1, "golf")');
    const hotel2 = await evalJs('window.__test.wordCenter(1, "hotel")');
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: golf2.left, y: golf2.y, button: 'none', buttons: 0 });
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x: golf2.left, y: golf2.y, button: 'left', buttons: 1, clickCount: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: hotel2.right, y: hotel2.y, button: 'left', buttons: 1 });
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: hotel2.right, y: hotel2.y, button: 'left', buttons: 0, clickCount: 1 });
    await waitTick();
    assert.equal(await evalJs('window.__test.selected()'), 'golf hotel');

    ws.close();
  } finally {
    proc?.kill();
    await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
});
