package com.longbridge.nsh;

import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/**
 * What a file is offered to other apps as ({@link ViewTypes}). Plain JDK, no Android APIs:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/ViewTypes.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/ViewTypesTest.java
 * java -cp target/java-tests com.longbridge.nsh.ViewTypesTest
 * </pre>
 */
public final class ViewTypesTest {
    public static void main(String[] args) {
        types("a known type is the only one", "application/pdf", false, "application/pdf");
        types("a binary file of no known type is offered as such", ViewTypes.UNKNOWN, false, ViewTypes.UNKNOWN);
        types("text of no known type opens as text first", ViewTypes.UNKNOWN, true, "text/plain", ViewTypes.UNKNOWN);
        types("text of a type of its own opens as that first", "text/x-rust", true, "text/x-rust", "text/plain");
        types("plain text is offered once", "text/plain", true, "text/plain");
        types("text is no video", "video/mp2ts", true, "text/plain");
        types("a video is one", "video/mp2ts", false, "video/mp2ts");

        List<String> play = Collections.singletonList("com.google.android.gms");
        check("Play services alone show no unknown file", ViewTypes.shownByNone(ViewTypes.UNKNOWN, play));
        check("beside a viewer the user chooses",
                !ViewTypes.shownByNone(ViewTypes.UNKNOWN, Arrays.asList("com.google.android.gms", "org.example.hex")));
        check("no app the system names may still be one", !ViewTypes.shownByNone(ViewTypes.UNKNOWN, Collections.emptyList()));
        check("what they take by its type they show", !ViewTypes.shownByNone("application/vnd.apple.pkpass", play));

        text("ASCII is text", "fn main() {}\n".getBytes(StandardCharsets.UTF_8), true);
        text("so is UTF-8", "你好".getBytes(StandardCharsets.UTF_8), true);
        text("and an empty file", new byte[0], true);
        text("a character cut off at the end is one", Arrays.copyOf("你好".getBytes(StandardCharsets.UTF_8), 5), true);
        text("a NUL is no text", new byte[] {'a', 0, 'b'}, false);
        text("nor is what UTF-8 has no such bytes for", new byte[] {'a', (byte) 0xff, 'b'}, false);
        System.out.println("ViewTypesTest: ok");
    }

    private static void types(String what, String type, boolean text, String... expected) {
        check(what, ViewTypes.of(type, text).equals(Arrays.asList(expected)));
    }

    private static void text(String what, byte[] bytes, boolean expected) {
        check(what, ViewTypes.isText(bytes, bytes.length) == expected);
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
