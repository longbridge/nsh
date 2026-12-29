package com.longbridge.nsh;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.HashMap;
import java.util.Map;
import java.util.UUID;

/**
 * The files that are made once another app opens them ({@link Activities#contentUri}), and which of them are whole. Free
 * of Android types so it is testable on a plain JDK.
 *
 * <p>The app writes such a file where it is served from, so that it is there does not say that it is whole: another app
 * may open it a second time meanwhile, and the process may end half way. While a file is made an empty one beside it
 * says so, which outlives the process.
 */
final class LateFiles {
    private LateFiles() {}

    /** Writes the whole file, waiting for it, and answers whether it could. */
    interface Maker {
        boolean make();
    }

    private static final class Late {
        final File file;
        final Maker maker;
        /** Guarded by this object, which who makes the file holds. */
        boolean made;

        Late(File file, Maker maker) {
            this.file = file;
            this.maker = maker;
        }
    }

    /** The files still to be made, by the key their URI has. */
    private static final Map<Long, Late> files = new HashMap<>();

    static void add(long key, File file, Maker maker) {
        synchronized (files) {
            files.put(key, new Late(file, maker));
        }
    }

    /** Lets go of the maker of {@code key}: a file it did not make by now is not made any more. */
    static void forget(long key) {
        synchronized (files) {
            files.remove(key);
        }
    }

    /** The file of {@code key} if it is still to be made. Keys start over with the process, but not for the same file. */
    private static Late find(long key, File file) {
        synchronized (files) {
            Late late = files.get(key);
            return late != null && late.file.equals(file) ? late : null;
        }
    }

    /** Whether the whole of {@code file} is there now; does not wait. */
    static boolean isMade(long key, File file) {
        return find(key, file) == null && file.isFile() && !mark(file).exists();
    }

    /**
     * Makes {@code file} unless it is whole already, and answers whether it is. Who asks while it is made waits for the
     * same one. What a maker that failed has written goes, and who asks next has it try again.
     */
    static boolean make(long key, File file) {
        Late late = find(key, file);
        if (late == null) return isMade(key, file);
        synchronized (late) {
            if (late.made) return file.isFile();
            File mark = mark(file);
            try {
                // One that is there already is of a process that ended half way.
                mark.createNewFile();
            } catch (IOException e) {
                return false;
            }
            boolean made = false;
            try {
                made = late.maker.make() && file.isFile();
            } finally {
                // The mark stays with a half file that cannot be deleted.
                if (made || file.delete() || !file.exists()) mark.delete();
            }
            late.made = made;
        }
        if (late.made) forget(key);
        return late.made;
    }

    /** The file that says {@code file} is not whole yet. Its name is as long for a name of any length. */
    private static File mark(File file) {
        UUID name = UUID.nameUUIDFromBytes(file.getName().getBytes(StandardCharsets.UTF_8));
        return new File(file.getParentFile(), ".nsh-making-" + name);
    }
}
