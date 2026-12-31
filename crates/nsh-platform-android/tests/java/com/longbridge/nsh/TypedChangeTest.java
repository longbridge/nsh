package com.longbridge.nsh;

/**
 * Coverage for what a view hears of a keyboard's edits ({@link TypedChange}). Plain JDK, no Android APIs:
 *
 * <pre>
 * javac -encoding UTF-8 -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/TypedChange.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/TypedChangeTest.java
 * java -cp target/java-tests com.longbridge.nsh.TypedChangeTest
 * </pre>
 */
public final class TypedChangeTest {
    public static void main(String[] args) {
        check("a letter", "ab", "abc", 0, "c");
        check("nothing", "ab", "ab", 0, "");
        check("a Backspace", "ab", "a", 1, "");
        check("a deleted word", "one two", "one ", 3, "");
        check("two spaces to a full stop", "ab ", "ab. ", 1, ". ");
        check("a corrected word", "teh", "the ", 2, "he ");
        check("an accent", "tiêng", "tiếng", 3, "ếng");
        check("another emoji", "a\uD83D\uDE00", "a\uD83D\uDE01", 1, "\uD83D\uDE01");
        check("an emoji sent in halves", "\uD83D", "\uD83D\uDE00", 1, "\uD83D\uDE00");
        // A letter and its accent, two code points: the user deletes one character, a keyboard changes both.
        check("a deleted accented letter", "xe\u0301", "x", 1, "");
        check("a changed accented letter", "xe\u0301", "xa", 2, "a");
        System.out.println("TypedChangeTest: ok");
    }

    private static void check(String what, String heard, String text, int deletes, String added) {
        TypedChange change = new TypedChange(heard, text);
        if (change.deletes != deletes || !change.added.equals(added)) {
            throw new AssertionError(what + ": " + change.deletes + " Backspaces, then \"" + change.added + "\"");
        }
    }
}
