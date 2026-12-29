package com.longbridge.nsh;

/**
 * Which intents of the app's activity open a link ({@link NshView#handleUrlSchemeIntent}). Plain JDK, no Android APIs,
 * so its test runs without a device ({@code tests/java/com/longbridge/nsh/LinkIntentsTest.java}).
 */
final class LinkIntents {
    /** {@code Intent.ACTION_VIEW}. */
    static final String ACTION_VIEW = "android.intent.action.VIEW";
    /** What ChromeOS sends an Android app for a link opened in its browser, in place of {@code ACTION_VIEW}. */
    static final String ACTION_ARC_VIEW = "org.chromium.arc.intent.action.VIEW";

    private LinkIntents() {}

    /** Whether an intent with {@code action} and {@code flags} opens the link in its data. */
    static boolean opens(String action, int flags) {
        if ((flags & ForeignIntents.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) return false;
        return ACTION_VIEW.equals(action) || ACTION_ARC_VIEW.equals(action);
    }
}
