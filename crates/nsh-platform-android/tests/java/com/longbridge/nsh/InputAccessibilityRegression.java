package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction;
import android.widget.FrameLayout;
import java.util.Objects;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Native instrumentation: what a screen reader gets of an input is on its field, the view it goes to, and the box
 * around it is no element; an editor's hidden input keeps its document off the field.
 */
public final class InputAccessibilityRegression extends Instrumentation {
    private static final int INVALID = 1 << 14, DISABLED = 1, COLLAPSED = 64, COMBOBOX = 13;

    /** Starts the native regression on the instrumentation thread. */
    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    /** Reads the nodes of inputs as a service does. */
    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        HostActivity activity = null;
        try {
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            activity = (HostActivity) startActivitySync(intent);
            HostActivity host = activity;
            onMain(() -> {
                namesTheField(host);
                keepsTheFieldsKind(host);
                hides(host);
                leavesAnEditorsInput(host);
                exploresThePadding(host);
                activates(host);
            });
            result.putString("stream", "InputAccessibilityRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "InputAccessibilityRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (activity != null) {
                HostActivity host = activity;
                onMain(host::finish);
            }
        }
        finish(status, result);
    }

    private static void namesTheField(HostActivity host) {
        InputBox input = input(host);
        input.edit.setHint("name@example.com");
        A11y a = new A11y(host.surface.mounter(), 1000);
        a.label = "Email";
        a.hint = "Enter an email.";
        a.testId = "email";
        a.state = INVALID | DISABLED;
        a.apply(input);
        AccessibilityNodeInfo field = input.edit.createAccessibilityNodeInfo();
        check("Email, name@example.com, Enter an email.", field.getHintText(), "what an empty field is");
        check("Email, name@example.com, Enter an email.", String.valueOf(field.getText()), "an empty field's text");
        check(true, field.isShowingHintText(), "an empty field shows its hint");
        // TalkBack passes over it, and older ones read it in place of the text.
        check(null, field.getContentDescription(), "the field's content description");
        check("email", field.getViewIdResourceName(), "the field's test id");
        check(true, field.isContentInvalid(), "invalid");
        check(false, field.isEnabled(), "enabled");
        check(View.IMPORTANT_FOR_ACCESSIBILITY_NO, input.getImportantForAccessibility(), "the box's importance");
        check(null, input.getContentDescription(), "the box's name");

        input.edit.setText("ada@example.com");
        field = input.edit.createAccessibilityNodeInfo();
        check("ada@example.com", String.valueOf(field.getText()), "a field's text");
        check("Email, Enter an email.", field.getHintText(), "what a field with text is");
        check(false, field.isShowingHintText(), "a field with text shows its hint");

        A11y later = new A11y(host.surface.mounter(), 1000);
        later.apply(input);
        later.changed(input, a);
        field = input.edit.createAccessibilityNodeInfo();
        check("name@example.com", field.getHintText(), "a name taken away");
        check(false, field.isContentInvalid(), "invalid once valid");
        check(null, field.getViewIdResourceName(), "a test id taken away");
    }

    /** A role, a value or a press listener of the app's leaves it the text field services edit. */
    private static void keepsTheFieldsKind(HostActivity host) {
        InputBox input = input(host);
        input.edit.setText("App");
        A11y a = new A11y(host.surface.mounter(), 1000);
        a.role = COMBOBOX;
        a.state = COLLAPSED;
        a.hasValue = true;
        a.valueText = "Apple";
        a.apply(input);
        AccessibilityNodeInfo field = input.edit.createAccessibilityNodeInfo();
        check("android.widget.EditText", field.getClassName(), "a combobox's class");
        check("App", String.valueOf(field.getText()), "a combobox's text");
        check(true, field.getActionList().contains(AccessibilityAction.ACTION_EXPAND), "a combobox expands");
        if (Build.VERSION.SDK_INT < 30) return;
        check("collapsed, Apple", field.getStateDescription(), "what a combobox has chosen beside its query");
        input.edit.setText("Apple");
        field = input.edit.createAccessibilityNodeInfo();
        check("collapsed", field.getStateDescription(), "a value that is the field's text");
    }

    private static void hides(HostActivity host) {
        InputBox input = input(host);
        A11y a = new A11y(host.surface.mounter(), 1000);
        a.hidden = true;
        a.apply(input);
        check(false, input.edit.isImportantForAccessibility(), "a hidden field is read");
        A11y shown = new A11y(host.surface.mounter(), 1000);
        shown.apply(input);
        check(true, input.edit.isImportantForAccessibility(), "a field shown again is read");
        A11y none = new A11y(host.surface.mounter(), 1000);
        none.accessible = 0;
        none.apply(input);
        check(false, input.edit.isImportantForAccessibility(), "a field that is no element is read");
    }

