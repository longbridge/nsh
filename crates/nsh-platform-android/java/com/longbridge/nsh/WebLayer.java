package com.longbridge.nsh;

import android.annotation.TargetApi;
import android.graphics.Canvas;
import android.graphics.Matrix;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.RenderNode;
import android.view.View;

/**
 * The page of a web view in a layer that the window and the backdrops over the page ({@link Backdrop}) both draw. A
 * WebView paints for the place and size it is drawn at, so a page drawn into a backdrop as well would paint for one,
 * then for the other, and leave out what shows or never come to rest: the layer draws it once. It holds the whole page,
 * which then moves with a scroll view around it without being drawn again. No layer is longer than the GPU's largest
 * texture: of a longer page it holds the part around what the window shows.
 */
@TargetApi(31)
final class WebLayer {
    private final RenderNode node = new RenderNode("nsh-web");
    /** The GPU's largest texture, on either side. */
    private final int most;
    /** The part of the web view the layer holds. */
    final Rect part = new Rect();
    private final RectF window = new RectF();
    private final Matrix intoWeb = new Matrix();

    WebLayer() {
        node.setUseCompositingLayer(true, null);
        most = node.beginRecording().getMaximumBitmapWidth();
        node.endRecording();
    }

    /**
     * Has the layer hold all of {@code web}, or of one too long for it what the window shows and a quarter window more
     * on every side: that moves along when less than half of the more is left on one. Whether the part changed: the
     * page is then to be drawn anew.
     */
    boolean follow(View web) {
        int w = web.getWidth(), h = web.getHeight();
        if (w <= most && h <= most) {
            part.set(0, 0, w, h);
            return node.setPosition(part);
        }
        View root = web.getRootView();
        // Turned edge on, nothing of it shows.
        if (!HeroFlight.into(root, web, intoWeb)) return false;
        window.set(0, 0, root.getWidth(), root.getHeight());
        // Of a page turned in perspective this is all that lies before the camera, also where the horizon shows.
        intoWeb.mapRect(window);
        if (holds(part.left, part.right, window.left, window.right, w)
                && holds(part.top, part.bottom, window.top, window.bottom, h)) {
            return false;
        }
        int width = Math.min(w, (int) Math.ceil(window.width() * 1.5f));
        int height = Math.min(h, (int) Math.ceil(window.height() * 1.5f));
        part.left = Math.max(0, Math.min(w - width, Math.round(window.centerX() - width / 2f)));
        part.top = Math.max(0, Math.min(h - height, Math.round(window.centerY() - height / 2f)));
        part.right = part.left + width;
        part.bottom = part.top + height;
        return node.setPosition(part);
    }

    /**
     * Whether {@code from..to} of a view {@code size} long holds what the window, at {@code start..end} of it, shows
     * and an eighth of a window more on both sides.
     */
    private static boolean holds(int from, int to, float start, float end, int size) {
        float more = (end - start) / 8;
        return from <= Math.max(0, start - more) && to >= Math.min(size, end + more) && to <= size;
    }

    /** Draws the page of {@code web} on the layer, and the layer on {@code canvas}, its display list's. */
    void draw(Canvas canvas, WebBox.Page web) {
        // The canvas is moved by how far the page is scrolled, the layer lies still in the view.
        int x = web.getScrollX(), y = web.getScrollY();
        Canvas own = node.beginRecording();
        own.translate(-part.left - x, -part.top - y);
        try {
            web.drawPage(own);
        } finally {
            node.endRecording();
        }
        canvas.save();
        canvas.translate(x, y);
        canvas.drawRenderNode(node);
        canvas.restore();
    }
}
