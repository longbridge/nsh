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

    private static int clamp(double v, int max) {
        return (int) Math.min(max, Math.max(0, Math.round(v)));
    }

    /**
     * Whether a decode cropped for {@code cover} no longer fits its view, now {@code width} × {@code height}
     * pixels: a larger view, or one of another shape (by more than 1%), shows parts the crop does not hold. A smaller
     * view of the same shape scales the crop down.
     */
    static boolean outdated(Box cover, int width, int height) {
        if (cover == null || !cover.crop || width <= 0 || height <= 0 || cover.width <= 0 || cover.height <= 0) {
            return false;
        }
        double shape = ((double) width * cover.height) / ((double) height * cover.width);
        return width > cover.width + 1 || height > cover.height + 1 || Math.abs(shape - 1) > 0.01;
    }
}
