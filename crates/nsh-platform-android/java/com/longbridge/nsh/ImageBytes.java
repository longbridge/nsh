package com.longbridge.nsh;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InterruptedIOException;
import java.nio.charset.StandardCharsets;
import java.util.function.LongConsumer;

/**
 * An encoded image's bytes: read up to a limit, and told apart by their header. They come from the network and from
 * other apps, so neither their number nor their contents are to be trusted. No Android class: the JVM tests load it.
 */
final class ImageBytes {
    /** The largest response or file {@link Images} reads: {@code nsh_core::image::loader::MAX_BYTES}. */
    static final long MAX_BYTES = 64L << 20;

    /** The most reserved for a length that was only declared: more is taken as the bytes come. */
    private static final int MAX_RESERVED = 8 << 20;

    private ImageBytes() {}

    /** More bytes than the limit. */
    static final class TooLarge extends IOException {
        /** The size the source declared, else the bytes read when it passed the limit: the source has more. */
        final long size;

        TooLarge(long limit, long size) {
            super("larger than " + limit + " bytes");
            this.size = size;
        }
    }

    /**
     * The bytes of {@code in}, which the caller closes. Stops with {@link TooLarge} once they are over {@code limit}, or
     * at once when {@code length}, what the source declares (0 or less: nothing), is.
     *
     * @param progress hears the bytes read so far after each piece
     */
    static byte[] read(InputStream in, long limit, long length, LongConsumer progress) throws IOException {
        if (length > limit) throw new TooLarge(limit, length);
        ByteArrayOutputStream out =
                new ByteArrayOutputStream(length > 0 ? (int) Math.min(length, MAX_RESERVED) : 1 << 16);
        byte[] buffer = new byte[1 << 15];
        while (true) {
            // File and content streams may ignore the interrupt from Download.cancel.
            if (Thread.currentThread().isInterrupted()) throw new InterruptedIOException("cancelled");
            int n = in.read(buffer);
            if (n <= 0) break;
            long read = (long) out.size() + n;
            if (read > limit) throw new TooLarge(limit, read);
            out.write(buffer, 0, n);
            progress.accept(read);
        }
        return out.toByteArray();
    }

    /** GIF, animated WebP (VP8X with the animation flag) or APNG (acTL). */
    static boolean animated(byte[] b) {
        if (b.length > 6 && b[0] == 'G' && b[1] == 'I' && b[2] == 'F') return true;
        if (b.length > 21 && b[0] == 'R' && b[1] == 'I' && b[2] == 'F' && b[3] == 'F'
                && b[8] == 'W' && b[9] == 'E' && b[10] == 'B' && b[11] == 'P'
                && b[12] == 'V' && b[13] == 'P' && b[14] == '8' && b[15] == 'X') {
            return (b[20] & 0x02) != 0;
        }
        if (b.length > 8 && (b[0] & 0xff) == 0x89 && b[1] == 'P' && b[2] == 'N' && b[3] == 'G') {
            // acTL comes before the first IDAT.
            for (int i = 8; i + 8 < b.length; ) {
                int length = ((b[i] & 0xff) << 24) | ((b[i + 1] & 0xff) << 16) | ((b[i + 2] & 0xff) << 8) | (b[i + 3] & 0xff);
                String type = new String(b, i + 4, 4, StandardCharsets.US_ASCII);
                if (type.equals("acTL")) return true;
                // A chunk that says it ends past the file has none after it, and would overflow `i`.
                if (type.equals("IDAT") || length < 0 || length > b.length - i - 12) return false;
                i += 12 + length;
            }
        }
        return false;
    }
}
