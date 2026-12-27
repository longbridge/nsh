package com.longbridge.nsh;

/**
 * Coverage for the distances between a view and its window's edges that the safe area and the keyboard inset are
 * measured from ({@link WindowGaps}). Plain JDK, no Android APIs, so it runs on a developer machine or in CI without
 * a device:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/WindowGaps.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/WindowGapsTest.java
 * java -cp target/java-tests com.longbridge.nsh.WindowGapsTest
 * </pre>
 *
 * The numbers are a 780 x 360 dp landscape window at 3x: status bar 72 px, keyboard 744 px, and a focused field the
 * rotation left under the keyboard, so the view root panned the window up by 452 px.
 */
public final class WindowGapsTest {
    public static void main(String[] args) {
        int w = 2340, h = 1080, statusBar = 72, keyboard = 744, pan = 452;

        // A full-window view, not panned.
        int[] gaps = WindowGaps.of(at(0, 0), w, h, at(0, 0), w, h);
        same("a full-window view touches every edge", gaps, 0, 0, 0, 0);
        check("its top inset is the status bar", statusBar - gaps[1] == statusBar);
        check("its keyboard is the keyboard", keyboard - gaps[3] == keyboard);

        // The same view while the window is panned: the root view and this
        // one both sit `pan` higher in the window.
        gaps = WindowGaps.of(at(0, -pan), w, h, at(0, -pan), w, h);
        same("the pan does not move the view away from the window's edges", gaps, 0, 0, 0, 0);
        check("the top inset stays the status bar while panned", Math.max(0, statusBar - gaps[1]) == statusBar);
        check("the keyboard stays the keyboard while panned", Math.max(0, keyboard - gaps[3]) == keyboard);

        // An embedded view below a 168 px toolbar, inset 24 px from the
        // sides and 96 px from the bottom, panned or not.
        int vw = w - 48, vh = h - 168 - 96;
        same("an embedded view's gaps", WindowGaps.of(at(24, 168), vw, vh, at(0, 0), w, h), 24, 168, 24, 96);
        same("an embedded view's gaps while panned",
                WindowGaps.of(at(24, 168 - pan), vw, vh, at(0, -pan), w, h), 24, 168, 24, 96);

        // A pager's pages beside the one shown are measured as they come in:
        // wholly out of the window, and partly.
        same("the page before the one shown", WindowGaps.of(at(-w, 0), w, h, at(0, 0), w, h), 0, 0, 0, 0);
        same("the page after the one shown", WindowGaps.of(at(w, 0), w, h, at(0, 0), w, h), 0, 0, 0, 0);
        same("a page half in", WindowGaps.of(at(-w / 2, 0), w, h, at(0, 0), w, h), 0, 0, 0, 0);
        same("the page above the one shown", WindowGaps.of(at(0, -h), w, h, at(0, 0), w, h), 0, 0, 0, 0);
        same("the page below the one shown", WindowGaps.of(at(0, h), w, h, at(0, 0), w, h), 0, 0, 0, 0);
        same("a page below a panned window", WindowGaps.of(at(0, h - pan), w, h, at(0, -pan), w, h), 0, 0, 0, 0);
        same("a page below a toolbar, beside the one shown",
                WindowGaps.of(at(-w, 168), w, vh, at(0, 0), w, h), 0, 168, 0, h - 168 - vh);
        same("a card out at the right",
                WindowGaps.of(at(w - 100, 168), 300, 200, at(0, 0), w, h), w - 300, 168, 0, h - 368);
        same("a view wider than its window", WindowGaps.of(at(-100, 0), w + 400, h, at(0, 0), w, h), 0, 0, -400, 0);
        // Below a collapsing toolbar, the view reaches out of the window by
        // the toolbar's scroll range: its bottom inset counts that.
        same("a view partly below the window", WindowGaps.of(at(0, 168), w, h, at(0, 0), w, h), 0, 168, 0, -168);

        System.out.println("WindowGapsTest: all passed");
    }

    private static int[] at(int x, int y) {
        return new int[] {x, y};
    }

    private static void same(String name, int[] gaps, int left, int top, int right, int bottom) {
        check(name + " (got " + java.util.Arrays.toString(gaps) + ")",
                gaps[0] == left && gaps[1] == top && gaps[2] == right && gaps[3] == bottom);
    }

    private static void check(String name, boolean ok) {
        if (!ok) throw new AssertionError(name);
        System.out.println("ok - " + name);
    }
}
