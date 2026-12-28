package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.view.WindowInsets;
import android.view.WindowInsetsAnimation;
import android.view.inputmethod.InputMethodManager;
import android.view.inspector.WindowInspector;
import java.io.File;
import java.io.InputStream;
import java.nio.file.Files;
import java.util.List;
import java.util.function.BooleanSupplier;

/**
 * Native instrumentation: what makes room for the software keyboard moves with it, frame by frame, in a dialog's window
 * (a sheet) as in the app's own, as the keyboard comes and as it goes. Needs Android 11 and a docked keyboard.
 */
public final class DialogKeyboardRegression extends Instrumentation {
    private static final int IME = WindowInsets.Type.ime();

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        StringBuilder report = new StringBuilder(), failures = new StringBuilder();
        try {
            for (String name : new String[] {"bundle.js", "capabilities.json"}) {
                try (InputStream asset = getTargetContext().getAssets().open(name)) {
                    Files.write(new File(getTargetContext().getFilesDir(), name).toPath(), asset.readAllBytes());
                }
            }
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            HostActivity activity = (HostActivity) startActivitySync(intent);
            NshView app = activity.surface;
            await(() -> app.hasWindowFocus() && find(app, InputBox.class) != null, "no app");
            // The sheet first: a keyboard over the page would leave its motion behind.
            app.send("open", true);
            View[] sheet = new View[1];
            await(() -> {
                List<View> windows = WindowInspector.getGlobalWindowViews();
                sheet[0] = windows.get(windows.size() - 1);
                return sheet[0] != app.getRootView() && sheet[0].hasWindowFocus() && find(sheet[0], InputBox.class) != null;
            }, "no sheet");
            Thread.sleep(800);
            for (int i = 0; i < 2; i++) {
                move("sheet", sheet[0], true, true, report, failures);
                move("sheet", sheet[0], true, false, report, failures);
            }
            // Its keyboard goes with it.
            move("sheet", sheet[0], true, true, report, failures);
            app.send("open", false);
            await(() -> app.hasWindowFocus() && WindowInspector.getGlobalWindowViews().size() == 1, "the sheet stayed");
            Thread.sleep(800);
            for (int i = 0; i < 2; i++) {
                move("page", app.getRootView(), false, true, report, failures);
                move("page", app.getRootView(), false, false, report, failures);
            }
            runOnMainSync(activity::finish);
            if (failures.length() > 0) throw new AssertionError("\n" + failures);
            result.putString("stream", "DialogKeyboardRegression: PASS" + report + "\n");
        } catch (Throwable error) {
            result.putString("stream", "DialogKeyboardRegression: FAIL " + android.util.Log.getStackTraceString(error) + report + "\n");
            status = Activity.RESULT_CANCELED;
        }
        finish(status, result);
    }

    /** Shows or hides the keyboard of {@code window} and compares the text's bottom with the keyboard's top in each frame. */
    private void move(String name, View window, boolean sheet, boolean show, StringBuilder report, StringBuilder failures)
            throws Exception {
        View input = find(window, android.widget.EditText.class), text = find(window, TextBox.class);
        Frames frames = new Frames(window, text, sheet);
        runOnMainSync(() -> {
            window.setWindowInsetsAnimationCallback(frames);
            window.getViewTreeObserver().addOnPreDrawListener(frames);
            if (show) {
                input.requestFocus();
                getTargetContext().getSystemService(InputMethodManager.class).showSoftInput(input, 0);
            } else {
                input.getWindowInsetsController().hide(IME);
            }
        });
        String what = name + (show ? ", keyboard comes" : ", keyboard goes");
        await(() -> frames.ended, what + ": it did not move");
        // The system may cancel a motion and start it over: the last one counts.
        do {
            Thread.sleep(500);
        } while (!frames.ended);
        runOnMainSync(() -> {
            window.setWindowInsetsAnimationCallback(null);
            window.getViewTreeObserver().removeOnPreDrawListener(frames);
        });
        float density = window.getResources().getDisplayMetrics().density;
        report.append(String.format(java.util.Locale.US, "\n%s: %d ms, %d frames and %d before the app answered, covered %.1f dp, gap %.1f dp, last %.1f dp",
                what, frames.duration, frames.count, frames.waited, frames.covered / density, frames.gap / density, frames.last / density));
        if (frames.count < 3) failures.append(what).append(": too few frames\n");
        if (Math.max(frames.covered, frames.gap) > TOLERANCE * density) failures.append(what).append(": apart from the keyboard\n");
    }

    /**
     * How far the text may be from where the keyboard has it, in dp. It is within 1, but for a keyboard shown again: the
     * system may take its height back for a moment, and the text starts from where that left it.
     */
    private static final int TOLERANCE = 20;

    private static final class Frames extends WindowInsetsAnimation.Callback implements ViewTreeObserver.OnPreDrawListener {
        private final View window, text;
        private final boolean sheet;
        private final int[] at = new int[2];
        private float height, full;
        private int from;
        long duration;
        /** Frames since the text started to move, and before: the app answers the keyboard's height on its own thread. */
        int count, waited;
        float covered, gap, last;
        volatile boolean ended;

        Frames(View window, View text, boolean sheet) {
            super(DISPATCH_MODE_CONTINUE_ON_SUBTREE);
            this.window = window;
            this.text = text;
            this.sheet = sheet;
        }

        @Override public WindowInsetsAnimation.Bounds onStart(WindowInsetsAnimation animation, WindowInsetsAnimation.Bounds bounds) {
            if ((animation.getTypeMask() & IME) != 0) {
                duration = animation.getDurationMillis();
                full = bounds.getUpperBound().bottom;
                ended = false;
                height = -1;
                count = waited = 0;
                covered = gap = last = 0;
                text.getLocationInWindow(at);
                from = at[1];
            }
            return bounds;
        }

        @Override public WindowInsets onProgress(WindowInsets insets, List<WindowInsetsAnimation> running) {
            for (WindowInsetsAnimation a : running) if ((a.getTypeMask() & IME) != 0) height = insets.getInsets(IME).bottom;
            return insets;
        }

        @Override public void onEnd(WindowInsetsAnimation animation) {
            if ((animation.getTypeMask() & IME) != 0) ended = true;
        }

        @Override public boolean onPreDraw() {
            if (height < 0 || full <= 0 || ended) return true;
            // A sheet stands on the navigation bar, and the keyboard's height includes that bar.
            int bar = sheet ? window.getRootWindowInsets().getInsets(WindowInsets.Type.navigationBars()).bottom : 0;
            float bottom = window.getHeight() - bar - height * (full - bar) / full;
            text.getLocationInWindow(at);
            last = bottom - (at[1] + text.getHeight());
            if (count == 0 && at[1] == from) {
                if (height > 0 && height < full) waited++;
                return true;
            }
            covered = Math.max(covered, -last);
            gap = Math.max(gap, last);
            count++;
            return true;
        }
    }

    private static <T> T find(View in, Class<T> type) {
        if (type.isInstance(in)) return type.cast(in);
        if (!(in instanceof ViewGroup)) return null;
        for (int i = 0; i < ((ViewGroup) in).getChildCount(); i++) {
            T found = find(((ViewGroup) in).getChildAt(i), type);
            if (found != null) return found;
        }
        return null;
    }

    private static void await(BooleanSupplier done, String otherwise) throws Exception {
        long end = System.currentTimeMillis() + 10_000;
        while (!done.getAsBoolean()) {
            if (System.currentTimeMillis() > end) throw new AssertionError(otherwise);
            Thread.sleep(30);
        }
    }

    /** A host with the app in its window. */
    public static final class HostActivity extends Activity {
        NshView surface;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            surface = new NshView(this);
            setContentView(surface);
            surface.loadBundleFile(new File(getFilesDir(), "bundle.js"));
        }

        @Override protected void onDestroy() {
            surface.destroy();
            super.onDestroy();
        }
    }
}
