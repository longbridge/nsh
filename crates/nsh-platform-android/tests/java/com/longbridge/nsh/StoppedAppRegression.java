package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.View;
import android.view.ViewGroup;
import java.io.File;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.Collections;
import java.util.concurrent.atomic.AtomicReference;

/**
 * An app that replaces another one in the same {@link NshView} (a reload, a signed package started in place) takes over
 * nothing from its views. Both count their node ids from the start, and no {@code DELETE} follows for the views of the
 * one that stopped: a view of the new app stood turned by the angle a spinner of the same id had stopped at, or faded,
 * or moved, until it was unmounted.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/stopped-app/run.py
 * </pre>
 */
public final class StoppedAppRegression extends Instrumentation {
    private static final int ROUNDS = 5;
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
            File bundle = new File(getTargetContext().getFilesDir(), "bundle.js");
            try (InputStream asset = getTargetContext().getAssets().open("bundle.js")) {
                Files.copy(asset, bundle.toPath(), StandardCopyOption.REPLACE_EXISTING);
            }
            for (int round = 0; round < ROUNDS; round++) {
                run(bundle, true);
                // Another moment of the turn each time.
                SystemClock.sleep(300 + round * 130);
                onMain(() -> require(moved(host.app) > 20, "the views of the first app move"));
                run(bundle, false);
                onMain(() -> require(moved(page()) == 0, moved(page()) + " views of the new app are turned, faded or moved"));
            }
            result.putString("stream", "StoppedAppRegression: PASS (" + ROUNDS + " apps replaced)\n");
        } catch (Throwable error) {
            result.putString("stream", "StoppedAppRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    /** Starts the app in place of the one that runs, and waits until it draws. */
    private void run(File bundle, boolean moving) {
        AtomicReference<View> before = new AtomicReference<>();
        onMain(() -> {
            before.set(page());
            host.app.setParams(Collections.singletonMap("moving", moving));
            require(host.app.loadBundleFile(bundle), "the bundle loads");
        });
        long end = SystemClock.uptimeMillis() + 10_000;
        AtomicReference<View> now = new AtomicReference<>();
        do {
            require(SystemClock.uptimeMillis() < end, "the app draws");
            SystemClock.sleep(50);
            onMain(() -> now.set(page()));
        } while (now.get() == null || now.get() == before.get());
        waitForIdleSync();
        SystemClock.sleep(200);
    }

    /** The page of the app that runs: the last one in the root. */
    private View page() {
        ViewGroup root = host.app.mounter().root;
        return root.getChildCount() == 0 ? null : root.getChildAt(root.getChildCount() - 1);
    }

    /** How many views of {@code v}'s subtree are turned, scaled, faded or moved. */
    private static int moved(View v) {
        int n = v.getRotation() != 0 || v.getScaleX() != 1 || v.getScaleY() != 1 || v.getAlpha() != 1
                || v.getTranslationX() != 0 || v.getTranslationY() != 0 ? 1 : 0;
        if (v instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) v;
            for (int i = 0; i < group.getChildCount(); i++) n += moved(group.getChildAt(i));
        }
        return n;
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    public static final class HostActivity extends Activity {
        NshView app;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            app = new NshView(this);
            setContentView(app);
        }

        @Override protected void onDestroy() {
            if (app != null) app.destroy();
            super.onDestroy();
        }
    }
}
