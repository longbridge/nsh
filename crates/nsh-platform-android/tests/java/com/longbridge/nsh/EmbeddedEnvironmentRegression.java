package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.os.Looper;
import android.view.View;
import android.widget.FrameLayout;
import java.io.File;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.Map;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/**
 * Native instrumentation: an app in a view added to a window already open reads the real system as it starts, the safe
 * area of a view out of its window is the one it comes in with, and the host hears the errors of the apps the view
 * loads.
 */
public final class EmbeddedEnvironmentRegression extends Instrumentation {
    /** Starts the native regression on the instrumentation thread. */
    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    /** Adds a surface once the window has had its insets and layout, and takes what the app read. */
    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        HostActivity activity = null;
        try {
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            activity = (HostActivity) startActivitySync(intent);
            waitForIdleSync();
            File files = getTargetContext().getFilesDir();
            for (String name : new String[] {"bundle.js", "capabilities.json"}) {
                try (InputStream asset = getTargetContext().getAssets().open(name)) {
                    Files.copy(asset, new File(files, name).toPath(), StandardCopyOption.REPLACE_EXISTING);
                }
            }
            CompletableFuture<Object> read = new CompletableFuture<>();
            BlockingQueue<Object> safeAreas = new LinkedBlockingQueue<>();
            HostActivity host = activity;
            runOnMainSync(() -> {
                host.surface = new NshView(host);
                host.surface.setErrorListener(message -> read.completeExceptionally(new AssertionError(message)));
                host.surface.handle("platform", (data, reply) -> read.complete(data));
                host.surface.handle("safeArea", (data, reply) -> safeAreas.add(data));
                // As a pager lays out the page before the one it shows.
                host.surface.setTranslationX(-host.root.getWidth());
                host.root.addView(host.surface, new FrameLayout.LayoutParams(-1, -1));
                host.surface.loadBundleFile(new File(files, "bundle.js"));
            });
            Map<?, ?> platform = (Map<?, ?>) read.get(10, TimeUnit.SECONDS);
            boolean pad = getTargetContext().getResources().getConfiguration().smallestScreenWidthDp >= 600;
            require(platform.get("os"), "android");
            require(platform.get("version"), String.valueOf(Build.VERSION.SDK_INT));
            require(platform.get("idiom"), pad ? "pad" : "phone");
            checkOutOfWindow(host, safeAreas);
            checkErrors(host, files);
            result.putString("stream", "EmbeddedEnvironmentRegression: PASS " + platform + "\n");
        } catch (Throwable error) {
            result.putString("stream", "EmbeddedEnvironmentRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (activity != null) runOnMainSync(activity::finish);
        }
        finish(status, result);
    }

    /** Out of the window, the view has the safe area it comes in with: its app reads no other as it does. */
    private void checkOutOfWindow(HostActivity host, BlockingQueue<Object> safeAreas) throws InterruptedException {
        Object beside = atRest(safeAreas);
        // The window has no bar at a side, in portrait.
        require(number(beside, "left"), 0f);
        require(number(beside, "right"), 0f);
        if (number(beside, "top") <= 0) throw new AssertionError("no status bar over the window: " + beside);
        for (int y : new int[] {host.root.getHeight(), -host.root.getHeight(), 0}) {
            runOnMainSync(() -> {
                host.surface.setTranslationX(0);
                host.surface.setTranslationY(y);
                // Measures the view again.
                host.surface.requestApplyInsets();
            });
            Object other = safeAreas.poll(2, TimeUnit.SECONDS);
            if (other != null) throw new AssertionError("at " + y + " read " + other + ", expected " + beside);
        }
    }

    /** The last safe area the app read, once it reads no other for a second. */
    private static Object atRest(BlockingQueue<Object> safeAreas) throws InterruptedException {
        Object last = safeAreas.poll(10, TimeUnit.SECONDS);
        for (Object next = last; next != null; next = safeAreas.poll(1, TimeUnit.SECONDS)) last = next;
        if (last == null) throw new AssertionError("the app read no safe area");
        return last;
    }

    private static float number(Object insets, String side) {
        return ((Number) ((Map<?, ?>) insets).get(side)).floatValue();
    }

    /** Both error listeners hear an app that does not load, one that throws later and a bundle that is not there. */
    private void checkErrors(HostActivity host, File files) throws Exception {
        File load = new File(files, "throws-at-load.js");
        Files.write(load.toPath(), "throw new Error('at load');".getBytes("UTF-8"));
        File later = new File(files, "throws-later.js");
        String throwsLater = "function fail() { throw new Error('later'); }\nsetTimeout(fail, 0);";
        Files.write(later.toPath(), throwsLater.getBytes("UTF-8"));
        BlockingQueue<Object> heard = new LinkedBlockingQueue<>();
        runOnMainSync(() -> {
            host.surface.setErrorListener(message -> {
                requireMainThread();
                heard.add(message);
            });
            host.surface.setAppErrorListener(error -> {
                requireMainThread();
                heard.add(error);
                // A host falls back to another build from the listener.
                if ("Error: at load".equals(error.message)) host.surface.loadBundleFile(later);
            });
            host.surface.loadBundleFile(load);
        });
        requireError(heard, NshAppError.Kind.LOAD, true, "Error: at load");
        NshAppError thrown = requireError(heard, NshAppError.Kind.UNCAUGHT, false, "Error: later");
        if (thrown.stack == null || !thrown.stack.contains("at fail")) {
            throw new AssertionError("no stack: " + thrown.stack);
        }
        File missing = new File(files, "missing.js");
        runOnMainSync(() -> require(host.surface.loadBundleFile(missing), false));
        requireError(heard, NshAppError.Kind.LOAD, true, null);
    }

    /** The next error, which the text listener hears first; {@code message} null for any. */
    private static NshAppError requireError(BlockingQueue<Object> heard, NshAppError.Kind kind, boolean fatal,
            String message) throws InterruptedException {
        Object text = heard.poll(10, TimeUnit.SECONDS);
        Object typed = heard.poll(10, TimeUnit.SECONDS);
        if (!(typed instanceof NshAppError)) throw new AssertionError("heard " + text + ", then " + typed);
        NshAppError error = (NshAppError) typed;
        require(error.kind, kind);
        require(error.isFatal(), fatal);
        if (message != null) require(error.message, message);
        require(text, error.stack == null ? error.message : error.message + "\n" + error.stack);
        return error;
    }

    private static void requireMainThread() {
        if (Looper.myLooper() != Looper.getMainLooper()) throw new AssertionError("heard off the main thread");
    }

    private static void require(Object actual, Object expected) {
        if (!expected.equals(actual)) throw new AssertionError("read " + actual + ", expected " + expected);
    }

    /** A window open before the surface comes. */
    public static final class HostActivity extends Activity {
        FrameLayout root;
        NshView surface;

        /** Shows an empty window. */
        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            // Under the system bars, as tall as the window, on every Android version.
            getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
            root = new FrameLayout(this);
            setContentView(root);
        }

        /** Releases the embedded native surface with its owner. */
        @Override protected void onDestroy() {
            if (surface != null) surface.destroy();
            super.onDestroy();
        }
    }
}
