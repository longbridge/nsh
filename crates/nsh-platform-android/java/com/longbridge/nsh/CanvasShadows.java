package com.longbridge.nsh;

import java.util.ArrayList;

/**
 * Blurred canvas shadows drawn from cached masks instead of blurred per draw: the keys and the cache of
 * {@link CanvasPainter}'s fill shadows, as {@code nsh-platform-apple} {@code canvas_shadow.rs} does for macOS and iOS.
 *
 * <p>{@code Paint.setShadowLayer} makes Skia blur a mask of the shape each time it is drawn: on a hardware canvas
 * the blur runs on the CPU (RenderThread) and the mask is uploaded as a texture, and Skia's own mask cache is keyed
 * on the shape's position to the subpixel, so shapes that move every frame (a glow on every note of a falling-notes
 * view) blur and upload again every frame, churning CPU and memory. Such a drawing repeats its shapes, and a fill's
 * shadow only depends on the shape and the blur: the painter blurs it once into an {@code ALPHA_8} bitmap (a quarter
 * of an ARGB one) and draws that bitmap with a paint of the shadow's color where the shadow falls, a texture already
 * on the GPU. One mask serves every shadow color and global alpha.
 *
 * <p>A shape is the same when its path, in the painter's device pixels and relative to its bounds' start, matches to
 * 1/64 of a pixel, and where its shadow starts (the bounds' start plus the offset) falls on the same quarter of a
 * pixel: the mask is then drawn at whole pixels, at most an eighth of a pixel from where Skia would blur it. From a
 * deviation of {@link #WHOLE_PIXEL_SIGMA} the mask is placed at the nearest whole pixel: half a pixel is lost in a
 * Gaussian that wide, and a shape moving by fractions of a pixel would otherwise need four masks per axis.
 *
 * <p>Shapes that differ only in the length of straight sides (notes of one width but many heights) share a mask:
 * a band of the shape that only straight lines across it cross casts the same shadow along all but the ends of it,
 * so the key holds the band shrunk to a fixed length and the mask is drawn with its middle row (or column) repeated
 * over the length removed ({@link #prepare}). Without that, every note of another height misses, and a drawing of
 * more than {@link #MAX_ENTRIES} of them cycles through the cache.
 *
 * <p>Limits: {@link #MAX_ENTRIES} masks and {@link #MAX_PIXELS} pixels, the least recently drawn going first. When a
 * drawing repeats more shapes than that, a miss does not push out a mask drawn within {@link #IN_USE_NANOS}: that
 * shape keeps Skia's shadow layer, so the masks kept keep hitting instead of every shape paying for a blur and for a
 * mask that is gone before it is drawn again. Paths of more than {@link #MAX_ELEMENTS} elements (comparing them
 * costs about what the blur does) and masks larger than {@link #MAX_SIDE} a side (a backdrop-sized shadow, drawn
 * once, not repeated) are not cached.
 *
 * <p>One cache for the UI thread ({@link #UI}), shared by every {@link CanvasBox}: the limits are per process, as
 * Apple's are per thread, so many canvases do not multiply them, and an animation's shapes repeat across canvases
 * too. Offscreen renders paint once on their own thread and keep Skia's shadows. {@link Caches} lets go of the masks
 * under memory pressure ({@link #clearCaches}); display lists still drawing one keep it until they are replaced.
 *
 * <p>Plain JDK: the masks are opaque objects here (the painter's {@code Bitmap}s), so the keys and the eviction are
 * tested without Android ({@code CanvasShadowsTest}). One thread.
 */
final class CanvasShadows {
    /** Shapes with more path elements keep Skia's shadow layer. */
    static final int MAX_ELEMENTS = 256;
    /** Masks kept, and their pixels (bytes, as {@code ALPHA_8}). */
    static final int MAX_ENTRIES = 128;
    static final long MAX_PIXELS = 8L << 20;
    /** A larger mask keeps Skia's shadow layer. */
    static final int MAX_SIDE = 1024;
    /** Deviations (device pixels) from which masks are placed at whole pixels (Apple's blur of 24). */
    static final float WHOLE_PIXEL_SIGMA = 12;
    /** A mask drawn this recently is in use and is not evicted for another. */
    static final long IN_USE_NANOS = 250_000_000L;

