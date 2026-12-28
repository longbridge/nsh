// `nsh:canvas`: nsh's `Canvas` (a view drawn with an HTML Canvas 2D
// context, replayed natively), `Path2D` and the classes of the context and
// gradients, on ts-lite (nsh-js's `canvas.rs`).
//
// The context records codes and arguments into a flat list (the recording
// methods and properties that only push are generated from the core's
// specs: `nsh:canvas-ops`, src/canvas.rs); when `draw` returns, Rust reads
// the list (`drawCanvas`) and the core decodes it. Paths and
// gradients are taken as they are when a drawing uses them (`fill(path)`,
// `fillStyle = gradient`), as a browser draws at once.
import {
  canvasHit,
  drawCanvas,
  keptByClear,
  measureText as measureWidth,
  renderCanvas,
  textExtent,
} from "native:nsh-canvas";
import { later } from "nsh:components";
import type { Blob } from "nsh:fetch";
import {
  CanvasContextRecorder,
  CanvasRecorder,
  CanvasState,
  CV_CLIP,
  CV_DRAW_IMAGE,
  CV_FILL,
  CV_FILL_STYLE,
  CV_FILL_TEXT,
  CV_LINE_DASH,
  CV_RESTORE,
  CV_ROUND_RECT,
  CV_SAVE,
  CV_SET_TRANSFORM,
  CV_SHADOW_OFFSET,
  CV_STROKE,
  CV_STROKE_STYLE,
  CV_STROKE_TEXT,
  CV_SVG_PATH,
} from "nsh:canvas-ops";
import { element, prop, spread } from "nsh:rt";
import { keep } from "nsh:dom";
import { AnimatedNode } from "nsh:animated";
import { Cell, renderEffect, track, write } from "nsh-reactive";
import type {
  CanvasContextMethods,
  CanvasNumber,
  CanvasPaint,
  CanvasPath,
  CanvasProperties,
  CanvasProps,
  CanvasSize,
  ImageEncodeOptions,
  TextMetrics,
} from "nsh:decl.d.ts";
import type { Bounds, ImageAsset, JSX } from "nsh:types";

type FillRuleName = "nonzero" | "evenodd";

/** Pushes `values` on recording `r` (unless it is closed). */
function record(r: CanvasRecorder, values: unknown[]): void {
  if (r.closed) return;
  for (const v of values) r.recorded.push(v);
}

/** `roundRect(x, y, w, h, radii = 0)`: one radius, or 2–4 as in CSS
 * `border-radius` (top-left first). */
function roundRect(
  r: CanvasRecorder,
  x: CanvasNumber,
  y: CanvasNumber,
  w: CanvasNumber,
  h: CanvasNumber,
  radii?: CanvasNumber | CanvasNumber[],
): void {
  const list: CanvasNumber[] = [];
  if (Array.isArray(radii)) {
    const all: CanvasNumber[] = radii;
    for (let i = 0; i < all.length && i < 4; i++) list.push(all[i]);
  } else if (radii !== undefined) {
    const one: CanvasNumber = radii;
    list.push(one);
  }
  const get = (i: number): CanvasNumber => {
    const v: CanvasNumber | undefined = i < list.length ? list[i] : undefined;
    return v === undefined ? 0 : v;
  };
  let corners: CanvasNumber[];
  if (list.length >= 4) corners = [get(0), get(1), get(2), get(3)];
  else if (list.length === 3) corners = [get(0), get(1), get(2), get(1)];
  else if (list.length === 2) corners = [get(0), get(1), get(0), get(1)];
  else corners = [get(0), get(0), get(0), get(0)];
  record(r, [CV_ROUND_RECT, x, y, w, h, corners[0], corners[1], corners[2], corners[3]]);
}

/**
 * A path to fill, stroke or clip; `new Path2D("M0 0 L10 10")` takes SVG
 * path data (parsed natively).
 */
export class Path2D extends CanvasRecorder implements CanvasPath {
  constructor(path?: Path2D | string) {
    super();
    if (typeof path === "string") this.recorded.push(CV_SVG_PATH, path);
    else if (path instanceof Path2D) this.addPath(path);
  }

  /** `radii`: one radius, or 2–4 as in CSS `border-radius` (top-left first). */
  roundRect(x: CanvasNumber, y: CanvasNumber, w: CanvasNumber, h: CanvasNumber, radii?: CanvasNumber | CanvasNumber[]): void {
    roundRect(this, x, y, w, h, radii);
  }

  /** Appends `path`'s subpaths. */
  addPath(path: Path2D): void {
    const from = path.recorded.slice();
    for (const v of from) this.recorded.push(v);
  }
}

/**
 * A gradient from `createLinearGradient` / `createRadialGradient` /
 * `createConicGradient`: recorded as `[kind, ...geometry, [offset, color,
 * ...]]`.
 */
