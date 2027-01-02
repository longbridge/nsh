package com.longbridge.nsh;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.Set;

/** App-owned copies of provider streams, independent of Android for large-file regression tests. */
final class PickedPaths {
    private PickedPaths() {}

    /** Folders within folders copied at most: a provider may name new ones without end. */
    static final int MAX_DEPTH = 128;

    /**
     * Enters folder {@code id} of a provider, {@code open} being the ones it is in; the caller removes it as it
     * leaves. Fails for a folder that is in itself, whose copy would not end, and past {@link #MAX_DEPTH}.
     */
    static void enter(Set<String> open, String id) throws IOException {
        if (open.size() >= MAX_DEPTH) throw new IOException("picked folders nest too deep");
        if (!open.add(id)) throw new IOException("a picked folder holds itself");
    }

    /**
     * All of {@code in}: read into one array of {@code length} when its provider tells one, which may be wrong (0 or
     * less: unknown, and so is one past {@code max}). Fails past {@code max} bytes. The caller owns the stream.
     */
    static byte[] readAll(InputStream in, long length, int max) throws IOException {
        byte[] told = new byte[length > 0 && length <= max ? (int) length : 0];
        int read = 0;
        for (int n; read < told.length && (n = in.read(told, read, told.length - read)) > 0; ) read += n;
        // It ends where it said, or is longer (or shorter) than that.
        int next = in.read();
        if (next < 0 && read == told.length) return told;
        ByteArrayOutputStream out = new ByteArrayOutputStream(Math.min(max, read + 64 * 1024));
        out.write(told, 0, read);
        if (next >= 0) out.write(next);
        byte[] buffer = new byte[64 * 1024];
        for (int n; next >= 0 && out.size() <= max && (n = in.read(buffer)) > 0; ) out.write(buffer, 0, n);
        if (out.size() > max) throw new IOException("larger than " + max + " bytes");
        return out.toByteArray();
    }

    /** The caller owns the stream. Never replaces a file or leaves a partial copy on failure. */
    static void copy(InputStream in, File file) throws IOException {
        copy(in, file, Long.MAX_VALUE);
    }

    /**
     * Copies at most {@code maxBytes} from {@code in} into a new {@code file}, returning the bytes written.
     * The caller owns the stream. Never replaces a file or leaves a partial copy on failure.
     */
    static long copy(InputStream in, File file, long maxBytes) throws IOException {
        if (in == null) throw new IOException("no stream for picked file");
        if (maxBytes < 0) throw new IOException("larger than " + maxBytes + " bytes");
        if (!file.createNewFile()) throw new IOException("duplicate document name");
        boolean complete = false;
        long total = 0;
        try {
            try (FileOutputStream out = new FileOutputStream(file)) {
                byte[] buffer = new byte[64 * 1024];
                for (int n; (n = in.read(buffer)) != -1; ) {
                    if (n > maxBytes - total) throw new IOException("larger than " + maxBytes + " bytes");
                    out.write(buffer, 0, n);
                    total += n;
                }
            }
            complete = true;
            return total;
        } finally {
            if (!complete && !file.delete()) file.deleteOnExit();
        }
    }
}
