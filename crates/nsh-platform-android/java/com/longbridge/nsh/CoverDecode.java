package com.longbridge.nsh;

/**
 * The size and part a covering image decodes at. A view that an image covers ({@code objectFit: cover}) shows it
 * scaled until it fills both of the view's sides, so an image of another shape than the view (a tall screenshot in a
 * wide card) needs a longer side past the view's own to stay sharp; the decode then keeps only the part the view
 * shows ({@link #visiblePart}), so it costs about the view's pixels.
 */
final class CoverDecode {
    /** The longest side and the decoded size a covering decode grows to. */
    static final int MAX_SIDE = 8192;
    static final long MAX_BYTES = 64L << 20;

    private CoverDecode() {}

    /** A view an image covers, in pixels, and its {@code objectPosition} ({@link #place}). */
    static final class Box {
        final int width, height;
        final float x, y;
        final int flags;
        /**
         * The image is placed by fractions of the free space only: the view shows the same part of it at any size
         * of its shape, and the decode keeps only that part. Lengths move the image by pixels: the whole image is
         * decoded.
         */
        final boolean crop;

        Box(int width, int height, float x, float y, int flags) {
            this(width, height, x, y, flags, relative(x, flags) && relative(y, flags >> 2));
        }

        private Box(int width, int height, float x, float y, int flags, boolean crop) {
            this.width = width;
            this.height = height;
            this.x = x;
            this.y = y;
            this.flags = flags;
            this.crop = crop;
        }

        /** A view whose decode keeps the whole image. */
        static Box whole(int width, int height) {
            return new Box(width, height, 0.5f, 0.5f, 2 | (2 << 2), false);
        }

        private static boolean relative(float value, int flags) {
            return (flags & 2) != 0 || value == 0;
        }

        /** Its part of an image's cache key: each size, and each position of a cropped decode, is its own image. */
        String key() {
            return crop ? "c" + width + "x" + height + "p" + x + "," + y + "," + flags : "c" + width + "x" + height;
        }

        @Override public boolean equals(Object o) {
            if (!(o instanceof Box)) return false;
            Box b = (Box) o;
            return width == b.width && height == b.height && x == b.x && y == b.y && flags == b.flags && crop == b.crop;
        }

        @Override public int hashCode() {
            return key().hashCode();
        }
    }

    /**
     * Where content starts along one axis, {@code free} pixels being the view's size less the content's (negative
     * when it overflows): {@code value} from the start or end edge ({@code flags} bit 1), in pixels or ({@code
     * flags} bit 2) as a fraction of the free space, as CSS's {@code object-position} places it. Shared with
     * {@link ImageBox}'s drawing, so a crop is the part it shows.
     */
    static float place(float free, float value, int flags) {
        float d = (flags & 2) != 0 ? value * free : value;
        return (flags & 1) != 0 ? free - d : d;
    }

    /**
     * The longer side to decode a {@code width} × {@code height} image at, for a view {@code maxPx} long on its
     * longer side that the image covers when {@code cover} is not null. Never below {@code maxPx}; at most
     * {@link #MAX_SIDE} past it.
     */
    static int side(int maxPx, Box cover, int width, int height) {
        if (maxPx <= 0 || cover == null || cover.width <= 0 || cover.height <= 0 || width <= 0 || height <= 0) {
            return maxPx;
        }
        double fill = Math.max((double) cover.width / width, (double) cover.height / height);
        double side = Math.ceil(Math.max(width, height) * fill);
        return Math.max(maxPx, (int) Math.min(side, MAX_SIDE));
    }

