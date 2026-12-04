package com.longbridge.nsh;

/**
 * When a schedule shows next ({@link NotificationSchedules}): the arithmetic of a repeat, plain JDK so its test runs
 * without a device ({@code tests/java/com/longbridge/nsh/ScheduleMathTest.java}).
 */
final class ScheduleMath {
    /** Every hour, every day, every week, or once (the app's `repeat`: 0, 1, 2, -1). */
    static final int ONCE = -1;

    private ScheduleMath() {}

    /** How long one period of {@code repeat} lasts, in milliseconds; 0 for one that shows once. */
    static long period(int repeat) {
        switch (repeat) {
            case 0:
                return 60L * 60 * 1000;
            case 1:
                return 24L * 60 * 60 * 1000;
            case 2:
                return 7L * 24 * 60 * 60 * 1000;
            default:
                return 0;
        }
    }

    /**
     * The first time at or after {@code now} that something at {@code at} showing every {@code period} milliseconds
     * shows: {@code at} itself when it is still to come, else whole periods on from it. One that shows once stays
     * {@code at}.
     */
    static long nextAt(long at, long period, long now) {
        if (period <= 0 || at >= now) return at;
        return at + ((now - at) / period + 1) * period;
    }
}
