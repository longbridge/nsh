package com.longbridge.nsh;

/**
 * Coverage for when a repeated schedule shows next ({@link ScheduleMath}). Plain JDK, no Android APIs, so it runs on
 * a developer machine or in CI without a device:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/ScheduleMath.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/ScheduleMathTest.java
 * java -cp target/java-tests com.longbridge.nsh.ScheduleMathTest
 * </pre>
 */
public final class ScheduleMathTest {
    private static final long MINUTE = 60L * 1000;
    private static final long HOUR = 60 * MINUTE;
    private static final long DAY = 24 * HOUR;
    private static final long WEEK = 7 * DAY;

    public static void main(String[] args) {
        check("an hourly repeat lasts an hour", ScheduleMath.period(0) == HOUR);
        check("a daily repeat lasts a day", ScheduleMath.period(1) == DAY);
        check("a weekly repeat lasts a week", ScheduleMath.period(2) == WEEK);
        check("one that shows once has no period", ScheduleMath.period(ScheduleMath.ONCE) == 0);

        long now = 1_000 * DAY;
        check("a time still to come stays", ScheduleMath.nextAt(now + 5 * MINUTE, HOUR, now) == now + 5 * MINUTE);
        check("a time now stays", ScheduleMath.nextAt(now, HOUR, now) == now);
        check("a time passed moves on one period", ScheduleMath.nextAt(now - MINUTE, HOUR, now) == now + HOUR - MINUTE);
        // A time long passed moves on whole periods, not one at a time.
        check("a time passed days ago lands after now",
                ScheduleMath.nextAt(now - 3 * DAY, DAY, now) == now + DAY - 3 * DAY + 3 * DAY);
        check("a weekly repeat keeps its weekday",
                ScheduleMath.nextAt(now - 8 * DAY, WEEK, now) == now - 8 * DAY + 2 * WEEK);
        check("one that shows once keeps its time",
                ScheduleMath.nextAt(now - 3 * DAY, ScheduleMath.period(ScheduleMath.ONCE), now) == now - 3 * DAY);

        // A schedule armed just after its time, by a reboot, is to come.
        long late = ScheduleMath.nextAt(now - 1, HOUR, now);
        check("a repeat armed a moment late is after now", late > now);

        System.out.println("ScheduleMathTest: periods and next times passed");
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