    /**
     * The power-of-two sample size that keeps a {@code width} × {@code height} image at least {@link #side} long. A
     * covering decode, which can ask for more than the view's side, also stays within {@link #MAX_SIDE} and
     * {@link #MAX_BYTES} (ARGB_8888).
     */
    static int sample(int width, int height, int maxPx, Box cover) {
        int side = side(maxPx, cover, width, height);
        int longest = Math.max(width, height);
        int sample = 1;
        // Power-of-two downsampling while the result stays at least `side`.
        while (side > 0 && longest / (sample * 2) >= side) sample *= 2;
        if (side > maxPx) {
            while (longest / sample > MAX_SIDE || (long) (width / sample) * (height / sample) * 4 > MAX_BYTES) {
                sample *= 2;
            }
        }
        return sample;
    }

    /**
     * The exact size to decode a {@code width} × {@code height} image covering {@code cover} at: its longer side
     * {@link #side} (never past the image's own), within {@link #MAX_BYTES} (ARGB_8888). Null when the image does not
     * cover the view, so it keeps its power-of-two {@link #sample} size: power-of-two sampling alone leaves a covering
     * decode up to twice as large on each side as it needs.
     */
    static int[] size(int width, int height, int maxPx, Box cover) {
        if (maxPx <= 0 || cover == null || cover.width <= 0 || cover.height <= 0 || width <= 0 || height <= 0) {
            return null;
        }
        int side = side(maxPx, cover, width, height);
        double f = Math.min(1.0, (double) side / Math.max(width, height));
        double bytes = width * f * (height * f) * 4;
        if (bytes > MAX_BYTES) f *= Math.sqrt(MAX_BYTES / bytes);
        int w = Math.max(1, (int) Math.round(width * f)), h = Math.max(1, (int) Math.round(height * f));
        // Rounding up can pass the byte limit by a row or a column.
        while ((long) w * h * 4 > MAX_BYTES) {
            if (w >= h) w--;
            else h--;
        }
        return new int[] {w, h};
    }

    /**
     * The part of a {@code width} × {@code height} image that {@code cover} shows, as {@code {left, top, width,
     * height}} in the image's pixels, placed as {@link ImageBox} places it. Null when the image is not cropped: the
     * box keeps the whole image ({@link Box#crop}), the image leaves a gap in the view (a fraction past 0–100%), or
     * the view shows all of it.
     */
    static int[] visiblePart(int width, int height, Box cover) {
        if (cover == null || !cover.crop || width <= 0 || height <= 0 || cover.width <= 0 || cover.height <= 0) {
            return null;
        }
        double scale = Math.max((double) cover.width / width, (double) cover.height / height);
        double fittedW = width * scale, fittedH = height * scale;
        double x = -place((float) (cover.width - fittedW), cover.x, cover.flags);
        double y = -place((float) (cover.height - fittedH), cover.y, cover.flags >> 2);
        // Half a pixel of rounding either way.
        if (x < -0.5 || y < -0.5 || x + cover.width > fittedW + 0.5 || y + cover.height > fittedH + 0.5) return null;
        int left = clamp(x / scale, width), top = clamp(y / scale, height);
        int w = Math.max(1, clamp(cover.width / scale, width - left));
        int h = Math.max(1, clamp(cover.height / scale, height - top));
        return w < width || h < height ? new int[] {left, top, w, h} : null;
    }

    /**
     * The size to decode {@code part} ({@link #visiblePart}, which spans {@code cover}) at: the view's pixels, never
     * past the part's own, within {@link #MAX_BYTES} (ARGB_8888).
     */
    static int[] partSize(int[] part, Box cover) {
        double f = Math.min(1.0, Math.max((double) cover.width / part[2], (double) cover.height / part[3]));
        double bytes = part[2] * f * (part[3] * f) * 4;
        if (bytes > MAX_BYTES) f *= Math.sqrt(MAX_BYTES / bytes);
        int w = Math.max(1, (int) Math.floor(part[2] * f)), h = Math.max(1, (int) Math.floor(part[3] * f));
        return new int[] {w, h};
    }

    /** The power-of-two sample size that keeps {@code part} at least {@code size} ({@link #partSize}). */
    static int partSample(int[] part, int[] size) {
        int sample = 1;
        while (part[2] / (sample * 2) >= size[0] && part[3] / (sample * 2) >= size[1]) sample *= 2;
        return sample;
    }

