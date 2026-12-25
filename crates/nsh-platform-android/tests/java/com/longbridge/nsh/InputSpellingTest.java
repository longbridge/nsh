package com.longbridge.nsh;

/**
 * Coverage for the Android input type spelling/auto-correction flag matrix ({@link InputSpelling#flags}). Plain JDK,
 * no Android APIs:
 *
 * <pre>
 * javac -d target/java-tests crates/nsh-platform-android/java/com/longbridge/nsh/InputSpelling.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/InputSpellingTest.java
 * java -cp target/java-tests com.longbridge.nsh.InputSpellingTest
 * </pre>
 */
public final class InputSpellingTest {
    public static void main(String[] args) {
        check("spelling and autoCorrect on", InputSpelling.flags(false, true, true) == InputSpelling.Flags.AUTO_CORRECT);
        check("spelling on, autoCorrect off leaves both flags clear",
                InputSpelling.flags(false, false, true) == InputSpelling.Flags.NONE);
        check("spelling off disables suggestions",
                InputSpelling.flags(false, true, false) == InputSpelling.Flags.NO_SUGGESTIONS);
        check("spelling off and autoCorrect off disables suggestions",
                InputSpelling.flags(false, false, false) == InputSpelling.Flags.NO_SUGGESTIONS);
        check("a masked password never checks spelling or corrects",
                InputSpelling.flags(true, true, true) == InputSpelling.Flags.NO_SUGGESTIONS);
        check("a visible password never checks spelling or corrects",
                InputSpelling.flags(true, false, true) == InputSpelling.Flags.NO_SUGGESTIONS);
        System.out.println("InputSpellingTest: ok");
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
