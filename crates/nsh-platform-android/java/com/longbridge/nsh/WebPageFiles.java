package com.longbridge.nsh;

import android.os.Handler;
import android.os.SystemClock;
import android.util.Base64;
import android.webkit.ValueCallback;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.UUID;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.TimeUnit;
import org.json.JSONException;
import org.json.JSONObject;
import org.json.JSONTokener;

/**
 * The bytes of a page's {@code blob:} URL, which only the page can read ({@link WebDownloads}).
 *
 * <p>{@link #SCRIPT} keeps the {@code Blob} behind each URL the page makes, and the app reads that object in parts. It
 * does not fetch the URL: the page's own {@code Content-Security-Policy} may refuse that ({@code connect-src}), and a
 * page may revoke the URL as soon as it clicked the link. The app asks with {@code evaluateJavascript}, so the page
 * gets no way to call the app.
 */
final class WebPageFiles {
    /** Bytes in one part: its base64 crosses from the renderer in one message. */
    private static final int PART = 512 * 1024;
    /** The longest {@code next} answers: a sign and a part's base64. A page can make its own reader give more. */
    private static final int SAID = 1 + (PART + 2) / 3 * 4;
    /** A longer {@code download} is no file name. */
    private static final int LONGEST_NAME = 4096;
    /** How long after the page revokes a clicked URL its file stays: the click's download is told a moment later. */
    private static final int REVOKED_MS = 10_000;
    /** Between two questions, while the page still reads the part. */
    private static final int ASK_AGAIN_MS = 10;
    /** As a request's read timeout ({@link WebDownloads}): a page that gives nothing for this long fails the read. */
    private static final int STALLED_MS = 60_000;
    /** The bytes of a file name, as on the other platforms. */
    private static final int NAME_BYTES = 200;

    /**
     * Runs before the page's own scripts, once in a document. {@code hold} takes a URL's file for one download's key,
     * {@code next} gives its parts ({@code +} and base64; empty: not read yet; {@code .}: the end; {@code !} and why
     * it failed), {@code drop} lets it go. The name is the clicked link's {@code download}: a link outside the document,
     * which many pages click, tells no listener, so its {@code click} and {@code dispatchEvent} are heard too. A link
     * whose own click handler gives it its URL is looked at again in {@code hold}. A file no link was clicked for goes as
     * the page revokes its URL: a page that draws from many would otherwise keep them all for a while. A page
     * that calls {@code document.open()} runs this again in the same window, without its listeners.
     *
     * <p>The files are kept in objects without a prototype, not in a {@code Map}: a page that comes after the one that
     * offered a download could replace {@code Map.prototype.get} and answer for a file it never had. Nor can it
     * {@code hold} a file of its own for that download: no page is told a download's key, which is random. A size is
     * read with the browser's own getter: one the page put in its place could answer with any amount of text.
     */
    static final String SCRIPT = "(function () {"
            + " if (window.__nshFiles) return window.__nshFiles.listen();"
            + " const files = Object.create(null), held = Object.create(null), apply = Reflect.apply, Reader = FileReader,"
            + " create = URL.createObjectURL, revoke = URL.revokeObjectURL, later = window.setTimeout,"
            + " sizeOf = Object.getOwnPropertyDescriptor(Blob.prototype, 'size').get, cut = Blob.prototype.slice,"
            + " size = (blob) => apply(sizeOf, blob, []);"
            + " let last = null;"
            + " URL.createObjectURL = function createObjectURL(object) {"
            + " const url = apply(create, this, arguments);"
            + " if (object instanceof Blob) files[url] = { blob: object, name: '', clicked: false };"
            + " return url; };"
            + " URL.revokeObjectURL = function revokeObjectURL(url) {"
            + " const key = String(url);"
            + " const file = files[key];"
            + " if (file && (file.clicked || last && last.href === key)) later(() => { delete files[key]; }, "
            + REVOKED_MS + ");"
            + " else delete files[key];"
            + " return apply(revoke, this, arguments); };"
            + " const clicked = (link) => {"
            + " last = link || null;"
            + " const file = link && files[link.href];"
            + " if (file) { file.name = link.download; file.clicked = true; } };"
            + " const heard = (e) => clicked(e.composedPath().find((node) => node instanceof HTMLAnchorElement));"
            + " const listen = () => window.addEventListener('click', heard, true);"
            + " listen();"
            + " const link = HTMLAnchorElement.prototype, click = link.click, dispatch = link.dispatchEvent;"
            + " link.click = function () { clicked(this); return apply(click, this, arguments); };"
            + " link.dispatchEvent = function (event) {"
            + " if (event && event.type === 'click') clicked(this);"
            + " return apply(dispatch, this, arguments); };"
            + " const read = (file) => {"
            + " const start = file.at, reader = new Reader();"
            + " file.at = Math.min(start + " + PART + ", size(file.blob));"
            + " file.reading = true;"
            + " reader.onload = () => { file.reading = false;"
            + " file.part = '+' + reader.result.slice(reader.result.indexOf(',') + 1); };"
            + " reader.onerror = () => { file.reading = false; file.part = '!' + reader.error; };"
            + " reader.readAsDataURL(apply(cut, file.blob, [start, file.at])); };"
            + " Object.defineProperty(window, '__nshFiles', { value: Object.freeze({ listen,"
            + " hold: (key, url) => {"
            + " const file = files[url];"
            + " if (!file) return null;"
            + " held[key] = { blob: file.blob, at: 0, part: '', reading: false };"
            + " const name = file.clicked || !last || last.href !== url ? file.name : last.download;"
            + " const named = typeof name === 'string' && name.length <= " + LONGEST_NAME + ";"
            + " return { name: named ? name : '', size: size(file.blob) }; },"
            + " next: (key) => {"
            + " const file = held[key];"
            + " if (!file) return null;"
            + " const part = file.part;"
            + " file.part = '';"
            + " if (typeof part !== 'string' || part.length > " + SAID + ") return '!it gives too much';"
            + " if (!file.reading && part[0] !== '!') {"
            + " if (file.at < size(file.blob)) read(file);"
            + " else if (!part) { delete held[key]; return '.'; } }"
            + " return part; },"
            + " drop: (key) => { delete held[key]; } }) }); })();";

