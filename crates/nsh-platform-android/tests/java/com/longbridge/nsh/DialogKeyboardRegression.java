package com.longbridge.nsh;

import android.animation.ValueAnimator;
import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import android.os.SystemClock;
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
import java.nio.file.StandardCopyOption;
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
                    Files.copy(asset, new File(getTargetContext().getFilesDir(), name).toPath(), StandardCopyOption.REPLACE_EXISTING);
                }
            }
            runOnMainSync(() -> {
                startedOver(false, failures);
                startedOver(true, failures);
            });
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
            turn("sheet", sheet[0], true, failures);
            // Its keyboard goes with it.
            move("sheet", sheet[0], true, true, report, failures);
            app.send("open", false);
            await(() -> app.hasWindowFocus() && WindowInspector.getGlobalWindowViews().size() == 1, "the sheet stayed");
            Thread.sleep(800);
            for (int i = 0; i < 2; i++) {
                move("page", app.getRootView(), false, true, report, failures);
                move("page", app.getRootView(), false, false, report, failures);
            }
            turn("page", app.getRootView(), false, failures);
            takenOut(app, failures);
            runOnMainSync(activity::finish);
            if (failures.length() > 0) throw new AssertionError("\n" + failures);
            result.putString("stream", "DialogKeyboardRegression: PASS" + report + "\n");
        } catch (Throwable error) {
            result.putString("stream", "DialogKeyboardRegression: FAIL " + android.util.Log.getStackTraceString(error) + report + "\n");
            status = Activity.RESULT_CANCELED;
        }
        finish(status, result);
    }

    /** The system cancels a motion and starts it over: what followed it goes on, and what starts in between follows too. */
    private static void startedOver(boolean begun, StringBuilder failures) {
        KeyboardMotion motion = new KeyboardMotion();
        motion.prepare(null, 285);
        ValueAnimator before = following(motion);
        if (begun) {
            motion.begin(true);
            motion.move(0.25f);
        }
        motion.end();
        motion.prepare(null, 285);
        ValueAnimator between = following(motion);
        // The keyboard waits for a slow frame, and so do they.
        SystemClock.sleep(120);
        before.setCurrentPlayTime(120);
        float waits = before.getAnimatedFraction();
        if (waits != (begun ? 0.25f : 0)) failures.append("started over: went on to ").append(waits).append(" alone\n");
        motion.begin(true);
        ValueAnimator after = following(motion);
        motion.move(0.5f);
        String at = before.getAnimatedFraction() + " " + between.getAnimatedFraction() + " " + after.getAnimatedFraction();
        if (!at.equals("0.5 0.5 0.5")) failures.append("started over: at ").append(at).append(" of the way, not 0.5\n");
        motion.move(1);
        motion.end();
        if (before.isRunning() || between.isRunning() || after.isRunning()) failures.append("started over: still running\n");
    }

    private static ValueAnimator following(KeyboardMotion motion) {
        ValueAnimator a = ValueAnimator.ofFloat(0, 1).setDuration(motion.duration);
        a.setInterpolator(motion.curve);
        a.start();
        motion.follow(a);
        return a;
    }

    private void request(View input, boolean show) {
        runOnMainSync(() -> {
            if (show) {
                input.requestFocus();
                getTargetContext().getSystemService(InputMethodManager.class).showSoftInput(input, 0);
            } else {
                input.getWindowInsetsController().hide(IME);
            }
        });
    }

    /** Hides the keyboard on its way up, and shows it on its way down: the text ends where the keyboard does. */
    private void turn(String name, View window, boolean sheet, StringBuilder failures) throws Exception {
        View input = find(window, android.widget.EditText.class), text = find(window, TextBox.class);
        for (boolean shown : new boolean[] {false, true}) {
            for (boolean show : new boolean[] {!shown, shown}) {
                request(input, show);
                Thread.sleep(150);
            }
            Thread.sleep(1200);
            runOnMainSync(() -> {
                WindowInsets insets = window.getRootWindowInsets();
                int bar = sheet ? insets.getInsets(WindowInsets.Type.navigationBars()).bottom : 0;
                int[] at = new int[2];
                text.getLocationInWindow(at);
                float off = (window.getHeight() - Math.max(bar, insets.getInsets(IME).bottom) - at[1] - text.getHeight())
                        / window.getResources().getDisplayMetrics().density;
                // Where the keyboard is: the system may ignore the second request.
                if (Math.abs(off) > TOLERANCE) failures.append(name)
                        .append(shown ? ", shown on its way down: " : ", hidden on its way up: ").append(off).append(" dp off\n");
            });
        }
        // Down again, as it was.
        request(input, false);
        Thread.sleep(900);
    }

    /** An embedder takes the app out of its window while the keyboard comes, and puts it back when that is gone. */
    private void takenOut(NshView app, StringBuilder failures) throws Exception {
        ViewGroup parent = (ViewGroup) app.getParent();
        View window = app.getRootView(), input = find(app, android.widget.EditText.class), text = find(app, TextBox.class);
        boolean[] comes = new boolean[1];
        request(input, true);
        await(() -> {
            runOnMainSync(() -> {
                int[] at = new int[2];
                text.getLocationInWindow(at);
                comes[0] = at[1] + text.getHeight() < window.getHeight() - 1;
                if (comes[0]) parent.removeView(app);
            });
            return comes[0];
        }, "page, taken out: the keyboard did not come");
        // As in `move`: the system may ignore a request.
        boolean[] stays = {true};
        for (int i = 0; i < 5 && stays[0]; i++) {
            runOnMainSync(() -> window.getWindowInsetsController().hide(IME));
            Thread.sleep(1200);
            runOnMainSync(() -> stays[0] = window.getRootWindowInsets().isVisible(IME));
        }
        runOnMainSync(() -> parent.addView(app));
        Thread.sleep(1200);
        runOnMainSync(() -> {
            int[] at = new int[2];
            text.getLocationInWindow(at);
            float off = (window.getHeight() - at[1] - text.getHeight()) / window.getResources().getDisplayMetrics().density;
            if (window.getRootWindowInsets().isVisible(IME)) failures.append("page, taken out: the keyboard stayed\n");
            else if (Math.abs(off) > TOLERANCE) failures.append("page, taken out: ").append(off).append(" dp off\n");
        });
    }

    /** Shows or hides the keyboard of {@code window} and compares the text's bottom with the keyboard's top in each frame. */
    private void move(String name, View window, boolean sheet, boolean show, StringBuilder report, StringBuilder failures)
            throws Exception {
        View input = find(window, android.widget.EditText.class), text = find(window, TextBox.class);
        Frames frames = new Frames(window, text, sheet);
        runOnMainSync(() -> {
            window.setWindowInsetsAnimationCallback(frames);
            window.getViewTreeObserver().addOnPreDrawListener(frames);
        });
        String what = name + (show ? ", keyboard comes" : ", keyboard goes");
        // The system may ignore a request, just after a window got the keyboard.
        for (int i = 0; i < 5 && !frames.ended; i++) {
            request(input, show);
            for (int waited = 0; waited < 2000 && !frames.ended; waited += 30) Thread.sleep(30);
        }
        if (!frames.ended) throw new AssertionError(what + ": it did not move");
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
        // A slow device may draw few frames, but not with the text where it was.
        if (frames.count == 0 || frames.waited > frames.count) failures.append(what).append(": the text did not follow\n");
        if (Math.max(frames.covered, frames.gap) > TOLERANCE * density) failures.append(what).append(": apart from the keyboard\n");
    }

    /** How far the text may be from where the keyboard has it, in dp. */
    private static final int TOLERANCE = 4;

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
            // As from Android 15 on by itself.
            getWindow().setDecorFitsSystemWindows(false);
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
