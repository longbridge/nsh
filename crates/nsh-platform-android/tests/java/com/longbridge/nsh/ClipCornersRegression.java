package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Path;
import android.graphics.Rect;
import android.graphics.Region;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.text.Layout;
import android.text.PrecomputedText;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.text.style.AbsoluteSizeSpan;
import android.view.PixelCopy;
import android.view.View;
import android.view.ViewGroup;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/**
 * A view that clips its content ({@code overflow: hidden}) clips it to the corners a transition of {@code borderRadius}
 * shows. Before the fix its background's corners moved, and its content was cut to the corners at the end of the
 * transition from its first frame, the delay before it included.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/clip-corners/run.py
 * </pre>
 */
public final class ClipCornersRegression extends Instrumentation {
    private static final int VIEW_STYLE = 5, SHAPE = 16;
    private static final int DELAY = 1000, DURATION = 3000;
    /** The views (dp): their side, where they are down the screen, and the corners they go to. */
    private static final int SIDE = 100, GAP = 10, RADIUS = 50;
    /** What tells the views apart; each is filled by a red child. */
    private static final String[] VIEWS = {"a box", "a box with a shadow", "continuous corners", "uneven corners", "a scroll view",
            "continuous corners with a shadow", "continuous corners over many draws"};
    private static final int SHADOW = 1, CONTINUOUS = 2, UNEVEN = 3, SCROLL = 4, CONTINUOUS_SHADOW = 5, CONTINUOUS_MANY = 6;
    /** The children of {@link #CONTINUOUS_MANY}. */
    private static final int MANY = 20;
    /** Px the clip on screen may be off along the corner's diagonal: a frame or two of the move, and its soft edge. */
    private static final int OFF = 3;
    private HostActivity host;
    private Handler copies;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        try {
            HandlerThread thread = new HandlerThread("copies");
            thread.start();
            copies = new Handler(thread.getLooper());
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            host = (HostActivity) startActivitySync(intent);
            waitForIdleSync();
            onMain(this::styledLabel);
            onMain(this::textInk);
            onMain(this::mixedCorners);
            onMain(() -> styles(0, false));
            Thread.sleep(500);
            StringBuilder failures = new StringBuilder();
            moves(1, failures);
            moves(0, failures);
            require(failures.length() == 0, failures.toString());
            result.putString("stream", "ClipCornersRegression: PASS (" + String.join(", ", VIEWS) + ")\n");
        } catch (Throwable error) {
            result.putString("stream", "ClipCornersRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    /** Four independent CSS corners keep their wire order, clipping and round reset across native paths. */
    private void mixedCorners() {
        float[] shapes = {-1, 2, Float.NEGATIVE_INFINITY, 0}; // scoop, squircle, notch, bevel
        for (int k : new int[] {0, SHADOW, SCROLL}) {
            style(k, 20, false, shapes);
            Decor decor = Decor.of(host.views[k]);
            require(java.util.Arrays.equals(decor.cornerShapes, shapes), "four CSS Ks lost their wire order");
            require(!decor.continuous && !decor.uniformRadius(), "mixed shapes took the legacy round fast path");
            // An omitted optional record must reset every corner, not retain a previous shape.
            style(k, 20, false);
            require(decor.roundShapes() && decor.uniformRadius(), "round packet retained mixed corners");
        }
        style(CONTINUOUS, 20, false);
        Decor legacy = Decor.of(host.views[CONTINUOUS]);
        require(legacy.continuous && legacy.roundShapes(), "legacy continuous packet changed");
        style(CONTINUOUS, 20, false, new float[] {2, 1, 1, 1});
        require(!legacy.continuous && java.util.Arrays.equals(legacy.cornerShapes, new float[] {2, 1, 1, 1}),
                "a single CSS corner did not replace continuous with three round corners");

        Box box = new Box(host, host.owner.mounter(), 90);
        box.layout(0, 0, 120, 120);
        box.clip = true;
        Decor decor = box.decor;
        java.util.Arrays.fill(decor.radii, 40);
        System.arraycopy(shapes, 0, decor.cornerShapes, 0, 4);
        decor.clip(box, true);
        require(decor.needsPathClip(true), "mixed corners did not select path clipping");
        Path path = decor.shape(new Rect(0, 0, 120, 120), 0, new Path());
        Region region = new Region();
        region.setPath(path, new Region(0, 0, 120, 120));
        int[][] points = {{15, 15}, {105, 15}, {105, 105}, {15, 105}};
        boolean[] inside = {false, true, false, false};
        for (int i = 0; i < 4; i++) {
            int x = points[i][0], y = points[i][1];
            require(region.contains(x, y) == inside[i], "wrong mixed painted corner " + i);
            require(decor.clipsOut(box, x, y) != inside[i], "wrong mixed touch corner " + i);
        }
        // A round corner in a mixed path must remain convex, not take scoop's reflection.
        decor.cornerShapes[0] = 1;
        region.setPath(decor.shape(new Rect(0, 0, 120, 120), 0, path), new Region(0, 0, 120, 120));
        require(region.contains(15, 15) && !decor.clipsOut(box, 15, 15), "mixed round corner became concave");
        decor.cornerShapes[0] = -2;
        region.setPath(decor.shape(new Rect(0, 0, 120, 120), 0, path), new Region(0, 0, 120, 120));
        require(!region.contains(15, 15) && decor.clipsOut(box, 15, 15), "changed K reused a stale curve");
        cornerCaches(box);
        // Changing K reuses bounded per-corner buffers; a square ignores its numeric radius.
        java.util.Arrays.fill(decor.cornerShapes, Float.POSITIVE_INFINITY);
        region.setPath(decor.shape(new Rect(0, 0, 120, 120), 0, path), new Region(0, 0, 120, 120));
        require(region.contains(1, 1) && !decor.clipsOut(box, 1, 1), "square still cut into its radius");
        java.util.Arrays.fill(decor.cornerShapes, 1);
        decor.cornersChanged(box, false);
        region.setPath(decor.shape(new Rect(0, 0, 120, 120), 0, path), new Region(0, 0, 120, 120));
        require(decor.uniformRadius() && box.getClipToOutline() && region.contains(15, 15),
                "round reset lost native outline clipping");
    }

    /** Private geometry caches keep all four Ks in their keys, without growing the curve buffers. */
    private void cornerCaches(Box box) {
        try {
            Decor decor = box.decor;
            Rect bounds = new Rect(0, 0, 120, 120);
            Path shape = decor.shape(bounds, 0, new Path());
            java.lang.reflect.Field curvesField = Decor.class.getDeclaredField("shapedCurves");
            curvesField.setAccessible(true);
            float[][] buffers = ((float[][]) curvesField.get(decor)).clone();
            decor.cornerShapes[0] = -3;
            decor.shape(bounds, 2, shape);
            float[][] after = (float[][]) curvesField.get(decor);
            require(after.length == 4 && after[0] == buffers[0] && after[1] == buffers[1],
                    "changing K or inset allocated another curve buffer");

            java.lang.reflect.Method outside = Box.class.getDeclaredMethod("outside", Path.class, float.class);
            outside.setAccessible(true);
            require((Boolean) outside.invoke(box, decor.shape(bounds, 0, shape), 0f), "could not build corner pieces");
            java.lang.reflect.Field keyField = Box.class.getDeclaredField("outsideFor");
            keyField.setAccessible(true);
            float[] key = (float[]) keyField.get(box);
            for (int i = 0; i < 4; i++) {
                decor.cornerShapes[i] = i % 2 == 0 ? -1 : 2;
                require((Boolean) outside.invoke(box, decor.shape(bounds, 0, shape), 0f), "could not update corner pieces");
                require(key == keyField.get(box) && key[8 + i] == decor.cornerShapes[i], "stale corner pieces " + i);
            }
            decor.cornerShapes[2] = Float.NEGATIVE_INFINITY;
            decor.borderWidths[0] = 4;
            decor.borderWidths[1] = 6;
            decor.borderWidths[2] = 8;
            decor.borderWidths[3] = 10;
            java.lang.reflect.Method padding = Decor.class.getDeclaredMethod("paddingShape", Rect.class, float.class, Path.class);
            padding.setAccessible(true);
            Path inner = (Path) padding.invoke(decor, bounds, 0f, new Path());
            Region region = new Region();
            region.setPath(inner, new Region(bounds));
            require(!region.contains(105, 105) && region.contains(60, 60), "padding shadow ignored the notch corner");

            Decor.clearCaches();
            decor.boxShadows = new float[] {0, 0, 4, 0, 0};
            decor.boxShadowColors = new int[] {0x80000000};
            java.lang.reflect.Field shadowsField = Decor.class.getDeclaredField("SHADOWS");
            shadowsField.setAccessible(true);
            android.util.LruCache<?, ?> shadows = (android.util.LruCache<?, ?>) shadowsField.get(null);
            Bitmap image = Bitmap.createBitmap(160, 160, Bitmap.Config.ARGB_8888);
            Canvas canvas = new Canvas(image);
            for (String method : new String[] {"drawShadowSlices", "drawCachedShadow"}) {
                java.lang.reflect.Method draw = Decor.class.getDeclaredMethod(method, Canvas.class, Rect.class,
                        method.equals("drawShadowSlices") ? boolean.class : int.class);
                draw.setAccessible(true);
                for (boolean inset : new boolean[] {false, true}) {
                    decor.boxShadows[4] = inset ? 1 : 0;
                    decor.cornerShapes[1] = 2;
                    draw.invoke(decor, canvas, bounds, method.equals("drawShadowSlices") ? (Object) inset : (Object) 0);
                    int misses = shadows.missCount();
                    decor.cornerShapes[1] = 0;
                    draw.invoke(decor, canvas, bounds, method.equals("drawShadowSlices") ? (Object) inset : (Object) 0);
                    require(shadows.missCount() > misses, method + " reused a stale " + (inset ? "inset" : "outer") + " shadow");
                }
            }
            image.recycle();
            Decor.clearCaches();
        } catch (ReflectiveOperationException error) {
            throw new AssertionError(error);
        }
    }

    /** Updating the tick beside a price should not damage the list just because the price has two colors. */
    private void styledLabel() {
        if (android.os.Build.VERSION.SDK_INT < 29) return;
        Mounter m = host.owner.mounter();
        Box window = new Box(host, m, 10), list = new Box(host, m, 11), row = new Box(host, m, 12);
        TextBox price = new TextBox(host, m, 13);
        Box tick = new Box(host, m, 14);
        window.layout(0, 0, 480, 800);
        list.layout(0, 0, 400, 600);
        row.layout(0, 0, 360, 80);
        tick.layout(300, 20, 320, 40);
        row.addView(price);
        row.addView(tick);
        list.addView(row);
        window.addView(list);
        for (Layout label : new Layout[] {price(0), price(4), price(-4), price(4.2f),
                label("AV", 42, 4.2f, 2), label("MARKET", 42, -1.05f, 6), label("abc abc ", 42, -4, 4, 8)}) {
            price.layout(0, 0, 280, 80);
            price.setLayout(label, 8, 8, 260, 64);
            tick.setTranslationX(tick.getTranslationX() + 1);
            require(price.drawsInside() && row.getClipChildren() && list.getClipChildren() && window.getClipChildren(),
                    "a styled price lost clipping: row=" + row.getClipChildren() + ", list=" + list.getClipChildren()
                            + ", window=" + window.getClipChildren());
            // Shift one pixel of actual ink past each edge. A tight advance alone misses overhangs.
            Bitmap image = Bitmap.createBitmap(280, 80, Bitmap.Config.ARGB_8888);
            Canvas canvas = new Canvas(image);
            canvas.translate(8, 8);
            TextLayouts.drawLayout(label).draw(canvas);
            int first = image.getWidth(), last = -1;
            for (int y = 0; y < image.getHeight(); y++) {
                for (int x = 0; x < image.getWidth(); x++) {
                    if (image.getPixel(x, y) == 0) continue;
                    first = Math.min(first, x);
                    last = Math.max(last, x);
                }
            }
            require(first > 0 && first < last && last < image.getWidth() - 1, "expected ink with a clear margin");
            if (android.os.Build.VERSION.SDK_INT >= 35) {
                // Keep the bitmap's margin out of the test box. Negative tracking can put real ink past
                // the advance; in that case clipping would be wrong even though the label is one line.
                // The core gives negative tracking its spacing back: a pixel more here.
                int tight = (int) Math.ceil(label.getLineWidth(0));
                for (int width = tight; width <= tight + 1; width++) {
                    boolean fits = first >= 8 && last < 8 + width;
                    price.layout(0, 0, width, 80);
                    price.setLayout(label, 0, 8, width, 64);
                    tick.setTranslationX(tick.getTranslationX() + 1);
                    require(price.drawsInside() == fits && row.getClipChildren() == fits
                                    && list.getClipChildren() == fits && window.getClipChildren() == fits,
                            label.getText() + ": ink " + (first - 8) + ".." + (last - 8) + " in " + width
                                    + "px, clipping=" + row.getClipChildren());
                }
            }
            for (int shift : new int[] {-first - 1, price.getWidth() - last}) {
                price.setLayout(label, 8 + shift, 8, price.getWidth(), 64);
                require(!price.drawsInside() && !row.getClipChildren() && !list.getClipChildren() && !window.getClipChildren(),
                        "the price would clip at offset " + shift);
            }
        }
        if (android.os.Build.VERSION.SDK_INT < 35) return;
        // Both edges with the shift of the letter spacing, or both without it: the first line's right edge is in doubt
        // here, the second line has the left one.
        Layout lines = label("MARKET\nA", 42, -1.05f, 8);
        float[] shifted = TextBox.ink(lines, TextLayouts.drawLayout(lines), 2, 260);
        float[] doubtful = TextBox.ink(lines, TextLayouts.drawLayout(lines), 2, shifted[2] - 0.1f);
        require(doubtful[2] < shifted[2] && doubtful[0] < shifted[0], "a right edge without the shift, a left one with it: "
                + java.util.Arrays.toString(shifted) + ", " + java.util.Arrays.toString(doubtful));
    }

    private static Layout price(float spacing) {
        String text = "189.84 +1.25%";
        return spacing == 0 ? label(text, 18, 0, 7, text.length()) : label(text, 18, spacing, 3, 7, text.length());
    }

    private static Layout label(String text, int size, float spacing, int... ends) {
        boolean mixed = ends.length == 3;
        int[] runs = new int[12 * ends.length];
        float[] metrics = new float[9 * ends.length];
        for (int i = 0; i < ends.length; i++) {
            int[] run = {i == 0 ? 0 : ends[i - 1], ends[i], 400, 0, i == 0 ? 0xff222222 : 0xff008844,
                    0, -1, -1, 0, 0, 0, -1};
            System.arraycopy(run, 0, runs, i * 12, 12);
            metrics[i * 9] = mixed && i == 1 ? 24 : size;
            metrics[i * 9 + 2] = mixed && i > 0 ? 0 : spacing;
        }
        Object prepared = TextLayouts.prepare(text, runs, metrics, new String[0], TextLayouts.ALIGN_LEFT,
                0, 0, 1, 0, 0, 0, 0, 0, new float[0], null, 400, false, size, 0);
        return (Layout) TextLayouts.layout(prepared, 260, 64);
    }

    /** A cheap ink check can let a parent clip its children. It must not remeasure a styled line for every run. */
    @SuppressWarnings("deprecation") // Only the constructor lets a StaticLayout count horizontal queries.
    private void textInk() {
        if (android.os.Build.VERSION.SDK_INT < 29) return;
        Mounter mounter = host.owner.mounter();
        TextBox text = new TextBox(host, mounter, 9001);
        text.layout(0, 0, 2048, 100);
        TextPaint paint = new TextPaint();
        paint.setTextSize(16);
        SpannableStringBuilder runs = new SpannableStringBuilder();
        for (int i = 0; i < 128; i++) {
            runs.append("w", new AbsoluteSizeSpan(12 + i % 2), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        PrecomputedText prepared = PrecomputedText.create(runs, new PrecomputedText.Params.Builder(paint).build());
        int[] queries = {0};
        Layout line = new StaticLayout(prepared, paint, 2048, Layout.Alignment.ALIGN_NORMAL, 1, 0, false) {
            @Override public float getPrimaryHorizontal(int offset) {
                queries[0]++;
                return super.getPrimaryHorizontal(offset);
            }
        };
        Layout plain = StaticLayout.Builder.obtain("Text", 0, 4, paint, 2048).build();
        text.setLayout(plain, 0, 0, 2048, 100);
        require(text.drawsInside(), "a short label should still allow clipping");
        text.setLayout(line, 0, 0, 2048, 100);
        require(queries[0] <= 1, "a single line asked for " + queries[0] + " horizontal positions");
        require(text.drawsInside(), "a long styled line that fits should allow clipping");
        text.setLayout(plain, -50, 0, 2048, 100);
        require(!text.drawsInside(), "a shifted label must not clip its overhang");
    }

    /** From square to round corners or back: checked in the delay, twice on the way, and at the end. */
    private void moves(int to, StringBuilder failures) throws Exception {
        onMain(() -> styles(to, true));
        int[] at = {DELAY / 2, DELAY + DURATION / 3, DELAY + 2 * DURATION / 3, DELAY + DURATION + 500};
        String[] when = {"in the delay", "a third of the way", "two thirds of the way", "at the end"};
        long start = android.os.SystemClock.uptimeMillis();
        for (int i = 0; i < at.length; i++) {
            Thread.sleep(Math.max(0, start + at[i] - android.os.SystemClock.uptimeMillis()));
            int[] corners = new int[VIEWS.length];
            // Plain round while they move, which is what keeps these frames cheap, and exact whenever they rest.
            boolean rests = i == 0 || i == 3;
            onMain(() -> {
                for (int k : new int[] {CONTINUOUS, CONTINUOUS_SHADOW, CONTINUOUS_MANY}) {
                    Box box = (Box) host.views[k];
                    Box clipping = k == CONTINUOUS_SHADOW ? (Box) box.getChildAt(0) : box; // its content wrapper
                    require(clipping.decor.clipsContinuous() == rests && clipping.getClipToOutline() != rests,
                            VIEWS[k] + ", " + (rests ? "at rest" : "moving") + ": clips to " + (rests ? "plain" : "continuous") + " corners");
                }
            });
            Bitmap shown = screen(corners);
            for (int k = 0; k < VIEWS.length; k++) {
                int cut = cut(shown, k);
                if (Math.abs(cut - corners[k]) > OFF) {
                    failures.append('\n').append(VIEWS[k]).append(to == 1 ? ", to round, " : ", to square, ").append(when[i])
                            .append(": its content is cut ").append(cut).append(" px into the corner, its shape ").append(corners[k]);
                }
            }
            // The check itself: the corners are where the transition has them.
            int full = (int) (RADIUS * density() * 0.29f);
            float part = i == 0 ? 1 - to : i == 3 ? to : to == 1 ? i / 3f : 1 - i / 3f;
            require(Math.abs(corners[0] - full * part) <= OFF + 2, when[i] + ": the shape is cut " + corners[0] + " px of " + full);
        }
    }

    /** What is on screen, and into {@code corners} how far each view's shape is cut at that moment. */
    private Bitmap screen(int[] corners) throws Exception {
        View root = host.owner;
        Bitmap[] shown = new Bitmap[1];
        CountDownLatch done = new CountDownLatch(1);
        AtomicReference<Integer> copied = new AtomicReference<>();
        onMain(() -> {
            shown[0] = Bitmap.createBitmap(root.getWidth(), root.getHeight(), Bitmap.Config.ARGB_8888);
            int[] at = new int[2];
            root.getLocationInWindow(at);
            for (int k = 0; k < VIEWS.length; k++) corners[k] = shape(host.views[k]);
            PixelCopy.request(host.getWindow(), new Rect(at[0], at[1], at[0] + root.getWidth(), at[1] + root.getHeight()), shown[0], code -> {
                copied.set(code);
                done.countDown();
            }, copies);
        });
        require(done.await(5, TimeUnit.SECONDS) && copied.get() == PixelCopy.SUCCESS, "no copy of the screen (" + copied.get() + ")");
        return shown[0];
    }

    /** How far down the diagonal from its top left corner (px) the shape of {@code v} starts. */
    private static int shape(View v) {
        Rect bounds = new Rect(0, 0, v.getWidth(), v.getHeight());
        Region region = new Region();
        region.setPath(Decor.of(v).shape(bounds, 0, new Path()), new Region(bounds));
        int i = 0;
        while (i < v.getWidth() / 2 && !region.contains(i, i)) i++;
        return i;
    }

    /** How far down that diagonal the content (red) of view {@code k} starts on screen. */
    private int cut(Bitmap shown, int k) {
        View v = host.views[k];
        int i = 0;
        while (i < v.getWidth() / 2) {
            int c = shown.getPixel(v.getLeft() + i, v.getTop() + i);
            if ((c >> 16 & 0xff) > 128 && (c >> 8 & 0xff) < 128) break;
            i++;
        }
        return i;
    }

    private float density() {
        return host.owner.mounter().density;
    }

    /** Every view square ({@code round} 0) or round (1). */
    private void styles(int round, boolean moving) {
        for (int k = 0; k < VIEWS.length; k++) style(k, round * RADIUS, moving);
    }

    /** {@code VIEW_STYLE} (`encode.rs`) of view {@code k}. */
    private void style(int k, float radius, boolean moving) {
        style(k, radius, moving, null);
    }

    private void style(int k, float radius, boolean moving, float[] shapes) {
        ByteBuffer b = ByteBuffer.allocate(4096).order(ByteOrder.LITTLE_ENDIAN);
        b.putInt(VIEW_STYLE).putInt(k + 1).putInt(0xffffffff);
        for (int i = 0; i < 4; i++) b.putFloat(k == UNEVEN && i % 2 == 1 ? 0 : radius);
        // Optional four Ks follow cornerFlags, before any border width (Mounter.style / encode.rs).
        b.putInt(shapes != null ? 2 : k == CONTINUOUS || k == CONTINUOUS_SHADOW || k == CONTINUOUS_MANY ? 1 : 0);
        if (shapes != null) for (float shape : shapes) b.putFloat(shape);
        for (int i = 0; i < 8; i++) b.putInt(0); // border widths and colors
        b.putInt(0).putFloat(1).putInt(1); // border style, opacity, overflow: hidden
        b.putFloat(0).putFloat(0).putFloat(1).putFloat(1);
        for (int i = 0; i < 5; i++) b.putFloat(0); // rotations, perspective, skew
        b.putInt(0).putInt(0).putFloat(0);
        b.putInt(1).putFloat(0.5f).putInt(1).putFloat(0.5f).putInt(0).putInt(0); // origin, backface, clip path
        boolean shadow = k == SHADOW || k == CONTINUOUS_SHADOW;
        b.putInt(shadow ? 1 : 0);
        if (shadow) b.putFloat(0).putFloat(1).putFloat(2).putFloat(0).putInt(0x40000000).putInt(0);
        b.putInt(0).putInt(0).putInt(0); // gradients, masks, clipped text
        for (int i = 0; i < 2 * 27; i++) b.putInt(0); // filters, backdrop
        b.putInt(0).putFloat(0).putInt(0).putInt(0).putFloat(0).putInt(0).putInt(0); // blend, outline, hidden, cursor
        b.putInt(moving ? SHAPE : 0).putFloat(DURATION).putFloat(moving ? DELAY : 0).putInt(0);
        b.putFloat(0).putFloat(0).putFloat(1).putFloat(1);
        b.putInt(0).putFloat(0).putFloat(0).putFloat(0).putFloat(0).putFloat(1).putFloat(1).putInt(1).putFloat(0); // keyframes
        b.putInt(0).putInt(0).putInt(0).putInt(0); // glass
        byte[] words = new byte[b.position()];
        b.flip();
        b.get(words);
        host.owner.mounter().apply(words, new Object[0], 0);
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    /** A host view with no engine: the test sends the styles the core would. */
    public static final class HostActivity extends Activity {
        NshView owner;
        final View[] views = new View[VIEWS.length];

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            owner = new NshView(this);
            owner.destroy();
            setContentView(owner);
            owner.setBackgroundColor(0xffffffff);
            Mounter m = owner.mounter();
            for (int k = 0; k < VIEWS.length; k++) {
                int id = k + 1;
                View v = k == SCROLL ? new ScrollBox(this, m, id) : new Box(this, m, id);
                place(v, GAP + k / 6 * (SIDE + GAP), GAP + k % 6 * (SIDE + GAP), m.density);
                m.root.addView(v);
                m.views.put(id, v);
                views[k] = v;
                for (int i = 0; i < (k == CONTINUOUS_MANY ? MANY : 1); i++) {
                    Box red = new Box(this, m, 100 * (i + 1) + id);
                    place(red, 0, 0, m.density);
                    red.decor.fill = 0xffff0000;
                    ((ViewGroup) (k == SCROLL ? ((ScrollBox) v).content : v)).addView(red);
                }
            }
        }

        private static void place(View v, int x, int y, float density) {
            Box.Frame f = Box.frame(v);
            f.left = Math.round(x * density);
            f.top = Math.round(y * density);
            f.right = f.left + Math.round(SIDE * density);
            f.bottom = f.top + Math.round(SIDE * density);
        }

        @Override protected void onDestroy() {
            if (owner != null) owner.destroy();
            super.onDestroy();
        }
    }
}
