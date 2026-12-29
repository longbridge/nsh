package com.longbridge.nsh;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;

/**
 * An export never costs the user a document of theirs ({@link FileExport}). Plain JDK, no Android APIs:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/FileExport.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/FileExportTest.java
 * java -cp target/java-tests com.longbridge.nsh.FileExportTest
 * </pre>
 */
public final class FileExportTest {
    /** A document with {@code content} (null: deleted), which fails to take more than {@code room} bytes. */
    private static final class Document implements FileExport.Target {
        final boolean made;
        final int room;
        String content;
        boolean opened;
        boolean failsOnClose;

        Document(boolean made, String content, int room) {
            this.made = made;
            this.content = content;
            this.room = room;
        }

        @Override
        public boolean made() {
            check("whose it is is asked before it is written", !opened);
            return made;
        }

        @Override
        public OutputStream replace() {
            opened = true;
            content = "";
            return new OutputStream() {
                final ByteArrayOutputStream bytes = new ByteArrayOutputStream();

                @Override
                public void write(int b) throws IOException {
                    if (bytes.size() == room) throw new IOException("no space left");
                    bytes.write(b);
                    content = new String(bytes.toByteArray(), StandardCharsets.UTF_8);
                }

                @Override
                public void close() throws IOException {
                    if (failsOnClose) throw new IOException("not uploaded");
                }
            };
        }

        @Override
        public void delete() {
            content = null;
        }
    }

    /** What went wrong copying {@code from} into {@code to}; null: nothing. */
    private static String copy(File from, Document to) {
        try {
            FileExport.copy(from, to);
            return null;
        } catch (Exception e) {
            return String.valueOf(e.getMessage());
        }
    }

    public static void main(String[] args) throws Exception {
        File file = File.createTempFile("nsh-export", ".txt");
        Files.write(file.toPath(), "report".getBytes(StandardCharsets.UTF_8));
        File missing = new File(file.getPath() + ".gone");

        Document document = new Document(true, "", 100);
        check("a new document gets the file", copy(file, document) == null && "report".equals(document.content));
        document = new Document(false, "an older, longer report", 100);
        check("one chosen to overwrite holds the file alone",
                copy(file, document) == null && "report".equals(document.content));

        // The app's file went away behind the picker.
        document = new Document(false, "the user's", 100);
        check("a missing file is an error", copy(missing, document) != null);
        check("and leaves the user's document as it was", !document.opened && "the user's".equals(document.content));
        document = new Document(true, "", 100);
        check("a document made for a missing file goes again", copy(missing, document) != null && document.content == null);

        // Writing fails half way.
        document = new Document(false, "the user's", 3);
        check("a write error is an error", "no space left".equals(copy(file, document)));
        check("and does not delete the user's document", document.content != null);
        document = new Document(true, "", 3);
        check("a new document cut short goes again", copy(file, document) != null && document.content == null);
        document = new Document(true, "", 100);
        document.failsOnClose = true;
        check("a copy whose end was not written is not whole", "not uploaded".equals(copy(file, document)));

        long shown = 1_700_000_000_000L;
        check("an empty document made since is the export's", FileExport.made(0L, shown + 5000, shown));
        check("also with a time in whole seconds", FileExport.made(0L, shown - 999, shown));
        check("one with something in it is the user's", !FileExport.made(1L, shown + 5000, shown));
        check("an empty one from before is the user's", !FileExport.made(0L, shown - 60_000, shown));
        check("so is one whose size or time is not known",
                !FileExport.made(null, shown, shown) && !FileExport.made(0L, null, shown));
        check("the test's file goes", file.delete());
        System.out.println("FileExportTest: ok");
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
