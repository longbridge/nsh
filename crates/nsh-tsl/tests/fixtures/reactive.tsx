// The reactive graph (`runtime/reactive.ts`): each check adds a line.
import { batch, computed, mount, signal, Text, View } from "nsh";
import { Cell, Computation, memo, onCleanup, renderEffect, root, Source, track, userEffect, write } from "nsh-reactive";

const lines: string[] = [];
const cell = (v: number): Cell<number> => new Cell<number>(v, null, false);
const get = (c: Cell<number>): number => {
  track(c);
  return c.value;
};

/** What is wrong with the links of `sources`, both ways. */
function broken(sources: Source[]): string {
  for (const s of sources) {
    if (s.observers.length !== s.observerSlots.length) return "lengths of a source";
    for (let i = 0; i < s.observers.length; i++) {
      const o: Computation = s.observers[i];
      if (o.disposed) return "a disposed observer";
      if (o.sources.length !== o.sourceSlots.length) return "lengths of a computation";
      const at = s.observerSlots[i];
      if (o.sources[at] !== s || o.sourceSlots[at] !== i) return "a link's place";
    }
  }
  return "ok";
}

// An owner runs before what it made, though it depends on `item` through a
// memo and its child directly: whatever the order of `item`'s readers, which
// the other readers change, the child never sees an item that is gone.
{
  let wrong = 0;
  let ran = 0;
  for (let others = 0; others < 6; others++) {
    const item = cell(1);
    root((): void => {
      for (let i = 0; i < others; i++) {
        renderEffect((): void => {
          get(item);
        });
      }
      const there = memo<boolean>((): boolean => get(item) % 4 !== 0, null, false);
      renderEffect((): void => {
        if (!there()) return;
        renderEffect((): void => {
          ran++;
          if (get(item) % 4 === 0) wrong++;
        });
      });
    });
    for (let i = 2; i <= 20; i++) write(item, i);
    if (broken([item]) !== "ok") wrong += 1000;
  }
  lines.push(`owner first: ran ${ran}, ${wrong} wrong`);
}

// A memo that stays equal stops there; one read in a batch is up to date.
{
  const a = cell(0);
  let ran = 0;
  const lines2: string[] = [];
  root((): void => {
    const half = memo<number>((): number => Math.floor(get(a) / 2), null, false);
    const next = memo<number>((): number => half() + 1, null, false);
    renderEffect((): void => {
      next();
      ran++;
    });
    write(a, 1);
    lines2.push(`${ran}`);
    batch((): void => {
      write(a, 4);
      lines2.push(`${next()}`);
    });
  });
  write(a, 5);
  lines2.push(`${ran}`);
  write(a, 6);
  lines2.push(`${ran}`);
  lines.push(`memos: ${lines2.join(" ")}`);
}

// Render effects before user effects, each once for a batch.
{
  const [a, b] = [cell(0), cell(0)];
  const log: string[] = [];
  root((): void => {
    userEffect((): void => {
      log.push(`user ${get(a) + get(b)}`);
    });
    renderEffect((): void => {
      log.push(`render ${get(a) + get(b)}`);
    });
  });
  log.length = 0;
  batch((): void => {
    write(a, 1);
    write(b, 2);
    write(a, 3);
  });
  lines.push(`batch: ${log.join(", ")}`);
}

// An error leaves the queue usable.
{
  const a = cell(0);
  let ran = 0;
  root((): void => {
    renderEffect((): void => {
      if (get(a) === 1) throw new Error("no");
    });
    renderEffect((): void => {
      get(a);
      ran++;
    });
  });
  let caught = "";
  try {
    write(a, 1);
  } catch (e) {
    caught = e instanceof Error ? e.message : "?";
  }
  write(a, 2);
  lines.push(`error: ${caught}, ran ${ran}`);
}

// Cleanups, and nothing linked once the root is gone.
{
  const a = cell(0);
  let cleaned = 0;
  let end: (() => void) | null = null;
  root((d: () => void): void => {
    end = d;
    for (let i = 0; i < 10; i++) {
      renderEffect((): void => {
        get(a);
        onCleanup((): void => {
          cleaned++;
        });
      });
    }
  });
  write(a, 1);
  const before = a.observers.length;
  const stop = end as (() => void) | null;
  if (stop !== null) stop();
  write(a, 2);
  lines.push(`dispose: ${before} then ${a.observers.length}, cleaned ${cleaned}`);
}

// Random graphs whose memos read other sources at each run, against the same
// values computed directly.
{
  let seed = 7;
  const rand = (n: number): number => {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    return Math.floor(seed / 65536) % n;
  };
  let bad = 0;
  let links = "ok";
  for (let round = 0; round < 20; round++) {
    const cells: Cell<number>[] = [];
    for (let i = 0; i < 6; i++) cells.push(cell(rand(10)));
    // Memo `k` reads a cell, and by its value one cell or an earlier memo, twice.
    const picks: number[][] = [];
    const memos: (() => number)[] = [];
    const direct = (k: number): number => {
      const p = picks[k];
      const v = cells[p[0]].value;
      const other = k > 0 && v % 2 === 0 ? direct(p[1] % k) : cells[p[1] % 6].value;
      return v + other + cells[p[0]].value;
    };
    let seen: number[] = [];
    const owner = root((d: () => void): (() => void) => {
      for (let k = 0; k < 12; k++) {
        const p = [rand(6), rand(60)];
        picks.push(p);
        memos.push(
          memo<number>(
            (): number => {
              const v = get(cells[p[0]]);
              const other = k > 0 && v % 2 === 0 ? memos[p[1] % k]() : get(cells[p[1] % 6]);
              return v + other + get(cells[p[0]]);
            },
            null,
            false,
          ),
        );
      }
      renderEffect((): void => {
        seen = memos.map((m) => m());
      });
      return d;
    });
    for (let step = 0; step < 40; step++) {
      batch((): void => {
        for (let i = rand(3); i >= 0; i--) write(cells[rand(6)], rand(10));
      });
      for (let k = 0; k < memos.length; k++) if (seen[k] !== direct(k)) bad++;
      const b = broken(cells);
      if (b !== "ok") links = b;
    }
    owner();
    for (const c of cells) if (c.observers.length > 0) links = "left after dispose";
  }
  lines.push(`random: ${bad} wrong, links ${links}`);
}

// Many readers of one signal.
{
  const s = signal(0);
  const all = Array.from({ length: 3000 }, (_, i) => computed(() => s() + i));
  const sum = computed(() => all.reduce((t, c) => t + c(), 0));
  for (let i = 1; i <= 20; i++) s.set(i);
  lines.push(`many: ${sum()}`);
}

mount(() => (
  <View>
    <Each of={lines}>{(line) => <Text>{line()}</Text>}</Each>
  </View>
));
