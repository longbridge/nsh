package com.longbridge.nsh;

import android.content.Context;
import android.media.MediaPlayer;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import java.io.IOException;
import java.io.InputStream;
import java.net.CookieHandler;
import java.net.CookieManager;
import java.net.HttpURLConnection;
import java.net.SocketTimeoutException;
import java.net.URL;
import java.util.Collections;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.Consumer;

/**
 * The source of one video or sound, and the redirects of a remote one for an app whose capabilities restrict the hosts
 * it reaches. {@link MediaPlayer} follows redirects itself and tells nobody, so:
 *
 * <ul>
 *   <li>The player gets a file at once, told not to leave its host. If it fails, a redirect is followed here, checked
 *       as an image's are, and a new player gets the URL it leads to the same way.
 *   <li>A playlist (HLS), whose segments may be on any host, and a file on a host that is granted in part only, have
 *       their redirects followed here before the player gets them.
 * </ul>
 *
 * <p>Used on the UI thread.
 */
final class MediaSources {
    /** As the shared image loader's ({@code nsh_core::image::loader}). */
    private static final int MAX_REDIRECTS = 20;
    private static final int TIMEOUT_MS = 10_000;
    /** An answer up to this long is read to its end, which leaves its connection to the player. */
    private static final int SMALL = 64 * 1024;
    /**
     * {@link MediaPlayer#setDataSource(Context, Uri, java.util.Map)}'s key for redirects to another host, or from
     * {@code http} to {@code https} and back.
     */
    private static final String CROSS_DOMAIN = "android-allow-cross-domain-redirect";

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final ExecutorService POOL = Executors.newCachedThreadPool(r -> {
        Thread t = new Thread(r, "nsh-media");
        t.setDaemon(true);
        return t;
    });

    private final NshView host;
    private final long handle;
    private final String uri;
    /** Whether the redirects of {@link #uri} are checked. */
    private final boolean checked;
    /** Where they led so far, once followed. */
    private String target;
    private int hops;
    /** Whether {@link #target} is known to redirect no further, */
    private boolean ended;
    /** and its server answered with the media. */
    private boolean answered;
    private boolean following;
    private volatile boolean cancelled;
    /** The request that is running. */
    private HttpURLConnection connection;

    MediaSources(NshView host, long handle, String uri) {
        this.host = host;
        this.handle = handle;
        this.uri = uri;
        checked = handle != 0
                && (uri.regionMatches(true, 0, "http://", 0, 7) || uri.regionMatches(true, 0, "https://", 0, 8))
                && Native.restrictsHosts(handle);
    }

    /** Has {@code player} prepare the source, now or once its redirects are checked. {@code failed} hears why not. */
    void prepare(MediaPlayer player, Consumer<String> failed) {
        if (!checked || target != null || (!playlist(uri) && Native.grantsHost(handle, uri))) {
            load(player, failed);
            return;
        }
        follow(end -> {
            target = end;
            load(player, failed);
        }, failed);
    }

    /**
     * The player failed with {@code message} before it was prepared: whether that may be a redirect it was told not to
     * follow. Then {@code again} runs once that is followed, to {@link #prepare} a new player, or
     * {@code failed} hears why not.
     */
    boolean redirected(String message, Runnable again, Consumer<String> failed) {
        if (following) return true; // A player can repeat its error.
        if (!checked || ended) return false;
        String from = target == null ? uri : target;
        follow(end -> {
            // The same URL may play now: a cookie the player was given can have ended the redirects.
            if (end.equals(from) && !answered) {
                failed.accept(message);
                return;
            }
            target = end;
            again.run();
        }, failed);
        return true;
    }

    /** The source is no longer wanted: nothing more is called, and a request that is running ends. */
    void cancel() {
        cancelled = true;
        HttpURLConnection c;
        synchronized (this) {
            c = connection;
        }
        // It may write to the network, which the UI thread must not.
        if (c != null) POOL.execute(c::disconnect);
    }

    private void load(MediaPlayer player, Consumer<String> failed) {
        try {
            if (!checked || playlist(uri)) {
                host.setMediaSource(player, uri);
            } else {
                Uri at = Uri.parse(target == null ? uri : target);
                player.setDataSource(host.getContext(), at, Collections.singletonMap(CROSS_DOMAIN, "0"));
            }
            player.prepareAsync();
        } catch (IOException | RuntimeException e) {
            failed.accept(String.valueOf(e.getMessage()));
        }
    }