    /** Runs a script in the page. */
    interface Page {
        /** False when there is no page to ask: {@code answer} hears nothing. */
        boolean evaluate(String script, ValueCallback<String> answer);
    }

    /** A file the page keeps for a download. */
    static final class Held {
        /** The clicked link's {@code download}; empty without one. */
        final String name;
        final long size;

        private Held(String name, long size) {
            this.name = name;
            this.size = size;
        }
    }

    private WebPageFiles() {}

    /** A download's key: a page that could guess it could answer in another's place. */
    static String key() {
        return UUID.randomUUID().toString();
    }

    /** The page keeps {@code url}'s file as {@code key}. */
    static String hold(String key, String url) {
        return call("hold", JSONObject.quote(key) + ", " + JSONObject.quote(url));
    }

    /** What {@link #hold} answered; null when the page has no such file (a frame's, one made before the script). */
    static Held held(String answer) {
        try {
            Object said = answer == null || answer.length() > 2 * PART ? null : value(answer);
            if (!(said instanceof JSONObject)) return null;
            JSONObject file = (JSONObject) said;
            long size = file.getLong("size");
            return size < 0 ? null : new Held(name(file.getString("name")), size);
        } catch (JSONException e) {
            return null;
        }
    }

    /**
     * A file name for the one a page gives: its last component, without separators, control and direction characters
     * or a leading dot, at most {@link #NAME_BYTES} with its extension kept; empty when nothing is left.
     */
    static String name(String given) {
        String name = given.substring(Math.max(given.lastIndexOf('/'), given.lastIndexOf('\\')) + 1)
                .replaceAll("[\\p{Cntrl}\\x{80}-\\x{9f}:\\x{61c}\\x{200e}\\x{200f}]", "")
                .replaceAll("[\\x{202a}-\\x{202e}\\x{2066}-\\x{206f}]", "")
                .trim().replaceFirst("^\\.+", "");
        if (bytes(name) <= NAME_BYTES) return name;
        int dot = name.lastIndexOf('.');
        String extension = dot > 0 && bytes(name.substring(dot)) < NAME_BYTES - 4 ? name.substring(dot) : "";
        String stem = name.substring(0, name.length() - extension.length());
        int end = 0;
        for (int left = NAME_BYTES - bytes(extension); end < stem.length(); ) {
            int next = stem.offsetByCodePoints(end, 1);
            left -= bytes(stem.substring(end, next));
            if (left < 0) break;
            end = next;
        }
        return stem.substring(0, end) + extension;
    }

