package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ScrollView;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

/**
 * A blurred overlay over a scroll view records the scroll view into a picture
 * before each frame (`Backdrop`). Android 12's stretch ends itself when it is
 * drawn there, so a drag held past the top snapped back on every frame (#7323).
 * Holding the drag must keep the rows stretched, and the overlay blurred. What
 * shows blurred must be stretched as well (#8049): an edge that goes on under
 * the overlay is at the same height in it as beside it. At rest a label
 * changing under one or several blurs must only schedule one traversal.
 * In motion only the window's draw may advance the scroll offset, and a fling
 * that reaches an end must start its stretch without a stalled window, the
 * scroll view drawn once a frame for all the blurs over it.
 */
public final class ScrollStretchBackdropRegression extends Instrumentation {
    /** How much further apart than at rest the rows must be while the drag is held (0.01 = 1%). */
    private static final double STRETCH = 0.005;

    private HostActivity host;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        try {
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            host = (HostActivity) startActivitySync(intent);
            afterFrame();
            checkLabelUpdates();
            // The window's enter animation fades it in: wait until the rows show at full contrast.
            List<Integer> rest;
            long deadline = SystemClock.uptimeMillis() + 5000;
            do {
                afterFrame();
                rest = edges();
            } while (rest.size() <= 10 && SystemClock.uptimeMillis() < deadline);
            require(rest.size() > 10, "rows not drawn: " + rest);
            double sharp = contrast();
            require(sharp < 12, "the overlay must blur the rows under it: " + sharp);
            int[] still = band();
            require(Math.abs(still[0] - still[1]) <= 3 * host.density, "the blurred edge must be where the sharp one is: "
                    + still[1] + ", " + still[0]);

            // Drag down from the upper third and hold: the scroll view is at its top, so the drag pulls its stretch.
            int[] at = new int[2];
            onMain(() -> host.scroll.getLocationOnScreen(at));
            float x = at[0] + host.scroll.getWidth() / 2f;
            float y = at[1] + host.scroll.getHeight() / 3f;
            float step = 6 * host.density;
            long down = SystemClock.uptimeMillis();
            touch(down, MotionEvent.ACTION_DOWN, x, y);
            for (int i = 1; i <= 30; i++) {
                touch(down, MotionEvent.ACTION_MOVE, x, y + i * step);
                frame();
            }
            for (int i = 0; i < 4; i++) frame();
            List<Integer> held = edges();
            double blurred = contrast();
            int[] moved = band();
            boolean holding = stretching();
            touch(down, MotionEvent.ACTION_UP, x, y + 30 * step);
            for (int i = 0; i < 120 && stretching(); i++) frame();
            afterFrame();
            int[] after = band();
            double stretch = pitch(held) / pitch(rest) - 1;
            String percent = Math.round(stretch * 1000) / 10.0 + "%";
            result.putString("measure", "row pitch at rest " + pitch(rest) + " px, held " + pitch(held)
                    + " px, stretch " + percent + ", overlay contrast at rest " + sharp + ", held " + blurred + "\n");
            require(stretch > STRETCH, "a held drag past the top must keep the rows stretched: " + percent
                    + "\nrest " + rest + "\nheld " + held);
            require(blurred < 12, "the overlay must stay blurred while stretched: " + blurred);
            int shift = moved[0] - still[0], follows = moved[1] - still[1];
            require(shift > 4 * host.density, "the edge must move with the stretch: " + shift);
            require(Math.abs(shift - follows) < shift / 3.0, "the blur must show the rows stretched: its edge moved "
                    + follows + " px, the one beside it " + shift + " px");
            require(holding && !stretching(), "the stretch must be known until it is over: " + holding);
            require(Math.abs(after[0] - still[0]) <= 1 && Math.abs(after[1] - still[1]) <= 1,
                    "both edges must go back once let go: " + after[0] + ", " + after[1]);
            checkScrollDuringRecording();
            String flings = checkFlingStretch();
            result.putString("stream", "ScrollStretchBackdropRegression: PASS (held stretch " + percent
                    + " under a blurred overlay, contrast " + Math.round(blurred) + ", edge moved " + shift
                    + " px, blurred " + follows + " px, one traversal per label update, no scroll during recording,"
                    + " stretch after a fling along " + flings + ")\n");
        } catch (Throwable error) {
            result.putString("stream", "ScrollStretchBackdropRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    /**
     * A fling that runs into the end hands its leftover velocity to the platform scroll view, which passes it to its
     * edge effect on the next frame. Under blurs over one another that frame records the scroll view into a render
     * node more than once; each recording must leave the frame its own draw, or the window goes idle until something
     * else draws it (#9262). A frame that shows the stretch draws the scroll view once, however many blurs there are.
     */
    private String checkFlingStretch() throws Exception {
        StringBuilder delays = new StringBuilder(), repeats = new StringBuilder();
        for (boolean horizontal : new boolean[] {false, true}) {
            onMain(() -> {
                host.scroll.configure(horizontal, true, 0);
                host.scroll.setContentSize(horizontal ? host.rowsHeight : host.scroll.getWidth(), host.rowsHeight);
            });
            for (int layers : new int[] {1, 2, 3}) {
                List<Box> bars = addBars(layers - 1, Color.argb(30, 255, 255, 255));
                afterFrame();
                int[] draws = new int[2];
                long delay = flingIntoEnd(horizontal, draws);
                delays.append(delays.length() == 0 ? "" : ", ").append(horizontal ? "x" : "y").append(" under ")
                        .append(layers).append(": ").append(delay).append(" ms");
                require(delay >= 0 && delay <= 250, "the stretch must start on the frames after the end: " + delays);
                // The frames on either side of the stretch draw it into a picture for each blur.
                if (draws[0] > draws[1] * 3 / 2) {
                    repeats.append(draws[0]).append(" draws in ").append(draws[1]).append(" frames under ")
                            .append(layers).append("; ");
                }
                removeBars(bars);
            }
        }
        require(repeats.length() == 0, "a stretched scroll view must be drawn once a frame: " + repeats);
        return delays.toString();
    }

    /**
     * Flings to the end of the content: how long after reaching it the stretch shows (ms), -1 for never. Counts in
     * `draws` how often the scroll view is drawn from then until the stretch is over, and in how many frames.
     */
    private long flingIntoEnd(boolean horizontal, int[] draws) throws Exception {
        View scroller = host.scroll.scroller();
        int[] end = new int[1];
        onMain(() -> {
            View content = ((ViewGroup) scroller).getChildAt(0);
            end[0] = horizontal ? content.getWidth() - scroller.getWidth() : content.getHeight() - scroller.getHeight();
            int from = end[0] - Math.round(240 * host.density);
            scroller.scrollTo(horizontal ? from : 0, horizontal ? 0 : from);
        });
        afterFrame();
        onMain(() -> {
            if (horizontal) ((HorizontalScrollView) scroller).fling(12000);
            else ((ScrollView) scroller).fling(12000);
        });
        long reached = 0;
        long deadline = SystemClock.uptimeMillis() + 3000;
        int[] at = new int[1];
        while (SystemClock.uptimeMillis() < deadline) {
            onMain(() -> at[0] = horizontal ? scroller.getScrollX() : scroller.getScrollY());
            long now = SystemClock.uptimeMillis();
            if (reached == 0 && at[0] >= end[0]) reached = now;
            if (reached != 0 && stretching()) {
                countDraws(draws);
                return now - reached;
            }
            SystemClock.sleep(4);
        }
        require(reached != 0, "the fling did not reach the end: " + at[0] + " of " + end[0]);
        return -1;
    }

    private void countDraws(int[] draws) throws Exception {
        AtomicInteger traversals = new AtomicInteger();
        ViewTreeObserver.OnPreDrawListener count = () -> {
            traversals.incrementAndGet();
            return true;
        };
        onMain(() -> {
            draws[0] = -host.scroll.frames;
            host.root.getViewTreeObserver().addOnPreDrawListener(count);
        });
        for (int i = 0; i < 120 && stretching(); i++) frame();
        onMain(() -> {
            draws[0] += host.scroll.frames;
            host.root.getViewTreeObserver().removeOnPreDrawListener(count);
        });
        draws[1] = traversals.get();
    }

    /**
     * Blurs over the scroll view and one another, under the overlay and as large. Under one with a {@code fill}, the
     * blurs after it record render nodes: a picture cannot draw its blur.
     */
    private List<Box> addBars(int count, int fill) {
        List<Box> bars = new ArrayList<>();
        onMain(() -> {
            for (int i = 0; i < count; i++) {
                Box bar = new Box(host, host.owner.mounter(), 20 + i);
                FrameLayout.LayoutParams layout = (FrameLayout.LayoutParams) host.overlay.getLayoutParams();
                host.root.addView(bar, host.root.indexOfChild(host.overlay), new FrameLayout.LayoutParams(layout));
                bar.decor.fill = fill;
                bar.decor.setBlur(bar, (7 + i * 10) * host.density);
                bars.add(bar);
            }
        });
        return bars;
    }

    private void removeBars(List<Box> bars) {
        onMain(() -> {
            for (Box bar : bars) {
                bar.decor.setBlur(bar, 0);
                host.root.removeView(bar);
            }
        });
    }

    /** Even a time-based scroller that finishes on schedule must not move during pre-draw. */
    private void checkScrollDuringRecording() throws Exception {
        CountDownLatch arrived = new CountDownLatch(1);
        AtomicInteger recorded = new AtomicInteger();
        NshScrollListener listener = (x, y, dx, dy) -> {
            if (Backdrop.recording) recorded.incrementAndGet();
            if (y == 200) arrived.countDown();
        };
        onMain(() -> {
            host.scroll.hostListeners.add(listener);
            host.scroll.scrollToPx(0, 200, true);
        });
        try {
            require(arrived.await(5, TimeUnit.SECONDS), "the animated scroll stalled under the blur");
            require(recorded.get() == 0, "the scroll moved " + recorded.get() + " times during backdrop recording");
        } finally {
            onMain(() -> host.scroll.hostListeners.remove(listener));
        }
    }

    /**
     * A child invalidation dirties its scroller too, even when no scroll is pending (#8876).
     * Count pre-draws: a second traversal with no damage need not submit a frame to the GPU.
     */
    private void checkLabelUpdates() throws Exception {
        AtomicInteger traversals = new AtomicInteger();
        ViewTreeObserver.OnPreDrawListener count = () -> {
            traversals.incrementAndGet();
            return true;
        };
        onMain(() -> {
            host.price = new TextView(host);
            host.price.setText("100");
            Box.Frame frame = Box.frame(host.price);
            frame.left = host.scroll.getWidth() / 2;
            frame.right = host.scroll.getWidth();
            frame.top = host.overlay.getTop();
            frame.bottom = host.overlay.getBottom();
            host.scroll.content.addView(host.price, frame);
        });
        // The last ones record render nodes.
        for (int[] blurs : new int[][] {{1, Color.TRANSPARENT}, {3, Color.TRANSPARENT}, {3, Color.argb(30, 255, 255, 255)}}) {
            int layers = blurs[0];
            List<Box> bars = addBars(layers - 1, blurs[1]);
            afterFrame();
            onMain(() -> {
                host.root.getViewTreeObserver().addOnPreDrawListener(count);
                host.price.setText("10" + layers);
            });
            // Give the next traversal a chance to run without invalidating the window ourselves.
            frame();
            afterFrame();
            onMain(() -> host.root.getViewTreeObserver().removeOnPreDrawListener(count));
            int frames = traversals.getAndSet(0);
            removeBars(bars);
            require(frames == 1, "one label change under " + layers + " blur(s) took " + frames + " traversals");
        }
        onMain(() -> host.scroll.content.removeView(host.price));
    }

    /** Read between frames: the scroller finds out anew each time it draws. */
    private boolean stretching() {
        boolean[] is = new boolean[1];
        onMain(() -> is[0] = host.scroll.stretching());
        return is[0];
    }

    /** The mean distance between the edges of the rows (px). */
    private static double pitch(List<Integer> edges) {
        return (edges.get(edges.size() - 1) - edges.get(0)) / (double) (edges.size() - 1);
    }

    /** Screen y of each edge between a dark and a light row, down the middle between the status bar and the overlay. */
    private List<Integer> edges() {
        int[] at = new int[2], overlay = new int[2];
        onMain(() -> {
            host.scroll.getLocationOnScreen(at);
            host.overlay.getLocationOnScreen(overlay);
        });
        Bitmap image = getUiAutomation().takeScreenshot();
        require(image != null, "OS screenshot unavailable");
        try {
            List<Integer> edges = new ArrayList<>();
            int x = at[0] + host.scroll.getWidth() / 2;
            int top = at[1] + Math.round(80 * host.density), bottom = Math.min(image.getHeight(), overlay[1]);
            boolean dark = Color.red(image.getPixel(x, top)) < 128;
            for (int y = top + 1; y < bottom; y++) {
                boolean now = Color.red(image.getPixel(x, y)) < 128;
                if (now != dark) edges.add(y);
                dark = now;
            }
            return edges;
        } finally { image.recycle(); }
    }

    /** Screen y of the edge between the band's halves: beside the overlay, and blurred in it. */
    private int[] band() {
        int[] at = new int[2];
        onMain(() -> host.overlay.getLocationOnScreen(at));
        Bitmap image = getUiAutomation().takeScreenshot();
        require(image != null, "OS screenshot unavailable");
        try {
            int beside = at[0] / 2, inside = at[0] + Math.round(40 * host.density);
            return new int[] {edge(image, beside, at[1]), edge(image, inside, at[1])};
        } finally { image.recycle(); }
    }

    /** Where column {@code x} turns from its darkest to its lightest, down the overlay's height from {@code top}. */
    private int edge(Bitmap image, int x, int top) {
        int bottom = top + host.overlay.getHeight(), low = 255, high = 0;
        for (int y = top + 4; y < bottom - 4; y++) {
            int red = Color.red(image.getPixel(x, y));
            low = Math.min(low, red); high = Math.max(high, red);
        }
        require(high - low > 40, "no edge in column " + x + ": " + low + " to " + high);
        for (int y = top + 4; y < bottom - 4; y++) {
            if (Color.red(image.getPixel(x, y)) > (low + high) / 2) return y;
        }
        throw new AssertionError("no edge in column " + x);
    }

    /** Standard deviation of red down the overlay's middle: the rows' sharp edges blurred away keep it low. */
    private double contrast() {
        int[] at = new int[2];
        onMain(() -> host.overlay.getLocationOnScreen(at));
        Bitmap image = getUiAutomation().takeScreenshot();
        require(image != null, "OS screenshot unavailable");
        try {
            double sum = 0, squares = 0;
            int count = 0;
            int x = at[0] + host.overlay.getWidth() / 2;
            for (int y = at[1] + 4; y < at[1] + host.overlay.getHeight() - 4; y++) {
                int red = Color.red(image.getPixel(x, y));
                sum += red; squares += red * red; count++;
            }
            return Math.sqrt(squares / count - Math.pow(sum / count, 2));
        } finally { image.recycle(); }
    }

    /**
     * Injects a touch, waiting only for its dispatch: a stretch not yet finished draws again on every frame
     * (`ScrollView.draw`), so the main thread does not go idle while the drag is held.
     */
    private void touch(long down, int action, float x, float y) {
        MotionEvent event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, y, 0);
        event.setSource(android.view.InputDevice.SOURCE_TOUCHSCREEN);
        require(getUiAutomation().injectInputEvent(event, true), "touch not injected");
        event.recycle();
    }

    /** Waits for two frames to be drawn, without waiting for the main thread to go idle. */
    private void frame() throws Exception {
        CountDownLatch frame = new CountDownLatch(1);
        onMain(() -> host.root.postOnAnimation(() -> host.root.postOnAnimation(frame::countDown)));
        require(frame.await(5, TimeUnit.SECONDS), "window did not produce a frame");
    }

    private void afterFrame() throws Exception {
        frame();
        waitForIdleSync();
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    /** A vertical scroll view of thin dark and light rows, a blurred overlay floating over its lower part. */
    public static final class HostActivity extends Activity {
        NshView owner;
        FrameLayout root;
        ScrollBox scroll;
        Box overlay;
        TextView price;
        int rowsHeight;
        final Box[] band = new Box[2];
        float density;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            density = getResources().getDisplayMetrics().density;
            owner = new NshView(this);
            root = new FrameLayout(this);
            scroll = new ScrollBox(this, owner.mounter(), 2);
            root.addView(scroll, new FrameLayout.LayoutParams(-1, -1));
            int width = getResources().getDisplayMetrics().widthPixels, row = Math.round(8 * density), rows = 300;
            for (int i = 0; i < rows; i++) {
                Box cell = new Box(this, owner.mounter(), 100 + i);
                cell.decor.fill = i % 2 == 0 ? Color.rgb(20, 46, 68) : Color.WHITE;
                Box.Frame frame = Box.frame(cell);
                frame.left = 0; frame.top = i * row; frame.right = width; frame.bottom = (i + 1) * row;
                scroll.content.addView(cell, frame);
            }
            // At the left, black over white, the edge between them under the upper part of the overlay.
            for (int i = 0; i < 2; i++) {
                band[i] = new Box(this, owner.mounter(), 10 + i);
                band[i].decor.fill = i == 0 ? Color.BLACK : Color.WHITE;
                scroll.content.addView(band[i], Box.frame(band[i]));
            }
            scroll.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
                int edge = b - t - Math.round(64 * density), half = Math.round(100 * density);
                for (int i = 0; i < 2; i++) {
                    Box.Frame frame = Box.frame(band[i]);
                    frame.left = 0; frame.right = width / 3;
                    frame.top = edge - half * (1 - i); frame.bottom = edge + half * i;
                    Box.place(band[i]);
                }
            });
            scroll.content.contentWidth = width;
            scroll.content.contentHeight = rowsHeight = rows * row;
            overlay = new Box(this, owner.mounter(), 8);
            overlay.decor.fill = Color.argb(140, 255, 255, 255);
            FrameLayout.LayoutParams frame = new FrameLayout.LayoutParams(-1, Math.round(60 * density),
                    android.view.Gravity.BOTTOM);
            frame.leftMargin = frame.rightMargin = Math.round(16 * density);
            frame.bottomMargin = Math.round(24 * density);
            root.addView(overlay, frame);
            overlay.decor.setBlur(overlay, 14 * density);
            setContentView(root);
        }

        @Override protected void onDestroy() {
            if (overlay != null) overlay.decor.setBlur(overlay, 0);
            if (owner != null) owner.destroy();
            super.onDestroy();
        }
    }
}