    /** Its value is the whole document, which a service would say at every key if the field had it. */
    private static void leavesAnEditorsInput(HostActivity host) {
        InputBox input = input(host);
        input.pointerEvents = 1;
        A11y a = new A11y(host.surface.mounter(), 1000);
        a.label = "Notes";
        a.hasValue = true;
        a.valueText = "The whole document";
        a.apply(input);
        check("Notes", input.createAccessibilityNodeInfo().getContentDescription(), "an editor's name");
        AccessibilityNodeInfo field = input.edit.createAccessibilityNodeInfo();
        check(null, field.getHintText(), "an editor's hidden field has a name");
        if (Build.VERSION.SDK_INT >= 30) check(null, field.getStateDescription(), "an editor's hidden field has a state");
    }

    /** A finger on the padding finds the field, a mouse does not. */
    private static void exploresThePadding(HostActivity host) {
        InputBox input = input(host);
        new A11y(host.surface.mounter(), 1000).apply(input);
        input.setPadding(36, 36, 36, 36);
        input.measure(View.MeasureSpec.makeMeasureSpec(400, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(120, View.MeasureSpec.EXACTLY));
        input.layout(0, 0, 400, 120);
        check(true, input.edit.getLeft() > 5 && input.edit.getTop() > 5, "the box has a padding");
        hover(input, MotionEvent.ACTION_HOVER_ENTER, InputDevice.SOURCE_TOUCHSCREEN, MotionEvent.TOOL_TYPE_FINGER);
        check(true, input.edit.isHovered(), "a finger on the padding finds the field");
        hover(input, MotionEvent.ACTION_HOVER_EXIT, InputDevice.SOURCE_TOUCHSCREEN, MotionEvent.TOOL_TYPE_FINGER);
        check(false, input.edit.isHovered(), "the finger left the field");
        hover(input, MotionEvent.ACTION_HOVER_ENTER, InputDevice.SOURCE_MOUSE, MotionEvent.TOOL_TYPE_MOUSE);
        check(false, input.edit.isHovered(), "a mouse on the padding hovers the field");
        hover(input, MotionEvent.ACTION_HOVER_EXIT, InputDevice.SOURCE_MOUSE, MotionEvent.TOOL_TYPE_MOUSE);
    }

    private static void hover(InputBox input, int action, int source, int tool) {
        MotionEvent.PointerProperties pointer = new MotionEvent.PointerProperties();
        pointer.toolType = tool;
        MotionEvent.PointerCoords at = new MotionEvent.PointerCoords();
        at.x = at.y = 5;
        long now = SystemClock.uptimeMillis();
        MotionEvent e = MotionEvent.obtain(now, now, action, 1, new MotionEvent.PointerProperties[] {pointer},
                new MotionEvent.PointerCoords[] {at}, 0, 0, 1, 1, 0, 0, source, 0);
        input.dispatchGenericMotionEvent(e);
        e.recycle();
    }

    /** A service's click on a field with the app's own action focuses it too, as a tap does. */
    private static void activates(HostActivity host) {
        InputBox input = input(host);
        A11y a = new A11y(host.surface.mounter(), 1000);
        a.actionNames = new String[] {"activate"};
        a.actionLabels = new String[] {null};
        a.apply(input);
        host.root.requestFocus();
        check(false, input.edit.isFocused(), "the field has the focus already");
        input.edit.performAccessibilityAction(AccessibilityNodeInfo.ACTION_CLICK, null);
        check(true, input.edit.isFocused(), "a click focuses a field with an action");
    }

    private static InputBox input(HostActivity host) {
        InputBox input = new InputBox(host, host.surface.mounter(), 1000);
        host.root.addView(input, new FrameLayout.LayoutParams(-1, 200));
        return input;
    }

    private static void check(Object expected, Object got, String what) {
        if (!Objects.equals(expected, got)) throw new AssertionError(what + ": expected " + expected + ", got " + got);
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> {
            try { action.run(); }
            catch (Throwable error) { failure.set(error); }
        });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    /** The activity the inputs are shown in, over a surface. */
    public static final class HostActivity extends Activity {
        NshView surface;
        FrameLayout root;

        /** Shows the surface, whose mounter the inputs belong to. */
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
