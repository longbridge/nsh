package com.longbridge.nsh;

import android.text.Layout;
import android.text.Spanned;
import android.text.SpannableStringBuilder;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.text.style.AbsoluteSizeSpan;
import android.text.style.MetricAffectingSpan;
import java.util.Random;

/**
 * Where the backgrounds and underlines of a line's runs start and end ({@link LineXs}): where Android says, without
 * asking it for each run, which walks the line from its start every time and stalled the main thread on every draw of a
 * long styled line.
 *
 * <p>An instrumentation on a device or emulator, built and run as {@link SelectionGeometryTest} (package
 * {@code com.longbridge.nsh.linexstest}). It prints {@code PASS} or {@code FAIL} per check and {@code ok} when all pass.
 */
public final class LineXsTest extends android.app.Instrumentation {
    private static final String[] WORDS = {"word ", "AVATAR", "To. ", "fi ffl ", "gypsy", " ", "股票 ", "naïve ", "👍", "e\u0301", "1,234.5 ",
            "नमस्ते ", "বাংলা"};
    /** Lines that are left to Android. */
    private static final String[] OTHERS = {"שלום ", "مرحبا ", "\ud83a\udd00\ud83a\udd01 ", "a\tb ", "two\nlines "};

    private final StringBuilder report = new StringBuilder();