export class CanvasGradient {
  private shape: number[];
  private stops: unknown[] = [];

  constructor(shape: number[]) {
    this.shape = shape;
  }

  /** `offset` 0..1; any CSS color. */
  addColorStop(offset: number, color: string): void {
    this.stops.push(Number(offset), String(color));
  }

  /** What a drawing records of it, as it is now. */
  recordedValue(): unknown[] {
    const out: unknown[] = [];
    for (const n of this.shape) out.push(n);
    out.push(this.stops.slice());
    return out;
  }
}

/** A paint as recorded: a gradient's recording, a color or an animated
 * value (interpolating colors) as it is. */
function paint(v: CanvasPaint): unknown {
  if (v instanceof CanvasGradient) return v.recordedValue();
  if (typeof v === "string") return v;
  if (v instanceof AnimatedNode) return v;
  return null;
}

/** `drawImage`'s natural size: NaN, which JSON has no number for. */
const NATURAL: unknown = NaN;

/** What `measureText` gives: the width at once, the font's extent on the
 * line when first read (laying a line out costs more than measuring it). */
class Metrics implements TextMetrics {
  width: number;
  private font: string;
  private numeric: string;
  private text: string;
  private extent: number[] | null = null;

  constructor(font: string, numeric: string, text: string) {
    this.font = font;
    this.numeric = numeric;
    this.text = text;
    this.width = measureWidth(font, numeric, text);
  }

  private lineExtent(): number[] {
    let e = this.extent;
    if (e === null) {
      const parsed: any = JSON.parse(textExtent(this.font, this.numeric, this.text));
      const ascent: number = parsed[0];
      const descent: number = parsed[1];
      e = [ascent, descent];
      this.extent = e;
    }
    return e;
  }

  get fontBoundingBoxAscent(): number {
    return this.lineExtent()[0];
  }

  get fontBoundingBoxDescent(): number {
    return this.lineExtent()[1];
  }
}

/**
 * The 2D context `<Canvas draw>` gets (an HTML Canvas 2D subset). Calls only
 * record operations; the platform draws them after `draw` returns.
 * Coordinates are in points, the origin at the canvas's top left.
 */
