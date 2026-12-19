package com.longbridge.nsh;

import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.List;

/**
 * Persistence model, intent-identity helpers and JSON encoding for scheduled local notifications on Android. Plain JDK,
 * no Android APIs, so its serialization, ordering, token matching, partitioning and press-action uniqueness are
 * exercised with plain {@code javac} / {@code java} (see
 * {@code tests/java/com/longbridge/nsh/ScheduledNotificationsTest.java}).
 */
final class ScheduledNotifications {
    private static final String PRESS_ACTION_PREFIX = "com.longbridge.nsh.NOTIFICATION_PRESS:";

    private ScheduledNotifications() {}

    static final class Entry {
        final String id;
        final String title;
        final String body;
        final boolean silent;
        final String sound;
        final long at;
        final String token;

        Entry(String id, String title, String body, boolean silent, String sound, long at, String token) {
            this.id = id == null ? "" : id;
            this.title = title == null ? "" : title;
            this.body = body == null ? "" : body;
            this.silent = silent;
            this.sound = sound == null ? "" : sound;
            this.at = at;
            this.token = token == null ? "" : token;
        }
    }

    static final class Partition {
        final List<Entry> due;
        final List<Entry> future;

        Partition(List<Entry> due, List<Entry> future) {
            this.due = due;
            this.future = future;
        }
    }

    private static final Comparator<Entry> BY_DELIVERY = (a, b) -> {
        int cmp = Long.compare(a.at, b.at);
        return cmp != 0 ? cmp : a.id.compareTo(b.id);
    };

    /**
     * Returns a distinct intent action for a notification press so {@code PendingIntent.getActivity} distinguishes
     * every notification id (even ids that share {@code String.hashCode()}, such as {@code "Aa"} and {@code "BB"})
     * without attaching a custom {@code data} URI that URL-scheme routing could misread.
     */
    static String pressAction(String id) {
        return PRESS_ACTION_PREFIX + (id == null ? "" : id);
    }

    /** Whether {@code entry} is still the active schedule generation matching {@code token}. */
    static boolean tokenMatches(Entry entry, String token) {
        if (entry == null) return false;
        String candidate = token == null ? "" : token;
        return entry.token.equals(candidate);
    }

    /** Inserts or replaces the entry with the same {@code id}, ordered by {@code at} then {@code id}. */
    static List<Entry> upsert(List<Entry> existing, Entry entry) {
        List<Entry> out = new ArrayList<>(existing.size() + 1);
        for (Entry item : existing) {
            if (!item.id.equals(entry.id)) out.add(item);
        }
        out.add(entry);
        Collections.sort(out, BY_DELIVERY);
        return out;
    }

    /** Removes the entry called {@code id}. */
    static List<Entry> remove(List<Entry> existing, String id) {
        List<Entry> out = new ArrayList<>(existing.size());
        for (Entry item : existing) {
            if (!item.id.equals(id)) out.add(item);
        }
        return out;
    }

    /** Finds the entry called {@code id}, or {@code null}. */
    static Entry find(List<Entry> existing, String id) {
        for (Entry item : existing) {
            if (item.id.equals(id)) return item;
        }
        return null;
    }

    /** Splits entries into overdue ({@code at <= nowMs}) and future ({@code at > nowMs}) lists, both sorted. */
    static Partition partition(List<Entry> existing, long nowMs) {
        List<Entry> due = new ArrayList<>();
        List<Entry> future = new ArrayList<>();
        for (Entry item : existing) {
            if (item.at > nowMs) future.add(item);
            else due.add(item);
        }
        Collections.sort(due, BY_DELIVERY);
        Collections.sort(future, BY_DELIVERY);
        return new Partition(due, future);
    }

