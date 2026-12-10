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
      { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 20000, maxBuffer: 1024 * 1024 });
    assert.equal(html.match(/data-result="([^"]*)"/)?.[1], 'passed');
  } finally { await rm(dir, { recursive: true, force: true }); }
});

// A list recycles its cells, so in the DOM they stay where they were made,
// not in their rows' order, and the browser's selection and the copy of it
// follow the DOM: a drag over the rows of a list in a selectable view
// selected them out of order.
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
        // A selectable view (or none) around a scroll view of its own, or
        // a list in its parent's viewport: a plain view whose props say its
        // cells are read in screen order.
        const mount = ({ selectable = true, horizontal = false, page = false } = {}) => {
          const root = document.createElement('div');
          root.className = 'nsh-root';
          root.style.cssText = 'position:absolute;left:0;top:0;width:300px;height:200px;';
          // The selectable view is the one around the list, or one beside it.
          const area = view(100, 'view', 'nsh-v');
          area.style.cssText = 'left:0;top:0;width:300px;height:200px;';
          const beside = view(101, 'view', 'nsh-v');
          const list = view(1, page ? 'view' : 'scroll', page ? 'nsh-v' : 'nsh-v nsh-scroll');
          list.style.cssText = 'left:0;top:0;width:300px;height:200px;';
          list._horizontal = horizontal;
          list._content = horizontal ? [2000, 200] : [300, 2000];
          area.append(list); root.append(area, beside); document.body.append(root);
          const player = Object.create(Player.prototype);
          player.root = root;
          player.views = new Map([[1, list], [100, area], [101, beside]]); player.changedStacks = new Set(); player.removals = [];
          player.appearing = []; player.disappearing = [];
          player.apply([['vp', selectable ? 100 : 101, { pointerEvents: 'auto', hitSlop: [0, 0, 0, 0], role: 'none', selectableView: true }]]);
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
          return { root, list, player, cell, dom, text: (id) => player.views.get(id).querySelector('.nsh-run').firstChild };
        };
        const copied = (player, target) => {
          let out = null;
          player.copyText({ target, preventDefault() {}, clipboardData: { setData: (type, s) => { out = s; } } });
          return out;
        };

        for (const mode of ['vertical', 'horizontal', 'page']) {
          const horizontal = mode === 'horizontal', page = mode === 'page';
          const { root, list, player, cell, dom, text } = mount({ horizontal, page });
          const frame = (row) => horizontal ? [row * 40, 0, 40, 200] : [0, row * 40, 300, 40];
          // Cells made for rows 0 to 3; rows 0 and 1 scrolled away and their
          // cells bound to rows 4 and 5; row 3's cell sticks.
          const rows = [[2, 4], [4, 5], [6, 2], [8, 3]];
          for (const [id, row] of rows) cell(id, 'row ' + row);
          player.apply(rows.flatMap(([id, row]) => [['i', 1, id, null], ['f', id, ...frame(row)]]));
          if (!page) player.apply([['sticky', 1, [[8, 120, 400]]]]);
          player.apply([['f', 4, ...frame(5)]]);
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
          check(dom() === '6,8,2,4', mode + ': dom order under a selection: ' + dom());
          check(player.selectedText() === want, mode + ': selected after rebinding ' + JSON.stringify(player.selectedText()));
          // The selection gone, the next cell bound puts them in order.
          sel.removeAllRanges();
          player.apply([['f', 8, ...frame(7)]]);
          check(dom() === '2,4,6,8', mode + ': dom order after the selection: ' + dom());
          root.remove();
        }

        // Only the cells a scroll recycled move, whichever way it went:
        // the cells around them keep their places (and what a move costs).
        for (const back of [false, true]) {
          const { root, list, player, cell, dom } = mount();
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
          check(dom() === (back ? '12,2,4,6,8,10' : '4,6,8,10,12,2'), 'one cell recycled: dom order: ' + dom());
          check(moved.join() === (back ? '12' : '2'), 'one cell recycled' + (back ? ' scrolling back' : '') + ': moved ' + moved.join());
          root.remove();
        }

        // Outside a selectable view the DOM, which is the paint order, is
        // left alone.
        {
          const { root, player, cell, dom } = mount({ selectable: false });
          const rows = [[2, 4], [4, 5], [6, 2], [8, 3]];
          for (const [id, row] of rows) cell(id, 'row ' + row);
          player.apply(rows.flatMap(([id, row]) => [['i', 1, id, null], ['f', id, 0, row * 40, 300, 40]]));
          check(dom() === '2,4,6,8', 'no selectable view: dom order: ' + dom());
          root.remove();
        }

        // A scroll view's content that overlaps paints in the DOM's order:
        // a view drawn over the texts before it stays after them.
        {
          const { root, player, cell, dom } = mount();
          cell(2, 'first paragraph'); cell(4, 'second paragraph'); cell(6, '');
          player.apply([['i', 1, 2, null], ['f', 2, 0, 8, 300, 40], ['i', 1, 4, null], ['f', 4, 0, 48, 300, 40],
            ['i', 1, 6, null], ['f', 6, 0, 0, 300, 30]]);
          check(dom() === '2,4,6', 'overlapping content: dom order: ' + dom());
          const over = document.elementFromPoint(150, 20);
          check(over === player.views.get(6), 'overlapping content: the view over the text is under it');
          root.remove();
        }

        // A field in a cell keeps the focus as the cells are put in order,
        // where the browser moves a view whole (moveBefore) and where it
        // does not: the cells around the field's move then.
        for (const whole of [true, false]) {
          const { root, list, player, cell, dom } = mount();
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
          check(dom() === '6,8,2,4', 'a focused field (' + (whole ? 'moveBefore' : 'insertBefore') + '): dom order: ' + dom());
          check(document.activeElement === field && !blurred, 'a focused field (' + (whole ? 'moveBefore' : 'insertBefore') + '): it lost the focus');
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
  } finally { await rm(dir, { recursive: true, force: true }); }
});