export class CanvasRenderingContext2D
  extends CanvasContextRecorder
  implements CanvasPath, CanvasContextMethods, CanvasProperties
{
  /** The canvas's size in points. */
  readonly canvas: { readonly width: number; readonly height: number };
  private stack: CanvasState[] = [];

  constructor(size: CanvasSize) {
    super();
    this.canvas = size;
  }

  get fillStyle(): CanvasPaint {
    return this.state.fillStyle;
  }
  set fillStyle(value: CanvasPaint) {
    this.state.fillStyle = value;
    record(this, [CV_FILL_STYLE, paint(value)]);
  }

  get strokeStyle(): CanvasPaint {
    return this.state.strokeStyle;
  }
  set strokeStyle(value: CanvasPaint) {
    this.state.strokeStyle = value;
    record(this, [CV_STROKE_STYLE, paint(value)]);
  }

  get shadowOffsetX(): number {
    return this.state.shadowOffsetX;
  }
  set shadowOffsetX(value: number) {
    this.state.shadowOffsetX = value;
    record(this, [CV_SHADOW_OFFSET, value, this.state.shadowOffsetY]);
  }

  get shadowOffsetY(): number {
    return this.state.shadowOffsetY;
  }
  set shadowOffsetY(value: number) {
    this.state.shadowOffsetY = value;
    record(this, [CV_SHADOW_OFFSET, this.state.shadowOffsetX, value]);
  }

  /** `radii`: one radius, or 2–4 as in CSS `border-radius` (top-left first). */
  roundRect(x: CanvasNumber, y: CanvasNumber, w: CanvasNumber, h: CanvasNumber, radii?: CanvasNumber | CanvasNumber[]): void {
    roundRect(this, x, y, w, h, radii);
  }

  save(): void {
    this.stack.push(this.state.copy());
    record(this, [CV_SAVE]);
  }

  restore(): void {
    const saved = this.stack.pop();
    if (saved === undefined) return;
    this.state = saved;
    record(this, [CV_RESTORE]);
  }

  resetTransform(): void {
    record(this, [CV_SET_TRANSFORM, 1, 0, 0, 1, 0, 0]);
  }

  /** A copy is kept for `getLineDash`. */
  setLineDash(segments: number[]): void {
    const copy: number[] = [];
    if (Array.isArray(segments)) for (const n of segments) copy.push(Number(n));
    this.state.lineDash = copy;
    record(this, [CV_LINE_DASH, copy.slice()]);
  }

  /** An odd count is repeated, as in canvas. */
  getLineDash(): number[] {
    const d = this.state.lineDash.slice();
    if (d.length % 2 === 1) {
      const n = d.length;
      for (let i = 0; i < n; i++) d.push(d[i]);
    }
    return d;
  }

  fill(path?: Path2D | FillRuleName, rule?: FillRuleName): void {
    this.fillLike(CV_FILL, path, rule);
  }

  stroke(path?: Path2D): void {
    record(this, [CV_STROKE, path instanceof Path2D ? path.recorded.slice() : null]);
  }

  clip(path?: Path2D | FillRuleName, rule?: FillRuleName): void {
    this.fillLike(CV_CLIP, path, rule);
  }

  private fillLike(code: number, path: Path2D | FillRuleName | undefined, rule: FillRuleName | undefined): void {
    if (path instanceof Path2D) {
      record(this, [code, path.recorded.slice(), rule === undefined ? "nonzero" : rule]);
    } else {
      record(this, [code, null, path === undefined ? "nonzero" : path]);
    }
  }

  fillText(text: string, x: CanvasNumber, y: CanvasNumber, maxWidth?: number): void {
    record(this, [CV_FILL_TEXT, String(text), x, y, maxWidth === undefined ? null : maxWidth]);
  }

  strokeText(text: string, x: CanvasNumber, y: CanvasNumber, maxWidth?: number): void {
    record(this, [CV_STROKE_TEXT, String(text), x, y, maxWidth === undefined ? null : maxWidth]);
  }

  /** Measured by the platform's text engine with the current `font`. */
  measureText(text: string): TextMetrics {
    return new Metrics(this.state.font, this.state.fontVariantNumeric, String(text));
  }

  /**
   * Whether (`x`, `y`) (in points, not transformed) is inside `path` under
   * the current transform, or inside the current path; answered natively
   * from what was recorded (after `draw` returned: everything it drew).
   */
  isPointInPath(x: number, y: number, rule?: FillRuleName): boolean;
  isPointInPath(path: Path2D, x: number, y: number, rule?: FillRuleName): boolean;
  isPointInPath(a: Path2D | number, b: number, c?: number | FillRuleName, d?: FillRuleName): boolean {
    if (a instanceof Path2D) return this.hit(a, b, typeof c === "number" ? c : NaN, d === "evenodd", false);
    return this.hit(null, a, b, c === "evenodd", false);
  }

  /**
   * Whether (`x`, `y`) is on the stroke of `path` or the current path, with
   * the current `lineWidth` and `lineCap` (joins as round, no dashes).
   */
  isPointInStroke(x: number, y: number): boolean;
  isPointInStroke(path: Path2D, x: number, y: number): boolean;
  isPointInStroke(a: Path2D | number, b: number, c?: number): boolean {
    if (a instanceof Path2D) return this.hit(a, b, c === undefined ? NaN : c, false, true);
    return this.hit(null, a, b, false, true);
  }

  private hit(path: Path2D | null, x: number, y: number, evenodd: boolean, stroke: boolean): boolean {
    return canvasHit(this.recorded, path === null ? null : path.recorded, Number(x), Number(y), evenodd, stroke);
  }

  createLinearGradient(x0: number, y0: number, x1: number, y1: number): CanvasGradient {
    return new CanvasGradient([0, Number(x0), Number(y0), Number(x1), Number(y1)]);
  }

  createRadialGradient(x0: number, y0: number, r0: number, x1: number, y1: number, r1: number): CanvasGradient {
    return new CanvasGradient([1, Number(x0), Number(y0), Number(r0), Number(x1), Number(y1), Number(r1)]);
  }

  /** `startAngle` in radians, clockwise from the x axis. */
  createConicGradient(startAngle: number, x: number, y: number): CanvasGradient {
    return new CanvasGradient([2, Number(startAngle), Number(x), Number(y)]);
  }

  /**
   * Draws an image (a URL or an imported asset), loaded natively:
   * `(image, dx, dy)` at its natural size, `(image, dx, dy, dw, dh)`, or
   * `(image, sx, sy, sw, sh, dx, dy, dw, dh)` for part of it (source in
   * image pixels).
   */
  drawImage(image: string | ImageAsset, ...args: CanvasNumber[]): void {
    let uri: unknown = null;
    let width: unknown = NATURAL;
    let height: unknown = NATURAL;
    if (typeof image === "string") {
      uri = image;
    } else if (image !== null && image !== undefined) {
      uri = image.url;
      const size = image.size;
      if (size !== null && size !== undefined) {
        if (size.width !== undefined) width = size.width;
        if (size.height !== undefined) height = size.height;
      }
    }
    if (args.length >= 8) {
      const src: CanvasNumber[] = [args[0], args[1], args[2], args[3]];
      record(this, [CV_DRAW_IMAGE, uri, src, args[4], args[5], args[6], args[7]]);
    } else if (args.length >= 4) {
      record(this, [CV_DRAW_IMAGE, uri, null, args[0], args[1], args[2], args[3]]);
    } else {
      const dx: CanvasNumber = args.length > 0 ? args[0] : 0;
      const dy: CanvasNumber = args.length > 1 ? args[1] : 0;
      record(this, [CV_DRAW_IMAGE, uri, null, dx, dy, width, height]);
    }
  }

  /** `draw` returned: what it recorded, kept for hit tests afterwards
   * (`isPointInPath` in a press handler); later calls are ignored. */
  close(): unknown[] {
    this.closed = true;
    return this.recorded;
  }
}

