package com.longbridge.nsh;

import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.Base64;

/** {@code DataUrls.percentDecoded}: a {@code data:} URL's escapes are its bytes. */
public final class DataUrlsTest {
    private static void check(String input, byte[] expected) {
        byte[] got = DataUrls.percentDecoded(input);
        if (!Arrays.equals(got, expected)) {
            throw new AssertionError(input + ": " + Arrays.toString(got) + ", not " + Arrays.toString(expected));
        }
    }

    public static void main(String[] args) {
        // A byte that is no UTF-8 on its own stays that byte, not U+FFFD.
        check("%FF%00", new byte[] {(byte) 0xFF, 0});
        check("a%20b", "a b".getBytes(StandardCharsets.UTF_8));
        // Escapes of UTF-8 bytes and characters written as they are read alike.
        check("%E4%BD%A0好", "你好".getBytes(StandardCharsets.UTF_8));
        // A percent that starts no escape is itself.
        check("100%", "100%".getBytes(StandardCharsets.UTF_8));
        check("%zz%4", "%zz%4".getBytes(StandardCharsets.UTF_8));
        check("", new byte[0]);
        // A base64 body keeps its alphabet: `+` is no space, written as it is or escaped (#8161).
        for (String body : new String[] {"Pj4+", "Pj4%2B", "Pj4%2b"}) {
            check(body, "Pj4+".getBytes(StandardCharsets.UTF_8));
            String text = new String(Base64.getDecoder().decode(DataUrls.percentDecoded(body)), StandardCharsets.UTF_8);
            if (!text.equals(">>>")) throw new AssertionError(body + ": " + text);
        }
        check("+/8%3D", "+/8=".getBytes(StandardCharsets.UTF_8));
        System.out.println("DataUrlsTest: ok");
    }
}
