package com.longbridge.nsh;

import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.PixelFormat;
import android.graphics.RectF;
import android.graphics.drawable.Drawable;
import android.view.View;
import android.view.ViewParent;
import java.util.ArrayList;
import java.util.List;

/**
 * A page's shared elements (`ScreenConfig.shared_elements`) flying with its
 * push, its pop or the back gesture: each pair's view on the page below and
 * the page's own hide, and the one that showed when the change started is
 * drawn over the stack, moving and scaling from where one rests to where the
 * other does on the same progress as the pages ({@link StackBox#place}'s `t`:
 * 0 the page covers the stack, 1 it is gone). The views draw live, so an
 * image still loading or a video keeps playing as it flies.
 */
final class SharedFlight extends Drawable {
    private static final class Pair {
        /** The view on the page below, and the page's own. */
        final View from, to;
        final int fromVisibility, toVisibility;
        /** Where each rests in the stack, once both are laid out. */
        RectF fromRect, toRect;
        /** The view drawn while it flies: the one showing as the change started. */
        View shown;
        final RectF now = new RectF();

        Pair(View from, View to) {
            this.from = from;
            this.to = to;
            fromVisibility = from.getVisibility();
            toVisibility = to.getVisibility();
        }
    }

    private final StackBox stack;
    private final List<Pair> pairs;
    /** Where the change started: it flies the view showing there. */
    private final float from;
    private boolean ended;

    private SharedFlight(StackBox stack, List<Pair> pairs, float from) {
        this.stack = stack;
        this.pairs = pairs;
        this.from = from;
    }

    /**
     * The flight of `upper`'s shared elements with `lower` from
     * `progress`, or null when it has none (or no view of them).
     */
    static SharedFlight start(StackBox stack, StackBox.ScreenBox lower, StackBox.ScreenBox upper, float progress) {
        int[] ids = upper.shared;
        if (ids == null || ids.length == 0) return null;
        List<Pair> pairs = new ArrayList<>();
        for (int i = 0; i + 1 < ids.length; i += 2) {
            View from = stack.mounter.views.get(ids[i]);
            View to = stack.mounter.views.get(ids[i + 1]);
            if (from == null || to == null || from == to) continue;
            if (!inside(from, lower) || !inside(to, upper)) continue;
            pairs.add(new Pair(from, to));
        }
        if (pairs.isEmpty()) return null;
        SharedFlight f = new SharedFlight(stack, pairs, progress);
        f.setBounds(0, 0, stack.getWidth(), stack.getHeight());
        stack.getOverlay().add(f);
        return f;
    }

    /**
     * Moves the views to progress `t` (0: on the page, 1: on the page below).
     * A pair whose views have no frame yet starts flying the first time
     * both do.
     */
    void place(float t) {
        if (ended) return;
        for (Pair p : pairs) {
            if (p.shown == null) {
                if (!laidOut(p.from) || !laidOut(p.to)) continue;
                p.fromRect = rest(p.from);
                p.toRect = rest(p.to);
                if (p.fromRect == null || p.toRect == null) continue;
                p.shown = from >= 0.5f ? p.from : p.to;
                p.from.setVisibility(View.INVISIBLE);
                p.to.setVisibility(View.INVISIBLE);
            }
            p.now.set(lerp(p.toRect.left, p.fromRect.left, t), lerp(p.toRect.top, p.fromRect.top, t),
                    lerp(p.toRect.right, p.fromRect.right, t), lerp(p.toRect.bottom, p.fromRect.bottom, t));
        }
        invalidateSelf();
    }

    /** It lands: the views show again where they rest, its drawing goes. */
    void end() {
        if (ended) return;
        ended = true;
        stack.getOverlay().remove(this);
        for (Pair p : pairs) {
            if (p.shown == null) continue;
            p.from.setVisibility(p.fromVisibility);
            p.to.setVisibility(p.toVisibility);
        }
    }

    @Override
    public void draw(Canvas canvas) {
        if (ended) return;
        for (Pair p : pairs) {
            View v = p.shown;
            if (v == null || v.getWidth() <= 0 || v.getHeight() <= 0) continue;
            int save = canvas.save();
            canvas.translate(p.now.left, p.now.top);
            canvas.scale(p.now.width() / v.getWidth(), p.now.height() / v.getHeight());
            v.draw(canvas);
            canvas.restoreToCount(save);
        }
    }

    private static float lerp(float a, float b, float t) {
        return a + (b - a) * t;
    }

    /** Whether `v` has its frame: the core places NSH's views itself, so `isLaidOut` does not tell. */
    private static boolean laidOut(View v) {
        return v.getWidth() > 0 && v.getHeight() > 0;
    }

    private static boolean inside(View v, View screen) {
        for (ViewParent p = v.getParent(); p instanceof View; p = p.getParent()) {
            if (p == screen) return true;
        }
        return false;
    }

    /**
     * Where `v` rests in the stack: its frame through its parents, their
     * scrolls and moves, leaving out its page's slide; null when it is not
     * in the stack.
     */
    private RectF rest(View v) {
        float x = v.getLeft() + v.getTranslationX(), y = v.getTop() + v.getTranslationY();
        ViewParent p = v.getParent();
        while (p instanceof View && !(p instanceof StackBox.ScreenBox)) {
            View g = (View) p;
            x += g.getLeft() + g.getTranslationX() - g.getScrollX();
            y += g.getTop() + g.getTranslationY() - g.getScrollY();
            p = g.getParent();
        }
        if (!(p instanceof StackBox.ScreenBox) || ((View) p).getParent() != stack) return null;
        View screen = (View) p;
        // The page's own translation is its slide: left out.
        x += screen.getLeft();
        y += screen.getTop();
        return new RectF(x, y, x + v.getWidth(), y + v.getHeight());
    }

    @Override
    public void setAlpha(int alpha) {}

    @Override
    public void setColorFilter(ColorFilter colorFilter) {}

    @Override
    public int getOpacity() {
        return PixelFormat.TRANSLUCENT;
    }
}
