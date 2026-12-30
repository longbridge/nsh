package com.longbridge.nsh;

import java.util.Arrays;

/**
 * The fold a host gives a view ({@link NshView#setWindowFold}), where it crosses the view: the {@code "division"} the
 * app reads among {@code reservedRegions()}. The fold is the window's, and a host may show the view in one part of the
 * window only: it is cut to the view, and none where they do not meet. Free of Android types so it is testable on a
 * plain JDK. UI thread.
 */
final class WindowFold {
    /** The fold in the window's pixels: left, top, right, bottom; null: none. */
    private int[] bounds;
    /** What {@link #publish} gave last: x, y, width, height in the view's points, or null. */
    private float[] shown;

    /** Sets the fold, in the window's pixels (left, top, right, bottom), or none; whether it changed. */
    boolean set(int[] bounds) {
        if (Arrays.equals(this.bounds, bounds)) return false;
        this.bounds = bounds == null ? null : bounds.clone();
        if (bounds == null) shown = null;
        return true;
    }

    /** There is a fold, wherever it is. */
    boolean any() {
        return bounds != null;
    }

    /**
     * Where it crosses a view at {@code x}, {@code y} in the window, {@code width} by {@code height} pixels, as the view
     * publishes it: x, y, width and height in the view's points ({@code density} pixels each), or null.
     */
    float[] publish(int x, int y, int width, int height, float density) {
        shown = in(x, y, width, height, density);
        return shown;
    }

    /** Whether a view there has it elsewhere than it published last: it moved in the window, or its size changed. */
    boolean moved(int x, int y, int width, int height, float density) {
        return !Arrays.equals(in(x, y, width, height, density), shown);
    }

    private float[] in(int x, int y, int width, int height, float density) {
        if (bounds == null) return null;
        int[] across = cut(bounds[0], bounds[2], x, x + width);
        int[] down = cut(bounds[1], bounds[3], y, y + height);
        if (across == null || down == null) return null;
        return new float[] {
            (across[0] - x) / density, (down[0] - y) / density,
            (across[1] - across[0]) / density, (down[1] - down[0]) / density,
        };
    }

    /**
     * The part of {@code from} to {@code to} between {@code start} and {@code end}, or null. A hinge that hides nothing
     * is a line there: a pixel thick, or it would be no region at all, where it divides the view, not on its edge.
     */
    private static int[] cut(int from, int to, int start, int end) {
        if (from == to) return from > start && from < end ? new int[] {from, from + 1} : null;
        int low = Math.max(from, start), high = Math.min(to, end);
        return low < high ? new int[] {low, high} : null;
    }
}
