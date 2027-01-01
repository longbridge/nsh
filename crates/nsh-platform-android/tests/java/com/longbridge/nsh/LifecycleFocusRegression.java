package com.longbridge.nsh;

import android.accessibilityservice.AccessibilityService;
import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

/**
 * `lifecycle()` follows the app's window focus on a resumed activity: inactive while the notification shade has the
 * focus, active again once it closes, and active throughout an alert or a menu of the app's own, whose windows take
 * the focus from the activity's. A view without an activity, in a window that never takes the focus (a custom
 * keyboard's), follows that window: active while it shows, in the background while it is hidden or the device sleeps.
 */
public final class LifecycleFocusRegression extends Instrumentation {
    private static final int DIALOG = 7;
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
            await("the view's window has the focus", () -> host.view.hasWindowFocus());
            settle();
            expect("resumed with the focus", 0);

            // The settled state never changes through an own window's hand-offs.
            AtomicInteger changes = new AtomicInteger();
            onMain(() -> AppFocus.FOCUS.listen(changes::incrementAndGet));
            // An alert, as `AlertDialog.show` makes it.
            AtomicReference<android.app.AlertDialog> alert = new AtomicReference<>();
            onMain(() -> {
                SystemUi.dialog(host.view.mounter(), DIALOG, "Title", "Message", true, false,
                        new String[] {"Cancel", "OK"}, new int[] {1, 0}, null, null, false, false);
                alert.set(host.view.mounter().dialogs.get(DIALOG));
                require(alert.get() != null && alert.get().isShowing(), "the alert did not show");
            });
            await("the alert has the focus", () -> alert.get().getWindow().getDecorView().hasWindowFocus()
                    && !host.view.hasWindowFocus());
            settle();
            expect("an alert of the app's own over the activity", 0);
            onMain(() -> alert.get().dismiss());
            await("the view's window has the focus back", () -> host.view.hasWindowFocus());
            settle();
            expect("the alert gone", 0);
            // A menu, as a menu button shows it.
            AtomicReference<SystemMenus.Popup> menu = new AtomicReference<>();
            onMain(() -> {
                java.util.Map<String, Object> item = new java.util.HashMap<>();
                item.put("id", "share");
                item.put("label", "Share");
                menu.set(SystemMenus.popup(host, false, host.view, android.view.Gravity.START, "Menu",
                        SystemMenus.parse(java.util.Collections.singletonList(item)), id -> {}));
                menu.get().show();
            });
            await("the menu has the focus", () -> !host.view.hasWindowFocus());
            settle();
            expect("a menu of the app's own over the activity", 0);
            onMain(() -> menu.get().dismiss());
            await("the view's window has the focus back", () -> host.view.hasWindowFocus());
            settle();
            expect("the menu gone", 0);
            require(changes.get() == 0, "the app's own windows changed its focus " + changes.get() + " times");

            // The notification shade takes the focus; the activity stays resumed.
            require(getUiAutomation().performGlobalAction(AccessibilityService.GLOBAL_ACTION_NOTIFICATIONS),
                    "the notification shade did not open");
            awaitLifecycle("the notification shade open", 1);
            require(host.resumed, "the activity was paused: the shade is to leave it resumed");
            shell("cmd statusbar collapse");
            awaitLifecycle("the notification shade closed", 0);

