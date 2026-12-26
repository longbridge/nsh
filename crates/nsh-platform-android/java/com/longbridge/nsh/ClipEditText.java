package com.longbridge.nsh;

import android.content.Context;
import android.util.Log;
import android.view.DragEvent;
import android.widget.EditText;

/**
 * An {@link EditText} that outlives what it is given to paste or drop. TextView asks the provider of a clip item's URI
 * for its types and its text, and writes out the intent of another: both are the other app's, and what they throw
 * reaches TextView's caller, which would end the app (the errors as for an intent's extras, {@code
 * Notifications.stringExtra}). TextView inserts item by item, so what came before such an item stays.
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
}
