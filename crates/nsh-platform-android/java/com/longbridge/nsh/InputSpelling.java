package com.longbridge.nsh;

/**
 * Policy for Android input type spelling and auto-correction flags, kept free of Android types so the matrix is
 * testable on a plain JDK. `TYPE_TEXT_FLAG_NO_SUGGESTIONS` overrides `TYPE_TEXT_FLAG_AUTO_CORRECT` on Android, so
 * spelling off asks keyboards to drop suggestions (and normally auto-correction with them); spelling on with
 * `autoCorrect` off leaves both flags clear, so suggestions stay but keyboards that honor the flags skip
 * auto-correction. Some keyboards may still correct multiline fields with neither flag set.
 */
final class InputSpelling {
    /** The text class flags a field needs, mapped to Android constants by `InputBox`. */
    enum Flags {
        NONE,
        AUTO_CORRECT,
        NO_SUGGESTIONS,
    }

    private InputSpelling() {}

    /** The flags for a text field from `autoCorrect` and the resolved spelling state. */
    static Flags forText(boolean autoCorrect, boolean spellCheck) {
        if (!spellCheck) return Flags.NO_SUGGESTIONS;
        return autoCorrect ? Flags.AUTO_CORRECT : Flags.NONE;
    }

    /** The flags for a masked or visible password: no suggestions or corrections. */
    static Flags forPassword() {
        return Flags.NO_SUGGESTIONS;
    }
}
