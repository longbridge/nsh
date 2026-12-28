package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.drawable.AdaptiveIconDrawable;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.InsetDrawable;
import android.os.Build;
import android.os.Bundle;

/**
 * The small icon of notifications is the artwork of the app's adaptive icon, not the filled circle the system makes of
 * the whole icon.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/small-icon/run.py
 * </pre>
 */
public final class SmallIconRegression extends Instrumentation {
    private static final int SIZE = 72;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        try {
            Drawable green = new ColorDrawable(Color.GREEN);
            // A square across the middle half of what a launcher shows of a layer: a third of the layer.
            Bitmap foreground = SmallIcon.silhouette(new AdaptiveIconDrawable(green, square(1 / 3f)), SIZE);
            covers("the foreground", foreground, SIZE / 4);
            if (Build.VERSION.SDK_INT >= 33) {
                Drawable icon = new AdaptiveIconDrawable(green, square(1 / 3f), square(5 / 12f));
                covers("the monochrome layer", SmallIcon.silhouette(icon, SIZE), SIZE * 3 / 8);
            }
            if (SmallIcon.silhouette(green, SIZE) != null) throw new AssertionError("an icon without layers has one");
            result.putString("stream", "SmallIconRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "SmallIconRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        }
        finish(status, result);
    }

    /** A red square in the middle of a layer, {@code inset} of its size from each edge. */
    private static Drawable square(float inset) {
        return new InsetDrawable(new ColorDrawable(Color.RED), inset);
    }

    /** Whether {@code icon} is white from {@code edge} px off each side and clear outside. */
    private static void covers(String what, Bitmap icon, int edge) {
        int middle = SIZE / 2;
        for (int x = 0; x < SIZE; x++) {
            // The edge itself may fall between two pixels.
            if (Math.abs(x - edge) <= 1 || Math.abs(x - (SIZE - edge)) <= 1) continue;
            int expected = x > edge && x < SIZE - edge ? Color.WHITE : Color.TRANSPARENT;
            if (icon.getPixel(x, middle) != expected || icon.getPixel(middle, x) != expected) {
                throw new AssertionError(what + " at " + x + ": " + Integer.toHexString(icon.getPixel(x, middle))
                        + ", " + Integer.toHexString(icon.getPixel(middle, x)));
            }
        }
    }
}
