package com.longbridge.nsh;

/**
 * Coverage for the Android input type spelling/auto-correction flag matrix ({@link InputSpelling#forText},
 * {@link InputSpelling#forPassword}). Plain JDK, no Android APIs:
 *
 * <pre>
 * javac -d target/java-tests crates/nsh-platform-android/java/com/longbridge/nsh/InputSpelling.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/InputSpellingTest.java
 * java -cp target/java-tests com.longbridge.nsh.InputSpellingTest
 * </pre>
 */
public final class InputSpellingTest {
    public static void main(String[] args) {
        check("spelling and autoCorrect on", InputSpelling.forText(true, true) == InputSpelling.Flags.AUTO_CORRECT);
        check("spelling on, autoCorrect off leaves both flags clear",
                InputSpelling.forText(false, true) == InputSpelling.Flags.NONE);
        check("spelling off disables suggestions",
                InputSpelling.forText(true, false) == InputSpelling.Flags.NO_SUGGESTIONS);
        check("spelling off and autoCorrect off disables suggestions",
                InputSpelling.forText(false, false) == InputSpelling.Flags.NO_SUGGESTIONS);
        check("a password never checks spelling or corrects",
                InputSpelling.forPassword() == InputSpelling.Flags.NO_SUGGESTIONS);
        System.out.println("InputSpellingTest: ok");
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
