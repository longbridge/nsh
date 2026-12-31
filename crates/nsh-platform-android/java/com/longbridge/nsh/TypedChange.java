package com.longbridge.nsh;

import java.text.BreakIterator;

/**
 * What a keyboard's edit is to a view that hears keys and text (`onTextInput`), kept free of Android types for the
 * plain-JDK test: Backspace for what is gone from the text it has typed, then what is new.
 */
final class TypedChange {
    /** How often Backspace is pressed. */
    final int deletes;
    /** The text typed then. */
    final String added;

    /** From {@code heard}, the text as the app knows it, to {@code text}. */
    TypedChange(String heard, String text) {
        int same = 0;
        while (same < heard.length() && same < text.length() && heard.codePointAt(same) == text.codePointAt(same)) {
            same += Character.charCount(heard.codePointAt(same));
        }
        String gone = heard.substring(same);
        added = text.substring(same);
        // Letters the keyboard changes count by code points, as in `Terminal`. What is only deleted, the user deletes,
        // to whom a flag or an accented letter is one character.
        deletes = added.isEmpty() ? characters(gone) : gone.codePointCount(0, gone.length());
    }

    private static int characters(String text) {
        BreakIterator each = BreakIterator.getCharacterInstance();
        each.setText(text);
        int count = 0;
        while (each.next() != BreakIterator.DONE) count++;
        return count;
    }
}
