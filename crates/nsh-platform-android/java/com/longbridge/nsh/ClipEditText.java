package com.longbridge.nsh;

import android.content.Context;
import android.os.Build;
import android.os.CancellationSignal;
import android.text.Editable;
import android.util.Log;
import android.view.DragEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.HandwritingGesture;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.view.inputmethod.PreviewableHandwritingGesture;
import android.widget.EditText;
import java.util.concurrent.Executor;
import java.util.function.IntConsumer;

/**
 * An {@link EditText} that outlives what it is given to paste or drop. TextView asks the provider of a clip item's URI
 * for its types and its text, and writes out the intent of another: both are the other app's, and what they throw
 * reaches TextView's caller, which would end the app (the errors as for an intent's extras, {@code
 * Notifications.stringExtra}). TextView inserts item by item, so what came before such an item stays.
 *
 * <p>It outlives a stylus gesture whose text Android cannot find, too ({@link GestureConnection}).
 */
class ClipEditText extends EditText {
    ClipEditText(Context context) {
        super(context);
    }

    @Override
    public boolean onTextContextMenuItem(int item) {
        try {
            return super.onTextContextMenuItem(item);
        } catch (RuntimeException | StackOverflowError | OutOfMemoryError e) {
            // The other items of the menu run no other app's code: what they throw is a bug to see.
            if (item != android.R.id.paste && item != android.R.id.pasteAsPlainText) throw e;
            Log.w("nsh", "cannot paste", e);
            return true;
        }
    }

    @Override
    public boolean onDragEvent(DragEvent event) {
        try {
            return super.onDragEvent(event);
        } catch (RuntimeException | StackOverflowError | OutOfMemoryError e) {
            if (event.getAction() != DragEvent.ACTION_DROP) throw e;
            Log.w("nsh", "cannot insert what was dropped", e);
            return false;
        }
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo info) {
        InputConnection connection = super.onCreateInputConnection(info);
        // Handwriting gestures came with Android 14.
        return connection == null || Build.VERSION.SDK_INT < 34 ? connection : new GestureConnection(connection);
    }

    /**
     * Fails a stylus gesture (circle to select, strike out to delete) that Android cannot match to text. Its {@code
     * Layout.getRangeForRect} reads past the end of a line's bounds where a right-to-left line ends in a
     * left-to-right word and a space, and what it throws in the input method's call would end the app. TextView looks
     * for the text before it changes any, so the gesture can still fail as one over no text does there.
     */
    private final class GestureConnection extends InputConnectionWrapper {
        GestureConnection(InputConnection target) {
            super(target, true);
        }

        @Override
        public void performHandwritingGesture(HandwritingGesture gesture, Executor executor, IntConsumer consumer) {
            try {
                super.performHandwritingGesture(gesture, executor, consumer);
            } catch (IndexOutOfBoundsException e) {
                if (!findingRange(e)) throw e;
                Log.w("nsh", "cannot find the text of a handwriting gesture", e);
                int result = fail(gesture);
                if (executor != null && consumer != null) executor.execute(() -> consumer.accept(result));
            }
        }

        @Override
        public boolean previewHandwritingGesture(PreviewableHandwritingGesture gesture, CancellationSignal signal) {
            try {
                return super.previewHandwritingGesture(gesture, signal);
            } catch (IndexOutOfBoundsException e) {
                if (!findingRange(e)) throw e;
                return false;
            }
        }

        /** As TextView's {@code handleGestureFailure}: the text the gesture stands for, if any, goes in instead. */
        private int fail(HandwritingGesture gesture) {
            String fallback = gesture.getFallbackText();
            if (fallback == null || fallback.isEmpty()) return HANDWRITING_GESTURE_RESULT_FAILED;
            Editable text = getText();
            text.replace(getSelectionStart(), getSelectionEnd(), fallback);
            return HANDWRITING_GESTURE_RESULT_FALLBACK;
        }

        /** Whether Android threw {@code e} looking for a gesture's text, not the app's reaction to an edit. */
        private boolean findingRange(IndexOutOfBoundsException e) {
            for (StackTraceElement frame : e.getStackTrace()) {
                if (frame.getClassName().equals("android.text.Layout")
                        && frame.getMethodName().equals("getRangeForRect")) {
                    return true;
                }
            }
            return false;
        }
    }
}