    /** Path verbs of a {@link Shape}. */
    static final int MOVE = 0, LINE = 1, QUAD = 2, CUBIC = 3, CLOSE = 4;

    /** The UI thread's cache. */
    static final CanvasShadows UI = new CanvasShadows();

    /** Lets go of the UI thread's masks ({@link Caches}, UI thread). */
    static void clearCaches() {
        UI.clear();
    }

    /**
     * A path's elements as the painter adds them to its {@code Path}, in view space (the canvas transform applied):
     * Android's {@code PathIterator} is API 34, and these arrays are allocated once per painter.
     */
    static final class Shape {
        final int[] verbs = new int[MAX_ELEMENTS];
        final float[] points = new float[MAX_ELEMENTS * 6];
        int verbCount, pointCount;
        /** More than {@link #MAX_ELEMENTS} elements: not cached. */
        boolean overflow;

        void reset() {
            verbCount = 0;
            pointCount = 0;
            overflow = false;
        }

        /** Adds an element of `verb` with its `n` points from `pts` (x, y pairs). */
        void add(int verb, float[] pts, int n) {
            if (verbCount == MAX_ELEMENTS) {
                overflow = true;
                return;
            }
            verbs[verbCount++] = verb;
            for (int k = 0; k < 2 * n; k++) points[pointCount++] = pts[k];
        }
    }

    static final class Entry {
        final int[] key;
        final int hash;
        /** The blurred mask (a {@code Bitmap}) and how far it reaches past the shape's bounds. */
        final Object mask;
        final int margin;
        final int pixels;
        long used, usedAt;

        Entry(int[] key, int hash, Object mask, int margin, int pixels) {
            this.key = key;
            this.hash = hash;
            this.mask = mask;
            this.margin = margin;
            this.pixels = pixels;
        }
    }

    private final ArrayList<Entry> entries = new ArrayList<>();
    private long pixels, clock;

    // The last {@link #prepare}d shadow, read by the painter.
    /**
     * The key: verbs and coordinates (1/64 pixels from the bounds' start, bands shrunk), then {@link #TRAILER} words:
     * the rule, deviation, quarters and the bands' middle rows.
     */
    final int[] key = new int[MAX_ELEMENTS * 7 + TRAILER];
    static final int TRAILER = 6;
    int keyLength, hash;
    /** The whole pixel and quarter where the shadow's bounds start, and the mask's margin and size. */
    int originX, originY, quarterX, quarterY, margin, maskWidth, maskHeight;
    /**
     * Stretchable bands ({@link #prepare}): the mask's column and row repeated, -1 for none, and how many more times
     * they are drawn.
     */
    int bandColumn, bandRow, extraX, extraY;

    // Scratch, so that a lookup allocates nothing: the points in device pixels, one axis's values sorted, and the
    // gaps between them that segments block.
    private final float[] device = new float[MAX_ELEMENTS * 6];
    private final float[] sorted = new float[MAX_ELEMENTS * 3];
    private final int[] blocked = new int[MAX_ELEMENTS * 3 + 1];
    private float gapLow, gapHigh;

