package com.longbridge.nsh;

/**
 * Policy for Android input type spelling and auto-correction flags, kept free of Android types so the matrix is
 * testable on a plain JDK. `TYPE_TEXT_FLAG_NO_SUGGESTIONS` overrides `TYPE_TEXT_FLAG_AUTO_CORRECT` on Android, so
 * spelling off disables keyboard suggestions (and with them auto-correction); spelling on with `autoCorrect` off
 * leaves both flags clear, so the keyboard's suggestions stay.
 */
final class InputSpelling {
    /** The text class flags a field needs, mapped to Android constants by `InputBox`. */
    enum Flags {
        NONE,
        AUTO_CORRECT,
        NO_SUGGESTIONS,
    }

    private InputSpelling() {}

    /** The flags for a password (masked or visible), for `autoCorrect`, and for the resolved spelling state. */
    static Flags flags(boolean password, boolean autoCorrect, boolean spellCheck) {
        if (password || !spellCheck) return Flags.NO_SUGGESTIONS;
        return autoCorrect ? Flags.AUTO_CORRECT : Flags.NONE;
    }
}