/** An offscreen canvas's context: a clear of the whole canvas drops what it
 * recorded before. */
class OffscreenContext extends CanvasRenderingContext2D {
  clearRect(x: CanvasNumber, y: CanvasNumber, w: CanvasNumber, h: CanvasNumber): void {
    super.clearRect(x, y, w, h);
    const recorded = this.recorded;
    const kept = keptByClear(recorded, this.canvas.width, this.canvas.height);
    if (kept === null) return;
    const out: unknown[] = [];
    for (let i = 0; i < kept.length; i += 2) {
      for (let k = kept[i]; k < kept[i + 1]; k++) out.push(recorded[k]);
    }
    this.recorded = out;
  }
}

/** A size as WebIDL's `[EnforceRange] unsigned long long` reads it: a
 * finite number, truncated, not negative. */
function dimension(value: number, name: string): number {
  const n = Number(value);
  if (!Number.isFinite(n) || n < 0) {
    throw new TypeError(`OffscreenCanvas: ${name} must be a finite number not below 0`);
  }
  return Math.trunc(n);
}

/** A canvas of its own size with no view, rendered into an image by the
 * platform. */
export class OffscreenCanvas {
  /** Its width in points. */
  readonly width: number;
  /** Its height in points. */
  readonly height: number;
  private context: OffscreenContext | null = null;

  /** A canvas `width` × `height` points. */
  constructor(width: number, height: number) {
    this.width = dimension(width, "width");
    this.height = dimension(height, "height");
  }

  /** Its 2D context, the same object each time; `null` for other kinds. */
  getContext(contextId: "2d"): CanvasRenderingContext2D;
  getContext(contextId: string): CanvasRenderingContext2D | null;
  getContext(contextId: string): CanvasRenderingContext2D | null {
    if (contextId !== "2d") return null;
    let context = this.context;
    if (context === null) {
      context = new OffscreenContext({ width: this.width, height: this.height });
      this.context = context;
    }
    return context;
  }

  /** What the context drew as an image (PNG), `scale` pixels per point. */
  convertToBlob(options?: ImageEncodeOptions): Promise<Blob> {
    const recorded: unknown[] = this.context === null ? [] : this.context.recorded;
    const type = options?.type;
    const scale = options?.scale;
    return later<Blob>((): any =>
      renderCanvas(
        recorded,
        this.width,
        this.height,
        type === undefined ? "" : String(type),
        scale === undefined ? null : Number(scale),
      ),
    );
  }
}

/** The props the canvas itself handles. */
const OWN_PROPS: Record<string, number> = { children: 1, draw: 1, onLayout: 1 };

/**
 * A view drawn with a 2D context (HTML Canvas 2D API). `draw` runs once the
 * size is known, and again when the size or the signals it reads change;
 * the platform replays what it recorded natively.
 */
export function Canvas(props: CanvasProps): JSX.Element {
  const node = element("canvas");
  spread(node, props, OWN_PROPS);
  // Read as `any`: merged props (a spread) are read by name, and ts-lite
  // cannot check a function read so.
  const p: any = props;
  const size = new Cell<CanvasSize | null>(null, null, false);
  prop(node, "onLayout", (e: { bounds: Bounds }): void => {
    const w = e.bounds.size.width;
    const h = e.bounds.size.height;
    const current = size.value;
    if (current === null || current.width !== w || current.height !== h) write(size, { width: w, height: h });
    const own: any = p.onLayout;
    if (typeof own === "function") own(e);
  });
  renderEffect((): void => {
    track(size);
    const s = size.value;
    if (s === null) return;
    const cx = new CanvasRenderingContext2D(s);
    // What was recorded is drawn even when `draw` throws (rethrown).
    try {
      const draw: any = p.draw;
      draw(cx, s);
    } finally {
      // (The animated values it reads live as long as it is drawn.)
      const recorded = cx.close();
      keep(node, "drawing", drawCanvas(node.id, recorded) ? recorded : undefined);
    }
  });
  return node;
}