    /**
     * Keys the shadow of filling `shape` at `scale` device pixels per view point, blurred by `sigma` device pixels and
     * moved by `offsetX`, `offsetY` device pixels. False when it is not cached: a long path, a large or non-finite
     * one.
     *
     * <p>Stretchable bands: a row of a Gaussian shadow depends only on the shape within three deviations of it. Where
     * a horizontal band of the shape is crossed by vertical lines only (the straight sides of a rectangle or rounded
     * rectangle between its corners), every shadow row farther than {@code pad = ceil(3 sigma) + 1} from both of the
     * band's ends is the same. A band longer than {@code 2 pad + 1} by at least a whole pixel is shrunk in the key
     * to {@code 2 pad + 1} plus the quarter of a pixel (whole pixel for wide blurs) its length had past whole pixels:
     * so the shape's far edge keeps its phase, and the length removed ({@link #extraY}) is whole pixels. The mask
     * of that shorter shape is drawn in three slices, its middle row ({@link #bandRow}) repeated over the length
     * removed. The same across (vertical bands crossed by horizontal lines only): together nine slices. Notes of
     * one width, corners and blur but any height then share a mask.
     */
    boolean prepare(Shape shape, float scale, float sigma, boolean evenOdd, float offsetX, float offsetY) {
        if (shape.overflow || shape.pointCount == 0 || !(sigma >= 0) || Float.isInfinite(sigma)) return false;
        int count = shape.pointCount;
        float[] d = device;
        for (int k = 0; k < count; k++) {
            d[k] = shape.points[k] * scale;
            if (d[k] != d[k]) return false;
        }
        float minX = min(d, count, 0), minY = min(d, count, 1);
        float width = max(d, count, 0) - minX, height = max(d, count, 1) - minY;
        // Also false for NaN and infinities.
        if (!(width >= 0 && height >= 0 && width < 1e7f && height < 1e7f)) return false;
        int steps = sigma >= WHOLE_PIXEL_SIGMA ? 1 : 4;
        int pad = (int) Math.ceil(sigma * 3) + 1;
        float bandX = shrink(shape, 0, pad, steps), bandY = shrink(shape, 1, pad, steps);
        // Where the bands start in the key's 1/64 pixels (the shapes' starts do not move).
        int lowX = Math.round((gapLowX - minX) * 64), lowY = Math.round((gapLowY - minY) * 64);
        width = max(d, count, 0) - minX;
        height = max(d, count, 1) - minY;
        int m = margin(sigma);
        if (!(width + 2 * m + 1 <= MAX_SIDE && height + 2 * m + 1 <= MAX_SIDE)) return false;
        float startX = minX + offsetX, startY = minY + offsetY;
        if (!(Math.abs(startX) < 1e7f && Math.abs(startY) < 1e7f)) return false;
        long px = phase(startX, steps), py = phase(startY, steps);
        originX = (int) (px >> 8);
        quarterX = (int) (px & 0xff);
        originY = (int) (py >> 8);
        quarterY = (int) (py & 0xff);
        margin = m;
        maskWidth = (int) Math.ceil(width + 2 * m + 1);
        maskHeight = (int) Math.ceil(height + 2 * m + 1);
        // The middle of each band, from the key's own quantities (all multiples of 1/128 of a pixel).
        bandColumn = extraX > 0 ? (int) Math.floor(m + quarterX / 4f + lowX / 64f + bandX / 2) : -1;
        bandRow = extraY > 0 ? (int) Math.floor(m + quarterY / 4f + lowY / 64f + bandY / 2) : -1;
        int n = 0, at = 0;
        for (int v = 0; v < shape.verbCount; v++) {
            int verb = shape.verbs[v];
            key[n++] = verb;
            int points = verb == MOVE || verb == LINE ? 1 : verb == QUAD ? 2 : verb == CUBIC ? 3 : 0;
            for (int k = 0; k < points; k++) {
                key[n++] = Math.round((d[at++] - minX) * 64);
                key[n++] = Math.round((d[at++] - minY) * 64);
            }
        }
        key[n++] = evenOdd ? 1 : 0;
        key[n++] = Math.round(sigma * 16);
        key[n++] = quarterX;
        key[n++] = quarterY;
        key[n++] = bandColumn;
        key[n++] = bandRow;
        keyLength = n;
        int h = 1;
        for (int k = 0; k < n; k++) h = 31 * h + key[k];
        hash = h;
        return true;
    }

    /** Where the shrunk bands start (device pixels). */
    private float gapLowX, gapLowY;