    /** Follows the redirects on a thread of their own; {@code found} hears where they led, or {@code failed} why not. */
    private void follow(Consumer<String> found, Consumer<String> failed) {
        following = true;
        String from = target == null ? uri : target;
        long own = Native.retain(handle);
        POOL.execute(() -> {
            String end = null;
            String error = null;
            try {
                end = resolve(own, from);
            } catch (IOException | RuntimeException e) {
                error = String.valueOf(e.getMessage());
            } finally {
                Native.release(own);
            }
            String url = end;
            String message = error;
            MAIN.post(() -> {
                following = false;
                if (cancelled) return;
                if (url != null) found.accept(url);
                else failed.accept(message);
            });
        });
    }

    /**
     * Follows the redirects of {@code from}, to their end or to a host that is granted; throws for one the app is not
     * granted, which is not requested. A server that does not answer here is left to the player, which plays it or says
     * what is wrong: only its redirects are refused.
     */
    private String resolve(long handle, String from) throws IOException {
        keepCookies();
        String url = from;
        while (true) {
            HttpURLConnection c = ask(url);
            if (c == null) {
                ended = true;
                return url;
            }
            String location;
            try {
                if (!redirects(c.getResponseCode())) {
                    ended = answered = true;
                    return url;
                }
                location = c.getHeaderField("Location");
            } finally {
                finish(c);
            }
            if (location == null || hops++ >= MAX_REDIRECTS) throw new IOException("redirect from " + url);
            String next = Native.mediaRedirect(handle, url, location);
            if (next == null) throw new IOException("redirect to " + location + " is not granted");
            url = next;
            // Not asked here, as it may answer only once, unless the player went there itself before it failed. If it
            // redirects again the player fails, and this goes on.
            if (!playlist(uri) && !sameHost(from, url) && Native.grantsHost(handle, url)) return url;
        }
    }

    /**
     * Has the process keep cookies, as the player does before its first request ({@code MediaHTTPService}): the end of
     * the redirects may need one that a redirect set.
     */
    private static void keepCookies() {
        synchronized (MediaSources.class) {
            if (CookieHandler.getDefault() == null) CookieHandler.setDefault(new CookieManager());
        }
    }

    /** The answer of {@code url}'s server, a redirect or the media, or null when there is none. */
    private HttpURLConnection ask(String url) throws IOException {
        // Only the head matters, the player asks for the media itself. Some servers refuse a range: then without.
        for (String range : new String[] {"bytes=0-0", null}) {
            HttpURLConnection c = (HttpURLConnection) new URL(url).openConnection();
            boolean answered = false;
            try {
                running(c);
                c.setInstanceFollowRedirects(false);
                c.setConnectTimeout(TIMEOUT_MS);
                c.setReadTimeout(TIMEOUT_MS);
                if (range != null) c.setRequestProperty("Range", range);
                int code = c.getResponseCode();
                answered = code / 100 == 2 || redirects(code);
                if (answered) return c;
            } catch (SocketTimeoutException e) {
                return null; // Asking again would keep the player waiting as long again.
            } catch (IOException e) {
                if (cancelled) throw e;
                // Asked again, then left to the player.
            } finally {
                if (!answered) {
                    running(null);
                    c.disconnect();
                }
            }
        }
        return null;
    }

    /** The request {@link #cancel} ends from here on. */
    private synchronized void running(HttpURLConnection c) throws IOException {
        connection = c;
        if (c != null && cancelled) throw new IOException("cancelled");
    }

    /** Ends an answered request, and keeps its connection for the next one to that server where that is cheap. */
    private void finish(HttpURLConnection c) throws IOException {
        int length = c.getContentLength();
        boolean read = false;
        if (length >= 0 && length <= SMALL) {
            try (InputStream in = c.getInputStream()) {
                byte[] buffer = new byte[4096];
                while (in.read(buffer) >= 0) {}
                read = true;
            } catch (IOException e) {
                // Then the player connects itself.
            }
        }
        running(null);
        if (!read) c.disconnect();
    }

    /** Whether the player follows a redirect from {@code a} to {@code b} itself ({@code MediaHTTPConnection}). */
    private static boolean sameHost(String a, String b) throws IOException {
        URL from = new URL(a);
        URL to = new URL(b);
        return from.getProtocol().equals(to.getProtocol()) && from.getHost().equals(to.getHost());
    }

    private static boolean redirects(int code) {
        return code == 301 || code == 302 || code == 303 || code == 307 || code == 308;
    }

    /** Whether the player opens {@code uri} as a playlist: by the URL it is given alone ({@code IsHTTPLiveURL}). */
    private static boolean playlist(String uri) {
        return uri.contains("m3u8") || uri.toLowerCase(Locale.ROOT).endsWith(".m3u8");
    }
}
