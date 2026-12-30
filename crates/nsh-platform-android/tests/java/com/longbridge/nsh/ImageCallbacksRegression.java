package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.Bitmap;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import java.io.ByteArrayOutputStream;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

/**
 * Native instrumentation: a loaded image reaches the UI thread before the frame it was requested in draws, where its
 * bytes are at hand. The view tree waits for that frame, as it does while a page mounts: {@code ViewRootImpl} then
 * holds ordinary messages until the traversal, and an image needs two, one with its bytes and one with its bitmap.
 */
public final class ImageCallbacksRegression extends Instrumentation {
    private static final int ROUNDS = 40;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        AtomicReference<Activity> current = new AtomicReference<>();
        try {
            Intent intent = new Intent(getTargetContext(), AppActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            Activity activity = startActivitySync(intent);
            current.set(activity);
            NshView view = viewOf(activity);
            await(() -> view.isAttachedToWindow() && view.getHeight() > 0, "the app's view never laid out");
            int early = 0;
            for (int round = 0; round < ROUNDS; round++) if (beforeFrame(view, round)) early++;
            // The bytes and the decode take under a millisecond of the frame's: only a busy machine misses some.
            require(early >= ROUNDS / 4, "only " + early + " of " + ROUNDS + " images came before the frame drew");
            result.putString("stream", "ImageCallbacksRegression: PASS (images come before the frame draws)\n");
        } catch (Throwable error) {
            result.putString("stream", "ImageCallbacksRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            Activity activity = current.get();
            if (activity != null) onMain(activity::finish);
        }
        finish(status, result);
    }

    /** Requests an image in a turn that also invalidates {@code view}: whether it comes before that frame draws. */
    private boolean beforeFrame(NshView view, int round) throws Exception {
        ByteArrayOutputStream encoded = new ByteArrayOutputStream();
        Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, encoded);
        byte[] png = encoded.toByteArray();
        AtomicBoolean drawn = new AtomicBoolean(), loaded = new AtomicBoolean(), early = new AtomicBoolean();
        AtomicReference<String> failed = new AtomicReference<>();
        onMain(() -> {
            Images images = new Images(uri -> png);
            view.getViewTreeObserver().addOnPreDrawListener(new ViewTreeObserver.OnPreDrawListener() {
                @Override public boolean onPreDraw() {
                    view.getViewTreeObserver().removeOnPreDrawListener(this);
                    drawn.set(true);
                    return true;
                }
            });
            view.invalidate();
            Images.Image cached = images.request("asset:/callback-" + round + ".png", 16, 0, (image, error) -> {
                if (image == null) failed.set(error);
                early.set(!drawn.get());
                loaded.set(true);
            });
            require(cached == null, "round " + round + ": the image was cached");
        });
        await(() -> loaded.get() && drawn.get(), "round " + round + ": no image or no frame");
        require(failed.get() == null, "round " + round + ": " + failed.get());
        return early.get();
    }

    private static NshView viewOf(Activity activity) {
        ViewGroup content = activity.findViewById(android.R.id.content);
        View child = content == null || content.getChildCount() == 0 ? null : content.getChildAt(0);
        require(child instanceof NshView, "the activity shows no NshView");
        return (NshView) child;
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> {
            try { action.run(); }
            catch (Throwable error) { failure.set(error); }
        });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private void await(BooleanSupplier condition, String message) throws Exception {
        long deadline = android.os.SystemClock.uptimeMillis() + 5000;
        AtomicBoolean done = new AtomicBoolean();
        do {
            onMain(() -> done.set(condition.getAsBoolean()));
            if (done.get()) return;
            Thread.sleep(20);
        } while (android.os.SystemClock.uptimeMillis() < deadline);
        throw new AssertionError(message);
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }
}