    /**
     * Shrinks the longest stretchable band of `axis` (0: x, 1: y) in {@link #device}, if one is long enough; sets
     * {@link #extraX} or {@link #extraY} to the whole pixels removed (0: none) and returns the band's new length.
     */
    private float shrink(Shape shape, int axis, int pad, int steps) {
        if (axis == 0) extraX = 0;
        else extraY = 0;
        if (!band(shape, axis)) return 0;
        float length = 2 * pad + 1;
        double over = (double) gapHigh - gapLow - length;
        int extra = (int) Math.floor(over);
        double part = Math.rint((over - extra) * steps);
        if (part >= steps) {
            extra++;
            part = 0;
        }
        if (extra < 1) return 0;
        float band = length + (float) (part / steps);
        float[] d = device;
        float low = gapLow, high = gapHigh;
        for (int k = axis; k < shape.pointCount; k += 2) {
            if (d[k] >= high) d[k] = low + band + (d[k] - high);
        }
        if (axis == 0) {
            extraX = extra;
            gapLowX = low;
        } else {
            extraY = extra;
            gapLowY = low;
        }
        return band;
    }

    /**
     * The longest gap between the values of `axis` of {@link #device}'s points that only straight lines across it
     * (constant on the other axis, to 1/64 of a pixel) cross: in {@link #gapLow}, {@link #gapHigh}. False for none.
     * Every other segment (a slanted line, a curve with its control points, a subpath's closing line, explicit or
     * not) blocks the gaps between its least and greatest value.
     */
    boolean band(Shape shape, int axis) {
        int count = shape.pointCount / 2;
        float[] d = device, v = sorted;
        for (int k = 0; k < count; k++) v[k] = d[2 * k + axis];
        java.util.Arrays.sort(v, 0, count);
        int distinct = 0;
        for (int k = 0; k < count; k++) {
            if (distinct == 0 || v[k] != v[distinct - 1]) v[distinct++] = v[k];
        }
        if (distinct < 2) return false;
        java.util.Arrays.fill(blocked, 0, distinct + 1, 0);
        int other = 1 - axis;
        int at = 0, current = -1, start = -1;
        for (int i = 0; i < shape.verbCount; i++) {
            int verb = shape.verbs[i];
            if (verb == MOVE) {
                if (current >= 0) segment(current, start, axis, other, distinct);
                current = start = at++;
            } else if (verb == LINE) {
                if (current >= 0) segment(current, at, axis, other, distinct);
                current = at++;
            } else if (verb == QUAD || verb == CUBIC) {
                int last = at + (verb == QUAD ? 1 : 2);
                // A curve blocks what its start, control points and end span.
                float lo = Float.POSITIVE_INFINITY, hi = Float.NEGATIVE_INFINITY;
                if (current >= 0) lo = hi = d[2 * current + axis];
                for (int k = at; k <= last; k++) {
                    float x = d[2 * k + axis];
                    if (x < lo) lo = x;
                    if (x > hi) hi = x;
                }
                block(lo, hi, distinct);
                current = last;
                at = last + 1;
            } else if (current >= 0) {
                segment(current, start, axis, other, distinct);
                current = start;
            }
        }
        if (current >= 0) segment(current, start, axis, other, distinct);
        int depth = 0;
        float best = 0;
        boolean found = false;
        for (int k = 0; k + 1 < distinct; k++) {
            depth += blocked[k];
            if (depth == 0 && v[k + 1] - v[k] > best) {
                best = v[k + 1] - v[k];
                gapLow = v[k];
                gapHigh = v[k + 1];
                found = true;
            }
        }
        return found;
    }

    /** The line from point `a` to point `b` blocks what it spans unless it is straight across `axis`. */
    private void segment(int a, int b, int axis, int other, int distinct) {
        float[] d = device;
        if (Math.abs(d[2 * a + other] - d[2 * b + other]) <= 1 / 64f) return;
        float p = d[2 * a + axis], q = d[2 * b + axis];
        block(Math.min(p, q), Math.max(p, q), distinct);
    }

