package com.longbridge.nsh;

import android.animation.ValueAnimator;
import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Rect;
import android.graphics.drawable.ColorDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.View;
import android.webkit.WebView;
import android.widget.FrameLayout;
import android.widget.TextView;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;

/** A real WebView must keep painting when a sibling samples its backdrop, including after updates. */
public final class WebBackdropRegression extends Instrumentation {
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
            await(() -> host.web.getHeight() > 0 && host.web.getContentHeight() > 1000);
            assertCaptured(false);
            assertPainted();
            require(contrast() > 15, "solid control must show the stripes through its fill");

            // Start a fresh page under the blur, as a real app does. Enabling blur only after
            // the full page has rasterized can leave old tiles in the cache and hide the failure.
            onMain(host::finish);
            waitForIdleSync();
            intent.putExtra("blur", true);
            host = (HostActivity) startActivitySync(intent);
            await(() -> host.web.getHeight() > 0 && host.web.getContentHeight() > 1000);
            assertPainted();
            assertCaptured(true);
            for (int count = 0; count <= 2; count++) {
                int value = count;
                onMain(() -> { host.counter.setText("Counter " + value); host.first.invalidate(); });
                assertPainted();
            }
            require(contrast() < 8, "the overlay must still blur its backdrop");

            // Two backdrops share the page's layer. Releasing one must not disable the other.
            onMain(() -> host.second.decor.setBlur(host.second, 20 * host.density));
            afterFrame();
            onMain(() -> host.first.decor.setBlur(host.first, 0));
            assertCaptured(true);
            assertPainted();
            onMain(() -> host.second.setVisibility(View.GONE));
            assertCaptured(false);
            onMain(() -> host.second.setVisibility(View.VISIBLE));
            assertCaptured(true);

            // A page moved in front of the backdrop is no longer sampled.
            onMain(() -> { host.root.removeView(host.page); host.root.addView(host.page, 2); });
            assertCaptured(false);
            onMain(() -> { host.root.removeView(host.page); host.root.addView(host.page, 0); });
            assertCaptured(true);
            onMain(() -> host.root.removeView(host.second));
            assertCaptured(false);
            onMain(() -> host.root.addView(host.second));
            assertCaptured(true);
            assertPainted();

