package com.longbridge.nsh;

import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/**
 * Coverage for Android scheduled notification persistence, ordering, deduplication, press-action uniqueness,
 * per-schedule token matching, overdue/future partitioning and JSON encoding. Plain JDK, no Android APIs:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/ScheduledNotifications.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/ScheduledNotificationsTest.java
 * java -cp target/java-tests com.longbridge.nsh.ScheduledNotificationsTest
 * </pre>
 */
public final class ScheduledNotificationsTest {
    public static void main(String[] args) {
        // Distinct launch/press actions even when String.hashCode() collides ("Aa" vs "BB").
        check("Aa and BB collide on hashCode", "Aa".hashCode() == "BB".hashCode());
        check("pressAction separates hash-colliding ids",
                !ScheduledNotifications.pressAction("Aa").equals(ScheduledNotifications.pressAction("BB")));

        ScheduledNotifications.Entry a = new ScheduledNotifications.Entry(
                "reminder:1", "Standup \"Daily\"", "Line 1\nLine 2 \\ \u0007 提醒", false, "ding", 2_000L, "tok-1");
        ScheduledNotifications.Entry b = new ScheduledNotifications.Entry(
                "reminder:0", "Early", "", true, "", 1_000L, "tok-0");
        ScheduledNotifications.Entry tie = new ScheduledNotifications.Entry(
                "reminder:a", "Tie", "body", false, "", 1_000L, "tok-a");

        List<ScheduledNotifications.Entry> list = ScheduledNotifications.upsert(Collections.emptyList(), a);
        list = ScheduledNotifications.upsert(list, tie);
        list = ScheduledNotifications.upsert(list, b);
        check("sorted by at then id",
                list.size() == 3
                        && list.get(0).id.equals("reminder:0")
                        && list.get(1).id.equals("reminder:a")
                        && list.get(2).id.equals("reminder:1"));

        // Replacing an existing id updates its fields and token without duplicating it.
        ScheduledNotifications.Entry updated = new ScheduledNotifications.Entry(
                "reminder:1", "Standup Moved", "Later", true, "", 3_000L, "tok-2");
        list = ScheduledNotifications.upsert(list, updated);
        ScheduledNotifications.Entry current = ScheduledNotifications.find(list, "reminder:1");
        check("upsert replaces existing id",
                list.size() == 3
                        && current != null
                        && current.at == 3_000L
                        && current.silent
                        && current.token.equals("tok-2"));

        // Stale broadcast tokens cannot consume a replacement schedule.
        check("matching token accepted", ScheduledNotifications.tokenMatches(current, "tok-2"));
        check("stale token rejected", !ScheduledNotifications.tokenMatches(current, "tok-1"));
        check("null token rejected when non-empty", !ScheduledNotifications.tokenMatches(current, null));
        check("missing entry rejected", !ScheduledNotifications.tokenMatches(null, "tok-2"));

        // Full store round-trip preserves escaping, booleans, sound, token, and 64-bit timestamps.
        ScheduledNotifications.Entry special = new ScheduledNotifications.Entry(
                "id:\"\\/\n\t", "Title\r\n", "Body \u0001 中文", false, "chime", 1_750_000_123_456L, "tok-special");
        list = ScheduledNotifications.upsert(list, special);
        String storeJson = ScheduledNotifications.formatStore(list);
        List<ScheduledNotifications.Entry> parsed = ScheduledNotifications.parseStore(storeJson);
        check("store round-trip count", parsed.size() == 4);
        ScheduledNotifications.Entry rt = ScheduledNotifications.find(parsed, "id:\"\\/\n\t");
        check("store round-trip special fields",
                rt != null
                        && rt.title.equals("Title\r\n")
                        && rt.body.equals("Body \u0001 中文")
                        && !rt.silent
                        && rt.sound.equals("chime")
                        && rt.at == 1_750_000_123_456L
                        && rt.token.equals("tok-special"));

        // Pending JSON includes only {id, title, body, at} ordered by delivery time (never internal token).
        String pendingJson = ScheduledNotifications.formatPending(Arrays.asList(updated, b));
        String expectedPending = "[{\"id\":\"reminder:0\",\"title\":\"Early\",\"body\":\"\",\"at\":1000},"
                + "{\"id\":\"reminder:1\",\"title\":\"Standup Moved\",\"body\":\"Later\",\"at\":3000}]";
        check("pending json matches contract: " + pendingJson, pendingJson.equals(expectedPending));

        // Removal and overdue/future partitioning (overdue inexact alarms are retained in `due`, not dropped).
        List<ScheduledNotifications.Entry> afterRemove = ScheduledNotifications.remove(parsed, "reminder:0");
        check("remove drops matching id",
                afterRemove.size() == 3 && ScheduledNotifications.find(afterRemove, "reminder:0") == null);
        ScheduledNotifications.Partition split = ScheduledNotifications.partition(afterRemove, 3_000L);
        check("partition separates due (<= now) and future (> now)",
                split.due.size() == 2
                        && split.due.get(0).id.equals("reminder:a")
                        && split.due.get(1).id.equals("reminder:1")
                        && split.future.size() == 1
                        && split.future.get(0).id.equals("id:\"\\/\n\t"));

        // Malformed or unknown-field JSON degrades safely.
        check("empty string parses empty", ScheduledNotifications.parseStore("").isEmpty());
        check("malformed json parses empty", ScheduledNotifications.parseStore("{broken").isEmpty());
        List<ScheduledNotifications.Entry> withExtra = ScheduledNotifications.parseStore(
                "[{\"id\":\"x\",\"title\":\"T\",\"extra\":{\"nested\":[1,true,null]},\"at\":5000}]");
        check("unknown fields are skipped and missing token defaults empty",
                withExtra.size() == 1
                        && withExtra.get(0).id.equals("x")
                        && withExtra.get(0).at == 5000L
                        && withExtra.get(0).token.isEmpty());

        System.out.println("ScheduledNotificationsTest: ok");
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