            settle();
            withoutActivity();
            settle();
            asleep();
            result.putString("stream", "LifecycleFocusRegression: PASS (own alert and menu, notification shade, no activity, asleep)\n");
        } catch (Throwable error) {
            result.putString("stream", "LifecycleFocusRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
            try {
                shell("cmd statusbar collapse");
            } catch (Throwable ignored) {
                // Already failing.
            }
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    /** A view as a service makes it, its context no activity, in a window that takes no focus. */
    private void withoutActivity() throws Exception {
        AtomicReference<NshView> made = new AtomicReference<>();
        onMain(() -> {
            NshView view = new NshView(getTargetContext());
            android.view.WindowManager.LayoutParams params = new android.view.WindowManager.LayoutParams(
                    200, 200, android.view.WindowManager.LayoutParams.TYPE_APPLICATION,
                    android.view.WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE, android.graphics.PixelFormat.OPAQUE);
            view.setVisibility(android.view.View.GONE);
            host.getWindowManager().addView(view, params);
            made.set(view);
        });
        NshView view = made.get();
        try {
            settle();
            expect(view, "added hidden", 2);
            onMain(() -> view.setVisibility(android.view.View.VISIBLE));
            awaitLifecycle(view, "first shown", 0);
            // A keyboard is used while another app has the focus, as the shade has here.
            require(getUiAutomation().performGlobalAction(AccessibilityService.GLOBAL_ACTION_NOTIFICATIONS),
                    "the notification shade did not open");
            awaitLifecycle("the activity's view under the shade", 1);
            settle();
            expect(view, "shown without an activity or the focus", 0);
            onMain(() -> view.setVisibility(android.view.View.GONE));
            awaitLifecycle(view, "its window hidden", 2);
            onMain(() -> require(view.stopped(), "its videos went on in a hidden window"));
            onMain(() -> view.setVisibility(android.view.View.VISIBLE));
            awaitLifecycle(view, "its window shown again", 0);
            onMain(() -> require(!view.stopped(), "its videos stayed stopped in a shown window"));
            shell("cmd statusbar collapse");
            awaitLifecycle("the shade closed over both", 0);
        } finally {
            onMain(() -> {
                host.getWindowManager().removeViewImmediate(view);
                view.destroy();
            });
        }
    }

    /**
     * The device sleeps and wakes under a service's window over the apps (`TYPE_APPLICATION_OVERLAY`), which stays
     * visible all along. A window of the activity's would hide with the activity.
     */
    private void asleep() throws Exception {
        shell("appops set " + getTargetContext().getPackageName() + " SYSTEM_ALERT_WINDOW allow");
        android.view.WindowManager windows = getTargetContext().getSystemService(android.view.WindowManager.class);
        NshView view = overlay(windows);
        NshView late = null;
        try {
            awaitLifecycle(view, "an overlay shown", 0);
            sleep(true);
            awaitLifecycle(view, "an overlay as the device sleeps", 2);
            onMain(() -> {
                require(view.getWindowVisibility() == android.view.View.VISIBLE, "the overlay's window was hidden");
                require(view.stopped(), "its videos went on while the device sleeps");
            });
            awaitLifecycle("the activity's view as the device sleeps", 2);
            late = overlay(windows);
            awaitLifecycle(late, "an overlay added while the device sleeps", 2);
            sleep(false);
            awaitLifecycle(view, "an overlay as the device wakes", 0);
            onMain(() -> require(!view.stopped(), "its videos stayed stopped on an awake device"));
            awaitLifecycle(late, "the overlay added asleep as the device wakes", 0);
            awaitLifecycle("the activity's view as the device wakes", 0);

            // Hidden meanwhile: waking does not show it.
            sleep(true);
            awaitLifecycle(view, "an overlay as the device sleeps again", 2);
            onMain(() -> view.setVisibility(android.view.View.GONE));
            sleep(false);
            awaitLifecycle(late, "the other overlay as the device wakes again", 0);
            settle();
            expect(view, "an overlay hidden while the device slept", 2);
            onMain(() -> view.setVisibility(android.view.View.VISIBLE));
            awaitLifecycle(view, "that overlay shown again", 0);
            onMain(() -> windows.removeViewImmediate(view));
            expect(view, "an overlay removed", 2);
        } finally {
            NshView second = late;
            onMain(() -> {
                for (NshView each : new NshView[] {view, second}) {
                    if (each == null) continue;
                    if (each.isAttachedToWindow()) windows.removeViewImmediate(each);
                    each.destroy();
                }
            });
            sleep(false);
        }
    }

    /** A view without an activity in an overlay window that takes no focus. */
    private NshView overlay(android.view.WindowManager windows) {
        AtomicReference<NshView> made = new AtomicReference<>();
        onMain(() -> {
            NshView view = new NshView(getTargetContext());
            windows.addView(view, new android.view.WindowManager.LayoutParams(
                    200, 200, android.view.WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                    android.view.WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE, android.graphics.PixelFormat.OPAQUE));
            made.set(view);
        });
        return made.get();
    }

    /** Puts the device to sleep, or wakes it and leaves its lock screen. */
    private void sleep(boolean sleeps) throws Exception {
        shell(sleeps ? "input keyevent KEYCODE_SLEEP" : "input keyevent KEYCODE_WAKEUP");
        if (!sleeps) shell("wm dismiss-keyguard");
    }

    /** The view's `lifecycle()` (0 active, 1 inactive, 2 background), as it publishes it. */
    private int lifecycle(NshView view) throws Exception {
        java.lang.reflect.Field field = NshView.class.getDeclaredField("lifecycle");
        field.setAccessible(true);
        AtomicInteger value = new AtomicInteger();
        AtomicReference<Exception> failure = new AtomicReference<>();
        runOnMainSync(() -> {
            try {
                value.set(field.getInt(view));
            } catch (Exception e) {
                failure.set(e);
            }
        });
        if (failure.get() != null) throw failure.get();
        return value.get();
    }

    private void expect(String what, int want) throws Exception {
        expect(host.view, what, want);
    }

    private void expect(NshView view, String what, int want) throws Exception {
        int got = lifecycle(view);
        require(got == want, what + ": lifecycle " + got + ", expected " + want);
    }

    private void awaitLifecycle(String what, int want) throws Exception {
        awaitLifecycle(host.view, what, want);
    }

    private void awaitLifecycle(NshView view, String what, int want) throws Exception {
        long deadline = SystemClock.uptimeMillis() + 10000;
        while (lifecycle(view) != want) {
            if (SystemClock.uptimeMillis() > deadline) {
                throw new AssertionError(what + ": lifecycle " + lifecycle(view) + ", expected " + want);
            }
            Thread.sleep(50);
        }
    }

    /** Longer than the reports of a focus change take to settle. */
    private void settle() throws InterruptedException {
        waitForIdleSync();
        Thread.sleep(WindowFocus.SETTLE_MS * 3);
        waitForIdleSync();
    }

    private void shell(String command) throws Exception {
        ParcelFileDescriptor out = getUiAutomation().executeShellCommand(command);
        try (java.io.InputStream in = new ParcelFileDescriptor.AutoCloseInputStream(out)) {
            while (in.read() != -1) {
                // Drain: the command ends with its output.
            }
        }
    }

    private void await(String what, BooleanSupplier condition) throws Exception {
        long deadline = SystemClock.uptimeMillis() + 10000;
        AtomicBoolean done = new AtomicBoolean();
        do {
            onMain(() -> done.set(condition.getAsBoolean()));
            if (done.get()) return;
            Thread.sleep(20);
        } while (SystemClock.uptimeMillis() < deadline);
        throw new AssertionError(what + ": timed out");
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    /** An activity showing an empty {@link NshView}. */
    public static final class HostActivity extends Activity {
        NshView view;
        volatile boolean resumed;

        @Override protected void onResume() {
            super.onResume();
            resumed = true;
        }

        @Override protected void onPause() {
            resumed = false;
            super.onPause();
        }

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            view = new NshView(this);
            setContentView(view);
        }

        @Override protected void onDestroy() {
            if (view != null) view.destroy();
            super.onDestroy();
        }
    }
}
