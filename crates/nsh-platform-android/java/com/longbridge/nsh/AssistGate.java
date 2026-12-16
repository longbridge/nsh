package com.longbridge.nsh;

import java.io.File;
import java.io.IOException;
import java.util.UUID;

/**
 * Whether an invocation of the app as the digital assistant reaches the
 * app, and what of it does ({@link AssistantSession}, {@code AppActivity},
 * {@code Application.on("assist")}).
 *
 * <p>The app's main activity is exported (it is the launcher activity),
 * so any installed app can start it with forged extras: nothing an
 * intent carries can be trusted as an invocation. The invocation itself
 * therefore never travels in the intent. The session keeps it here, in
 * this process (the session service and the activity run in the same
 * process), and the intent carries only the random id {@link #stash}
 * returns: knowing that id is what cannot be forged, it is taken
 * exactly once by {@link #take}, and {@link #accept} additionally
 * requires the app to have opted in as the assistant (the manifest's
 * {@code com.longbridge.nsh.ASSISTANT} meta-data, which the packager
 * writes only for {@code android.assistant}). An intent whose id was
 * never stashed, was already taken, or arrives at an app that did not
 * opt in hands nothing to the app.
 *
 * <p>Plain JDK, no Android APIs, so its test runs without a device
 * ({@code tests/java/com/longbridge/nsh/AssistTextTest.java}).
 */
final class AssistGate {
    /** The pending invocation's id and payload ({@code screenshotPath}, {@code text}, {@code url}). */
    private static String pendingId;
    private static String[] pending;

    private AssistGate() {}

    /**
     * Keeps one invocation for the activity it opens, replacing any
     * undelivered one (sessions do not overlap in practice, and one
     * pending invocation is all the activity can be handed). Its id:
     * the only thing the opening intent carries.
     */
    static synchronized String stash(String screenshotPath, String text, String url) {
        pendingId = UUID.randomUUID().toString();
        pending = new String[] {screenshotPath, text, url};
        return pendingId;
    }

    /**
     * The invocation {@code id} names, taken: {@code null} when no
     * invocation has that id (none stashed, a forged id, or one already
     * taken — an intent replayed after delivery finds nothing). A wrong
     * id does not take the pending invocation.
     */
    static synchronized String[] take(String id) {
        if (id == null || pending == null || !id.equals(pendingId)) return null;
        String[] taken = pending;
        pending = null;
        pendingId = null;
        return taken;
    }

    /** Whether {@code pending} (already taken by its id) reaches the app: the app opted in, and there is one. */
    static boolean accept(boolean enabled, String[] pending) {
        return enabled && pending != null;
    }

    /**
     * {@code path} when it names a file under the cache's {@code nsh-assist/}
     * (where {@link AssistantSession} copies screenshots), {@code null}
     * otherwise: a path naming another app's file, reached by {@code ..}
     * or through a symlink out of the cache, reaches no listener. Both
     * sides are canonicalized, so spellings of the same file agree.
     */
    static String screenshotPath(String path, File cacheDir) {
        if (path == null || cacheDir == null) return null;
        try {
            String root = new File(cacheDir, "nsh-assist").getCanonicalPath();
            String file = new File(path).getCanonicalPath();
            return file.startsWith(root + File.separator) ? file : null;
        } catch (IOException e) {
            return null;
        }
    }
}