    /** Marks the gaps between the values `lo` and `hi` (both among {@link #sorted}'s) blocked. */
    private void block(float lo, float hi, int distinct) {
        if (!(lo < hi)) return;
        int a = java.util.Arrays.binarySearch(sorted, 0, distinct, lo);
        int b = java.util.Arrays.binarySearch(sorted, 0, distinct, hi);
        if (a < 0 || b < 0) return;
        blocked[a]++;
        blocked[b]--;
    }

    private static float min(float[] d, int count, int axis) {
        float m = Float.POSITIVE_INFINITY;
        for (int k = axis; k < count; k += 2) if (d[k] < m) m = d[k];
        return m;
    }

    private static float max(float[] d, int count, int axis) {
        float m = Float.NEGATIVE_INFINITY;
        for (int k = axis; k < count; k += 2) if (d[k] > m) m = d[k];
        return m;
    }

    /** How far past a shape its shadow mask reaches for a deviation of `sigma` (three deviations and room). */
    static int margin(float sigma) {
        return (int) Math.ceil(sigma * 3) + 2;
    }

    /**
     * The whole pixel at or below `at` and the quarter of a pixel past it (0–3), in `steps` per pixel (4, or 1 for
     * whole pixels), rounded to the nearest step: a start rounded up to the next pixel is that pixel's step 0.
     * Packed as {@code pixel << 8 | quarter}, so a lookup allocates nothing.
     */
    static long phase(float at, int steps) {
        double floor = Math.floor(at);
        double step = Math.rint((at - floor) * steps);
        long pixel = (long) floor;
        if (step >= steps) return (pixel + 1) << 8;
        return (pixel << 8) | (long) (step * 4 / steps);
    }

    /** The mask of the last prepared key, marked drawn at `now`; null when it is not cached. */
    Entry find(long now) {
        clock++;
        for (int k = 0, n = entries.size(); k < n; k++) {
            Entry e = entries.get(k);
            if (e.hash != hash || e.key.length != keyLength) continue;
            boolean same = true;
            for (int j = 0; j < keyLength && same; j++) same = e.key[j] == key[j];
            if (same) {
                e.used = clock;
                e.usedAt = now;
                return e;
            }
        }
        return null;
    }

    /**
     * Whether a mask of `pixels` may go in at `now`: it fits, or the masks it would push out (least recently drawn
     * first) are all out of use. Masks are marked drawn in the order of the clock, so those out of use are the
     * least recently drawn ones: it fits once all of them go, or not without pushing out one in use.
     */
    boolean admits(int pixels, long now) {
        int count = entries.size() + 1;
        long total = this.pixels + pixels;
        if (count <= MAX_ENTRIES && total <= MAX_PIXELS) return true;
        for (int k = 0, n = entries.size(); k < n; k++) {
            Entry e = entries.get(k);
            if (now - e.usedAt >= IN_USE_NANOS) {
                count--;
                total -= e.pixels;
            }
        }
        return count <= MAX_ENTRIES && total <= MAX_PIXELS;
    }

    /** Keeps `mask` for the last prepared key, drawn at `now`, pushing out the least recently drawn past the limits. */
    Entry insert(Object mask, int pixels, long now) {
        Entry entry = new Entry(java.util.Arrays.copyOf(key, keyLength), hash, mask, margin, pixels);
        entry.used = ++clock;
        entry.usedAt = now;
        entries.add(entry);
        this.pixels += pixels;
        while (entries.size() > MAX_ENTRIES || this.pixels > MAX_PIXELS) {
            int oldest = 0;
            for (int k = 1, n = entries.size(); k < n; k++) {
                if (entries.get(k).used < entries.get(oldest).used) oldest = k;
            }
            Entry e = entries.get(oldest);
            int last = entries.size() - 1;
            entries.set(oldest, entries.get(last));
            entries.remove(last);
            this.pixels -= e.pixels;
        }
        return entry;
    }

    int size() {
        return entries.size();
    }

    long pixels() {
        return pixels;
    }

    void clear() {
        entries.clear();
        pixels = 0;
    }
}
