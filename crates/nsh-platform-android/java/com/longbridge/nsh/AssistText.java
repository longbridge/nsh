package com.longbridge.nsh;

/**
 * What of an assistant invocation's screen text and URL reaches the app
 * ({@link AssistantSession}, {@code Application.on("assist")}).
 *
 * <p>Plain JDK, no Android APIs, so its test runs without a device
 * ({@code tests/java/com/longbridge/nsh/AssistTextTest.java}).
 */
final class AssistText {
    /** The longest screen text taken, in UTF-16 units: a longer one is cut. */
    static final int MAX_TEXT = 100_000;

    /** The longest URL taken, in UTF-16 units. */
    static final int MAX_URL = 8_192;

    private AssistText() {}

    /**
     * The screen's text, or {@code null} when it has none: the leading and
     * trailing whitespace dropped, at most {@link #MAX_TEXT} UTF-16 units.
     */
    static String text(String text) {
        if (text == null) return null;
        String clean = text.trim();
        if (clean.isEmpty()) return null;
        return cut(clean, MAX_TEXT);
    }

    /**
     * The screen's URL, or {@code null} when it has none: the leading and
     * trailing whitespace dropped, at most {@link #MAX_URL} UTF-16 units.
     */
    static String url(String url) {
        if (url == null) return null;
        String clean = url.trim();
        if (clean.isEmpty()) return null;
        return cut(clean, MAX_URL);
    }

    /** {@code s} cut to at most {@code max} UTF-16 units, never between the halves of a surrogate pair. */
    private static String cut(String s, int max) {
        if (s.length() <= max) return s;
        int end = max;
        if (end > 0 && Character.isHighSurrogate(s.charAt(end - 1))) end--;
        return s.substring(0, end);
    }
}
