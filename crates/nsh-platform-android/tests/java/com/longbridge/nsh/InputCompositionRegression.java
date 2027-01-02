package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.RectF;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.text.GraphemeClusterSegmentFinder;
import android.text.InputType;
import android.text.Layout;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.DeleteGesture;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.HandwritingGesture;
import android.view.inputmethod.InputConnection;
import android.widget.FrameLayout;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Native instrumentation: an input whose look changes while an input method composes in it (a field that turns red as
 * its text changes) keeps the composition, and still takes the changes its keyboard depends on. An editor's hidden
 * input takes the text before the caret after each step of a held Delete without a restart of its keyboard, and a field
 * the app empties as a message is sent does without one too. A multiline input that submits takes the line breaks a
 * keyboard commits, and submits on the keyboard's action key. A stylus gesture whose text Android cannot find fails
 * rather than ending the app. A view that listens with `onTextInput` hears what a keyboard changes in the text it has
 * typed.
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
                for (float lineHeight : new float[] {0, 28}) empties(host, lineHeight);
                breaksLines(host);
                typesIntoView(host);
            });
            String gestures = "";
            if (Build.VERSION.SDK_INT >= 34) {
                AtomicReference<Boolean> broken = new AtomicReference<>();
                onMain(() -> broken.set(failsGestures(host)));
                gestures = broken.get() ? " (handwriting gestures)" : " (this Android finds the text of every gesture)";
            }
            result.putString("stream", "InputCompositionRegression: PASS" + gestures + "\n");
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
     * The focused field the app empties keeps its `Editable`, and with it the keyboard's connection, which goes on
     * typing. Nothing of the text that went comes back: not by undo or redo, nor as the style of what is typed next.
     */
    private static void empties(HostActivity host, float lineHeightDp) {
        InputBox field = input(host);
        configure(field, 0xff000000, false, true, true, 2, lineHeightDp);
        check(field.edit.requestFocus(), "the field takes no focus");
        InputConnection method = field.edit.onCreateInputConnection(new EditorInfo());
        android.text.Editable held = field.edit.getText();
        int undo = android.R.id.undo, redo = android.R.id.redo;

        // A styled text pasted in, the caret inside what follows it.
        android.text.SpannableString bold = new android.text.SpannableString("one");
        bold.setSpan(new android.text.style.StyleSpan(android.graphics.Typeface.BOLD), 0, 3, android.text.Spanned.SPAN_INCLUSIVE_INCLUSIVE);
        held.append(bold);
        method.commitText(" two", 1);
        method.setSelection(5, 5);
        android.view.autofill.AutofillId autofill = field.edit.getAutofillId();
        field.setValue("", field.count);
        check(field.edit.getText() == held, "emptying the field restarts its keyboard");
        check(field.edit.getAutofillId().equals(autofill), "emptying the field changes its autofill id");
        check(field.edit.getAutofillType() == View.AUTOFILL_TYPE_TEXT, "the field takes no autofill");
        check(held.length() == 0 && field.edit.getSelectionStart() == 0 && field.edit.getSelectionEnd() == 0,
                "the emptied field holds \"" + held + "\"");
        field.edit.onTextContextMenuItem(undo);
        field.edit.onTextContextMenuItem(redo);
        check(held.length() == 0, "undo brought back \"" + held + "\"");

        method.commitText("new", 1);
        check(held.toString().equals("new"), "after it was emptied the field takes \"" + held + "\"");
        check(held.getSpans(0, 3, android.text.style.StyleSpan.class).length == 0, "the new text is bold");
        InputBox fresh = input(host);
        check(!fresh.edit.getAutofillId().equals(autofill), "two fields share an autofill id");
        configure(fresh, 0xff000000, false, true, true, 2, lineHeightDp);
        fresh.edit.onCreateInputConnection(new EditorInfo()).commitText("new", 1);
        check(lineHeights(held) == lineHeights(fresh.edit.getText()), "the new text has " + lineHeights(held) + " line heights");
        for (int i = 0; i < 3; i++) field.edit.onTextContextMenuItem(undo);
        check(held.length() == 0, "undoing the new text left \"" + held + "\"");
        for (int i = 0; i < 3; i++) field.edit.onTextContextMenuItem(redo);
        check(held.toString().equals("new"), "redoing the new text left \"" + held + "\"");
        // Deleted by the user and typed anew, every step is undone, up to the text the app emptied.
        method.deleteSurroundingText(3, 0);
        method.commitText("last", 1);
        field.edit.onTextContextMenuItem(undo);
        field.edit.onTextContextMenuItem(undo);
        check(held.toString().equals("new"), "undoing a deletion left \"" + held + "\"");
        for (int i = 0; i < 3; i++) field.edit.onTextContextMenuItem(undo);
        check(held.length() == 0, "undoing everything left \"" + held + "\"");

        // Another value takes a new `Editable`, with an undo history of its own.
        field.setValue("else", field.count);
        check(field.edit.getText() != held, "another value kept the undo history");
        field.edit.onTextContextMenuItem(undo);
        check(field.edit.getText().toString().equals("else"), "an undo changed the app's text to " + field.edit.getText());
    }

    private static int lineHeights(android.text.Editable text) {
        return text.getSpans(0, text.length(), android.text.style.LineHeightSpan.class).length;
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

    /**
     * Android's {@code Layout.getRangeForRect} throws for an area by the space that ends a right-to-left line after a
     * left-to-right word. A gesture there fails as one over no text does: the text stays, or takes the gesture's
     * fallback; one beside it still deletes. False on an Android that has no such area.
     */
    private static boolean failsGestures(HostActivity host) {
        String arabic = "\u0645\u0631\u062d\u0628\u0627 \u0643\u064a\u0641 \u062d\u0627\u0644\u0643 ";
        String text = arabic + "please summarise the news of today and list what moved the most ".repeat(4) + arabic;
        InputBox input = laidOut(host, text);
        Layout layout = input.edit.getLayout();
        GraphemeClusterSegmentFinder characters = new GraphemeClusterSegmentFinder(text, input.edit.getPaint());
        RectF broken = null, sound = null;
        for (int line = 0; line < layout.getLineCount() && (broken == null || sound == null); line++) {
            float middle = (layout.getLineTop(line) + layout.getLineBottom(line)) / 2f;
            for (float x = -20; x < layout.getWidth() + 20; x += 2) {
                RectF area = new RectF(x, middle - 1, x + 8, middle + 1);
                try {
                    int[] range = layout.getRangeForRect(area, characters, Layout.INCLUSION_STRATEGY_CONTAINS_CENTER);
                    if (range != null && sound == null) sound = area;
                } catch (IndexOutOfBoundsException e) {
                    broken = area;
                }
            }
        }
        check(sound != null, "no area of the input holds a character");
        if (broken == null) return false;

        InputConnection method = input.edit.onCreateInputConnection(new EditorInfo());
        check(!method.previewHandwritingGesture(delete(input, broken, null), null), "a gesture over no text has a preview");
        check(perform(method, delete(input, broken, null)) == InputConnection.HANDWRITING_GESTURE_RESULT_FAILED,
                "a gesture over no text did not fail");
        check(input.edit.getText().toString().equals(text), "a failed gesture changed the text to " + input.edit.getText());
        check(perform(method, delete(input, sound, null)) == InputConnection.HANDWRITING_GESTURE_RESULT_SUCCESS,
                "a gesture over text failed");
        check(input.edit.length() < text.length(), "a delete gesture deleted nothing");

        InputBox other = laidOut(host, text);
        method = other.edit.onCreateInputConnection(new EditorInfo());
        check(perform(method, delete(other, broken, "x")) == InputConnection.HANDWRITING_GESTURE_RESULT_FALLBACK,
                "a gesture over no text did not fall back");
        check(other.edit.getText().toString().equals("x" + text), "after a fallback the input holds " + other.edit.getText());
        return true;
    }

    /** Texts in brackets, compositions in parentheses, `<` for Backspace and `~` for Return, as the app hears them. */
    private static void typesIntoView(HostActivity host) {
        StringBuilder heard = new StringBuilder();
        Box view = new Box(host, host.surface.mounter(), 1001) {
            @Override boolean wantsTextInput() {
                return true;
            }

            @Override void commitCustomText(String text) {
                heard.append('[').append(text).append(']');
                super.commitCustomText(text);
            }

            @Override void sendCustomComposition(boolean composing, String text) {
                heard.append('(').append(text).append(')');
            }

            @Override public boolean onKeyDown(int code, KeyEvent event) {
                heard.append(code == KeyEvent.KEYCODE_DEL ? "<" : code == KeyEvent.KEYCODE_ENTER ? "~" : "?");
                return true;
            }
        };
        view.setFocusable(true);
        view.setFocusableInTouchMode(true);
        ((ViewGroup) host.surface.getChildAt(0)).addView(view);
        view.layout(0, 0, 100, 100);
        check(view.requestFocus(), "the view takes no focus");
        EditorInfo info = new EditorInfo();
        InputConnection method = view.onCreateInputConnection(info);
        int caret = method.getTextBeforeCursor(9, 0).length();
        // The system asks for connections it does not use.
        InputConnection unused = view.onCreateInputConnection(new EditorInfo());

        // A keyboard that corrects a word, one that makes a full stop of two spaces.
        for (String letter : new String[] {"t", "e", "h"}) method.commitText(letter, 1);
        method.beginBatchEdit();
        method.deleteSurroundingText(3, 0);
        method.commitText("the ", 1);
        method.endBatchEdit();
        method.deleteSurroundingText(1, 0);
        method.commitText(". ", 1);
        hears(heard, "[t][e][h]<<[he ]<[. ]");
        check(info.initialSelStart == caret, "the keyboard counts from " + info.initialSelStart + ", its caret is at " + caret);
        if (Build.VERSION.SDK_INT >= 34) {
            method.replaceText(3, 4, "\u1ebf", 1, null);
            hears(heard, "<<<[\u1ebf. ]");
        }

        // The app's caret moves: the keyboard finds nothing to change, and its Backspace is still heard.
        long now = SystemClock.uptimeMillis();
        MotionEvent finger = MotionEvent.obtain(now, now, MotionEvent.ACTION_DOWN, 50, 50, 0);
        host.surface.dispatchTouchEvent(finger);
        finger.setAction(MotionEvent.ACTION_CANCEL);
        host.surface.dispatchTouchEvent(finger);
        finger.recycle();
        check(method.getTextBeforeCursor(9, 0).toString().equals("\n"), "after a touch the keyboard finds " + method.getTextBeforeCursor(9, 0));
        for (int i = 0; i < 2; i++) method.deleteSurroundingText(1, 0);
        hears(heard, "<<");

        // A family is one character to the user.
        String family = "\ud83d\udc68\u200d\ud83d\udc69\u200d\ud83d\udc67";
        method.commitText(family, 1);
        method.deleteSurroundingText(family.length(), 0);
        hears(heard, "[" + family + "]<");

        // Keys the app hears change the text too.
        method.commitText("ab", 1);
        KeyEvent delete = new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL);
        host.getWindow().getDecorView().dispatchKeyEvent(delete);
        method.commitText("c", 1);
        check(method.getTextBeforeCursor(9, 0).toString().equals("\nac"), "after a key the keyboard finds " + method.getTextBeforeCursor(9, 0));
        hears(heard, "[ab]<[c]");

        // Composed text that is chosen, ended and cancelled, and a line break that is the Return key.
        method.setComposingText("ni", 1);
        method.commitText("\u4f60", 1);
        method.setComposingText("hao", 1);
        method.beginBatchEdit();
        method.finishComposingText();
        method.commitText("\n", 1);
        method.endBatchEdit();
        method.setComposingText("ni", 1);
        unused.closeConnection();
        view.cancelCustomComposition();
        method.finishComposingText();
        hears(heard, "(ni)[\u4f60]()(hao)[hao]()~(ni)()");

        // A finger slides from Backspace: the keyboard selects what it deletes when the finger lifts, from either end.
        method.commitText("one two", 1);
        method.setSelection(caret + 6, caret + 7);
        method.setSelection(caret + 4, caret + 7);
        method.commitText("", 1);
        method.setSelection(caret + 4, caret + 2);
        method.commitText("", 1);
        hears(heard, "[one two]<<<<<");
        // It moves the caret: typing goes on at the end.
        method.setSelection(caret, caret);
        method.commitText("c", 1);
        hears(heard, "[c]");

        // However much it has typed, the keyboard finds the last of it, and the app hears each edit.
        String much = new String(new char[2500]).replace("\0", "\ud83d\ude00") + "m";
        method.commitText(much, 1);
        method.commitText("ab", 1);
        method.deleteSurroundingText(1, 0);
        String found = method.getTextBeforeCursor(9999, 0).toString();
        check(found.endsWith("ma") && found.length() < 2100, "the keyboard finds " + found.length() + " characters");
        check(Character.isHighSurrogate(found.charAt(caret)), "the keyboard finds half an emoji");
        hears(heard, "[" + much + "][ab]<");

        // The keyboard leaves in the middle of a word.
        method.setComposingText("ni", 1);
        method.closeConnection();
        view.cancelCustomComposition();
        hears(heard, "(ni)()");
    }

    private static void hears(StringBuilder heard, String expected) {
        check(heard.toString().equals(expected), "the view hears " + heard + ", not " + expected);
        heard.setLength(0);
    }

    /** A multiline input 700 px wide that holds {@code text}, its caret at the start. */
    private static InputBox laidOut(HostActivity host, String text) {
        InputBox input = input(host);
        configure(input, 0xff000000, false, true, true);
        input.setValue(text, 0);
        input.measure(View.MeasureSpec.makeMeasureSpec(700, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1200, View.MeasureSpec.EXACTLY));
        input.layout(0, 0, 700, 1200);
        input.edit.setSelection(0);
        return input;
    }

    /** A strike-out over {@code area} of {@code input}'s text layout. */
    private static DeleteGesture delete(InputBox input, RectF area, String fallback) {
        int[] at = new int[2];
        input.edit.getLocationOnScreen(at);
        RectF onScreen = new RectF(area);
        onScreen.offset(at[0] + input.edit.getTotalPaddingLeft() - input.edit.getScrollX(),
                at[1] + input.edit.getTotalPaddingTop() - input.edit.getScrollY());
        return new DeleteGesture.Builder().setGranularity(HandwritingGesture.GRANULARITY_CHARACTER)
                .setDeletionArea(onScreen).setFallbackText(fallback).build();
    }

    private static int perform(InputConnection method, HandwritingGesture gesture) {
        int[] result = {-1};
        method.performHandwritingGesture(gesture, Runnable::run, code -> result[0] = code);
        return result[0];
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
