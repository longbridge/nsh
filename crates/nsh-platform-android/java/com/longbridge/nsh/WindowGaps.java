package com.longbridge.nsh;

/**
 * Between a view and its window's edges, which the safe area and the keyboard inset are measured from ({@link
 * NshView}). Plain arithmetic, so it can be tested without a device.
 *
 * <p>{@code View.getLocationInWindow} includes the window's pan: when a layout leaves the focused view under the
 * keyboard (a rotation with the keyboard up), the view root scrolls the whole window up to show it, and every
 * view's location in the window moves up with it, the root view's included. The insets do not move: the system bars
 * and the keyboard stay where they are on the screen. Measured from the location alone, the pan would count as the
 * view sitting under the status bar and above the keyboard: a taller top inset and a shorter keyboard, by the pan.
 * Measured from the root view's location, it cancels out.
 *
 * <p>A host can lay a view out beside its window and move it in later without another layout (the pages of a {@code
 * ViewPager2}), which tells the view nothing. Measured where it is, such a view would keep an inset as wide as its
 * distance from the window. It is measured at the place inside the window nearest to it instead, where a page comes to
 * rest.
 */
final class WindowGaps {
    private WindowGaps() {}

    /**
     * Between the view and its window's edges (px: left, top, right, bottom): those of the place nearest to the view
     * inside the window when it is out of it sideways, wholly or in part, or wholly above or below. A view that is
     * partly above or below keeps its own distances, negative on that side: below a collapsing toolbar a view is laid
     * out taller than what shows of it, and its bottom inset counts what is out of the window.
     *
     * @param at the view's location in the window ({@code getLocationInWindow})
     * @param rootAt the root view's location in the window, which is the window's pan (0, -scroll)
     */
    static int[] of(int[] at, int width, int height, int[] rootAt, int rootWidth, int rootHeight) {
        int left = inside(at[0] - rootAt[0], width, rootWidth), top = at[1] - rootAt[1];
        if (top >= rootHeight || top + height <= 0) top = inside(top, height, rootHeight);
        return new int[] {left, top, rootWidth - left - width, rootHeight - top - height};
    }

    /**
     * The place nearest to {@code at} where a view {@code size} px long is inside a window {@code window} px long: the
     * window's start when the view is longer than the window.
     */
    private static int inside(int at, int size, int window) {
        return Math.max(0, Math.min(at, window - size));
    }
}
