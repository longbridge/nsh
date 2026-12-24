// `nsh:globals`: the web globals nsh's apps call that ts-lite has not got,
// as global declarations (a project global file). `requestAnimationFrame`
// callbacks wait here for the next display frame, which `nsh:rt` runs
// (`setFrames`).

// Web types nsh declares (its globals.d.ts) that ts-lite has not got yet:
// placeholders (docs/nsh-integration.md in the ts-lite repository).
type AbortSignal = any;
type Blob = any;
type File = any;

let __nshFrames: Map<number, (time: number) => void> = new Map<number, (time: number) => void>();
let __nshLastFrame = 0;

/** Calls `callback` at the next display frame with the frame's time
 * (`performance.now()` when it began); returns its handle. */
function requestAnimationFrame(callback: (time: number) => void): number {
  __nshLastFrame++;
  __nshFrames.set(__nshLastFrame, callback);
  return __nshLastFrame;
}

/** Withdraws the callback of `handle`, if it has not run. */
function cancelAnimationFrame(handle: number): void {
  __nshFrames.delete(handle);
}

/** Runs the callbacks requested so far with `time`; those they request
 * wait for the next frame. */
function __nshRunFrames(time: number): void {
  const due = __nshFrames;
  __nshFrames = new Map<number, (time: number) => void>();
  due.forEach((f: (time: number) => void): void => {
    f(time);
  });
}

/** Whether callbacks wait for a frame. */
function __nshWantsFrame(): boolean {
  return __nshFrames.size > 0;
}