    /** Serializes all fields of {@code entries} for {@code SharedPreferences}. */
    static String formatStore(List<Entry> entries) {
        List<Entry> sorted = new ArrayList<>(entries);
        Collections.sort(sorted, BY_DELIVERY);
        StringBuilder sb = new StringBuilder();
        sb.append('[');
        for (int i = 0; i < sorted.size(); i++) {
            if (i > 0) sb.append(',');
            Entry e = sorted.get(i);
            sb.append("{\"id\":");
            appendString(sb, e.id);
            sb.append(",\"title\":");
            appendString(sb, e.title);
            sb.append(",\"body\":");
            appendString(sb, e.body);
            sb.append(",\"silent\":").append(e.silent);
            sb.append(",\"sound\":");
            appendString(sb, e.sound);
            sb.append(",\"at\":").append(e.at);
            sb.append(",\"token\":");
            appendString(sb, e.token);
            sb.append('}');
        }
        sb.append(']');
        return sb.toString();
    }

    /** Serializes {@code entries} in the {@code PendingNotification} JSON shape for {@code NotificationEvent.PENDING}. */
    static String formatPending(List<Entry> entries) {
        List<Entry> sorted = new ArrayList<>(entries);
        Collections.sort(sorted, BY_DELIVERY);
        StringBuilder sb = new StringBuilder();
        sb.append('[');
        for (int i = 0; i < sorted.size(); i++) {
            if (i > 0) sb.append(',');
            Entry e = sorted.get(i);
            sb.append("{\"id\":");
            appendString(sb, e.id);
            sb.append(",\"title\":");
            appendString(sb, e.title);
            sb.append(",\"body\":");
            appendString(sb, e.body);
            sb.append(",\"at\":").append(e.at).append('}');
        }
        sb.append(']');
        return sb.toString();
    }

    /** Parses the JSON written by {@link #formatStore}; malformed input yields an empty list. */
    static List<Entry> parseStore(String json) {
        if (json == null || json.isEmpty()) return new ArrayList<>();
        Parser p = new Parser(json);
        try {
            List<Entry> parsed = p.parseArray();
            Collections.sort(parsed, BY_DELIVERY);
            return parsed;
        } catch (IllegalArgumentException e) {
            return new ArrayList<>();
        }
    }