    private static int bytes(String text) {
        return text.getBytes(StandardCharsets.UTF_8).length;
    }

    static String drop(String key) {
        return call("drop", JSONObject.quote(key));
    }

    private static String call(String name, String arguments) {
        return "window.__nshFiles ? window.__nshFiles." + name + "(" + arguments + ") : null";
    }

    private static Object value(String json) throws JSONException {
        return new JSONTokener(json).nextValue();
    }

    /** Reads the file held as {@code key}, on a transfer thread; the page is asked on the UI thread. */
    static final class Stream extends InputStream {
        /** {@code evaluateJavascript}'s answer where nothing holds the file. */
        private static final String NOTHING = "null";

        private final String script;
        private final Page page;
        private final Handler ui;
        private final BlockingQueue<String> answers = new ArrayBlockingQueue<>(1);
        private volatile boolean gone;
        private byte[] part = new byte[0];
        private int at;
        /** What the page may still give: no more than the size it offered. */
        private long left;

        Stream(String key, long size, Page page, Handler ui) {
            this.left = size;
            this.script = call("next", JSONObject.quote(key));
            this.page = page;
            this.ui = ui;
        }

        /** The page answers no more: a read waiting for it fails. */
        void gone() {
            gone = true;
            answers.offer(NOTHING);
        }

        @Override
        public int read() throws IOException {
            byte[] one = new byte[1];
            return read(one, 0, 1) == -1 ? -1 : one[0] & 0xff;
        }

        @Override
        public int read(byte[] into, int offset, int length) throws IOException {
            if (length == 0) return 0;
            while (at == part.length) {
                String next = next();
                if (next.equals(".")) return -1;
                if (next.startsWith("!")) throw new IOException("the page cannot read its file: " + next.substring(1));
                byte[] given = Base64.decode(next.substring(1), Base64.DEFAULT);
                // The script gives neither: an empty part, again and again, would never end the download.
                if (given.length == 0 || given.length > PART) throw new IOException("the page's answer does not read");
                left -= given.length;
                if (left < 0) throw new IOException("the page gives more than the size it said");
                at = 0;
                part = given;
            }
            int count = Math.min(length, part.length - at);
            System.arraycopy(part, at, into, offset, count);
            at += count;
            return count;
        }

        /** The page's next answer that says something. */
        private String next() throws IOException {
            long since = SystemClock.uptimeMillis();
            try {
                while (!gone) {
                    ui.post(() -> {
                        if (gone || !page.evaluate(script, answers::offer)) answers.offer(NOTHING);
                    });
                    String answer = answers.poll(STALLED_MS, TimeUnit.MILLISECONDS);
                    if (answer == null) throw new IOException("the page does not give its file");
                    if (answer.length() > 2 * PART) throw new IOException("the page gives too much at once");
                    Object said = value(answer);
                    if (!(said instanceof String)) break;
                    if (!((String) said).isEmpty()) return (String) said;
                    // After the answer: a process that was frozen meanwhile comes back late with a good one.
                    if (SystemClock.uptimeMillis() - since > STALLED_MS) {
                        throw new IOException("the page does not give its file");
                    }
                    Thread.sleep(ASK_AGAIN_MS);
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                throw new IOException("the download was interrupted");
            } catch (JSONException e) {
                throw new IOException("the page's answer does not read");
            }
            throw new IOException("the page that holds the file is gone");
        }
    }
}
