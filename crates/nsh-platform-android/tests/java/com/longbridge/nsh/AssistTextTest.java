package com.longbridge.nsh;

/**
 * Coverage for what of an assistant invocation's screen text and URL reaches
 * the app. Plain JDK, no Android APIs, so it runs on a developer machine or
 * in CI without a device:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/AssistText.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/AssistTextTest.java
 * java -cp target/java-tests com.longbridge.nsh.AssistTextTest
 * </pre>
 */
public final class AssistTextTest {
    public static void main(String[] args) {
        check("text keeps its content, trimmed", "Hello\nworld".equals(AssistText.text("  Hello\nworld \n")));
        check("no text is no invocation text", AssistText.text(null) == null);
        check("blank text is no invocation text", AssistText.text(" \n\t ") == null);
        check("empty text is no invocation text", AssistText.text("") == null);

        StringBuilder longText = new StringBuilder();
        for (int i = 0; i < AssistText.MAX_TEXT + 100; i++) longText.append('a');
        check("long text is cut", AssistText.text(longText.toString()).length() == AssistText.MAX_TEXT);

        // A cut never leaves half a surrogate pair: it shortens by one instead.
        String pairs = repeat('a', AssistText.MAX_TEXT - 1) + "\uD83D\uDE00" + "b";
        String cut = AssistText.text(pairs);
        check("cut text ends on a character", cut.length() == AssistText.MAX_TEXT - 1);
        check("cut text has no lone surrogate", !Character.isHighSurrogate(cut.charAt(cut.length() - 1)));

        check("a URL is trimmed", "https://example.com".equals(AssistText.url(" https://example.com ")));
        check("no URL is none", AssistText.url(null) == null);
        check("blank URL is none", AssistText.url("  ") == null);
        check("a long URL is cut", AssistText.url(repeat('u', AssistText.MAX_URL + 5)).length()
                == AssistText.MAX_URL);

        System.out.println("AssistTextTest: invocation text and URL bounds passed");
    }

    private static String repeat(char c, int count) {
        StringBuilder s = new StringBuilder(count);
        for (int i = 0; i < count; i++) s.append(c);
        return s.toString();
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
