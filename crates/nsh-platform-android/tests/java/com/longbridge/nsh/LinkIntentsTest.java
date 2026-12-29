package com.longbridge.nsh;

/**
 * Coverage for which intents open a link. Plain JDK, no Android APIs, so it runs on a developer machine or in CI
 * without a device:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/{ForeignIntents,LinkIntents}.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/LinkIntentsTest.java
 * java -cp target/java-tests com.longbridge.nsh.LinkIntentsTest
 * </pre>
 */
public final class LinkIntentsTest {
    /** {@code Intent.FLAG_ACTIVITY_NEW_TASK}. */
    private static final int NEW_TASK = 0x10000000;

    public static void main(String[] args) {
        check("a link opens", LinkIntents.opens(LinkIntents.ACTION_VIEW, NEW_TASK));
        check("a link of ChromeOS's browser opens", LinkIntents.opens(LinkIntents.ACTION_ARC_VIEW, NEW_TASK));
        check("the link a task started with does not open again from Recents",
                !LinkIntents.opens(LinkIntents.ACTION_VIEW,
                        NEW_TASK | ForeignIntents.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY));
        check("a launch opens none", !LinkIntents.opens(ForeignIntents.ACTION_MAIN, 0));
        check("an intent without an action opens none", !LinkIntents.opens(null, 0));
        System.out.println("LinkIntentsTest: ok");
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
