package com.longbridge.nsh;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.RectF;
import android.view.Choreographer;
import android.view.Display;
import android.view.SurfaceView;
import android.view.TextureView;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewParent;
import java.util.ArrayList;
import java.util.List;

/**
 * A still of a view deleted while its page still shows leaving ({@link Mounter#delete}): taken as the view is
 * deleted, it shows in its place until the page is gone, so the live view (a web view, a native component) can stop
 * at once instead of playing on, heard, under the leaving page.
 *
 * <p>Stills are drawn on the main thread as the views are deleted, their page's transition running, so what one mount
 * batch draws stays within a frame: only the part of a view the window shows is drawn, and the stills of a batch
 * share a budget of pixels ({@link #budget}), smaller on a faster display. A view drawn smaller than it shows is
 * stretched back over its place; the page is moving and fading out meanwhile.
 */
@SuppressLint("ViewConstructor")
final class Frozen extends View {
    /** The smallest scale a still is drawn at: a view the budget leaves less for has none. */
    private static final double MIN_SCALE = 0.25;
    /** The display's refresh rate (Hz) tests set; 0 reads the display's. */
    static float refreshRate;

    private Bitmap still;
    /** The part of the view the still shows, in the view's bounds as it was taken, and those bounds' size. */
    private final Rect area;
    private final int viewWidth, viewHeight;
    private final RectF bounds = new RectF();
    /** A still smaller than the view is stretched to it: filtered, not blocky. */
    private final Paint paint = new Paint(Paint.FILTER_BITMAP_FLAG);

    private Frozen(Context context, Bitmap still, Rect area, int viewWidth, int viewHeight) {
        super(context);
        this.still = still;
        this.area = area;
        this.viewWidth = viewWidth;
        this.viewHeight = viewHeight;
    }

    /**
     * A still of what {@code view} shows now, to lay out over its bounds, or null when none can be had: no part of
     * it shows (hidden, out of the window, clipped away by what holds it), the mount batch's budget is spent
     * ({@link Mounter#stillPixels}), it holds a surface the app's window does not draw ({@link SurfaceView}), its
     * software drawing fails (a hardware bitmap in it), or the memory for it is short.
     */
    static Frozen of(View view, Mounter mounter) {
        int w = view.getWidth(), h = view.getHeight();
        // A view draws itself even when hidden: what its parents would not draw has no still.
        if (w <= 0 || h <= 0 || !view.isShown()) return null;
        Rect area = new Rect();
        if (!shown(view, area)) return null;
        List<TextureView> textures = new ArrayList<>();
        if (!drawable(view, textures)) return null;
        if (mounter.stillPixels < 0) mounter.stillPixels = budget(view);
        long left = mounter.stillPixels;
        double scale = Math.min(1, Math.sqrt((double) left / ((double) area.width() * area.height())));
        if (scale < MIN_SCALE) return null;
        // Rounded down, so the batch's stills never hold more than its budget.
        int stillWidth = (int) (area.width() * scale), stillHeight = (int) (area.height() * scale);
        if (stillWidth <= 0 || stillHeight <= 0) return null;
        Bitmap still;
        try {
            still = Bitmap.createBitmap(stillWidth, stillHeight, Bitmap.Config.ARGB_8888);
        } catch (OutOfMemoryError | IllegalArgumentException e) {
            return null;
        }
        // Spent whether the drawing then succeeds or not: the budget bounds the time drawing takes.
        long pixels = (long) stillWidth * stillHeight;
        mounter.stillPixels = left - pixels;
        try {
            Canvas c = new Canvas(still);
            float sx = stillWidth / (float) area.width(), sy = stillHeight / (float) area.height();
            c.scale(sx, sy);
            c.translate(-area.left, -area.top);
            int at = c.save();
            // As the view draws into its own node: what it draws assumes its scroll offset is already applied.
            c.translate(-view.getScrollX(), -view.getScrollY());
            view.draw(c);
            c.restoreToCount(at);
            // A texture view draws only on the GPU: its last frame goes over the drawing where it shows, read back
            // at the still's scale, and at most as many pixels as the still holds.
            Matrix m = new Matrix();
            RectF placed = new RectF();
            for (TextureView t : textures) {
                int tw = t.getWidth(), th = t.getHeight();
                if (tw <= 0 || th <= 0) continue;
                m.reset();
                for (View v = t; v != view; v = (View) v.getParent()) {
                    m.postConcat(v.getMatrix());
                    View parent = (View) v.getParent();
                    m.postTranslate(v.getLeft() - parent.getScrollX(), v.getTop() - parent.getScrollY());
                }
                placed.set(0, 0, tw, th);
                m.mapRect(placed);
                if (!placed.intersects(area.left, area.top, area.right, area.bottom)) continue;
                double fit = Math.min(1, Math.sqrt(pixels / ((double) tw * sx * th * sy)));
                Bitmap frame = t.getBitmap(Math.max(1, (int) (tw * sx * fit)), Math.max(1, (int) (th * sy * fit)));
                if (frame == null) continue;
                c.save();
                c.concat(m);
                c.drawBitmap(frame, null, new Rect(0, 0, tw, th), null);
                c.restore();
                frame.recycle();
            }
        } catch (RuntimeException | OutOfMemoryError e) {
            still.recycle();
            return null;
        }
        Frozen frozen = new Frozen(view.getContext(), still, area, w, h);
        // Its parent applies its transparency: the still shows as it did.
        frozen.setAlpha(view.getAlpha());
        return frozen;
    }

