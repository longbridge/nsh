package com.longbridge.nsh;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Rect;
import android.view.Choreographer;
import android.view.SurfaceView;
import android.view.TextureView;
import android.view.View;
import android.view.ViewGroup;
import java.util.ArrayList;
import java.util.List;

/**
 * A still of a view deleted while its page still shows leaving ({@link Mounter#delete}): taken as the view is
 * deleted, it shows in its place until the page is gone, so the live view (a web view, a native component) can stop
 * at once instead of playing on, heard, under the leaving page.
 *
 * <p>A still holds at most a quarter of the screen's pixels ({@link #maxPixels}): a larger view is drawn scaled down
 * and shown stretched to its bounds. The page it shows in is moving and fading out, and the view is drawn on the main
 * thread as it is deleted, its page's transition running: a smaller drawing takes less of that frame and less memory.
 */
@SuppressLint("ViewConstructor")
final class Frozen extends View {
    private Bitmap still;
    private final Rect bounds = new Rect();
    /** A still smaller than the view is stretched to it: filtered, not blocky. */
    private final Paint paint = new Paint(Paint.FILTER_BITMAP_FLAG);

    private Frozen(Context context, Bitmap still) {
        super(context);
        this.still = still;
    }

    /**
     * A still of what {@code view} shows now, or null when none can be had: it shows nothing (hidden, not laid out or
     * not in a window), it holds a surface the app's window does not draw ({@link SurfaceView}), its software drawing
     * fails (a hardware bitmap in it), or the memory for it is short.
     */
    static Frozen of(View view) {
        int w = view.getWidth(), h = view.getHeight();
        // A view draws itself even when hidden: what its parent would not draw has no still.
        if (w <= 0 || h <= 0 || view.getVisibility() != VISIBLE || !view.isAttachedToWindow()) return null;
        List<TextureView> textures = new ArrayList<>();
        if (!drawable(view, textures)) return null;
        // Scaled to hold at most the cap; rounded down, so it never holds more.
        double scale = Math.min(1, Math.sqrt((double) maxPixels(view) / ((double) w * h)));
        int stillWidth = Math.max(1, (int) (w * scale)), stillHeight = Math.max(1, (int) (h * scale));
        Bitmap still;
        try {
            still = Bitmap.createBitmap(stillWidth, stillHeight, Bitmap.Config.ARGB_8888);
        } catch (OutOfMemoryError | IllegalArgumentException e) {
            return null;
        }
        try {
            Canvas c = new Canvas(still);
            float sx = stillWidth / (float) w, sy = stillHeight / (float) h;
            c.scale(sx, sy);
            int at = c.save();
            // As the view draws into its own node: what it draws assumes its scroll offset is already applied.
            c.translate(-view.getScrollX(), -view.getScrollY());
            view.draw(c);
            c.restoreToCount(at);
            // A texture view draws only on the GPU: its last frame, at the still's scale, goes over the drawing.
            Matrix m = new Matrix();
            for (TextureView t : textures) {
                Bitmap frame = t.getBitmap(Math.max(1, Math.round(t.getWidth() * sx)),
                        Math.max(1, Math.round(t.getHeight() * sy)));
                if (frame == null) continue;
                m.reset();
                for (View v = t; v != view; v = (View) v.getParent()) {
                    m.postConcat(v.getMatrix());
                    View parent = (View) v.getParent();
                    m.postTranslate(v.getLeft() - parent.getScrollX(), v.getTop() - parent.getScrollY());
                }
                c.save();
                c.concat(m);
                c.drawBitmap(frame, null, new Rect(0, 0, t.getWidth(), t.getHeight()), null);
                c.restore();
                frame.recycle();
            }
        } catch (RuntimeException | OutOfMemoryError e) {
            still.recycle();
            return null;
        }
        Frozen frozen = new Frozen(view.getContext(), still);
        // Its parent applies its transparency: the still shows as it did.
        frozen.setAlpha(view.getAlpha());
        return frozen;
    }

    /** The most pixels a still of {@code view} holds: a quarter of its screen's. */
    static long maxPixels(View view) {
        android.util.DisplayMetrics screen = view.getResources().getDisplayMetrics();
        return Math.max(1, (long) screen.widthPixels * screen.heightPixels / 4);
    }

    /**
     * Whether a software canvas draws what {@code view} shows, but for the texture views it collects into
     * {@code textures}: a visible {@link SurfaceView} in it shows a surface no canvas holds.
     */
    private static boolean drawable(View view, List<TextureView> textures) {
        if (view.getVisibility() != VISIBLE) return true;
        if (view instanceof SurfaceView) return false;
        if (view instanceof TextureView) {
            textures.add((TextureView) view);
            return true;
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                if (!drawable(group.getChildAt(i), textures)) return false;
            }
        }
        return true;
    }

    /** The still's pixels (tests). */
    Bitmap still() {
        return still;
    }

    @Override
    protected void onDraw(Canvas canvas) {
        Bitmap b = still;
        if (b == null) return;
        bounds.set(0, 0, getWidth(), getHeight());
        canvas.drawBitmap(b, null, bounds, paint);
    }

    /**
     * Lets the still go, its view taken down: its pixels are freed once a frame without it was drawn. The next
     * frame's traversal takes it out of what the window draws; until then the frame already sent may draw it.
     */
    void release() {
        Bitmap b = still;
        if (b == null) return;
        still = null;
        Choreographer.getInstance().postFrameCallback(
                first -> Choreographer.getInstance().postFrameCallback(second -> b.recycle()));
    }
}