            // The layer belongs to the WebBox, so a replacement renderer inherits the active capture.
            AtomicBoolean terminated = new AtomicBoolean();
            onMain(() -> {
                var process = host.web.getWebViewRenderProcess();
                if (process != null) terminated.set(process.terminate());
            });
            if (terminated.get()) {
                await(() -> host.box.getChildCount() == 0);
                onMain(() -> { host.box.command(4, null); host.web = (WebView) host.box.getChildAt(0); });
                await(() -> host.web.getContentHeight() > 1000);
                assertCaptured(true);
                assertPainted();
                result.putString("renderer", "Replacement renderer painted under the active backdrop");
            } else {
                result.putString("renderer", "No separate WebView renderer to terminate on this device");
            }
            onMain(() -> host.second.decor.setBlur(host.second, 0));
            assertCaptured(false);
            assertPainted();
            onMain(host::finish);
            waitForIdleSync();
            wholePage(intent);
            onMain(host::finish);
            waitForIdleSync();
            longPage(intent, page -> { });
            onMain(host::finish);
            waitForIdleSync();
            longPage(intent, HostActivity::makeCard);
            onMain(host::finish);
            waitForIdleSync();
            longPage(intent, HostActivity::makeShared);
            onMain(host::finish);
            waitForIdleSync();
            longPage(intent, HostActivity::makeSticky);
            onMain(host::finish);
            waitForIdleSync();
            longPage(intent, HostActivity::makeHero);
            flyBack();
            result.putString("stream",
                    "WebBackdropRegression: PASS (pixels, blur, shared layer lifetime, whole and long pages)\n");
        } catch (Throwable error) {
            result.putString("stream", "WebBackdropRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    private void assertCaptured(boolean captured) throws Exception {
        await(() -> (host.box.captureLayer() != null) == captured);
        afterFrame();
    }

    /** Opens a page of {@code rows} at its full length in a scroll view. */
    private void open(Intent intent, int rows) throws Exception {
        intent.putExtra("rows", rows);
        host = (HostActivity) startActivitySync(intent);
        await(() -> host.web.getContentHeight() >= rows * ROW && host.web.getHeight() >= rows * ROW * host.density - 1);
    }

    /** A page that fits the GPU's largest texture is on its layer whole: scrolling does not draw it again. */
    private void wholePage(Intent intent) throws Exception {
        open(intent, FEW_ROWS);
        assertRows(0);
        AtomicInteger drawn = new AtomicInteger();
        // Drawn with the page, each time.
        onMain(() -> host.web.setForeground(new ColorDrawable() {
            @Override public void draw(Canvas canvas) { drawn.incrementAndGet(); }
        }));
        await(() -> drawn.get() > 0);
        afterFrame();
        int before = drawn.get(), most = host.web.getHeight() - host.scroller.getHeight();
        glide(most);
        assertRows(most);
        glide(0);
        int again = drawn.get() - before;
        require(again == 0, "scrolling drew a page that fits its layer again, " + again + " times");
    }

    /**
     * A page longer than the GPU's largest texture, at its full length in a scroll view: wherever it is scrolled to, in
     * a jump or animated, it is painted, in the window and behind the blur, and the window comes to rest. So it does in
     * what {@code around} puts it in.
     */
    private void longPage(Intent intent, Consumer<HostActivity> around) throws Exception {
        open(intent, ROWS);
        onMain(() -> around.accept(host));
        int most = Math.round(host.web.getHeight() * host.scale) - host.scroller.getHeight();
        for (int to : new int[] {0, most / 2, most / 2 + host.scroller.getHeight() / 3, most}) {
            onMain(() -> host.scroller.scrollToPx(0, to, false));
            assertRows(to);
        }
        glide(0);
        assertRows(0);
        glide(most);
    }

    /**
     * The long page goes back into the page below with the finger, as a hero: its layer holds the rows that show where
     * the flight is, others than the scroll view would show, from the first frame on, which places the heroes as it is
     * drawn.
     */
    private void flyBack() throws Exception {
        int from = host.web.getHeight() / 2;
        onMain(() -> host.scroller.scrollToPx(0, from, false));
        assertRows(from);
        CountDownLatch flies = new CountDownLatch(1);
        AtomicBoolean held = new AtomicBoolean();
        onMain(() -> {
            host.stack.backStarted();
            host.stack.backProgressed(0.3f);
            host.root.postOnAnimation(new Runnable() {
                @Override public void run() {
                    if (host.stack.flight().flying() == 0) {
                        host.root.postOnAnimation(this);
                        return;
                    }
                    // Nothing has moved yet since the last frame was drawn.
                    held.set(host.layerHoldsWindow());
                    flies.countDown();
                }
            });
        });
        require(flies.await(5, TimeUnit.SECONDS), "the hero must fly");
        require(held.get(), "the first frame of the flight showed the page past its layer");
        assertRows(Math.round(from * 0.7f));
        onMain(() -> host.stack.backProgressed(0.6f));
        assertRows(Math.round(from * 0.4f));
        onMain(host.stack::backCancelled);
        await(() -> host.stack.flight() == null);
        assertRows(from);
    }

    /** The page of rows, scrolled to {@code at}, is painted there and comes to rest. */
    private void assertRows(int at) throws Exception {
        long deadline = SystemClock.uptimeMillis() + 5000;
        while (!rowsPainted()) {
            require(SystemClock.uptimeMillis() < deadline, "the page is not painted at " + at);
            Thread.sleep(50);
        }
        require(contrast() < 8, "the overlay must blur the page at " + at);
        require(behind() < 235, "the page must show behind the overlay at " + at + ": " + behind());
        Thread.sleep(500);
        int before = host.frames.get();
        Thread.sleep(2000);
        int drawn = host.frames.get() - before;
        // The scroll bar fades in the first of them.
        require(drawn < 40, "a page at rest at " + at + " was drawn " + drawn + " times in 2 seconds");
    }

    /**
     * Scrolls to {@code to} animated, several windows a frame here: every frame draws the page's layer around what it
     * shows, though the scroll view steps after the pre-draw that places it.
     */
    private void glide(int to) throws Exception {
        CountDownLatch there = new CountDownLatch(1);
        AtomicInteger frames = new AtomicInteger(), missed = new AtomicInteger();
        onMain(() -> {
            host.scroller.scrollToPx(0, to, true);
            host.root.postOnAnimation(new Runnable() {
                @Override public void run() {
                    // Nothing has moved yet since the last frame was drawn.
                    frames.incrementAndGet();
                    if (!host.layerHoldsWindow()) missed.incrementAndGet();
                    if (host.scroller.hostScrollY() == to) there.countDown();
                    else host.root.postOnAnimation(this);
                }
            });
        });
        require(there.await(5, TimeUnit.SECONDS), "the animated scroll must get to " + to);
        require(missed.get() == 0, missed + " of " + frames + " frames showed the page past its layer");
    }

    /** Whether the rows in the window have the colors of those the page is scrolled to. */
    private boolean rowsPainted() {
        Bitmap image = getUiAutomation().takeScreenshot();
        require(image != null, "OS screenshot unavailable");
        try {
            AtomicInteger top = new AtomicInteger();
            onMain(() -> top.set(host.top()));
            float row = ROW * host.density * host.scale;
            int bottom = image.getHeight() - Math.round(48 * host.density);
            for (int i = (int) ((bottom / 3 - top.get()) / row) + 1; ; i++) {
                int middle = Math.round(top.get() + (i + 0.5f) * row);
                if (middle >= bottom) return true;
                int pixel = image.getPixel(image.getWidth() * 7 / 8, middle);
                if (Math.abs(Color.green(pixel) - green(i)) > 5) return false;
            }
        } finally { image.recycle(); }
    }

    /** Check the actual window pixels: DOM, dimensions and native style all stay valid in the failure. */
    private void assertPainted() throws Exception {
        long deadline = SystemClock.uptimeMillis() + 5000;
        int hits, samples;
        do {
            afterFrame();
            int[] at = new int[2];
            onMain(() -> host.web.getLocationOnScreen(at));
            Bitmap image = getUiAutomation().takeScreenshot();
            require(image != null, "OS screenshot unavailable");
            try {
                int width = host.web.getWidth(), height = host.web.getHeight();
                hits = 0; samples = 0;
                for (int y = height * 3 / 4; y < height * 7 / 8; y += 4) {
                    for (int x = width * 3 / 4; x < width * 7 / 8; x += 4) {
                        int pixel = image.getPixel(at[0] + x, at[1] + y);
                        if (Math.abs(Color.red(pixel) - 199) < 5 && Math.abs(Color.green(pixel) - 230) < 5
                                && Math.abs(Color.blue(pixel) - 250) < 5) hits++;
                        samples++;
                    }
                }
                if (hits > samples * 0.9) return;
            } finally { image.recycle(); }
        } while (SystemClock.uptimeMillis() < deadline);
        throw new AssertionError("lower WebView content is not painted: " + hits + "/" + samples);
    }

    /** The overlay's mean red: the page's dark stripes show in it, a missing page leaves its fill over white. */
    private double behind() {
        return reds()[0];
    }

    /** Stripe contrast inside the overlay; blurring keeps its fill but removes the sharp stripes. */
    private double contrast() {
        return reds()[1];
    }

    /** The mean and standard deviation of the overlay's red where the page is striped. */
    private double[] reds() {
        int[] at = new int[2];
        onMain(() -> host.first.getLocationOnScreen(at));
        Bitmap image = getUiAutomation().takeScreenshot();
        require(image != null, "OS screenshot unavailable");
        try {
            double sum = 0, squares = 0;
            int count = 0;
            int y = at[1] + host.first.getHeight() / 2;
            for (int x = host.first.getWidth() / 8; x < host.first.getWidth() / 3; x++) {
                int red = Color.red(image.getPixel(at[0] + x, y));
                sum += red; squares += red * red; count++;
            }
            return new double[] {sum / count, Math.sqrt(squares / count - Math.pow(sum / count, 2))};
        } finally { image.recycle(); }
    }

    private void afterFrame() throws Exception {
        CountDownLatch frame = new CountDownLatch(1);
        onMain(() -> host.root.postOnAnimation(() -> host.root.postOnAnimation(frame::countDown)));
        require(frame.await(5, TimeUnit.SECONDS), "window did not produce a frame");
        waitForIdleSync();
    }

    private void await(BooleanSupplier condition) throws Exception {
        long deadline = SystemClock.uptimeMillis() + 10000;
        AtomicBoolean done = new AtomicBoolean();
        do {
            onMain(() -> done.set(condition.getAsBoolean()));
            if (done.get()) return;
            Thread.sleep(20);
        } while (SystemClock.uptimeMillis() < deadline);
        throw new AssertionError("native condition timed out");
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    /** The rows of the long page, and how high each is (CSS px, dp): 84,000 px on a Pixel. */
    private static final int ROWS = 400, ROW = 80;
    /** The rows of one that fits any GPU's largest texture: 6,300 px on a Pixel, more than two windows. */
    private static final int FEW_ROWS = 30;

    private static int green(int row) {
        return 60 + row * 37 % 180;
    }

    /** A nested WebBox, two native siblings, and constant HTML taller than the viewport, or a page of rows. */
    public static final class HostActivity extends Activity {
        NshView owner;
        WebBox box;
        WebView web;
        FrameLayout root, page;
        Box first, second;
        TextView counter;
        ScrollBox scroller;
        StackBox stack;
        final AtomicInteger frames = new AtomicInteger();
        float density, scale = 1;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            density = getResources().getDisplayMetrics().density;
            owner = new NshView(this);
            root = new FrameLayout(this);
            page = new FrameLayout(this);
            root.addView(page, new FrameLayout.LayoutParams(-1, -1));
            box = (WebBox) WebBox.make(this, owner.mounter(), 4);
            web = (WebView) box.getChildAt(0);
            int rows = getIntent().getIntExtra("rows", 0);
            if (rows > 0) {
                scroller = new ScrollBox(this, owner.mounter(), 2);
                scroll(box, getResources().getDisplayMetrics().widthPixels, Math.round(rows * ROW * density));
                page.addView(scroller, new FrameLayout.LayoutParams(-1, -1));
                getWindow().addOnFrameMetricsAvailableListener((window, metrics, dropped) -> frames.incrementAndGet(),
                        new Handler(Looper.getMainLooper()));
            } else {
                page.addView(box, new FrameLayout.LayoutParams(-1, -1));
            }
            String html = "<!doctype html><meta name='viewport' content='width=device-width,initial-scale=1'>"
                    + "<style>body{margin:0;background:white;font:24px/1.6 sans-serif}"
                    + "header{height:100px;background:repeating-linear-gradient(90deg,#142e44 0 12px,white 12px 24px)}"
                    + "section{box-sizing:border-box;height:180px;padding:24px;background:#c7e6fa}</style><header></header>";
            for (int i = 0; i < 20; i++) html += "<section>Persistent WebView paragraph " + i + ".</section>";
            if (rows > 0) html = rowsHtml(rows);
            box.configure(new Object[]{2, html, "https://blur.test/"}, null, null, null, true, true, false, false, null, null, false);
            first = overlay(6, 36);
            second = overlay(8, 120);
            if (getIntent().getBooleanExtra("blur", false)) first.decor.setBlur(first, 20 * density);
            counter = new TextView(this);
            counter.setTextSize(16);
            counter.setGravity(Gravity.CENTER);
            first.addView(counter);
            first.addOnLayoutChangeListener((v,l,t,r,b,ol,ot,or_,ob) -> {
                Box.Frame frame = Box.frame(counter);
                frame.right = r - l; frame.bottom = b - t;
                Box.place(counter);
            });
            setContentView(root);
        }

        /** Puts {@code view} in the scroll view, {@code width} by {@code height}. */
        private void scroll(View view, int width, int height) {
            scroller.content.contentWidth = width;
            scroller.content.contentHeight = height;
            put(view, scroller.content, width, height);
        }

        private static void put(View view, Box in, int width, int height) {
            Box.Frame frame = Box.frame(view);
            frame.right = width;
            frame.bottom = height;
            in.addView(view, frame);
        }

        /** Where the top of the page is on the screen: a hero shows where its flight is. */
        int top() {
            int[] at = new int[2];
            HeroFlight flight = stack == null ? null : stack.flight();
            (flight == null ? web : stack).getLocationOnScreen(at);
            return flight == null ? at[1] : at[1] + Math.round(flight.bounds(0).top);
        }

        /** Whether the page's layer holds what the window shows of the page. */
        boolean layerHoldsWindow() {
            int[] at = new int[2];
            root.getLocationOnScreen(at);
            float top = (at[1] - top()) / scale, bottom = top + root.getHeight() / scale;
            Rect part = box.captureLayer().part;
            return part.top <= Math.max(0, top) && part.bottom >= Math.min(bottom, web.getHeight());
        }

        /** {@code overflow: "hidden"} and an outer {@code boxShadow}: a box of its own goes around the web view. */
        void makeCard() {
            box.decor.boxShadows = new float[] {0, 4 * density, 12 * density, 0, 0};
            box.decor.boxShadowColors = new int[] {Color.argb(64, 0, 0, 0)};
            box.setStyleClip(true);
            require(web.getParent() != box, "a box that clips and casts a shadow must wrap its web view");
        }

        /** In a shared element that has moved to 3/4 of its size ({@code sharedResize="scale"}), the window's width. */
        void makeShared() {
            scale = 0.75f;
            int shown = box.getWidth(), width = Math.round(shown / scale), height = box.getHeight();
            scroller.content.removeView(box);
            Box shared = new Box(this, owner.mounter(), 5);
            scroll(shared, shown, Math.round(height * scale));
            shared.addView(box);
            Box.Frame frame = Box.frame(box);
            frame.right = width;
            frame.bottom = height;
            Box.place(box);
            shared.follow(new ValueAnimator(), true, width, height);
        }

        /** Sticky: it stays where it is in the window until half of its length is scrolled. */
        void makeSticky() {
            owner.mounter().views.put(4, box);
            float half = box.getHeight() / 2f;
            scroller.setSticky(new int[] {4}, new float[] {0}, new float[] {half}, new boolean[] {false});
        }

        /** A hero, at its full length, of a page over its source's, which is as wide as the window and half as high. */
        void makeHero() {
            Mounter mounter = owner.mounter();
            int width = root.getWidth(), height = root.getHeight();
            stack = new StackBox(this, mounter, 9);
            StackBox.ScreenBox[] pages = new StackBox.ScreenBox[2];
            for (int i = 0; i < 2; i++) {
                pages[i] = new StackBox.ScreenBox(this, mounter, 10 + i);
                Box.Frame frame = Box.frame(pages[i].root);
                frame.right = width;
                frame.bottom = height;
                pages[i].root.setLayoutParams(frame);
                mounter.views.put(10 + i, pages[i]);
                stack.screens.add(10 + i);
            }
            Box source = new Box(this, mounter, 12);
            put(source, pages[0].root, width, height / 2);
            root.removeView(page);
            put(page, pages[1].root, width, height);
            root.addView(stack, 0, new FrameLayout.LayoutParams(-1, -1));
            stack.reconcile();
            mounter.views.put(4, box);
            mounter.views.put(12, source);
            // A page that fades; the hero, its source, not their bounds alone, and both clipped as they change size.
            pages[1].animation = 1;
            pages[1].heroLinks = new int[] {4, 12, 0, 1, 1};
        }

        /** Rows striped on the left half, each of a color of its own on the right. */
        private static String rowsHtml(int rows) {
            StringBuilder html = new StringBuilder("<!doctype html><meta name='viewport' content='width=device-width'>"
                    + "<style>body{margin:0}div{height:" + ROW + "px;background:"
                    + "repeating-linear-gradient(90deg,#142e44 0 12px,white 12px 24px)}i{display:block;height:100%;"
                    + "margin-left:50%}</style>");
            for (int i = 0; i < rows; i++) {
                html.append("<div><i style='background:rgb(200,").append(green(i)).append(",250)'></i></div>");
            }
            return html.toString();
        }

        private Box overlay(int id, int top) {
            Box overlay = new Box(this, owner.mounter(), id);
            overlay.decor.fill = Color.argb(199, 245, 245, 250);
            FrameLayout.LayoutParams frame = new FrameLayout.LayoutParams(-1, Math.round(48 * density));
            frame.leftMargin = frame.rightMargin = Math.round(24 * density);
            frame.topMargin = Math.round(top * density);
            root.addView(overlay, frame);
            return overlay;
        }

        @Override protected void onDestroy() {
            if (first != null) first.decor.setBlur(first, 0);
            if (second != null) second.decor.setBlur(second, 0);
            if (box != null) box.destroy();
            if (owner != null) owner.destroy();
            super.onDestroy();
        }
    }
}
