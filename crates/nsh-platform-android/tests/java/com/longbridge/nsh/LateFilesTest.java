package com.longbridge.nsh;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Another app never reads the half of a file that is made as it opens it ({@link LateFiles}). Plain JDK, no Android APIs:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/LateFiles.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/LateFilesTest.java
 * java -cp target/java-tests com.longbridge.nsh.LateFilesTest
 * </pre>
 */
public final class LateFilesTest {
    private static File directory;

    public static void main(String[] args) throws Exception {
        directory = Files.createTempDirectory("nsh-late").toFile();
        ExecutorService apps = Executors.newCachedThreadPool();
        try {
            twoReadersGetTheWholeFile(apps);
            aHalfFileIsNeverServed();
            aProcessThatEndedLeavesNoHalfFile();
            aKeyOfAnotherProcessMakesNothing();
            namesOfAnyLengthAreMarked();
        } finally {
            apps.shutdownNow();
        }
        for (File file : directory.listFiles()) check("the test's files go", file.delete());
        check("and its directory", directory.delete());
        System.out.println("LateFilesTest: ok");
    }

    private static void twoReadersGetTheWholeFile(ExecutorService apps) throws Exception {
        File file = new File(directory, "twice.txt");
        CountDownLatch half = new CountDownLatch(1);
        CountDownLatch rest = new CountDownLatch(1);
        AtomicInteger runs = new AtomicInteger();
        LateFiles.add(1, file, () -> {
            runs.incrementAndGet();
            write(file, "half");
            half.countDown();
            await(rest);
            write(file, "half and half");
            return true;
        });
        check("a file is not made before it is asked for", !LateFiles.isMade(1, file) && runs.get() == 0);
        Future<String> first = apps.submit(() -> LateFiles.make(1, file) ? read(file) : null);
        await(half);
        check("half a file is there, and not made", file.isFile() && !LateFiles.isMade(1, file));
        Future<String> second = apps.submit(() -> LateFiles.make(1, file) ? read(file) : null);
        try {
            second.get(200, TimeUnit.MILLISECONDS);
            check("the second reader waits", false);
        } catch (TimeoutException expected) {
            // It does.
        }
        rest.countDown();
        check("the first reads the whole file", "half and half".equals(first.get(5, TimeUnit.SECONDS)));
        check("so does the second", "half and half".equals(second.get(5, TimeUnit.SECONDS)));
        check("which was made once", runs.get() == 1);
        check("and is there for a third", LateFiles.isMade(1, file) && LateFiles.make(1, file) && runs.get() == 1);
    }

    private static void aHalfFileIsNeverServed() {
        File file = new File(directory, "fails.txt");
        AtomicInteger runs = new AtomicInteger();
        LateFiles.add(2, file, () -> {
            write(file, "half");
            if (runs.incrementAndGet() == 2) throw new IllegalStateException("gone wrong");
            return runs.get() == 3;
        });
        check("a maker that fails half way fails the reader", !LateFiles.make(2, file));
        check("and its half goes", !file.exists() && !LateFiles.isMade(2, file));
        try {
            LateFiles.make(2, file);
            check("what a maker throws is thrown", false);
        } catch (IllegalStateException expected) {
            check("and its half goes as well", !file.exists() && !LateFiles.isMade(2, file));
        }
        check("who asks next has it made", LateFiles.make(2, file) && LateFiles.isMade(2, file) && runs.get() == 3);
        File never = new File(directory, "never.txt");
        LateFiles.add(3, never, () -> true);
        check("a maker that says it wrote one it did not fails", !LateFiles.make(3, never));
        LateFiles.forget(3);
        check("a file whose maker is let go of is not made", !LateFiles.make(3, never));
    }

    /** Another process has no makers: what it knows is on the disk. */
    private static void aProcessThatEndedLeavesNoHalfFile() {
        File file = new File(directory, "ended.txt");
        LateFiles.add(4, file, () -> {
            write(file, "half");
            LateFiles.forget(4);
            check("half a file is not whole for the next process", !LateFiles.isMade(4, file) && !LateFiles.make(4, file));
            write(file, "whole");
            return true;
        });
        check("a file is made though its time is up meanwhile", LateFiles.make(4, file));
        check("and whole for the next process", LateFiles.isMade(4, file) && LateFiles.make(4, file));
    }

    private static void aKeyOfAnotherProcessMakesNothing() {
        File file = new File(directory, "mine.txt");
        File other = new File(directory, "other.txt");
        AtomicInteger runs = new AtomicInteger();
        LateFiles.add(5, file, () -> runs.incrementAndGet() > 0);
        check("a key makes its own file only", !LateFiles.make(5, other) && runs.get() == 0);
        write(other, "whole");
        check("the other is served as it is", LateFiles.make(5, other) && runs.get() == 0);
        LateFiles.forget(5);
    }

    private static void namesOfAnyLengthAreMarked() {
        StringBuilder name = new StringBuilder();
        for (int i = 0; i < 250; i++) name.append('n');
        File file = new File(directory, name + ".txt");
        LateFiles.add(6, file, () -> {
            write(file, "whole");
            return true;
        });
        check("a file of the longest name is made", LateFiles.make(6, file));
    }

    private static void write(File file, String text) {
        try {
            Files.write(file.toPath(), text.getBytes(StandardCharsets.UTF_8));
        } catch (IOException e) {
            throw new AssertionError(e);
        }
    }

    private static String read(File file) throws IOException {
        return new String(Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8);
    }

    private static void await(CountDownLatch latch) {
        try {
            check("nobody waits for ever", latch.await(5, TimeUnit.SECONDS));
        } catch (InterruptedException e) {
            throw new AssertionError(e);
        }
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
