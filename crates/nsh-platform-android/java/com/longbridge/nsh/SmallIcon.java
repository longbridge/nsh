package com.longbridge.nsh;

import android.content.Context;
import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.drawable.AdaptiveIconDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.Icon;
import android.os.Build;

/**
 * The small icon of the app's notifications, in the status bar and, before Android 17, in the notification.
 *
 * <p>The system draws it in one color where it is opaque. An adaptive launcher icon is opaque all over, so it shows as a
 * filled circle, the same for every app. Its monochrome layer is made for this, and its foreground is the artwork on
 * nothing: a silhouette of the first of them the icon has takes its place.
 */
final class SmallIcon {
    /** Small icons are 24 dp. */
    private static final int SIZE_DP = 24;
    /** The layers of an adaptive icon are 108 dp, of which a launcher shows the middle 72. */
    private static final float LAYER = 108f / 72;

    /** The silhouette last made, and the size it was made for. UI thread. */
    private static Bitmap made;
    private static int madeSize;

    private SmallIcon() {}

    /** The app's, or the system's {@code fallback} for an app without an icon. UI thread. */
    static Icon of(Context context, int fallback) {
        int id = context.getApplicationInfo().icon;
        if (id == 0) return Icon.createWithResource(Resources.getSystem().getResourcePackageName(fallback), fallback);
        int size = Math.round(SIZE_DP * context.getResources().getDisplayMetrics().density);
        if (size != madeSize) {
            Drawable icon = null;
            try {
                icon = context.getDrawable(id);
            } catch (Resources.NotFoundException e) {
                // The system reads the resource itself, below.
            }
            made = silhouette(icon, size);
            madeSize = size;
        }
        return made != null ? Icon.createWithBitmap(made) : Icon.createWithResource(context, id);
    }

    /** The artwork of the adaptive {@code icon} in white, {@code size} px wide; null for an icon of another kind. */
    static Bitmap silhouette(Drawable icon, int size) {
        if (!(icon instanceof AdaptiveIconDrawable)) return null;
        AdaptiveIconDrawable adaptive = (AdaptiveIconDrawable) icon;
        Drawable layer = Build.VERSION.SDK_INT >= 33 ? adaptive.getMonochrome() : null;
        if (layer == null) layer = adaptive.getForeground();
        if (layer == null) return null;
        Bitmap bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
        int out = Math.round(size * (LAYER - 1) / 2);
        layer = layer.mutate();
        layer.setTint(Color.WHITE);
        layer.setBounds(-out, -out, size + out, size + out);
        layer.draw(new Canvas(bitmap));
        return bitmap;
    }
}
