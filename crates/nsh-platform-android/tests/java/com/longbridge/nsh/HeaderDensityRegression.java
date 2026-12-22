package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import java.io.InputStream;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

/**
 * Native instrumentation: a screen's header, laid out while the display's density changes (Settings' display size, a
 * window moved to another display), ends up as one made at the new density.
 */
public final class HeaderDensityRegression extends Instrumentation {
    /** Starts the native regression on the instrumentation thread. */
    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    /** Changes the display's own density: the activity keeps its views through it, as a NSH app's does. */
    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        HostActivity activity = null;
        try {
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            activity = (HostActivity) startActivitySync(intent);
            HostActivity host = activity;
            float before = host.getResources().getDisplayMetrics().density;
            StackBox.ScreenBox[] kept = new StackBox.ScreenBox[1];
            onMain(() -> kept[0] = screen(host));
            await(() -> kept[0].toolbar.getHeight() > 0);
            shell("wm density " + Math.round(before * 160 * 1.25f));
            await(() -> host.surface.mounter().density > before * 1.2f);
            StackBox.ScreenBox[] made = new StackBox.ScreenBox[1];
            onMain(() -> made[0] = screen(host));
            await(() -> made[0].toolbar.getHeight() > 0 && !kept[0].isLayoutRequested());
            onMain(() -> {
                String was = describe(kept[0].toolbar), is = describe(made[0].toolbar);
                if (!was.equals(is)) throw new AssertionError("the header kept its density:\n" + was + "\nmade now:\n" + is);
            });
            result.putString("stream", "HeaderDensityRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "HeaderDensityRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (activity != null) {
                HostActivity host = activity;
                onMain(host::finish);
            }
        }
        finish(status, result);
    }

    /** A screen with a title and an up arrow, shown over the host's surface. */
    private static StackBox.ScreenBox screen(HostActivity host) {
        Mounter mounter = host.surface.mounter();
        StackBox.ScreenBox screen = new StackBox.ScreenBox(host, mounter, 1000);
        host.root.addView(screen, new FrameLayout.LayoutParams(-1, 600));
        screen.configure(mounter, "Title", true, false, false, 0, 0, 0, true, true, false, 0, -1, -1, -1, 56,
                false, false, true, null);
        return screen;
    }

    /** The bounds and insets of the header's views. */
    private static String describe(ViewGroup toolbar) {
        StringBuilder s = new StringBuilder("insets " + ((android.widget.Toolbar) toolbar).getContentInsetStart());
        for (int i = 0; i < toolbar.getChildCount(); i++) {
            View v = toolbar.getChildAt(i);
            s.append("; ").append(v.getClass().getSimpleName()).append(' ').append(v.getLeft()).append(',')
                    .append(v.getTop()).append(' ').append(v.getWidth()).append('x').append(v.getHeight());
            if (v instanceof android.widget.ImageButton) {
                s.append(" icon ").append(((android.widget.ImageButton) v).getDrawable().getIntrinsicWidth());
            }
        }
        return s.append("; height ").append(toolbar.getHeight()).toString();
    }

    private void shell(String command) throws Exception {
        try (InputStream in = new ParcelFileDescriptor.AutoCloseInputStream(getUiAutomation().executeShellCommand(command))) {
            while (in.read() >= 0) { }
        }
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> {
            try { action.run(); }
            catch (Throwable error) { failure.set(error); }
        });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private void await(BooleanSupplier condition) throws Exception {
        long deadline = android.os.SystemClock.uptimeMillis() + 5000;
        AtomicBoolean done = new AtomicBoolean();
        do {
            onMain(() -> done.set(condition.getAsBoolean()));
            if (done.get()) return;
            Thread.sleep(20);
        } while (android.os.SystemClock.uptimeMillis() < deadline);
        throw new AssertionError("native condition timed out");
    }

    /** An activity that takes configuration changes itself, as a NSH app's does. */
    public static final class HostActivity extends Activity {
        NshView surface;
        FrameLayout root;

        /** Shows the surface, whose mounter the screens belong to. */
        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            root = new FrameLayout(this);
            surface = new NshView(this);
            root.addView(surface, new FrameLayout.LayoutParams(-1, -1));
            setContentView(root);
        }

        /** Releases the native surface with its owner. */
        @Override protected void onDestroy() {
            surface.destroy();
            super.onDestroy();
        }
    }
}
