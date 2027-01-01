package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.concurrent.atomic.AtomicReference;

/**
 * The mounter lets go of a layout animation once it has moved its view. A move that stayed kept the view after its
 * {@code DELETE}, and {@link Mounter#finishMotion} ended it again, which put a view placed elsewhere since back.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/layout-move-forgets/run.py
 * </pre>
 */
public final class LayoutMoveForgetsRegression extends Instrumentation {
    private static final int INSERT = 1, FRAME = 4, LAYOUT_ANIMATION = 20;
    private static final int ROOT = 1, BOX = 10;
    private static final int SIDE = Float.floatToIntBits(50);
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
            waitForIdleSync();
            placedAfterItsMove();
            result.putString("stream", "LayoutMoveForgetsRegression: PASS (placed after its move)\n");
        } catch (Throwable error) {
            result.putString("stream", "LayoutMoveForgetsRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    /** A box moves to 100 and, once there, is placed at 200: it stays there when the motion is finished. */
    private void placedAfterItsMove() throws Exception {
        Mounter m = host.owner.mounter();
        Box box = new Box(host, m, BOX);
        Box.Frame frame = Box.frame(box);
        onMain(() -> {
            m.views.put(BOX, box);
            apply(m, INSERT, ROOT, BOX, -1, FRAME, BOX, 0, 0, SIDE, SIDE);
            // Only an update phase: linear, over 100 ms.
            apply(m, LAYOUT_ANIMATION, 0, 1, 0, 0, 0, Float.floatToIntBits(100), 0, 0, FRAME, BOX, 0, Float.floatToIntBits(100), SIDE, SIDE);
            require(frame.mover != null, "the box is on its way");
        });
        AtomicReference<Boolean> moving = new AtomicReference<>(true);
        for (int i = 0; i < 100 && moving.get(); i++) {
            Thread.sleep(20);
            onMain(() -> moving.set(frame.mover != null));
        }
        require(!moving.get(), "the move ends");
        onMain(() -> {
            apply(m, FRAME, BOX, 0, Float.floatToIntBits(200), SIDE, SIDE);
            int placed = frame.top;
            m.finishMotion(box);
            require(frame.top == placed, "the box stays at " + placed + ", it is at " + frame.top);
        });
    }

    private static void apply(Mounter m, int... words) {
        ByteBuffer batch = ByteBuffer.allocate(words.length * 4).order(ByteOrder.LITTLE_ENDIAN);
        batch.asIntBuffer().put(words);
        m.apply(batch.array(), new Object[0], 0);
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    /** A host view with no engine: the test sends the batches the core would. */
    public static final class HostActivity extends Activity {
        NshView owner;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            owner = new NshView(this);
            owner.destroy();
            setContentView(owner);
        }

        @Override protected void onDestroy() {
            if (owner != null) owner.destroy();
            super.onDestroy();
        }
    }
}
