package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.os.Bundle;
import android.util.SparseArray;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.concurrent.atomic.AtomicReference;

/**
 * A deleted view takes its mounter entries with it (#6028): a scroll view removed with its sticky cells, a sticky
 * cell removed before its scroll view, and a view that had effects. Node ids are never reused, so an entry left
 * behind is never overwritten and keeps the scroll view (and its scroller, content and spinner) alive. A view
 * whose style has no filter, blend mode, pointer, transition or animation keeps no effects entry at all.
 */
public final class RemovedViewsRegression extends Instrumentation {
    private static final int CREATE = 0, DELETE = 3, VIEW_STYLE = 5, STICKY_CELLS = 24;
    private static final int BOX = 0, SCROLL = 3;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        try {
            onMain(() -> {
                NshView owner = new NshView(getTargetContext());
                try {
                    Mounter mounter = owner.mounter();
                    scrollViewFirst(mounter);
                    cellFirst(mounter);
                    effects(mounter);
                } finally {
                    owner.destroy();
                }
            });
            result.putString("stream", "RemovedViewsRegression: PASS (scroll view deleted first, cell deleted first, effects)\n");
        } catch (Throwable error) {
            result.putString("stream", "RemovedViewsRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        }
        finish(status, result);
    }

    /** A list released at once: its scroll view's delete comes before its sticky cell's. */
    private static void scrollViewFirst(Mounter mounter) {
        int scroll = 10, cell = 11;
        stickyList(mounter, scroll, cell);
        mounter.apply(new Words().put(DELETE, scroll).bytes(), new Object[0], 0);
        require(mounter.stickyHosts.isEmpty(), "a deleted scroll view leaves its cells' hosts behind");
        require(mounter.stickyOffset(cell) == 0, "a deleted scroll view leaves its cell's animated offset behind");
        mounter.apply(new Words().put(DELETE, cell).bytes(), new Object[0], 0);
        require(mounter.stickyHosts.isEmpty(), "the cell's delete brings back no host");
    }

    /** A sticky cell deleted before its scroll view (or with no sticky cells sent after it). */
    private static void cellFirst(Mounter mounter) {
        int scroll = 20, cell = 21;
        stickyList(mounter, scroll, cell);
        mounter.apply(new Words().put(DELETE, cell).bytes(), new Object[0], 0);
        require(!mounter.stickyHosts.containsKey(cell), "a deleted sticky cell keeps its host");
        require(mounter.stickyOffset(cell) == 0, "a deleted sticky cell keeps its animated offset");
        mounter.apply(new Words().put(DELETE, scroll).bytes(), new Object[0], 0);
        require(mounter.stickyHosts.isEmpty(), "the scroll view's delete leaves an entry behind");
    }

    /** A scroll view pinning one cell, which an animated value sticks 8 points further in. */
    private static void stickyList(Mounter mounter, int scroll, int cell) {
        mounter.apply(new Words().put(CREATE, scroll, SCROLL).put(CREATE, cell, BOX)
                .put(STICKY_CELLS, scroll, 1, cell).putFloat(0).putFloat(100).put(0).bytes(), new Object[0], 0);
        // An animation output frame (`animation.rs`): not running, then the cell's sticky offset (property 15).
        mounter.outputs(new float[] {0, Float.intBitsToFloat(cell), 15, 8});
        require(mounter.stickyHosts.get(cell) != null, "the scroll view pins its cell");
        require(mounter.stickyOffset(cell) != 0, "the cell sticks further in");
    }

    private static void effects(Mounter mounter) throws Exception {
        java.lang.reflect.Field field = Mounter.class.getDeclaredField("effects");
        field.setAccessible(true);
        SparseArray<?> effects = (SparseArray<?>) field.get(mounter);
        int plain = 30, blended = 31;
        mounter.apply(new Words().put(CREATE, plain, BOX).put(CREATE, blended, BOX).bytes(), new Object[0], 0);
        mounter.apply(style(plain, 0), new Object[0], 0);
        require(effects.get(plain) == null, "a style without effects keeps an effects entry");
        mounter.apply(style(blended, 1), new Object[0], 0);
        require(effects.get(blended) != null, "a blend mode is kept to compare the next style with");
        mounter.apply(style(blended, 0), new Object[0], 0);
        require(effects.get(blended) == null, "a style that drops its effects keeps the old entry");
        mounter.apply(style(blended, 1), new Object[0], 0);
        mounter.apply(new Words().put(DELETE, blended).put(DELETE, plain).bytes(), new Object[0], 0);
        require(effects.size() == 0, "a deleted view keeps its effects entry");
    }

    /**
     * A VIEW_STYLE item (`encode.rs` `view_style`, then `effects`) with default values but opacity and
     * scale 1, and the blend mode {@code blend}.
     */
    private static byte[] style(int id, int blend) {
        Words w = new Words().put(VIEW_STYLE, id, 0);
        w.zeros(4).put(0).zeros(4).zeros(4).put(0); // radii, continuous, border widths, colors, style
        w.putFloat(1).put(0); // opacity, overflow
        w.zeros(2).putFloat(1).putFloat(1).zeros(4); // translate, scale, rotations, perspective
        w.zeros(2).zeros(1); // tint, elevation
        w.zeros(4).put(0); // transform origin, backface
        w.put(0).zeros(12); // clip path
        w.zeros(3); // shadows, gradients, masks
        w.zeros(27).zeros(27); // filters, backdrop filters
        w.put(blend);
        w.zeros(4).put(0).put(0); // outline, hidden, cursor
        w.zeros(4).zeros(4); // transition
        w.zeros(3).zeros(4).put(0); // keyframes
        return w.bytes();
    }

    /** Little-endian mount words. */
    private static final class Words {
        private final ByteBuffer buffer = ByteBuffer.allocate(4096).order(ByteOrder.LITTLE_ENDIAN);

        Words put(int... words) {
            for (int word : words) buffer.putInt(word);
            return this;
        }

        Words putFloat(float value) {
            buffer.putFloat(value);
            return this;
        }

        Words zeros(int count) {
            for (int i = 0; i < count; i++) buffer.putInt(0);
            return this;
        }

        byte[] bytes() {
            byte[] out = new byte[buffer.position()];
            System.arraycopy(buffer.array(), 0, out, 0, out.length);
            return out;
        }
    }

    private void onMain(ThrowingRunnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private interface ThrowingRunnable {
        void run() throws Exception;
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }
}
