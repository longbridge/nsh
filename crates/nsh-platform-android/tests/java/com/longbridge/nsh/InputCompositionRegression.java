package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.widget.FrameLayout;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Native instrumentation: an input whose look changes while an input method composes in it (a field that turns red as
 * its text changes) keeps the composition, and still takes the changes its keyboard depends on. An editor's hidden
 * input takes the text before the caret after each step of a held Delete without a restart of its keyboard. A multiline
 * input that submits takes the line breaks a keyboard commits, and submits on the keyboard's action key.
 */
public final class InputCompositionRegression extends Instrumentation {
    /** Starts the native regression on the instrumentation thread. */
    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    /** Composes through the field's own input connection, as an input method does. */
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
                for (boolean multiline : new boolean[] {false, true}) composes(host, multiline);
                changesType(host);
                refills(host);
                breaksLines(host);
            });
            result.putString("stream", "InputCompositionRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "InputCompositionRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (activity != null) {
                HostActivity host = activity;
                onMain(host::finish);
            }
        }
        finish(status, result);
    }

    private static void composes(HostActivity host, boolean multiline) {
        InputBox input = input(host);
        configure(input, 0xff000000, false, multiline, true, multiline ? 2 : 1, multiline ? 24 : 0);
        InputConnection method = input.edit.onCreateInputConnection(new EditorInfo());
        method.setComposingText("ni", 1);
        configure(input, 0xffff0000, false, multiline, true, multiline ? 2 : 1, multiline ? 28 : 0);
        String was = multiline ? "a multiline input" : "an input";
        check(BaseInputConnection.getComposingSpanStart(input.edit.getText()) == 0, was + " lost its composition");
        method.setComposingText("nih", 1);
        method.commitText("\u4f60", 1);
        check(input.edit.getText().toString().equals("\u4f60"), was + " holds " + input.edit.getText());
        check(input.edit.getCurrentTextColor() == 0xffff0000, was + " kept its color");
    }

    /** What the keyboard depends on still changes, and stays through later updates. */
    private static void changesType(HostActivity host) {
        InputBox input = input(host);
        configure(input, 0xff000000, false, false, true);
        input.setValue("secret", 0);
        configure(input, 0xff000000, true, false, true);
        for (int color : new int[] {0xff000000, 0xffff0000}) {
            configure(input, color, true, false, true);
            check((input.edit.getInputType() & InputType.TYPE_MASK_VARIATION) == InputType.TYPE_TEXT_VARIATION_PASSWORD
                    && input.edit.getTransformationMethod() instanceof android.text.method.PasswordTransformationMethod, "a secure input shows its text");
        }
        for (int color : new int[] {0xff000000, 0xffff0000}) {
            configure(input, color, false, false, false);
            check(input.edit.getKeyListener() == null, "a read-only input edits");
        }
        for (int color : new int[] {0xff000000, 0xffff0000}) {
            configure(input, color, false, true, true);
            check(input.edit.getKeyListener() != null && !input.edit.isSingleLine(), "a multiline input stayed read-only");
        }
    }

    /**
     * `setText` makes a new `Editable` and restarts the keyboard's input, which ends a held Delete: an editor's
     * hidden input keeps its own as the text before its caret comes back, and any other value replaces it.
     */
    private static void refills(HostActivity host) {
        InputBox sink = input(host);
        configure(sink, 0, false, true, true);
        sink.edit.setCursorVisible(false);
        sink.setValue("ab", 0);
        InputConnection method = sink.edit.onCreateInputConnection(new EditorInfo());
        android.text.Editable held = sink.edit.getText();
        method.deleteSurroundingText(1, 0);
        method.deleteSurroundingText(1, 0);
        sink.setValue("one two", 2);
        check(sink.edit.getText() == held, "refilling an editor's emptied input restarts its keyboard");
        check(held.toString().equals("one two") && sink.edit.getSelectionStart() == 7 && sink.edit.getSelectionEnd() == 7,
                "a refilled input holds " + held + " with its caret at " + sink.edit.getSelectionStart());
        sink.edit.onTextContextMenuItem(android.R.id.undo);
        check(held.toString().equals("one two"), "an undo changed a refilled input to " + held);
        method.deleteSurroundingText(1, 0);
        check(held.toString().equals("one tw"), "a Delete after a refill leaves " + held);
        // A keyboard that sends the Delete as a key: the editor takes it, and the input still holds the text deleted.
        method.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL));
        method.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL));
        // The line's start, a line longer than what the input holds, its last character gone, and the line before it.
        for (String next : new String[] {"one t", " one ", "", "before"}) {
            sink.setValue(next, 3);
            check(sink.edit.getText() == held, "a Delete key's text restarts the keyboard at \"" + next + "\"");
            check(held.toString().equals(next) && sink.edit.getSelectionStart() == next.length()
                    && sink.edit.getSelectionEnd() == next.length(), "after a Delete key the input holds \"" + held + "\"");
        }
        method.commitText("!", 1);
        sink.setValue("else", 4);
        check(sink.edit.getText() != held && sink.edit.getText().toString().equals("else"), "another value holds " + sink.edit.getText());

        InputBox field = input(host);
        configure(field, 0xff000000, false, true, true);
        android.text.Editable was = field.edit.getText();
        field.setValue("one", 0);
        check(field.edit.getText() != was && field.edit.getText().toString().equals("one"), "an input with a caret kept its undo history");
    }

    /**
     * A keyboard sends the action key as an editor action, and commits a line break for a return with Shift: the
     * first submits (here it also unfocuses, `"blurAndSubmit"`), the second is text.
     */
    private static void breaksLines(HostActivity host) {
        InputBox input = input(host);
        configure(input, 0xff000000, false, true, true, 1, 0);
        input.edit.requestFocus();
        EditorInfo info = new EditorInfo();
        InputConnection method = input.edit.onCreateInputConnection(info);
        check((info.imeOptions & EditorInfo.IME_FLAG_NO_ENTER_ACTION) == 0, "an input that submits shows no action key");
        method.setComposingText("one", 1);
        method.finishComposingText();
        method.commitText("\n", 1);
        method.commitText("two", 1);
        check(input.edit.getText().toString().equals("one\ntwo"), "after a line break the input holds " + input.edit.getText());
        check(input.edit.isFocused(), "a line break submitted the input");
        method.performEditorAction(EditorInfo.IME_ACTION_SEND);
        check(!input.edit.isFocused(), "the action key did not submit the input");
        check(input.edit.getText().toString().equals("one\ntwo"), "after the action key the input holds " + input.edit.getText());
    }

    private static InputBox input(HostActivity host) {
        InputBox input = new InputBox(host, host.surface.mounter(), 1000);
        host.root.addView(input, new FrameLayout.LayoutParams(-1, 200));
        return input;
    }

    private static void configure(InputBox input, int color, boolean secure, boolean multiline, boolean editable) {
        configure(input, color, secure, multiline, editable, multiline ? 2 : 1, 0);
    }

    private static void configure(InputBox input, int color, boolean secure, boolean multiline, boolean editable, int submit,
                                  float lineHeightDp) {
        input.configure(16, 400, false, color, null, 0, 0, "", false, 0, secure, 0, 0, 0, true, true, multiline, -1,
                editable, false, false, false, 0, false, 0, submit, false, null, null, lineHeightDp);
    }

    private static void check(boolean holds, String message) {
        if (!holds) throw new AssertionError(message);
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
