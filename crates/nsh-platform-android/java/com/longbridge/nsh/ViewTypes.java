package com.longbridge.nsh;

import java.nio.ByteBuffer;
import java.nio.CharBuffer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

/**
 * The types to offer a file to other apps as, to view it ({@link SystemUi#openPath}). Free of Android types so it is
 * testable on a plain JDK.
 */
final class ViewTypes {
    private ViewTypes() {}

    /** The type of a file whose extension Android knows no type for. */
    static final String UNKNOWN = "application/octet-stream";

    /** Google Play services: they take files of {@link #UNKNOWN} type for wallet passes, and show nothing of others. */
    private static final String PLAY_SERVICES = "com.google.android.gms";

    /**
     * The types of a file of {@code type}, its extension's, in the order to try them. One that is {@code text} opens
     * as plain text where no app takes its own type, as source code and config files have one no app views ({@code
     * .rs}) or none. Text whose extension Android takes for a video's ({@code .ts}) is plain text only. {@link
     * #UNKNOWN} is the last.
     */
    static List<String> of(String type, boolean text) {
        List<String> types = new ArrayList<>();
        boolean unknown = UNKNOWN.equals(type);
        if (!unknown && !(text && type.startsWith("video/"))) types.add(type);
        if (text && !types.contains("text/plain")) types.add("text/plain");
        if (unknown) types.add(UNKNOWN);
        return types;
    }

    /**
     * Whether nothing would show a file of {@code type}, going by the apps that take it ({@code packages}; none: the
     * system names none, which it does not have to).
     */
    static boolean shownByNone(String type, List<String> packages) {
        if (!UNKNOWN.equals(type) || packages.isEmpty()) return false;
        for (String app : packages) {
            if (!PLAY_SERVICES.equals(app)) return false;
        }
        return true;
    }

    /** Whether a file that starts with the {@code length} first bytes of {@code head} is UTF-8 text without a NUL. */
    static boolean isText(byte[] head, int length) {
        for (int i = 0; i < length; i++) {
            if (head[i] == 0) return false;
        }
        // Not the end of the input: the last character may be cut off.
        return !StandardCharsets.UTF_8.newDecoder()
                .decode(ByteBuffer.wrap(head, 0, length), CharBuffer.allocate(length), false)
                .isError();
    }
}