    /**
     * The pixels the stills of one mount batch hold together: a quarter of the screen's at 60 Hz, less on a faster
     * display, whose frames are shorter.
     */
    static long budget(View view) {
        android.util.DisplayMetrics screen = view.getResources().getDisplayMetrics();
        float rate = refreshRate;
        if (rate <= 0) {
            Display display = view.getDisplay();
            rate = display != null ? display.getRefreshRate() : 60;
        }
        // A 60 Hz display reports a little over 60 (60.000004 on an emulator): rates count in whole hertz.
        double share = Math.min(1, 60.0 / Math.max(1, Math.round(rate)));
        return Math.max(1, (long) ((double) screen.widthPixels * screen.heightPixels / 4 * share));
    }

    /**
     * The part of {@code view}'s bounds the window shows, into {@code area} (rounded out to whole pixels), and
     * whether there is any: inside the window and the clips of what holds it (a box with `overflow: hidden`, a group
     * clipping its children, a clip outline or clip bounds), through their transforms and scrolling.
     */
    private static boolean shown(View view, Rect area) {
        RectF r = new RectF(0, 0, view.getWidth(), view.getHeight());
        // From the view's coordinates to those of the ancestor `r` is in.
        Matrix up = new Matrix();
        View v = view;
        while (true) {
            ViewParent p = v.getParent();
            // The window clips its root; a group clipping its children clips each to its bounds.
            boolean clips = !(p instanceof View) || v.getClipToOutline()
                    || (v != view && v instanceof Box && ((Box) v).clip)
                    || (p instanceof ViewGroup && ((ViewGroup) p).getClipChildren());
            if (clips && !r.intersect(0, 0, v.getWidth(), v.getHeight())) return false;
            Rect clip = v.getClipBounds();
            if (clip != null && !r.intersect(clip.left, clip.top, clip.right, clip.bottom)) return false;
            if (!(p instanceof View)) break;
            View parent = (View) p;
            Matrix m = v.getMatrix();
            if (!m.isIdentity()) {
                up.postConcat(m);
                m.mapRect(r);
            }
            float dx = v.getLeft() - parent.getScrollX(), dy = v.getTop() - parent.getScrollY();
            up.postTranslate(dx, dy);
            r.offset(dx, dy);
            v = parent;
        }
        Matrix down = new Matrix();
        if (!up.invert(down)) return false;
        down.mapRect(r);
        if (!r.intersect(0, 0, view.getWidth(), view.getHeight())) return false;
        area.set((int) Math.floor(r.left), (int) Math.floor(r.top), (int) Math.ceil(r.right),
                (int) Math.ceil(r.bottom));
        return !area.isEmpty();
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

    /** The part of the view the still shows, in the view's bounds (tests). */
    Rect area() {
        return new Rect(area);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        Bitmap b = still;
        if (b == null) return;
        // Laid out over the view's bounds: its part goes where it showed.
        float kx = getWidth() / (float) viewWidth, ky = getHeight() / (float) viewHeight;
        bounds.set(area.left * kx, area.top * ky, area.right * kx, area.bottom * ky);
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