    private static void appendString(StringBuilder out, String s) {
        out.append('"');
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            switch (c) {
                case '"': out.append("\\\""); break;
                case '\\': out.append("\\\\"); break;
                case '\b': out.append("\\b"); break;
                case '\f': out.append("\\f"); break;
                case '\n': out.append("\\n"); break;
                case '\r': out.append("\\r"); break;
                case '\t': out.append("\\t"); break;
                default:
                    if (c < 0x20) {
                        out.append(String.format("\\u%04x", (int) c));
                    } else {
                        out.append(c);
                    }
            }
        }
        out.append('"');
    }

    private static final class Parser {
        private final String s;
        private int i;

        Parser(String s) {
            this.s = s;
        }

        List<Entry> parseArray() {
            skipWs();
            expect('[');
            List<Entry> out = new ArrayList<>();
            skipWs();
            if (peek(']')) {
                i++;
                return out;
            }
            while (true) {
                skipWs();
                Entry entry = parseObject();
                if (!entry.id.isEmpty() && !entry.title.isEmpty() && entry.at >= 0) {
                    out.add(entry);
                }
                skipWs();
                if (peek(',')) {
                    i++;
                } else {
                    expect(']');
                    return out;
                }
            }
        }

        private Entry parseObject() {
            expect('{');
            String id = "";
            String title = "";
            String body = "";
            boolean silent = false;
            String sound = "";
            long at = -1;
            String token = "";
            skipWs();
            if (peek('}')) {
                i++;
                return new Entry(id, title, body, silent, sound, at, token);
            }
            while (true) {
                skipWs();
                String key = parseString();
                skipWs();
                expect(':');
                skipWs();
                switch (key) {
                    case "id": id = parseString(); break;
                    case "title": title = parseString(); break;
                    case "body": body = parseString(); break;
                    case "sound": sound = parseString(); break;
                    case "token": token = parseString(); break;
                    case "silent": silent = parseBoolean(); break;
                    case "at": at = parseLong(); break;
                    default: skipValue(); break;
                }
                skipWs();
                if (peek(',')) {
                    i++;
                } else {
                    expect('}');
                    return new Entry(id, title, body, silent, sound, at, token);
                }
            }
        }

        private String parseString() {
            expect('"');
            StringBuilder out = new StringBuilder();
            while (i < s.length()) {
                char c = s.charAt(i++);
                if (c == '"') return out.toString();
                if (c == '\\') {
                    if (i >= s.length()) throw new IllegalArgumentException("unterminated escape");
                    char esc = s.charAt(i++);
                    switch (esc) {
                        case '"': out.append('"'); break;
                        case '\\': out.append('\\'); break;
                        case '/': out.append('/'); break;
                        case 'b': out.append('\b'); break;
                        case 'f': out.append('\f'); break;
                        case 'n': out.append('\n'); break;
                        case 'r': out.append('\r'); break;
                        case 't': out.append('\t'); break;
                        case 'u':
                            if (i + 4 > s.length()) throw new IllegalArgumentException("short unicode escape");
                            int code = Integer.parseInt(s.substring(i, i + 4), 16);
                            out.append((char) code);
                            i += 4;
                            break;
                        default:
                            throw new IllegalArgumentException("bad escape: " + esc);
                    }
                } else {
                    out.append(c);
                }
            }
            throw new IllegalArgumentException("unterminated string");
        }

        private boolean parseBoolean() {
            if (s.startsWith("true", i)) {
                i += 4;
                return true;
            }
            if (s.startsWith("false", i)) {
                i += 5;
                return false;
            }
            throw new IllegalArgumentException("expected boolean");
        }

        private long parseLong() {
            int start = i;
            if (i < s.length() && s.charAt(i) == '-') i++;
            while (i < s.length() && Character.isDigit(s.charAt(i))) i++;
            if (i == start) throw new IllegalArgumentException("expected integer");
            try {
                return Long.parseLong(s.substring(start, i));
            } catch (NumberFormatException e) {
                throw new IllegalArgumentException(e);
            }
        }

        private void skipValue() {
            if (i >= s.length()) throw new IllegalArgumentException("unexpected end");
            char c = s.charAt(i);
            if (c == '"') {
                parseString();
            } else if (c == '{') {
                i++;
                skipWs();
                if (peek('}')) {
                    i++;
                    return;
                }
                while (true) {
                    skipWs();
                    parseString();
                    skipWs();
                    expect(':');
                    skipWs();
                    skipValue();
                    skipWs();
                    if (peek(',')) i++;
                    else {
                        expect('}');
                        return;
                    }
                }
            } else if (c == '[') {
                i++;
                skipWs();
                if (peek(']')) {
                    i++;
                    return;
                }
                while (true) {
                    skipWs();
                    skipValue();
                    skipWs();
                    if (peek(',')) i++;
                    else {
                        expect(']');
                        return;
                    }
                }
            } else if (s.startsWith("true", i)) {
                i += 4;
            } else if (s.startsWith("false", i)) {
                i += 5;
            } else if (s.startsWith("null", i)) {
                i += 4;
            } else {
                int start = i;
                while (i < s.length()) {
                    char ch = s.charAt(i);
                    if ("-0123456789.eE+".indexOf(ch) >= 0) i++;
                    else break;
                }
                if (i == start) throw new IllegalArgumentException("unexpected char: " + c);
            }
        }

        private void skipWs() {
            while (i < s.length()) {
                char c = s.charAt(i);
                if (c == ' ' || c == '\t' || c == '\r' || c == '\n') i++;
                else break;
            }
        }

        private boolean peek(char c) {
            return i < s.length() && s.charAt(i) == c;
        }

        private void expect(char c) {
            if (!peek(c)) throw new IllegalArgumentException("expected " + c);
            i++;
        }
    }
}
