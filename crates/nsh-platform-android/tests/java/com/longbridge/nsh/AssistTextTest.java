package com.longbridge.nsh;

import java.io.File;
import java.nio.file.Files;

/**
 * Coverage for what of an assistant invocation's screen text and URL reaches
 * the app, and for a forged invocation reaching it not at all ({@link AssistGate}).
 * Plain JDK, no Android APIs, so it runs on a developer machine or
 * in CI without a device:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/AssistText.java \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/AssistGate.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/AssistTextTest.java
 * java -cp target/java-tests com.longbridge.nsh.AssistTextTest
 * </pre>
 */
public final class AssistTextTest {
    public static void main(String[] args) throws Exception {
        check("text keeps its content, trimmed", "Hello\nworld".equals(AssistText.text("  Hello\nworld \n")));
        check("no text is no invocation text", AssistText.text(null) == null);
        check("blank text is no invocation text", AssistText.text(" \n\t ") == null);
        check("empty text is no invocation text", AssistText.text("") == null);

        StringBuilder longText = new StringBuilder();
        for (int i = 0; i < AssistText.MAX_TEXT + 100; i++) longText.append('a');
        check("long text is cut", AssistText.text(longText.toString()).length() == AssistText.MAX_TEXT);

        // A cut never leaves half a surrogate pair: it shortens by one instead.
        String pairs = repeat('a', AssistText.MAX_TEXT - 1) + "\uD83D\uDE00" + "b";
        String cut = AssistText.text(pairs);
        check("cut text ends on a character", cut.length() == AssistText.MAX_TEXT - 1);
        check("cut text has no lone surrogate", !Character.isHighSurrogate(cut.charAt(cut.length() - 1)));

        check("a URL is trimmed", "https://example.com".equals(AssistText.url(" https://example.com ")));
        check("no URL is none", AssistText.url(null) == null);
        check("blank URL is none", AssistText.url("  ") == null);
        check("a long URL is cut", AssistText.url(repeat('u', AssistText.MAX_URL + 5)).length()
                == AssistText.MAX_URL);

        // Forged invocations: only the id the session stashed, taken once, in an app that opted in.
        String id = AssistGate.stash("/cache/nsh-assist/abc/screenshot.png", "screen text", "https://example.com");
        check("a forged id takes nothing", AssistGate.take("forged") == null);
        check("a missing id takes nothing", AssistGate.take(null) == null);
        String[] pending = AssistGate.take(id);
        check("the stashed invocation is taken by its id", pending != null
                && "/cache/nsh-assist/abc/screenshot.png".equals(pending[0])
                && "screen text".equals(pending[1]) && "https://example.com".equals(pending[2]));
        check("a taken invocation is not taken twice", AssistGate.take(id) == null);
        check("an opted-in app accepts a taken invocation", AssistGate.accept(true, pending));
        check("an app that did not opt in accepts nothing", !AssistGate.accept(false, pending));
        check("no invocation is nothing to accept", !AssistGate.accept(true, null));

        // Screenshot paths: only copies under the cache's nsh-assist/.
        File cache = new File("/data/user/0/com.example/cache");
        String inside = "/data/user/0/com.example/cache/nsh-assist/abc/screenshot.png";
        check("a screenshot copy in the cache is kept", inside.equals(AssistGate.screenshotPath(inside, cache)));
        check("another app's file is no screenshot copy",
                AssistGate.screenshotPath("/data/data/com.victim/files/token", cache) == null);
        check("escaping the cache is no screenshot copy",
                AssistGate.screenshotPath(
                        "/data/user/0/com.example/cache/nsh-assist/../../files/token", cache) == null);
        check("a look-alike directory is no screenshot copy",
                AssistGate.screenshotPath(
                        "/data/user/0/com.example/cache/nsh-assist-evil/shot.png", cache) == null);
        check("no screenshot path is none", AssistGate.screenshotPath(null, cache) == null);

        // A symlink out of nsh-assist/ escapes the allowlist just the same.
        File tmp = Files.createTempDirectory("assist-gate").toFile();
        File cacheDir = new File(tmp, "cache");
        File links = new File(cacheDir, "nsh-assist");
        check("temp cache made", links.mkdirs());
        File outside = new File(tmp, "outside");
        check("temp outside made", outside.mkdirs());
        Files.createSymbolicLink(new File(links, "link").toPath(), outside.toPath());
        check("a symlink out of the cache is no screenshot copy",
                AssistGate.screenshotPath(new File(links, "link/secret.png").getPath(), cacheDir) == null);

        System.out.println("AssistTextTest: invocation text and URL bounds and forged-invocation gate passed");
    }

    private static String repeat(char c, int count) {
        StringBuilder s = new StringBuilder(count);
        for (int i = 0; i < count; i++) s.append(c);
        return s.toString();
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
