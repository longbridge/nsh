package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.Message;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import java.io.File;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.concurrent.atomic.AtomicReference;

/**
 * A key that comes right after the focused input was replaced with a new {@code autoFocus} one, before the next layout,
 * is typed in the new one. The new input took the focus only after that layout, and the key reached no field. One that
 * gives the focus away as it gets it does not get it back.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/replaced-input/run.py
 * </pre>
 */
public final class ReplacedInputRegression extends Instrumentation {
    private static final int ROUNDS = 5;
    private HostActivity host;
    /** Rounds whose key came before the layout the new input asked for. */
    private int early;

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
            try (InputStream in = getTargetContext().getAssets().open("bundle.js")) {
                Files.copy(in, bundle.toPath(), StandardCopyOption.REPLACE_EXISTING);
            }
            onMain(() -> require(host.app.loadBundleFile(bundle), "the bundle loads"));
            StringBuilder typed = new StringBuilder();
            EditText field = fieldAfter(null, "", true);
            for (int round = 0; round < ROUNDS; round++) {
                EditText old = field;
                keyAsReplaced(old, KeyEvent.KEYCODE_X);
                onMain(() -> key(KeyEvent.KEYCODE_1));
                field = fieldAfter(old, typed.append("1x").toString(), true);
            }
            require(early > 0, "no key came before a layout");
            for (int round = 0; round < ROUNDS; round++) {
                // A key that types nothing, and gives the input the focus all the same.
                keyAsReplaced(field, KeyEvent.KEYCODE_SHIFT_LEFT);
                onMain(() -> key(KeyEvent.KEYCODE_2));
                String left = typed.append("2f").toString();
                EditText now = fieldAfter(field, left, false);
                SystemClock.sleep(300);
                onMain(() -> {
                    require(!now.hasFocus(), "the input that gave the focus away has it");
                    require(left.contentEquals(now.getText()), "it got the focus again: " + now.getText());
                    now.requestFocus();
                });
                field = fieldAfter(null, typed.append("f").toString(), true);
            }
            result.putString("stream", "ReplacedInputRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "ReplacedInputRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    /** Sends a key as the next thing the thread does once {@code old} has left, before the layout. */
    private void keyAsReplaced(EditText old, int code) {
        onMain(() -> old.addOnAttachStateChangeListener(new View.OnAttachStateChangeListener() {
            @Override public void onViewAttachedToWindow(View v) {}

            @Override public void onViewDetachedFromWindow(View v) {
                Message next = Message.obtain(new Handler(Looper.getMainLooper()), () -> {
                    if (host.getWindow().getDecorView().isLayoutRequested()) early++;
                    key(code);
                });
                next.setAsynchronous(true);
                next.getTarget().sendMessageAtFrontOfQueue(next);
            }
        }));
    }

    private void key(int code) {
        View window = host.getWindow().getDecorView();
        window.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, code));
        window.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, code));
    }

    /** Waits for another field than {@code old} to hold {@code text}, with the focus or without. */
    private EditText fieldAfter(EditText old, String text, boolean focused) {
        AtomicReference<EditText> field = new AtomicReference<>();
        AtomicReference<String> shown = new AtomicReference<>();
        long end = SystemClock.uptimeMillis() + 10_000;
        do {
            require(SystemClock.uptimeMillis() < end, "the new input holds " + shown.get() + ", not " + text);
            SystemClock.sleep(50);
            onMain(() -> {
                EditText now = field(host.app);
                field.set(now);
                shown.set(now != null && now != old && now.hasFocus() == focused ? now.getText().toString() : null);
            });
        } while (!text.equals(shown.get()));
        waitForIdleSync();
        return field.get();
    }

    private static EditText field(View v) {
        if (v instanceof EditText) return (EditText) v;
        for (int i = 0; v instanceof ViewGroup && i < ((ViewGroup) v).getChildCount(); i++) {
            EditText found = field(((ViewGroup) v).getChildAt(i));
            if (found != null) return found;
        }
        return null;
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
