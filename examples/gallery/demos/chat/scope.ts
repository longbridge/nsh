/** Thrown into what waits in a scope that ends. */
export class Stopped extends Error {}

export type Scope = ReturnType<typeof createScope>;

/** Timers, waits and whatever else goes on by itself, ended together and at once. */
export function createScope() {
  const held = new Set<() => void>();
  let over = false;
  /** Has `stop` run when the scope ends; the function given back takes that off again. */
  const hold = (stop: () => void) => {
    if (over) stop();
    else held.add(stop);
    return () => void held.delete(stop);
  };
  /** Settles when `start` calls back, or throws `Stopped` when the scope ends first. */
  const until = (start: (done: () => void) => () => void) =>
    new Promise<void>((resolve, reject) => {
      if (over) return reject(new Stopped());
      const cancel = start(() => {
        free();
        resolve();
      });
      const free = hold(() => {
        cancel();
        reject(new Stopped());
      });
    });
  return {
    get over() {
      return over;
    },
    hold,
    after: (ms: number, run: () => void) => {
      if (over) return;
      const id = setTimeout(() => {
        free();
        run();
      }, ms);
      const free = hold(() => clearTimeout(id));
    },
    every: (ms: number, run: () => void) => {
      if (over) return;
      const id = setInterval(run, ms);
      hold(() => clearInterval(id));
    },
    wait: (ms: number) =>
      until((done) => {
        const id = setTimeout(done, ms);
        return () => clearTimeout(id);
      }),
    frame: () =>
      until((done) => {
        const id = requestAnimationFrame(() => done());
        return () => cancelAnimationFrame(id);
      }),
    end: () => {
      if (over) return;
      over = true;
      const stops = [...held];
      held.clear();
      stops.forEach((stop) => stop());
    },
  };
}
