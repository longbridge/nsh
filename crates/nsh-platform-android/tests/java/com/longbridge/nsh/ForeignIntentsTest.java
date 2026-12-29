package com.longbridge.nsh;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Coverage for which intents are presses of notifications NSH did not show, and their extras as JSON. Plain JDK, no
 * Android APIs, so it runs on a developer machine or in CI without a device:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/{ForeignIntents,LinkIntents}.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/ForeignIntentsTest.java
 * java -cp target/java-tests com.longbridge.nsh.ForeignIntentsTest
 * </pre>
 */
public final class ForeignIntentsTest {
    private static final List<String> PAYLOAD = Arrays.asList("chat", "message_id");

    public static void main(String[] args) {
        check("the launch intent with a payload is a press",
                ForeignIntents.isPress(ForeignIntents.ACTION_MAIN, 0, PAYLOAD));
        check("an intent naming the activity with a payload is a press",
                ForeignIntents.isPress(null, 0, PAYLOAD));
        check("an SDK's own action with a payload is a press",
                ForeignIntents.isPress("com.example.push.OPEN", 0, PAYLOAD));
        check("a plain launch is not a press",
                !ForeignIntents.isPress(ForeignIntents.ACTION_MAIN, 0, Collections.emptyList()));
        check("an intent without extras is not a press", !ForeignIntents.isPress(null, 0, null));
        check("a link opened is not a press",
                !ForeignIntents.isPress("android.intent.action.VIEW", 0, PAYLOAD)
                        && !ForeignIntents.isPress(LinkIntents.ACTION_ARC_VIEW, 0, PAYLOAD));
        check("a share is not a press",
                !ForeignIntents.isPress("android.intent.action.SEND", 0, PAYLOAD));
        check("Recents opening the task again is not a press",
                !ForeignIntents.isPress(ForeignIntents.ACTION_MAIN,
                        ForeignIntents.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY, PAYLOAD));
        check("NSH's own extras are no payload",
                !ForeignIntents.isPress(ForeignIntents.ACTION_MAIN, 0,
                        Arrays.asList("nsh.env.API_URL", "com.longbridge.nsh.NOTIFICATION")));
        check("a payload beside NSH's own extras is a press",
                ForeignIntents.isPress(ForeignIntents.ACTION_MAIN, 0, Arrays.asList("nsh.env.API_URL", "chat")));

        Map<String, Object> message = new LinkedHashMap<>();
        message.put("title", "Hi \"Ada\"\n\u0001");
        Map<Object, Object> numbers = new LinkedHashMap<>();
        numbers.put(1, "not a string key");
        List<Object> list = new ArrayList<>();
        list.add("a");
        list.add(null);
        Map<String, Object> extras = new LinkedHashMap<>();
        extras.put("message", message);
        extras.put("chat", "42");
        extras.put("badge", 3);
        extras.put("id", Long.MAX_VALUE);
        extras.put("ratio", 0.1f);
        extras.put("half", 0.5);
        extras.put("nan", Double.NaN);
        extras.put("unread", true);
        extras.put("initial", 'A');
        extras.put("ids", new long[] {1, -7});
        extras.put("tags", new String[] {"x", "y"});
        extras.put("list", list);
        extras.put("bytes", new byte[] {1, 2});
        extras.put("chars", new char[] {'o', 'k'});
        extras.put("sent", new Object());
        extras.put("numbers", numbers);
        String json = json(extras);
        String expected = "{\"message\":{\"title\":\"Hi \\\"Ada\\\"\\n\\u0001\"},\"chat\":\"42\",\"badge\":3,"
                + "\"id\":9223372036854775807,\"ratio\":0.1,\"half\":0.5,\"nan\":null,\"unread\":true,"
                + "\"initial\":\"A\",\"ids\":[1,-7],\"tags\":[\"x\",\"y\"],\"list\":[\"a\",null],\"bytes\":null,"
                + "\"chars\":\"ok\",\"sent\":null,\"numbers\":{}}";
        check("extras keep their values as JSON: " + json, json.equals(expected));
        check("no extras are null", json(null).equals("null"));

        // `Notifications` opens a `Bundle`, here a `StringBuilder`, wherever it is.
        check("values are opened at every level", ForeignIntents.json(new Object[] {new StringBuilder("b")},
                v -> v instanceof StringBuilder ? Collections.singletonMap("k", Arrays.asList(1, 2)) : v)
                .equals("[{\"k\":[1,2]}]"));

        // Any app can start the activity with these.
        for (int kind = 0; kind < 3; kind++) {
            Object nested = "end";
            for (int i = 0; i < 200_000; i++) {
                nested = kind == 0 ? Collections.singletonMap("k", nested)
                        : kind == 1 ? Collections.singletonList(nested) : new Object[] {nested};
            }
            String deep = json(nested);
            check("values nested without end are cut: " + deep.length(), deep.contains("null") && !deep.contains("end"));
        }
        Object kept = "end";
        for (int i = 0; i < ForeignIntents.MAX_DEPTH; i++) kept = Collections.singletonList(kept);
        check("values nested as deep as the limit are kept", json(kept).contains("\"end\""));
        check("one level more is cut", !json(Collections.singletonList(kept)).contains("end"));
        // Each list holds the one before it ten times: 10^20 strings in a few hundred bytes.
        check("a list named many times over is cut", json(named("0123456789")).length() < 8 * ForeignIntents.MAX_SIZE);
        // Maps whose keys write nothing count as well.
        Object silent = "x";
        for (int i = 0; i < 20; i++) {
            Map<Object, Object> map = new LinkedHashMap<>();
            for (int key = 0; key < 1000; key++) map.put(key, 0);
            map.put("a", silent);
            map.put("b", silent);
            silent = map;
        }
        check("so are maps with other keys", json(silent).length() < 8 * ForeignIntents.MAX_SIZE);
        // A long text named very often is copied only as often as it fits.
        int[] copies = {0};
        CharSequence counted = new CharSequence() {
            public int length() { return 300_000; }
            public char charAt(int i) { return 'x'; }
            public CharSequence subSequence(int a, int b) { return this; }
            public String toString() { copies[0]++; return new String(new char[length()]).replace('\0', 'x'); }
        };
        json(named(counted));
        check("copies of a text past the limit: " + copies[0], copies[0] == ForeignIntents.MAX_SIZE / 300_000);
        char[] control = new char[300_000];
        for (Object text : new Object[] {control, new StringBuilder().append(control)}) {
            long start = System.nanoTime();
            String cut = json(named(text));
            long ms = (System.nanoTime() - start) / 1_000_000;
            check("shared " + text.getClass().getSimpleName() + ": " + cut.length() + " in " + ms + " ms",
                    cut.length() < 8 * ForeignIntents.MAX_SIZE && ms < 5_000);
        }
        // As much as an intent holds is kept whole.
        char[] text = new char[1 << 20];
        Arrays.fill(text, 'x');
        check("a payload as large as an intent is kept", json(new String(text)).length() == text.length + 2);
        System.out.println("ForeignIntentsTest: ok");
    }

    /** {@code value} named 10^20 times. */
    private static Object named(Object value) {
        for (int i = 0; i < 20; i++) value = Collections.nCopies(10, value);
        return value;
    }

    private static String json(Object value) {
        return ForeignIntents.json(value, v -> v);
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
