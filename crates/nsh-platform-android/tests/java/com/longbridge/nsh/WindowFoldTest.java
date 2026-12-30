package com.longbridge.nsh;

import java.util.Arrays;

/**
 * Where a host's fold crosses the view ({@link WindowFold}): cut to the view, none where they do not meet, following
 * the view as it moves, and none once the fold goes. Runs on a plain JDK.
 */
public final class WindowFoldTest {
    private static final float DENSITY = 2;

    public static void main(String[] args) {
        WindowFold fold = new WindowFold();
        check("no fold", fold.publish(0, 0, 1000, 2000, DENSITY), null);
        check("no fold, nothing moves", fold.moved(500, 0, 1000, 2000, DENSITY), false);

        // A hinge that hides nothing across a view that fills the window: a line a pixel thick.
        check("a new fold", fold.set(new int[] {0, 1000, 1000, 1000}), true);
        check("the same fold again", fold.set(new int[] {0, 1000, 1000, 1000}), false);
        check("a line", fold.publish(0, 0, 1000, 2000, DENSITY), new float[] {0, 500, 500, 0.5f});

        // A hinge that hides a band down the middle of the window.
        fold.set(new int[] {980, 0, 1040, 2000});
        check("a band", fold.publish(0, 0, 2000, 2000, DENSITY), new float[] {490, 0, 30, 1000});

        // The host shows the view in part of the window.
        check("a view over part of the band", fold.publish(1000, 400, 1000, 800, DENSITY),
                new float[] {0, 0, 20, 400});
        check("a view beside the band", fold.publish(1040, 0, 960, 2000, DENSITY), null);
        check("a view above the window's fold", fold.publish(0, -2100, 2000, 2000, DENSITY), null);
        fold.set(new int[] {1000, 0, 1000, 2000});
        check("a line on the view's edge", fold.publish(1000, 0, 1000, 2000, DENSITY), null);
        check("a line on the other edge", fold.publish(0, 0, 1000, 2000, DENSITY), null);
        check("a line just inside", fold.publish(999, 0, 1001, 2000, DENSITY), new float[] {0.5f, 0, 0.5f, 1000});

        // The view moves in the window, with nothing else changing.
        fold.set(new int[] {980, 0, 1040, 2000});
        check("before the move", fold.publish(900, 0, 600, 2000, DENSITY), new float[] {40, 0, 30, 1000});
        check("where it was", fold.moved(900, 0, 600, 2000, DENSITY), false);
        check("moved off the fold", fold.moved(1100, 0, 600, 2000, DENSITY), true);
        check("published there", fold.publish(1100, 0, 600, 2000, DENSITY), null);
        check("still off it", fold.moved(1200, 0, 600, 2000, DENSITY), false);
        check("moved back over it", fold.moved(950, 0, 600, 2000, DENSITY), true);
        check("published again", fold.publish(950, 0, 600, 2000, DENSITY), new float[] {15, 0, 30, 1000});
        check("resized", fold.moved(950, 0, 60, 2000, DENSITY), true);

        // The display lies flat again.
        check("the fold goes", fold.set(null), true);
        check("none", fold.publish(950, 0, 600, 2000, DENSITY), null);
        check("nothing to follow", fold.moved(0, 0, 600, 2000, DENSITY), false);
        check("still none", fold.set(null), false);
        System.out.println("WindowFoldTest: ok");
    }

    private static void check(String what, float[] is, float[] expected) {
        if (!Arrays.equals(is, expected)) {
            throw new AssertionError(what + ": " + Arrays.toString(is) + ", not " + Arrays.toString(expected));
        }
    }

    private static void check(String what, boolean is, boolean expected) {
        if (is != expected) throw new AssertionError(what + ": " + is);
    }
}
