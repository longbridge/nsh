package com.longbridge.nsh;

import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InterruptedIOException;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/** {@code ImageBytes}: images of any length and with any header, as a server or another app may send them. */
public final class ImageBytesTest {
    /** A stream that never ends, and counts what was read of it. */
    private static final class Endless extends InputStream {
        long read;

        @Override
        public int read() {
            read++;
            return 7;
        }

        @Override
        public int read(byte[] buffer, int offset, int length) {
            read += length;
            return length;
        }
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }

    private static ImageBytes.TooLarge refused(InputStream in, long limit, long length) throws IOException {
        try {
            ImageBytes.read(in, limit, length, read -> {});
        } catch (ImageBytes.TooLarge e) {
            return e;
        }
        throw new AssertionError("read past the limit");
    }

    private static byte[] png(Object... chunks) {
        ByteBuffer out = ByteBuffer.allocate(1024);
        out.put(new byte[] {(byte) 0x89, 'P', 'N', 'G', '\r', '\n', 0x1a, '\n'});
        for (int i = 0; i < chunks.length; i += 2) {
            int length = (Integer) chunks[i + 1];
            out.putInt(length).put(((String) chunks[i]).getBytes(StandardCharsets.US_ASCII));
            // Its data and checksum, when it has the length it says.
            if (length >= 0 && length < 256) out.put(new byte[length + 4]);
        }
        return Arrays.copyOf(out.array(), out.position());
    }

    public static void main(String[] args) throws Exception {
        byte[] bytes = new byte[100_000];
        Arrays.fill(bytes, (byte) 3);
        List<Long> progress = new ArrayList<>();
        check("a stream reads whole", Arrays.equals(bytes,
                ImageBytes.read(new ByteArrayInputStream(bytes), ImageBytes.MAX_BYTES, 0, progress::add)));
        check("its progress ends at its size", progress.get(progress.size() - 1) == bytes.length);
        for (long told : new long[] {-1, 10, bytes.length}) {
            check("whatever length it declares: " + told, Arrays.equals(bytes,
                    ImageBytes.read(new ByteArrayInputStream(bytes), bytes.length, told, read -> {})));
        }
        check("one byte over the limit is too large",
                refused(new ByteArrayInputStream(bytes), bytes.length - 1, 0).size == bytes.length);

        // The last waiter cancels a read on a stream that ignores interrupts.
        ByteArrayInputStream cancelled = new ByteArrayInputStream(bytes);
        progress.clear();
        try {
            ImageBytes.read(cancelled, ImageBytes.MAX_BYTES, 0, read -> {
                progress.add(read);
                Thread.currentThread().interrupt();
            });
            throw new AssertionError("finished a cancelled read");
        } catch (InterruptedIOException expected) {
            check("no further read after cancellation", cancelled.available() == bytes.length - progress.get(0));
        } finally {
            Thread.interrupted();
        }

        // An endless body is given up at the limit, not read on.
        Endless endless = new Endless();
        ImageBytes.TooLarge over = refused(endless, 1 << 20, 0);
        check("it says so: " + over.getMessage(), over.getMessage().equals("larger than 1048576 bytes"));
        check("read " + endless.read, over.size == endless.read && endless.read <= (1 << 20) + (1 << 15));
        // A declared length over the limit: nothing is read, and the size told is the declared one.
        Endless declared = new Endless();
        check("the declared size is told", refused(declared, 1 << 20, 5L << 30).size == 5L << 30);
        check("nothing is read of it", declared.read == 0);
        // As much as the limit of `nsh_core::image::loader`.
        check("the limit is the loader's", ImageBytes.MAX_BYTES == 67_108_864);

        check("a PNG with acTL is animated", ImageBytes.animated(png("IHDR", 13, "acTL", 8, "IDAT", 4)));
        check("acTL after the first IDAT is not read", !ImageBytes.animated(png("IHDR", 13, "IDAT", 4, "acTL", 8)));
        check("a PNG without one is still", !ImageBytes.animated(png("IHDR", 13, "tEXt", 20)));
        // Lengths that end past the file, among them those `12 + length` overflows an int with.
        for (int length : new int[] {Integer.MAX_VALUE, 0x7ffffff5, 0x7ffffff4, 0x7ffffff3, 4096, -1, Integer.MIN_VALUE}) {
            check("a chunk of " + length, !ImageBytes.animated(png("tEXt", length, "tEXt", 40)));
            check("a second chunk of " + length, !ImageBytes.animated(png("IHDR", 13, "tEXt", length, "tEXt", 40)));
        }
        byte[] whole = png("IHDR", 13, "acTL", 8);
        for (int end = 0; end < whole.length; end++) ImageBytes.animated(Arrays.copyOf(whole, end));
        check("a GIF is animated", ImageBytes.animated("GIF89a\0".getBytes(StandardCharsets.US_ASCII)));
        System.out.println("ImageBytesTest: ok");
    }
}
