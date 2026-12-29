package com.longbridge.nsh;

import android.content.Context;
import android.media.MediaPlayer;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import java.io.IOException;
import java.net.HttpURLConnection;
import java.net.SocketTimeoutException;
import java.net.URL;
import java.util.Collections;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;

/**
 * Remote videos and sounds of an app whose capabilities restrict the hosts it reaches. {@link MediaPlayer} follows
 * redirects itself and tells nobody, so the source's are followed here first, each checked as an image's are, and the
 * player gets the URL they end at, with redirects to any other host turned off.
 *
 * <p>A playlist (HLS) is opened as in any other app once its own redirects are checked: it names its segments' hosts
 * itself, so redirects of those say nothing more, and the player tells a playlist by the URL the app wrote.
 */
final class MediaSources {
    private MediaSources() {}

    /** As the shared image loader's ({@code nsh_core::image::loader}). */
    private static final int MAX_REDIRECTS = 20;
    private static final int TIMEOUT_MS = 10_000;
    /** {@link MediaPlayer#setDataSource(Context, Uri, java.util.Map)}'s key for redirects to another host. */
    private static final String CROSS_DOMAIN = "android-allow-cross-domain-redirect";

    /** Where a source's redirects end, and whether that is a playlist. */
    private static final class Source {
        final String url;
        final boolean playlist;

        Source(String url, boolean playlist) {
            this.url = url;
            this.playlist = playlist;
        }
    }

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final ExecutorService POOL = Executors.newCachedThreadPool(r -> {
        Thread t = new Thread(r, "nsh-media");
        t.setDaemon(true);
        return t;
    });

    /** Whether the redirects of {@code uri} are checked for the app of {@code handle}. */
    static boolean checked(long handle, String uri) {
        return handle != 0
                && (uri.regionMatches(true, 0, "http://", 0, 7) || uri.regionMatches(true, 0, "https://", 0, 8))
                && Native.restrictsHosts(handle);
    }

    /**
     * Follows the redirects of {@code uri} and has {@code player} prepare what they lead to. On the UI thread, where
     * {@code failed} hears why it cannot; neither happens once {@code current} is false (the player was released).
     */
    static void open(Context context, long handle, MediaPlayer player, String uri, BooleanSupplier current,
            Consumer<String> failed) {
        long own = Native.retain(handle);
        POOL.execute(() -> {
            Source source = null;
            String error = null;
            try {
                source = resolve(own, uri);
            } catch (IOException | RuntimeException e) {
                error = String.valueOf(e.getMessage());
            } finally {
                Native.release(own);
            }
            Source target = source;
            String message = error;
            MAIN.post(() -> {
                if (!current.getAsBoolean()) return;
                if (target == null) {
                    failed.accept(message);
                    return;
                }
                try {
                    if (target.playlist) player.setDataSource(context, Uri.parse(uri));
                    else player.setDataSource(context, Uri.parse(target.url), Collections.singletonMap(CROSS_DOMAIN, "0"));
                    player.prepareAsync();
                } catch (IOException | RuntimeException e) {
                    failed.accept(String.valueOf(e.getMessage()));
                }
            });
        });
    }

    /**
     * Follows the redirects of {@code uri}; throws for one the app is not granted, which is not requested. A server that
     * does not answer here is left to the player, which plays it or says what is wrong: only its redirects are refused.
     */
    private static Source resolve(long handle, String uri) throws IOException {
        String url = uri;
        for (int hops = 0; ; hops++) {
            HttpURLConnection c = ask(url);
            if (c == null) return new Source(url, playlist(uri, url, null));
            String location;
            try {
                if (!redirects(c.getResponseCode())) return new Source(url, playlist(uri, url, c.getContentType()));
                location = c.getHeaderField("Location");
            } finally {
                c.disconnect();
            }
            if (location == null || hops >= MAX_REDIRECTS) throw new IOException("redirect from " + url);
            String next = Native.mediaRedirect(handle, url, location);
            if (next == null) throw new IOException("redirect to " + location + " is not granted");
            url = next;
        }
    }

    /** The answer of {@code url}'s server, a redirect or the media, or null when there is none. */
    private static HttpURLConnection ask(String url) throws IOException {
        // Only the head matters, the player asks for the media itself. Some servers refuse a range: then without.
        for (String range : new String[] {"bytes=0-0", null}) {
            HttpURLConnection c = (HttpURLConnection) new URL(url).openConnection();
            boolean answered = false;
            try {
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
                // Asked again, then left to the player.
            } finally {
                if (!answered) c.disconnect();
            }
        }
        return null;
    }

    private static boolean redirects(int code) {
        return code == 301 || code == 302 || code == 303 || code == 307 || code == 308;
    }

    /** Whether the source {@code uri}, redirected to {@code url} and served as {@code type}, is a playlist. */
    private static boolean playlist(String uri, String url, String type) {
        String mime = type == null ? "" : type.split(";", 2)[0].trim().toLowerCase(Locale.ROOT);
        // application/vnd.apple.mpegurl, application/x-mpegurl, audio/mpegurl and audio/x-mpegurl.
        if (mime.endsWith("mpegurl") || mime.equals("application/dash+xml")) return true;
        for (String at : new String[] {uri, url}) {
            // Anywhere in the URL, as the player looks for it.
            String lower = at.toLowerCase(Locale.ROOT);
            if (lower.contains("m3u8") || lower.split("[?#]", 2)[0].endsWith(".mpd")) return true;
        }
        return false;
    }
}