    /**
     * How a {@code bw} × {@code bh} picture of {@code crop} ({@link Images.Image#crop}) is drawn in a {@code w} ×
     * {@code h} cover view placing its image at {@code x}, {@code y} ({@link #place}): the whole image fitted, then
     * the part kept within it, as {@code {scaleX, scaleY, translateX, translateY}}. The view shows the right part of
     * the image while the crop holds it ({@link #holds}), and nothing where the crop falls short of the view.
     */
    static float[] cropMatrix(float[] crop, float bw, float bh, float w, float h, float x, float y, int flags) {
        float scale = Math.max(w / crop[0], h / crop[1]);
        return new float[] {
            crop[4] / bw * scale,
            crop[5] / bh * scale,
            place(w - crop[0] * scale, x, flags) + crop[2] * scale,
            place(h - crop[1] * scale, y, flags >> 2) + crop[3] * scale,
        };
    }

    /**
     * Whether {@code crop} ({@link Images.Image#crop}) still holds what a {@code w} × {@code h} cover view shows,
     * its image placed at {@code x}, {@code y} ({@link #place}): the part the view shows lies within the crop, and
     * needs no more pixels than the crop has unless the source has none to give ({@code sharper} false). A view
     * shrinking along the axis the crop cut keeps showing a part of it.
     */
    static boolean holds(float[] crop, boolean sharper, int w, int h, float x, float y, int flags) {
        double scale = Math.max((double) w / crop[0], (double) h / crop[1]);
        double fittedW = crop[0] * scale, fittedH = crop[1] * scale;
        double fx = place((float) (w - fittedW), x, flags), fy = place((float) (h - fittedH), y, flags >> 2);
        // The part shown, in the whole decode's pixels.
        double x0 = Math.max(0, -fx) / scale, y0 = Math.max(0, -fy) / scale;
        double x1 = Math.min(fittedW, w - fx) / scale, y1 = Math.min(fittedH, h - fy) / scale;
        // A pixel of rounding either way.
        boolean inside = x0 >= crop[2] - 1 && y0 >= crop[3] - 1 && x1 <= crop[2] + crop[4] + 1 && y1 <= crop[3] + crop[5] + 1;
        return inside && (!sharper || scale <= 1.01);
    }

    /**
     * Whether a view shows a crop that no longer holds it ({@link #holds}): never for an image not {@code shown}
     * (loading, or failed), one not {@code covering} its view, or a whole decode ({@code crop} null: an SVG, a GIF
     * played as a movie, a position with lengths or leaving a gap, an image of the view's shape).
     */
    static boolean stale(boolean shown, boolean covering, float[] crop, boolean sharper, int w, int h, float x, float y,
            int flags) {
        return shown && covering && crop != null && w > 0 && h > 0 && !holds(crop, sharper, w, h, x, y, flags);
    }

    /** How long a view keeps one size before its stale crop decodes again ({@link Refresh}). */
    static final long SETTLE_MS = 150;

    /**
     * When a cropped cover image decodes again for its view: after its view rested for {@link #SETTLE_MS} since its
     * last change, only while what it shows is {@link #stale}, and never while a load of it runs (the next change or
     * that load's end looks again). A size animated or dragged frame by frame decodes once, when it rests.
     */
    static final class Refresh {
        private int generation;

        /** The view changed: the generation to settle after {@link #SETTLE_MS} when it is {@code stale}, else -1. */
        int changed(boolean stale) {
            generation = (generation + 1) & Integer.MAX_VALUE;
            return stale ? generation : -1;
        }

        /** Settle {@code generation} is due: whether to decode again now. */
        boolean settled(int generation, boolean stale, boolean loading) {
            return generation == this.generation && stale && !loading;
        }
    }

    private static int clamp(double v, int max) {
        return (int) Math.min(max, Math.max(0, Math.round(v)));
    }
}
