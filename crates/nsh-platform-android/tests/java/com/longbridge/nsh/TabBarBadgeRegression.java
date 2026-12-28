package com.longbridge.nsh;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Activity;
import android.app.Instrumentation;
import android.app.UiAutomation;
import android.content.Intent;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.accessibility.AccessibilityManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.widget.FrameLayout;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.atomic.AtomicReference;

/**
 * A tab bar whose badge changes keeps its tabs: a finger on one still presses it, and the keyboard's and the screen
 * reader's focus stay where they are.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/tab-bar-badge/run.py
 * </pre>
 */
public final class TabBarBadgeRegression extends Instrumentation {
    private HostActivity host;
    private TabBarComponent component;
    private ViewGroup bar;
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
            onMain(() -> {
                component = new TabBarComponent(host, new NshComponentContext(host.surface, 1001), () -> false,
                        host.surface.mounter().images);
                component.setProp("$items", tabs("Home", "", "Search", null, "Inbox", "3"));
                bar = (ViewGroup) component.view();
                host.root.addView(bar, new FrameLayout.LayoutParams(-1, 300, android.view.Gravity.CENTER));
            });
            waitForIdleSync();
            SystemClock.sleep(500);
            press();
            keyboard();
            screenReader(automation);
            changes();
            if (failures.length() > 0) throw new AssertionError(failures.toString());
            result.putString("stream", "TabBarBadgeRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "TabBarBadgeRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    /** The badge counts up between the finger's down and up. */
    private void press() {
        long down = SystemClock.uptimeMillis();
        touch(down, MotionEvent.ACTION_DOWN);
        SystemClock.sleep(80);
        badge("4");
        SystemClock.sleep(80);
        touch(down, MotionEvent.ACTION_UP);
        waitForIdleSync();
        SystemClock.sleep(100);
        onMain(() -> expect(bar.getChildAt(1).isSelected(), "a press on a tab is lost as a badge changes"));
    }

    private void keyboard() {
        setInTouchMode(false);
        // The window hears of it later.
        boolean[] touch = {true};
        long end = SystemClock.uptimeMillis() + 5_000;
        while (touch[0] && SystemClock.uptimeMillis() < end) {
            SystemClock.sleep(20);
            onMain(() -> touch[0] = bar.isInTouchMode());
        }
        onMain(() -> expect(bar.getChildAt(1).requestFocus(), "a tab takes the keyboard's focus"));
        badge("5");
        onMain(() -> expect(bar.getChildAt(1).isFocused(), "the keyboard's focus leaves its tab as a badge changes"));
        setInTouchMode(true);
    }

    private void screenReader(UiAutomation automation) {
        // Views take this focus only while a service explores by touch.
        AccessibilityServiceInfo info = automation.getServiceInfo();
        info.flags |= AccessibilityServiceInfo.FLAG_REQUEST_TOUCH_EXPLORATION_MODE;
        automation.setServiceInfo(info);
        AccessibilityManager accessibility = getTargetContext().getSystemService(AccessibilityManager.class);
        long end = SystemClock.uptimeMillis() + 5_000;
        while (!accessibility.isTouchExplorationEnabled() && SystemClock.uptimeMillis() < end) SystemClock.sleep(20);
        List<AccessibilityNodeInfo> found = automation.getRootInActiveWindow().findAccessibilityNodeInfosByText("Search");
        boolean focused = false;
        for (AccessibilityNodeInfo node : found) {
            if (node.isClickable()) focused = node.performAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS);
        }
        expect(focused, "a tab takes the screen reader's focus");
        badge("6");
        onMain(() -> expect(bar.getChildAt(1).isAccessibilityFocused(),
                "the screen reader's focus leaves its tab as a badge changes"));
        info.flags &= ~AccessibilityServiceInfo.FLAG_REQUEST_TOUCH_EXPLORATION_MODE;
        automation.setServiceInfo(info);
    }

    /** What the tabs show and say follows the app, whatever was in their place. */
    private void changes() {
        onMain(() -> {
            says("Home, " + dot(), "Search", "Inbox, 6");
            component.setProp("$items", tabs("Inbox", null, "Home", "99+"));
            says("Inbox", "Home, 99+");
            component.setProp("$items", tabs("One", null, "Two", null, "Three", "1", "Four", null));
            says("One", "Two", "Three, 1", "Four");
            component.setProp("$selectedIndex", 3);
            expect(bar.getChildAt(3).isSelected() && !bar.getChildAt(1).isSelected(), "the selection follows the app");
            component.setProp("$items", null);
            says();
        });
    }

    private void says(String... tabs) {
        List<String> said = new ArrayList<>();
        for (int i = 0; i < bar.getChildCount(); i++) said.add(String.valueOf(bar.getChildAt(i).getContentDescription()));
        expect(said.equals(List.of(tabs)), "the tabs say " + said + ", expected " + List.of(tabs));
    }

    /** The system's words for a badge with no text. */
    private String dot() {
        android.content.res.Resources system = android.content.res.Resources.getSystem();
        return system.getString(system.getIdentifier("notification_hidden_text", "string", "android"));
    }

    private void badge(String text) {
        onMain(() -> component.setProp("$items", tabs("Home", "", "Search", null, "Inbox", text)));
        waitForIdleSync();
    }

    /** Titles, each with its badge or null. */
    private static List<Map<String, String>> tabs(String... titlesAndBadges) {
        List<Map<String, String>> tabs = new ArrayList<>();
        for (int i = 0; i < titlesAndBadges.length; i += 2) {
            String title = titlesAndBadges[i], badge = titlesAndBadges[i + 1];
            tabs.add(badge != null ? Map.of("title", title, "badge", badge) : Map.of("title", title));
        }
        return tabs;
    }

    /** A real touch in the middle of the second tab. */
    private void touch(long down, int action) {
        int[] at = new int[2];
        onMain(() -> {
            View tab = bar.getChildAt(1);
            tab.getLocationOnScreen(at);
            at[0] += tab.getWidth() / 2;
            at[1] += tab.getHeight() / 2;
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