    @Override
    public void onCreate(android.os.Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override
    public void onStart() {
        super.onStart();
        report.append("API ").append(android.os.Build.VERSION.SDK_INT).append('\n');
        int[] failed = {0};
        runOnMainSync(() -> {
            failed[0] += run("runs are where Android has them", LineXsTest::sameAsAndroid);
            failed[0] += run("a line that a right to left run goes on to is Android's", LineXsTest::wrappedRightToLeft);
            failed[0] += run("a line is asked for once", LineXsTest::asksOnce);
            failed[0] += run("a line is walked once, as far as it is asked for", LineXsTest::walksAsFarAsAsked);
        });
        report.append(failed[0] == 0 ? "ok" : failed[0] + " failed").append('\n');
        android.os.Bundle result = new android.os.Bundle();
        result.putString(android.app.Instrumentation.REPORT_KEY_STREAMRESULT, report.toString());
        finish(failed[0] == 0 ? android.app.Activity.RESULT_OK : android.app.Activity.RESULT_CANCELED, result);
    }

    private interface Check {
        String run() throws Exception;
    }

    private int run(String what, Check check) {
        String problem;
        try {
            problem = check.run();
        } catch (Throwable t) {
            problem = android.util.Log.getStackTraceString(t);
        }
        report.append(problem == null ? "PASS " : "FAIL ").append(what).append(problem == null ? "" : ": " + problem).append('\n');
        return problem == null ? 0 : 1;
    }

    /** A text of 1 to 24 runs: sizes, weights, letter spacing, backgrounds, lines, inline views, alignment, limits. */
    static Layout random(Random r) {
        int n = 1 + r.nextInt(24);
        boolean others = r.nextInt(4) == 0, spaced = r.nextBoolean(), views = r.nextInt(4) == 0;
        StringBuilder s = new StringBuilder();
        int[] ints = new int[n * 12];
        float[] floats = new float[n * 9];
        java.util.ArrayList<Integer> attached = new java.util.ArrayList<>();
        for (int i = 0; i < n; i++) {
            int o = i * 12, start = s.length();
            if (views && r.nextInt(4) == 0) {
                attached.add(start);
                s.append('\ufffc');
            } else {
                String[] words = others && r.nextInt(3) == 0 ? OTHERS : WORDS;
                for (int k = r.nextInt(3); k >= 0; k--) s.append(words[r.nextInt(words.length)]);
            }
            ints[o] = start;
            ints[o + 1] = s.length();
            ints[o + 2] = r.nextBoolean() ? 400 : 700;
            // Italic, underline, strikethrough, background, hidden.
            ints[o + 3] = r.nextInt(32) & ~8 | (r.nextInt(12) == 0 ? 32 : 0);
            ints[o + 4] = 0xff203040;
            ints[o + 5] = 0xff0000ff;
            ints[o + 6] = ints[o + 7] = ints[o + 11] = -1;
            ints[o + 8] = r.nextInt(4);
            ints[o + 9] = 0x40ff0000;
            ints[o + 10] = r.nextInt(3);
            floats[i * 9] = r.nextInt(3) == 0 ? 11 + r.nextInt(12) : 15;
            floats[i * 9 + 1] = 24;
            floats[i * 9 + 2] = spaced ? r.nextInt(5) * 0.7f - 0.7f : 0;
            floats[i * 9 + 4] = Float.NaN;
            floats[i * 9 + 5] = 3;
            floats[i * 9 + 8] = r.nextInt(8) == 0 ? 4 : 0;
        }
        float[] attachments = new float[attached.size() * 6];
        for (int i = 0; i < attached.size(); i++) {
            attachments[i * 6] = attached.get(i);
            attachments[i * 6 + 1] = 3 + r.nextInt(20);
            attachments[i * 6 + 2] = 12;
            attachments[i * 6 + 4] = -1;
        }
        float density = new float[] {2, 2.625f, 3.5f}[r.nextInt(3)];
        // The layout's direction is in the alignment's high bits.
        int align = r.nextInt(5) | (r.nextInt(8) == 0 ? 0x100 : 0);
        Object prepared = TextLayouts.prepareRuns(s.toString(), ints, floats, new String[0], align,
                r.nextInt(4) == 0 ? 1 + r.nextInt(2) : 0, r.nextInt(4), density, r.nextInt(4) == 0 ? 10 : 0, 0, 0, 0, 0,
                attachments, null, 400, false, 15, 24);
        return (Layout) TextLayouts.layout(prepared, r.nextInt(4) == 0 ? 2000 : 60 + r.nextInt(300), 2000);
    }

    private static String sameAsAndroid() {
        for (int seed = 0; seed < 4000; seed++) {
            Random r = new Random(seed);
            String problem = compare(TextLayouts.drawLayout(random(r)), r);
            if (problem != null) return "text " + seed + ", " + problem;
        }
        return null;
    }

    /** Where a run of {@code layout}, or an offset in one, is not where Android has it, asked for in any order. */
    private static String compare(Layout layout, Random r) {
        Spanned text = (Spanned) layout.getText();
        LineXs xs = new LineXs(layout);
        for (int line = 0; line < layout.getLineCount(); line++) {
            int end = layout.getLineEnd(line);
            java.util.ArrayList<Integer> offsets = new java.util.ArrayList<>();
            for (int at = layout.getLineStart(line), next; at < end; at = next) {
                next = text.nextSpanTransition(at, end, MetricAffectingSpan.class);
                offsets.add(at);
                if (r.nextInt(4) == 0) offsets.add(at + r.nextInt(next - at));
            }
            // Where a background or an underline that goes on to the next line ends.
            if (layout.getLineVisibleEnd(line) < end) offsets.add(layout.getLineVisibleEnd(line));
            if (r.nextInt(4) > 0) java.util.Collections.shuffle(offsets, r);
            for (int at : offsets) {
                float x = xs.x(line, at), android = layout.getPrimaryHorizontal(at);
                if (Math.abs(x - android) > 0.01f) {
                    return "line " + line + ", offset " + at + ": at " + x + ", not " + android;
                }
            }
        }
        return null;
    }

    /** The second line has no right to left character, and still draws "- " to the right of "123". */
    private static String wrappedRightToLeft() {
        TextPaint paint = new TextPaint();
        paint.setTextSize(16);
        String words = "word שלום ";
        SpannableStringBuilder text = new SpannableStringBuilder(words + "- 123 abc");
        int digits = words.length() + 2;
        text.setSpan(new AbsoluteSizeSpan(20), digits, digits + 3, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        for (int width = 40; width < 200; width++) {
            Layout layout = StaticLayout.Builder.obtain(text, 0, text.length(), paint, width).build();
            if (layout.getLineCount() < 2 || layout.getLineStart(1) != words.length()) continue;
            return compare(layout, new Random(width));
        }
        return "no width breaks the line after the right to left word";
    }

    @SuppressWarnings("deprecation") // Only the constructor lets a StaticLayout count what it is asked.
    private static String asksOnce() {
        if (android.os.Build.VERSION.SDK_INT < 29) return null;
        TextPaint paint = new TextPaint();
        paint.setTextSize(16);
        SpannableStringBuilder runs = new SpannableStringBuilder();
        for (int i = 0; i < 128; i++) {
            runs.append("w", new AbsoluteSizeSpan(12 + i % 2), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        int[] asked = {0};
        Layout line = new StaticLayout(runs, paint, 4096, Layout.Alignment.ALIGN_NORMAL, 1, 0, false) {
            @Override public float getPrimaryHorizontal(int offset) {
                asked[0]++;
                return super.getPrimaryHorizontal(offset);
            }
        };
        LineXs xs = new LineXs(line);
        for (int draw = 0; draw < 2; draw++) for (int i = 0; i < 128; i++) xs.x(0, i);
        return asked[0] <= 1 ? null : "asked " + asked[0] + " times for 128 runs";
    }

    /** One underlined word near the start of a long line takes the runs before it, not the whole line. */
    private static String walksAsFarAsAsked() {
        if (android.os.Build.VERSION.SDK_INT < 29) return null;
        int[] measured = {0};
        final class Run extends MetricAffectingSpan {
            @Override public void updateMeasureState(TextPaint paint) {
                measured[0]++;
            }

            @Override public void updateDrawState(TextPaint paint) {}
        }
        TextPaint paint = new TextPaint();
        paint.setTextSize(16);
        SpannableStringBuilder runs = new SpannableStringBuilder();
        for (int i = 0; i < 128; i++) runs.append("w", new Run(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        Layout line = StaticLayout.Builder.obtain(runs, 0, runs.length(), paint, 4096).build();
        LineXs xs = new LineXs(line);
        xs.x(0, 0);
        measured[0] = 0;
        xs.x(0, 2);
        if (measured[0] != 2) return measured[0] + " runs measured for the third";
        for (int draw = 0; draw < 2; draw++) for (int i = 127; i >= 0; i--) xs.x(0, i);
        return measured[0] == 127 ? null : measured[0] + " runs measured for the 127 before the last";
    }
}
