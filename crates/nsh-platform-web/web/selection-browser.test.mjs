import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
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

// Runs and views are placed by their coordinates, so nothing on screen tells
// their order in the DOM, which is the one a screen reader reads them in.
test('a text\'s inline views are read, and left out of a copy, where they are in it', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-inline-views-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player, KEYFRAMES };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8"><script type="module">
      import { Player, KEYFRAMES } from '${module}';
      try {
        const style = document.createElement('style'); style.textContent = KEYFRAMES; document.head.append(style);
        const same = (got, want, what) => { if (got !== want) throw Error(what + ': ' + JSON.stringify(got) + ', not ' + JSON.stringify(want)); };
        const player = Object.create(Player.prototype);
        const root = document.createElement('div');
        root.className = 'nsh-root'; root._id = 1; root._kind = 'view';
        document.body.append(root);
        player.root = root; player.views = new Map([[1, root]]);
        player.changedStacks = new Set(); player.removals = []; player.appearing = []; player.disappearing = [];
        const view = (id, text) => {
          const el = document.createElement('div');
          el.className = 'nsh-v'; el._id = id; el._kind = text ? 'text' : 'view'; el._events = new Set(); el._animation = {};
          player.views.set(id, el);
          return el;
        };
        const plain = (id, says) => ['t', id, 0, 0, 0, 0, [[0, 0, says, 0, 0]], [], true, null];
        const text = view(2, true);
        // A box holding a text, inside the text; another comes later.
        for (const [box, inner] of [[3, 4], [5, 6]]) { view(box); view(inner, true); }
        player.apply([['i', 1, 2, null], ['f', 2, 0, 0, 300, 40]]);
        const sentence = (runs, words, places) => ['t', 2, 0, 0, 0, 0, runs, [], true, null, null, [], [], [], words, places];
        const read = () => text.textContent;
        const label = () => text.getAttribute('aria-label');
        player.apply([
          ['i', 2, 3, null], ['i', 3, 4, null], plain(4, 'red'),
          sentence([[0, 0, 'Take the ', 0, 0], [90, 0, ' line', 0, 10, null, ' '], [0, 20, 'north.', 0, 16]],
            ['Take the ', ' line north.'], [[60, 0, 0, 0]]),
          ['f', 3, 60, 0, 30, 20],
        ]);
        same(read(), 'Take the red line north.', 'the DOM');
        same(label(), 'Take the red line north.', 'the name');
        // Its own words change, without the text around it.
        const box = player.views.get(3);
        player.apply([plain(4, 'blue')]);
        same(label(), 'Take the blue line north.', 'the name after the view changed');
        player.apply([['al', 3, 'Blue Line']]);
        same(label(), 'Take the Blue Line line north.', 'the name with a labelled view');
        player.apply([['al', 3, null]]);
        // A view that comes before it, appended after it; the runs change and
        // the line breaks after the second view. The first is never moved.
        let moved = 0;
        const seen = new MutationObserver(() => {});
        seen.observe(text, { childList: true });
        player.apply([
          ['i', 2, 5, null], ['i', 5, 6, null], plain(6, 'Now'),
          sentence([[30, 0, ' take the ', 0, 1, null, ' '], [0, 20, 'line', 0, 13], [40, 20, ' south.', 0, 17]],
            ['', ' take the ', ' line south.'], [[0, 0, 0, 1], [90, 0, 0, 0]]),
          ['f', 3, 90, 0, 30, 20], ['f', 5, 0, 0, 30, 20],
        ]);
        for (const r of seen.takeRecords()) if ([...r.removedNodes].includes(box)) moved++;
        same(moved, 0, 'moves of the view that stayed');
        same(read(), 'Now take the blue line south.', 'the DOM with two views');
        same(label(), 'Now take the blue line south.', 'the name with two views');
        // A copy leaves the views out, wherever the selection ends.
        const runs = [...text.querySelectorAll(':scope > .nsh-run')];
        getSelection().setBaseAndExtent(runs[0].firstChild, 0, runs[2].firstChild, 6);
        same(player.selectedText(), ' take the  line south', 'the copy');
        // Selected on its own, a view's text copies.
        const inner = player.views.get(4).querySelector('.nsh-run').firstChild;
        getSelection().setBaseAndExtent(inner, 0, inner, 4);
        same(player.selectedText(), 'blue', 'the copy of a view');
        // Cut to its first line, the text is still named by all of it.
        player.apply([
          sentence([[30, 0, ' take t…', 0, 1]], ['', ' take the ', ' line south.'], [[0, 0, 0, 1], null]),
          ['f', 3, -100000, 0, 30, 20],
        ]);
        same(label(), 'Now take the blue line south.', 'the name of a cut text');
        same(read(), 'Now take t…blue', 'the DOM of a cut text');
        // Alone on its last line, a view comes after the break before it.
        player.apply([
          sentence([[30, 0, ' take the', 0, 1, null, ' ']], ['', ' take the ', ''], [[0, 0, 0, 1], [0, 20, 0, 2]]),
          ['f', 3, 0, 20, 30, 20],
        ]);
        same(read(), 'Now take the blue', 'the DOM with a view on the last line');
        // Without views it is a text as any other.
        player.apply([['r', 3], ['r', 5], ['t', 2, 0, 0, 0, 0, [[0, 0, 'Gone', 0, 0]], [], true, null]]);
        same(label(), 'Gone', 'the name without views');
        same(read(), 'Gone', 'the DOM without views');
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

// Where a selection starts is an offset in the copy of the whole view, which
// lists the texts in a text's inline views after that text, not where they
// are in the DOM.
test('a selection by inline views starts where it is in the copy of the view', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-start-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player, KEYFRAMES };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8"><style>body { margin:0; font:16px/20px sans-serif; }</style>
    <script type="module">
      import { Player, KEYFRAMES } from '${module}';
      try {
        const style = document.createElement('style'); style.textContent = KEYFRAMES; document.head.append(style);
        const same = (got, want, what) => { if (got !== want) throw Error(what + ': ' + JSON.stringify(got) + ', not ' + JSON.stringify(want)); };
        const player = Object.create(Player.prototype);
        const root = document.createElement('div');
        root.className = 'nsh-root'; root._id = 1; root._kind = 'view';
        root.style.cssText = 'position:absolute;left:0;top:0;width:300px;height:200px;';
        document.body.append(root);
        player.root = root; player.views = new Map([[1, root]]);
        player.changedStacks = new Set(); player.removals = []; player.appearing = []; player.disappearing = [];
        for (const [id, kind] of [[2, 'view'], [3, 'text'], [4, 'view'], [5, 'text'], [6, 'text']]) {
          const el = document.createElement('div');
          el.className = 'nsh-v'; el._id = id; el._kind = kind; el._events = new Set(); el._animation = {};
          player.views.set(id, el);
        }
        const plain = (id, says) => ['t', id, 0, 0, 0, 0, [[0, 0, says, 0, 0]], [], null, null];
        const sentence = (copies) => ['t', 3, 0, 0, 0, 0, [[0, 0, 'Take the ', 0, 0], [90, 0, ' line north.', 0, 10]],
          [], null, null, null, [], [], copies, ['Take the ', ' line north.'], [[60, 0, 0, 0]]];
        player.apply([
          ['vp', 2, { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', selectableView: true }],
          ['i', 1, 2, null], ['f', 2, 0, 0, 300, 200], ['i', 2, 3, null], ['i', 2, 6, null],
          ['i', 3, 4, null], ['i', 4, 5, null], plain(5, 'red'), sentence([]), plain(6, 'Next one'),
          ['f', 3, 0, 0, 300, 20], ['f', 4, 60, 0, 30, 20], ['f', 5, 0, 0, 30, 20], ['f', 6, 0, 20, 300, 20],
        ]);
        const area = player.views.get(2);
        const chars = (id, n = 0) => player.views.get(id).querySelectorAll(':scope > .nsh-run')[n].firstChild;
        const [take, north, red, next] = [chars(3), chars(3, 1), chars(5), chars(6)];
        const all = document.createRange(); all.selectNodeContents(area);
        const copy = 'Take the  line north.\\tred\\nNext one';
        same(player.selectedText(area, all), copy, 'the copy of the view');
        const starts = (from, a, to, b, text, start) => {
          getSelection().setBaseAndExtent(from, a, to, b);
          same(player.selectedText(area), text, 'the copy');
          same(player.selectionStart(area), start, 'the start of ' + JSON.stringify(text));
        };
        starts(red, 0, red, 2, 're', 22);
        starts(red, 1, red, 3, 'ed', 23);
        starts(north, 0, next, 8, ' line north.\\nNext one', 9);
        starts(take, 5, north, 5, 'the  line', 5);
        starts(take, 0, next, 8, copy, 0);
        starts(red, 1, next, 4, ' line north.\\ted\\nNext', 9);
        starts(next, 5, next, 8, 'one', 31);
        // A copy text counts, and is the start when nothing comes before it.
        player.apply([sentence([[9, '(red)', 0, 0]])]);
        const again = chars(3), rest = chars(3, 1);
        starts(rest, 1, rest, 5, 'line', 15);
        starts(again, 9, rest, 5, '(red) line', 9);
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

test('a selection in rows of cells starts where it is in the copy of the view', { skip: !chromium }, async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nsh-selection-rows-'));
  try {
    const source = await readFile(new URL('./nsh.js', import.meta.url), 'utf8');
    const module = 'data:text/javascript;base64,' + Buffer.from(source + '\nexport { Player, KEYFRAMES };').toString('base64');
    await writeFile(join(dir, 'index.html'), `<!doctype html><meta charset="utf-8"><style>body { margin:0; font:16px/20px sans-serif; }</style>
    <script type="module">
      import { Player, KEYFRAMES } from '${module}';
      const failed = [];
      try {
        const style = document.createElement('style'); style.textContent = KEYFRAMES; document.head.append(style);
        const same = (got, want, what) => { if (got !== want) failed.push(what + ': ' + JSON.stringify(got) + ', not ' + JSON.stringify(want)); };
        const props = { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none' };
        // A text of [id, x, y, width, runs, views]: a run is [x, words, offset],
        // a view [id, x, run, texts in it, side of the run: 0 after it, 1 before].
        const text = ([id, , , , runs, views = []], selectable = null) => ['t', id, 0, 0, 0, 0, runs.map(([x, says, at]) => [x, 0, says, 0, at]), [],
          selectable, null, null, [], [], [], ...(views.length ? [[...views.filter((v) => v[4]).map(() => ''), ...runs.map(([, says]) => says)], views.map(([, x, run, , side = 0]) => [x, 0, run, side])] : [])];
        const show = (texts, chrome = []) => {
          document.querySelector('.nsh-root')?.remove();
          const player = Object.create(Player.prototype);
          const root = document.createElement('div');
          root.className = 'nsh-root'; root._id = 1; root._kind = 'view';
          root.style.cssText = 'position:absolute;left:0;top:0;width:600px;height:300px;';
          document.body.append(root);
          player.root = root; player.views = new Map([[1, root]]);
          player.changedStacks = new Set(); player.removals = []; player.appearing = []; player.disappearing = [];
          const make = (id, kind) => {
            const el = document.createElement('div');
            el.className = 'nsh-v'; el._id = id; el._kind = kind; el._events = new Set(); el._animation = {};
            player.views.set(id, el);
          };
          make(2, 'view');
          const ops = [['vp', 2, { ...props, selectableView: true }], ['i', 1, 2, null], ['f', 2, 0, 0, 600, 300]];
          const add = (parent, spec) => {
            const [id, x, y, w, , views = []] = spec;
            make(id, 'text');
            ops.push(['i', parent, id, null], text(spec, chrome.includes(id) ? false : null), ['f', id, x, y, w, 20]);
            for (const [view, at, , inner] of views) {
              make(view, 'view');
              ops.push(['i', id, view, null], ['f', view, at, 0, 30, 20]);
              for (const each of inner) add(view, each);
            }
          };
          for (const spec of texts) add(2, spec);
          player.apply(ops);
          const area = player.views.get(2);
          const chars = (id, n = 0) => player.views.get(id).querySelectorAll(':scope > .nsh-run')[n].firstChild;
          const all = document.createRange(); all.selectNodeContents(area);
          return { player, chars, copy: player.selectedText(area, all), starts: (what, from, a, to, b, copied, start) => {
            getSelection().setBaseAndExtent(from, a, to, b);
            same(player.selectedText(area), copied, what);
            same(player.selectionStart(area), start, 'the start of ' + what);
            getSelection().setBaseAndExtent(to, b, from, a);
            same(player.selectionStart(area), start, 'the start, backwards, of ' + what);
          } };
        };

        // A row of two cells under a gap: no blank line comes before it.
        let view = show([
          [10, 0, 0, 200, [[0, 'above', 0]]],
          [11, 0, 50, 200, [[0, 'left', 0]]], [12, 250, 50, 200, [[0, 'right', 0]]],
          [13, 0, 100, 200, [[0, 'below', 0]]],
        ]);
        same(view.copy, 'above\\nleft\\tright\\nbelow', 'the copy of a row of cells');
        view.starts('the first cell', view.chars(11), 0, view.chars(11), 4, 'left', 6);
        view.starts('the second cell', view.chars(12), 1, view.chars(13), 5, 'ight\\n\\nbelow', 12);
        view.starts('the text below', view.chars(13), 0, view.chars(13), 5, 'below', 17);

        // The same with an inline view in the second cell.
        view = show([
          [10, 0, 0, 200, [[0, 'above', 0]]],
          [11, 0, 50, 200, [[0, 'left', 0]]],
          [12, 250, 50, 200, [[0, 'Take ', 0], [80, ' north', 6]], [[20, 50, 0, [[21, 0, 0, 30, [[0, 'red', 0]]]]]]],
        ]);
        same(view.copy, 'above\\nleft\\tTake  north\\tred', 'the copy of a row whose second cell has an inline view');
        view.starts('the cell before one with an inline view', view.chars(11), 1, view.chars(12), 4, 'eft\\tTake', 7);

        // And in the first cell.
        view = show([
          [10, 0, 0, 200, [[0, 'above', 0]]],
          [11, 0, 50, 200, [[0, 'Take ', 0], [80, ' north', 6]], [[20, 50, 0, [[21, 0, 0, 30, [[0, 'red', 0]]]]]]],
          [12, 250, 50, 200, [[0, 'right', 0]]],
        ]);
        same(view.copy, 'above\\nTake  north\\tred\\tright', 'the copy of a cell with an inline view');
        view.starts('the words before the view', view.chars(11), 0, view.chars(11), 4, 'Take', 6);
        view.starts('the words after the view', view.chars(11, 1), 1, view.chars(12), 5, 'north\\tright', 12);
        view.starts('the words in the view', view.chars(21), 0, view.chars(21), 3, 'red', 18);

        // Two views, one holding a text with a view of its own.
        view = show([
          [10, 0, 0, 200, [[0, 'above', 0]]],
          [11, 0, 50, 300, [[0, 'A', 0], [60, 'B', 2], [120, 'C', 4]], [
            [20, 20, 0, [[21, 0, 0, 30, [[0, 'D', 0], [20, 'E', 2]], [[22, 10, 0, [[23, 0, 0, 10, [[0, 'F', 0]]]]]]]]],
            [24, 80, 1, [[25, 0, 0, 30, [[0, 'G', 0]]]]],
          ]],
        ]);
        same(view.copy, 'above\\nABC\\tDE\\tF\\tG', 'the copy of nested inline views');
        view.starts('the nested view', view.chars(23), 0, view.chars(23), 1, 'F', 13);
        view.starts('the words after the nested view', view.chars(21, 1), 0, view.chars(25), 1, 'B\\tE\\tG', 7);

        // A list marker goes with the text copied after it.
        view = show([
          [10, 20, 0, 200, [[0, 'Take ', 0], [80, ' north', 6]], [[20, 50, 0, [[21, 0, 0, 30, [[0, 'red', 0]]]]]]],
          [30, 0, 40, 10, [[0, '1.', 0]]],
          [31, 20, 40, 200, [[0, 'See ', 0], [80, ' here', 5]], [[32, 50, 0, [[33, 0, 0, 30, [[0, 'blue', 0]]]]]]],
        ], [30]);
        same(view.copy, 'Take  north\\tred\\n1. See  here\\tblue', 'the copy of a list item');
        view.starts('the words in a list item', view.chars(31, 1), 1, view.chars(31, 1), 5, 'here', 24);

        // It goes there once when the text begins with an inline view.
        view = show([
          [30, 0, 0, 10, [[0, '1.', 0]]],
          [31, 20, 0, 200, [[40, ' here', 1]], [[32, 0, 0, [[33, 0, 0, 30, [[0, 'blue', 0]]]], 1]]],
        ], [30]);
        same(view.copy, '1.  here\\tblue', 'the copy of a list item that begins with an inline view');
        view.starts('the view a list item begins with', view.chars(33), 1, view.chars(33), 4, 'lue', 10);

        // A selection stays as the view it goes past moves among the runs.
        view = show([[11, 0, 0, 300, [[0, 'one', 0], [60, 'two', 4], [120, 'three', 7]], [[20, 30, 0, []]]]]);
        const [one, two] = [view.chars(11), view.chars(11, 1)];
        getSelection().setBaseAndExtent(one, 1, two, 2);
        view.player.apply([['t', 11, 0, 0, 0, 0, [[0, 0, 'one', 0, 0], [40, 0, 'two', 0, 3], [120, 0, 'three', 0, 7]], [],
          null, null, null, [], [], [], ['onetwo', 'three'], [[90, 0, 1, 0]]], ['f', 20, 90, 0, 30, 20]]);
        same(getSelection().toString().replace(/\\s/g, ''), 'netw', 'the selection past a view that moved');

        // So does one that ends in the text itself, between its runs and views:
        // the third run ends a line, and the view goes to and from its end.
        view = show([[11, 0, 0, 300, [[0, 'one', 0], [60, 'two', 4], [120, 'three', 7]], [[20, 30, 0, [[21, 0, 0, 30, [[0, 'red', 0]]]]]]]]);
        const put = (run) => view.player.apply([['t', 11, 0, 0, 0, 0, [[0, 0, 'one', 0, 0], [40, 0, 'two', 0, 3], [120, 0, 'three', 0, 7, null, '\\n']], [],
          null, null, null, [], [], [], [['one', 'twothree'], ['onetwo', 'three'], ['onetwothree', '']][run], [[90, 0, run, 0]]], ['f', 20, 90, 0, 30, 20]]);
        const line = view.player.views.get(11);
        const covers = () => {
          const range = getSelection().getRangeAt(0);
          return [...line.children].filter((child) => range.intersectsNode(child)).map((child) => child.textContent).join(' ');
        };
        for (const [what, from, to, before, after] of [
          ['all of the text', () => [line, 0], () => [line, line.childNodes.length], 'one red two three', 'one two three red'],
          ['the text from its second run', () => [view.chars(11, 1), 0], () => [line, line.childNodes.length], 'two three', 'two three red'],
          ['the text to its view', () => [line, 0], () => [line, 2], 'one red', 'one two three red'],
          ['two runs', () => [line, 2], () => [line, 4], 'two three', 'two three'],
        ]) for (const backward of [false, true]) {
          put(0);
          getSelection().setBaseAndExtent(...(backward ? [...to(), ...from()] : [...from(), ...to()]));
          same(covers(), before, what);
          put(2);
          same(covers(), after, what + ', the view last');
          same(line.getAttribute('aria-label'), 'onetwothreered', 'the name with the view last');
          put(1);
          same(line.getAttribute('aria-label'), 'onetworedthree', 'the name with the view in it');
          const { anchorNode, anchorOffset } = getSelection(), { startContainer, startOffset } = getSelection().getRangeAt(0);
          same(anchorNode === startContainer && anchorOffset === startOffset, !backward, 'whether ' + what + ' is selected forwards');
        }
        document.body.dataset.result = failed.length ? 'failed: ' + failed.join('; ') : 'passed';
      } catch (e) { document.body.dataset.result = 'failed: ' + e.stack; }
    </script>`);
    const html = execFileSync(chromium, ['--headless', '--no-sandbox', '--disable-dev-shm-usage',
      '--disable-gpu', '--no-first-run', '--no-default-browser-check', '--virtual-time-budget=1000',
      '--user-data-dir=' + join(dir, 'profile'), '--dump-dom', pathToFileURL(join(dir, 'index.html')).href],
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); }
});
