package com.longbridge.nsh;

import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * Copies one of the app's own files into the document the user chose for it ({@code export_file}, {@link Picker}).
 * Free of Android types so it is testable on a plain JDK.
 *
 * <p>The system's picker also lets the user choose a document that is there already. Nothing of it changes before
 * the app's file is open: that may be gone by then (its cache was cleared behind the picker, or the process taken
 * away). A document that could not be written is taken back, rather than left empty or cut short where the user
 * saves things, but only one made for this export: whatever else the user chose stays.
 */
final class FileExport {
    private FileExport() {}

    /** The document, as its provider has it. */
    interface Target {
        /** Whether it was made for this export ({@link FileExport#made}); asked before anything is written. */
        boolean made();

        /** A stream that replaces what is in it. */
        OutputStream replace() throws Exception;

        void delete() throws Exception;
    }

    /** Copies {@code from} into {@code to}; throws why the copy is not whole. */
    static void copy(File from, Target to) throws Exception {
        boolean made = to.made();
        try (InputStream in = new FileInputStream(from)) {
            // Closed before the copy counts as whole: some providers write only then.
            try (OutputStream out = to.replace()) {
                byte[] buffer = new byte[64 * 1024];
                for (int n; (n = in.read(buffer)) != -1; ) out.write(buffer, 0, n);
            }
        } catch (Exception e) {
            if (made) {
                try {
                    to.delete();
                } catch (Exception kept) {
                    e.addSuppressed(kept);
                }
            }
            throw e;
        }
    }

    /** Providers may keep times in whole seconds, some in two. */
    private static final long CLOCK_MS = 2000;

    /**
     * Whether a document of {@code size} bytes last changed at {@code modified} was made by the picker shown at
     * {@code shown} (milliseconds since 1970): it is empty and no older. The picker does not say. One whose provider
     * tells neither ({@code null}) counts as the user's.
     */
    static boolean made(Long size, Long modified, long shown) {
        return size != null && size == 0 && modified != null && modified >= shown - CLOCK_MS;
    }
}
