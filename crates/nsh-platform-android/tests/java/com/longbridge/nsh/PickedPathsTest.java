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

    private static void copyIntoFolderRemovesEmptyFolderOnFailure() throws Exception {
        File directory = Files.createTempDirectory("nsh-picked-paths-folder-").toFile();
        File missingStreamDir = new File(directory, "missing-stream");
        File missingStreamFile = new File(missingStreamDir, "file.bin");
        File failedDir = new File(directory, "failed");
        File failedFile = new File(failedDir, "file.bin");
        File okDir = new File(directory, "ok");
        File okFile = new File(okDir, "file.bin");
        try {
            try {
                PickedPaths.copyIntoFolder(null, missingStreamDir, missingStreamFile);
                throw new AssertionError("missing stream accepted");
            } catch (IOException expected) {}
            if (missingStreamDir.exists()) throw new AssertionError("folder created for missing stream");

            try {
                PickedPaths.copyIntoFolder(new InputStream() {
                    public int read() throws IOException { throw new IOException("provider disconnected"); }
                }, failedDir, failedFile);
                throw new AssertionError("failed stream accepted");
            } catch (IOException expected) {}
            if (failedFile.exists()) throw new AssertionError("partial copy left behind");
            if (failedDir.exists()) throw new AssertionError("empty folder left behind after failed copy");

            PickedPaths.copyIntoFolder(counting(4096), okDir, okFile);
            if (okFile.length() != 4096) throw new AssertionError("folder copy length: " + okFile.length());

            try {
                PickedPaths.copyIntoFolder(counting(16), okDir, new File(okDir, "other.bin"));
                throw new AssertionError("existing folder reused");
            } catch (IOException expected) {}
            if (!okDir.exists() || !okFile.exists() || okFile.length() != 4096) {
                throw new AssertionError("pre-existing folder modified on collision");
            }
        } finally {
            Files.deleteIfExists(missingStreamFile.toPath());
            Files.deleteIfExists(missingStreamDir.toPath());
            Files.deleteIfExists(failedFile.toPath());
            Files.deleteIfExists(failedDir.toPath());
            Files.deleteIfExists(okFile.toPath());
            Files.deleteIfExists(okDir.toPath());
            Files.delete(directory.toPath());
        }
    }

    public static void main(String[] args) throws Exception {
        readsWhateverLengthIsTold();
        foldersEnd();
        copyIntoFolderRemovesEmptyFolderOnFailure();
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
