package com.longbridge.nsh;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Activity;
import android.app.Instrumentation;
import android.app.UiAutomation;
import android.content.Intent;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.TextView;
import java.util.concurrent.atomic.AtomicReference;

/**
 * A page's header that changes keeps the views in it: a search field stays the one typed in as a button appears beside
 * it, a finger on a button still presses it, and the screen reader's focus stays where it is.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/header-updates/run.py
 * </pre>
 */
public final class HeaderUpdateRegression extends Instrumentation {
    private static final int TITLE = 2001, CLEAR = 2002, BUTTON = 2003, LEADING = 2004;
    private HostActivity host;
    private Mounter mounter;
    private StackBox.ScreenBox screen;
    /** In the items {@link #TITLE} and {@link #BUTTON}. */
    private EditText field;
    private View button;
    private int presses, focusLosses;
    private final StringBuilder failures = new StringBuilder();

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        try {
            // Before the views: they send no accessibility events until a service listens.
            UiAutomation automation = getUiAutomation();
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            host = (HostActivity) startActivitySync(intent);
            onMain(this::build);
            waitForIdleSync();
            SystemClock.sleep(500);
            typing();
            press();
            screenReader(automation);
            arrangements();
            if (failures.length() > 0) throw new AssertionError(failures.toString());
            result.putString("stream", "HeaderUpdateRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "HeaderUpdateRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    private void build() {
        mounter = host.surface.mounter();
        field = new EditText(host);
        item(TITLE, 500, 120).addView(field);
        item(CLEAR, 150, 120);
        item(LEADING, 120, 120);
        button = new View(host);
        item(BUTTON, 150, 120).addView(button);
        button.setFocusable(true);
        button.setClickable(true);
        button.setContentDescription("Edit");
        button.setOnClickListener(v -> presses++);
        field.setOnFocusChangeListener((v, on) -> focusLosses += on ? 0 : 1);
        screen = new StackBox.ScreenBox(host, mounter, 1000);
        host.root.addView(screen, new FrameLayout.LayoutParams(-1, 600, Gravity.CENTER));
        configure("Inbox", -1, BUTTON, TITLE, false);
    }

    /** A header item of the size the core gives it; its one child fills it. */
    private Box item(int id, int width, int height) {
        Box box = new Box(host, mounter, id) {
            @Override protected void onLayout(boolean changed, int l, int t, int r, int b) {
                for (int i = 0; i < getChildCount(); i++) getChildAt(i).layout(0, 0, r - l, b - t);
            }
        };
        mounter.views.put(id, box);
        mounter.headerSizes.put(id, new int[] {width, height});
        return box;
    }

    private void configure(String text, int left, int right, int titleView, boolean centered) {
        screen.configure(mounter, text, true, false, false, 0, 0, 0, true, true, false, 0, left, right, titleView, 56,
                centered, false, false, null);
    }

    /** A button beside a search field appears as its user types. */
    private void typing() {
        onMain(() -> {
            expect(field.requestFocus(), "the search field takes the focus");
            focusLosses = 0;
            configure("Inbox", LEADING, BUTTON, TITLE, false);
        });
        waitForIdleSync();
        onMain(() -> {
            expect(field.isFocused() && focusLosses == 0, "the search field loses the focus as an item appears");
            field.clearFocus();
        });
    }

    /** The title changes between the finger's down and up. */
    private void press() {
        onMain(() -> configure("Inbox 1", -1, BUTTON, -1, false));
        waitForIdleSync();
        SystemClock.sleep(100);
        long down = SystemClock.uptimeMillis();
        touch(down, MotionEvent.ACTION_DOWN);
        SystemClock.sleep(80);
        onMain(() -> configure("Inbox 2", -1, BUTTON, -1, false));
        SystemClock.sleep(80);
        touch(down, MotionEvent.ACTION_UP);
        waitForIdleSync();
        SystemClock.sleep(100);
        onMain(() -> expect(presses == 1, "a press on a button is lost as the title changes"));
    }

    private void screenReader(UiAutomation automation) {
        // Views take this focus only while a service explores by touch.
        AccessibilityServiceInfo info = automation.getServiceInfo();
        info.flags |= AccessibilityServiceInfo.FLAG_REQUEST_TOUCH_EXPLORATION_MODE;
        automation.setServiceInfo(info);
        AccessibilityManager accessibility = getTargetContext().getSystemService(AccessibilityManager.class);
        long end = SystemClock.uptimeMillis() + 5_000;
        while (!accessibility.isTouchExplorationEnabled() && SystemClock.uptimeMillis() < end) SystemClock.sleep(20);
        onMain(() -> {
            expect(button.performAccessibilityAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS, null),
                    "a button takes the screen reader's focus");
            configure("Inbox 4", -1, BUTTON, -1, false);
            expect(button.isAccessibilityFocused(), "the screen reader's focus leaves its button as the title changes");
        });
        info.flags &= ~AccessibilityServiceInfo.FLAG_REQUEST_TOUCH_EXPLORATION_MODE;
        automation.setServiceInfo(info);
    }

    /** However it came to an arrangement, a header is laid out as one made with it. */
    private void arrangements() {
        int[][] all = {{-1, BUTTON, -1}, {LEADING, BUTTON, -1}, {LEADING, BUTTON, TITLE}, {-1, BUTTON, TITLE},
                {LEADING, -1, -1}, {-1, CLEAR, -1}, {-1, -1, -1}, {BUTTON, LEADING, -1}, {LEADING, BUTTON, TITLE}};
        for (int from = 0; from < all.length * 2; from++) {
            for (int to = 0; to < all.length * 2; to++) {
                int[] a = all[from / 2], b = all[to / 2];
                boolean centerA = from % 2 == 1, centerB = to % 2 == 1;
                String[] was = new String[2];
                onMain(() -> {
                    configure("One", a[0], a[1], a[2], centerA);
                    layOut();
                    configure("Two", b[0], b[1], b[2], centerB);
                    was[0] = layOut();
                    configure("", -1, -1, -1, false);
                    layOut();
                    configure("Two", b[0], b[1], b[2], centerB);
                    was[1] = layOut();
                });
                if (!was[0].equals(was[1])) {
                    expect(false, "from " + java.util.Arrays.toString(a) + centerA + " to " + java.util.Arrays.toString(b)
                            + centerB + ": " + was[0] + ", made anew: " + was[1]);
                }
            }
        }
    }

    /** Lays the header out: where its items and titles are, in the order of their names. */
    private String layOut() {
        screen.measure(View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(600, View.MeasureSpec.EXACTLY));
        screen.layout(0, 0, 1080, 600);
        java.util.TreeSet<String> places = new java.util.TreeSet<>();
        places(screen.toolbar, 0, 0, places);
        return places.toString();
    }

    private void places(ViewGroup group, int x, int y, java.util.Set<String> places) {
        for (int i = 0; i < group.getChildCount(); i++) {
            View v = group.getChildAt(i);
            int left = x + v.getLeft(), top = y + v.getTop();
            if (v instanceof StackBox.ScreenBox.HeaderRow) {
                places((ViewGroup) v, left, top, places);
                continue;
            }
            if (v instanceof TextView && ((TextView) v).length() == 0) continue;
            String name = v instanceof Box ? "item " + ((Box) v).nodeId() : v.getClass().getSimpleName();
            places.add(name + " " + left + "," + top + " " + v.getWidth() + "x" + v.getHeight());
        }
    }

    /** A real touch in the middle of the button. */
    private void touch(long down, int action) {
        int[] at = new int[2];
        onMain(() -> {
            button.getLocationOnScreen(at);
            at[0] += button.getWidth() / 2;
            at[1] += button.getHeight() / 2;
        });
        MotionEvent event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, at[0], at[1], 0);
        event.setSource(InputDevice.SOURCE_TOUCHSCREEN);
        getUiAutomation().injectInputEvent(event, true);
        event.recycle();
    }

    private void expect(boolean condition, String what) {
        if (!condition) failures.append('\n').append(what);
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    public static final class HostActivity extends Activity {
        NshView surface;
        FrameLayout root;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            root = new FrameLayout(this);
            surface = new NshView(this);
            root.addView(surface, new FrameLayout.LayoutParams(-1, -1));
            setContentView(root);
        }

        @Override protected void onDestroy() {
            surface.destroy();
            super.onDestroy();
        }
    }
}
