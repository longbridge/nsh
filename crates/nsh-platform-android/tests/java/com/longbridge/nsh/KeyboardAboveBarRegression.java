package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import java.io.File;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/**
 * Native instrumentation: in a window the system keeps above the navigation bar, the app reads the keyboard's height
 * as what it covers of the view, each time it comes up. The window's decor view takes the bar out of the insets it hands
 * on, the keyboard's included, so a view that took its own distance from the window's edge from those counted the bar
 * twice, and a field above the keyboard ended up behind it by the bar's height.
 *
 * <p>Needs a device with a navigation bar and a software keyboard.
 */
public final class KeyboardAboveBarRegression extends Instrumentation {
    /** Starts the native regression on the instrumentation thread. */
    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    /** Brings the keyboard up and down, and compares what the app read with the window's own insets. */
    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        HostActivity activity = null;
        try {
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            activity = (HostActivity) startActivitySync(intent);
            HostActivity host = activity;
            File files = getTargetContext().getFilesDir();
            for (String name : new String[] {"bundle.js", "capabilities.json"}) {
                try (InputStream asset = getTargetContext().getAssets().open(name)) {
                    Files.copy(asset, new File(files, name).toPath(), StandardCopyOption.REPLACE_EXISTING);
                }
            }
            BlockingQueue<Object> heights = new LinkedBlockingQueue<>();
            runOnMainSync(() -> {
                host.surface.handle("keyboard", (data, reply) -> heights.add(data));
                host.surface.loadBundleFile(new File(files, "bundle.js"));
            });
            StringBuilder read = new StringBuilder();
            require("before the keyboard", atRest(heights), 0);
            for (int time = 1; time <= 3; time++) {
                runOnMainSync(() -> showKeyboard(host));
                float height = atRest(heights);
                int[] covered = new int[1];
                runOnMainSync(() -> covered[0] = covered(host));
                float density = host.getResources().getDisplayMetrics().density;
                require("keyboard " + time, height * density, covered[0]);
                read.append(' ').append(Math.round(height * density));
                runOnMainSync(() -> keyboard(host).hideSoftInputFromWindow(host.surface.getWindowToken(), 0));
                require("after keyboard " + time, atRest(heights), 0);
            }
            result.putString("stream", "KeyboardAboveBarRegression: PASS" + read + "\n");
        } catch (Throwable error) {
            result.putString("stream", "KeyboardAboveBarRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (activity != null) runOnMainSync(activity::finish);
        }
        finish(status, result);
    }

    /** How much of the view the keyboard covers (px), by the window's insets as the system gave them. */
    private static int covered(HostActivity host) {
        View root = host.surface.getRootView();
        int[] at = new int[2], rootAt = new int[2];
        host.surface.getLocationInWindow(at);
        root.getLocationInWindow(rootAt);
        int below = root.getHeight() - (at[1] - rootAt[1]) - host.surface.getHeight();
        if (below <= 0) throw new AssertionError("no navigation bar below the view");
        int keyboard = SafeInsets.keyboard(host.surface, host.surface.getRootWindowInsets());
        if (keyboard <= below) throw new AssertionError("no software keyboard: " + keyboard);
        return keyboard - below;
    }

    private static void showKeyboard(HostActivity host) {
        EditText field = field(host.surface);
        if (field == null) throw new AssertionError("no field");
        field.requestFocus();
        keyboard(host).showSoftInput(field, 0);
    }

    private static InputMethodManager keyboard(HostActivity host) {
        return (InputMethodManager) host.getSystemService(Context.INPUT_METHOD_SERVICE);
    }

    private static EditText field(View in) {
        if (in instanceof EditText) return (EditText) in;
        if (!(in instanceof ViewGroup)) return null;
        ViewGroup group = (ViewGroup) in;
        for (int i = 0; i < group.getChildCount(); i++) {
            EditText field = field(group.getChildAt(i));
            if (field != null) return field;
        }
        return null;
    }

    /** The last height the app read (dp), once it reads no other for a second. */
    private static float atRest(BlockingQueue<Object> heights) throws InterruptedException {
        Object last = heights.poll(10, TimeUnit.SECONDS);
        for (Object next = last; next != null; next = heights.poll(1, TimeUnit.SECONDS)) last = next;
        if (last == null) throw new AssertionError("the app read no keyboard height");
        return ((Number) last).floatValue();
    }

    private static void require(String when, float actual, int expected) {
        if (Math.abs(actual - expected) > 1) {
            throw new AssertionError(when + ": read " + actual + ", expected " + expected);
        }
    }

    /** A window as an app without edge-to-edge has it: under the status bar, above the navigation bar. */
    public static final class HostActivity extends Activity {
        NshView surface;

        /** Shows the surface without an app. */
        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN);
            surface = new NshView(this);
            setContentView(surface);
        }

        /** Releases the embedded native surface with its owner. */
        @Override protected void onDestroy() {
            surface.destroy();
            super.onDestroy();
        }
    }
}
