package com.longbridge.nsh;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.RandomAccessFile;
import java.nio.file.Files;
import java.util.Arrays;

/** Run with -Xmx32m: copying a 513 MiB provider stream must not require a file-sized buffer. */
public final class PickedPathsTest {
    /** A stream of {@code size} bytes counting up from 0, in pieces of at most 1000. */
    private static InputStream counting(long size) {
        return new InputStream() {
            long at = 0;
            public int read() { return at == size ? -1 : (int) (at++ & 0xff); }
            public int read(byte[] buffer, int offset, int length) {
                if (at == size) return -1;
                int count = (int) Math.min(Math.min(size - at, length), 1000);
                for (int i = 0; i < count; i++) buffer[offset + i] = (byte) (at++ & 0xff);
                return count;
            }
        };
    }

    /** What a provider says of a length may be right, short, long, or missing: the bytes are the stream's. */
    private static void readsWhateverLengthIsTold() throws Exception {
        for (long size : new long[] {0, 1, 1000, 1001, 200_000}) {
            for (long told : new long[] {-1, 0, 1, size - 1, size, size + 1, size + 5000, Long.MAX_VALUE}) {
                byte[] bytes = PickedPaths.readAll(counting(size), told, 1 << 20);
                if (bytes.length != size) throw new AssertionError(size + " told " + told + ": " + bytes.length);
                for (int i = 0; i < bytes.length; i++) {
                    if (bytes[i] != (byte) i) throw new AssertionError(size + " told " + told + ": byte " + i);
                }
            }
        }
        if (PickedPaths.readAll(counting(5000), 100, 5000).length != 5000) throw new AssertionError("at the limit");
        for (long told : new long[] {-1, 4999, 5000, 5001, Long.MAX_VALUE}) {
            try {
                PickedPaths.readAll(counting(5001), told, 5000);
                throw new AssertionError("over the limit, told " + told);
            } catch (IOException expected) {}
        }
        try {
            PickedPaths.readAll(counting(Long.MAX_VALUE), -1, 1 << 20);
            throw new AssertionError("an endless stream was read");
        } catch (IOException expected) {}
    }

    private static void foldersEnd() throws Exception {
        java.util.Set<String> open = new java.util.HashSet<>();
        PickedPaths.enter(open, "a");
        PickedPaths.enter(open, "b");
        try {
            PickedPaths.enter(open, "a");
            throw new AssertionError("a folder within itself was entered");
        } catch (IOException expected) {}
        // Left, the same folder may come again beside it.
        open.remove("b");
        PickedPaths.enter(open, "b");
        try {
            for (int i = 0; ; i++) PickedPaths.enter(open, "deeper " + i);
        } catch (IOException expected) {}
        if (open.size() != PickedPaths.MAX_DEPTH) throw new AssertionError("depth " + open.size());
    }

    private static void copyEnforcesByteBudget() throws Exception {
        File directory = Files.createTempDirectory("nsh-picked-paths-budget-").toFile();
        File exact = new File(directory, "exact.bin");
        File multiChunk = new File(directory, "multi-chunk.bin");
        File overSmall = new File(directory, "over-small.bin");
        File overMulti = new File(directory, "over-multi.bin");
        File empty = new File(directory, "empty.bin");
        File overZero = new File(directory, "over-zero.bin");
        File negative = new File(directory, "negative.bin");
        try {
            long written = PickedPaths.copy(counting(4096), exact, 4096);
            if (written != 4096 || exact.length() != 4096) {
                throw new AssertionError("exact boundary copy failed: " + written);
            }
            byte[] bytes = Files.readAllBytes(exact.toPath());
            for (int i = 0; i < bytes.length; i++) {
                if (bytes[i] != (byte) i) throw new AssertionError("exact boundary byte " + i + " differs");
            }
            long multiWritten = PickedPaths.copy(counting(100_000), multiChunk, 100_000);
            if (multiWritten != 100_000 || multiChunk.length() != 100_000) {
                throw new AssertionError("multi-chunk exact copy failed: " + multiWritten);
            }
            try {
                PickedPaths.copy(counting(4097), overSmall, 4096);
                throw new AssertionError("over-limit small copy accepted");
            } catch (IOException expected) {}
            if (overSmall.exists()) throw new AssertionError("partial small copy left behind");
            try {
                PickedPaths.copy(counting(100_001), overMulti, 100_000);
                throw new AssertionError("over-limit multi-chunk copy accepted");
            } catch (IOException expected) {}
            if (overMulti.exists()) throw new AssertionError("partial multi-chunk copy left behind");
            if (PickedPaths.copy(counting(0), empty, 0) != 0 || empty.length() != 0) {
                throw new AssertionError("zero-byte copy at zero budget failed");
            }
            try {
                PickedPaths.copy(counting(1), overZero, 0);
                throw new AssertionError("non-empty copy at zero budget accepted");
            } catch (IOException expected) {}
            if (overZero.exists()) throw new AssertionError("partial copy at zero budget left behind");
            try {
                PickedPaths.copy(counting(0), negative, -1);
                throw new AssertionError("negative budget accepted");
            } catch (IOException expected) {}
            if (negative.exists()) throw new AssertionError("file created for negative budget");
        } finally {
            Files.deleteIfExists(exact.toPath());
            Files.deleteIfExists(multiChunk.toPath());
            Files.deleteIfExists(overSmall.toPath());
            Files.deleteIfExists(overMulti.toPath());
            Files.deleteIfExists(empty.toPath());
            Files.deleteIfExists(overZero.toPath());
            Files.deleteIfExists(negative.toPath());
            Files.delete(directory.toPath());
        }
    }

    public static void main(String[] args) throws Exception {
        readsWhateverLengthIsTold();
        foldersEnd();
        copyEnforcesByteBudget();
        File directory = Files.createTempDirectory("nsh-picked-paths-").toFile();
        File file = new File(directory, "large file.bin");
        long size = 513L * 1024 * 1024 + 17;
        try {
            InputStream generated = new InputStream() {
                long left = size;
                public int read() { if (left == 0) return -1; left--; return 90; }
                public int read(byte[] buffer, int offset, int length) {
                    if (left == 0) return -1;
                    int count = (int) Math.min(left, length);
                    Arrays.fill(buffer, offset, offset + count, (byte) 90);
                    left -= count;
                    return count;
                }
            };
            PickedPaths.copy(generated, file);
            if (file.length() != size) throw new AssertionError("large file truncated");
            try (RandomAccessFile read = new RandomAccessFile(file, "r")) {
                read.seek(size - 1);
                if (read.read() != 90) throw new AssertionError("last byte differs");
            }
            try {
                PickedPaths.copy(new ByteArrayInputStream(new byte[0]), file);
                throw new AssertionError("existing file overwritten");
            } catch (IOException expected) {}
            if (file.length() != size) throw new AssertionError("existing file changed");
            Files.delete(file.toPath());
            try {
                PickedPaths.copy(new InputStream() {
                    public int read() throws IOException { throw new IOException("provider disconnected"); }
                }, file);
                throw new AssertionError("failed stream accepted");
            } catch (IOException expected) {}
            if (file.exists()) throw new AssertionError("partial copy left behind");
            try {
                PickedPaths.copy(null, file);
                throw new AssertionError("missing stream accepted");
            } catch (IOException expected) {}
            System.out.println("PickedPathsTest: 513 MiB streamed with 32 MiB heap; failure cleanup passed");
        } finally {
            Files.deleteIfExists(file.toPath());
            Files.delete(directory.toPath());
        }
    }
}
