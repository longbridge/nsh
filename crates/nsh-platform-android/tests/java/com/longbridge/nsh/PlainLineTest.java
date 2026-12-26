package com.longbridge.nsh;

import android.text.Layout;
import android.text.StaticLayout;
import java.util.Arrays;

/**
 * A text in one style that fits its box is a {@code PlainLine}, without spans or line breaking. It is the same text as
 * the {@code StaticLayout} of its runs ({@code TextLayouts.prepareRuns}): its measured sizes, its line, carets, hits,
 * ranges and ink, and its pixels. So is one that is cut with an ellipsis at the end of its only line. Where a text does
 * not fit otherwise, and for any other text, such as one that may wrap, that layout is still made.
 *
 * <p>An instrumentation on a device or emulator, built and run as {@link SelectionGeometryTest} (package
 * {@code com.longbridge.nsh.plainlinetest}). It prints {@code PASS} or {@code FAIL} per check and {@code ok} when all
 * pass.
 */
public final class PlainLineTest extends android.app.Instrumentation {
    /** Texts with no place to wrap, plain lines on any number of lines. */
    private static final String[] PLAIN = {"+1,234.56", "(-12.34%)", "A", "股", "AVATAR,To.fi", "naïvecafé", "e\u0301a\u030a",
            "Привет,мир", "नमस्ते", "a\u00a0b", "3<4&&5>2", "€£¥₿→✓", "2026-12-26", "12/26", "15:30:00", "well-", "—",
            "฿1,234.56", "a\u2007b", "a\u00a0",
            // One that wraps where {@code TextLayouts.wraps} does not look.
            "ab!cd",
            // The longest there is ({@code PLAIN_EMS}).
            "Fourteen_chars"};
    /** Texts with a place to wrap, which are plain lines only on a single line with an ellipsis at its end. */
    private static final String[] WRAPS = {"Two words", "AVATAR To. fi", "腾讯控股 00700", "ＡＢＣ，１２３", "naïve café",
            "e\u0301 a\u030a", "Привет, мир", "ไทย", "ไทย ภาษา", "नमस्ते दु", "3 < 4 && 5 > 2", "€ £ ¥ ₿ → ✓", "100 shares", "买入",
            "カナ", "한글", "BRK-B", "USD/HKD", "HK|US", "09:30–16:00", "ລາວ", "မြန်မာ", "ខ្មែរ",
            "a\u2009b", "Fourteen chars", "八个汉字长的文字"};
    /** Texts that are no plain lines, on a single line either. */
    private static final String[] RUNS = {"", "two\nlines", "a\tb", "مرحبا", "שלום 12", "OK👍", "a\u200fb", "a\u2028b", "a\u200bb",
            " led, trailed ", "   ", "so\u00adft"};
    /** Longer than {@code PLAIN_EMS}, the first by a letter. */
    private static final String[] LONG = {"Fifteen_letters", "A title that may well wrap", "一行里多半放不下的较长标题文字"};
    /** Longer ones, which are plain lines where they are cut on their only line. */
    private static final String[] CUT = {"A name of twenty letters or more", "长桥证券（香港）有限公司 02588", "Cache layer for the  catalogue",
            "WAVE To. AVATAR fi ffl Ty", "a\u00a0b\u00a0c no\u00a0break", "Привет, мир и все остальные", "ภาษาไทย ที่ยาวกว่ากล่อง", "नमस्ते दुनिया कैसे हो",
            "1,234,567.89 USD (+12.34%)", "e\u0301 a\u030a e\u0301 a\u030a e\u0301 a\u030a", "Supercalifragilisticexpialidocious",
            "   Hello world", "❤\ufe0f ✓\ufe0f 1234567890",
            // The longest there are ({@code CUT_LENGTH}).
            "Sixty-four characters with spaces between the words, to the last", "六十四个汉字".repeat(10) + "到此为止"};
    private static final int[] ALIGNS = {TextLayouts.ALIGN_AUTO, TextLayouts.ALIGN_LEFT, TextLayouts.ALIGN_CENTER,
            TextLayouts.ALIGN_RIGHT};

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
        int failed = 0;
        failed += run("a plain line is what its runs lay out to", PlainLineTest::sameAsRuns);
        failed += run("its styles are its runs'", PlainLineTest::styles);
        failed += run("a text that does not fit wraps and ellipsizes", PlainLineTest::doesNotFit);
        failed += run("a line is cut as its runs are", PlainLineTest::cut);
        failed += run("any other text is laid out from its runs", PlainLineTest::otherTexts);
        report.append(failed == 0 ? "ok" : failed + " failed").append('\n');
        android.os.Bundle result = new android.os.Bundle();
        result.putString(android.app.Instrumentation.REPORT_KEY_STREAMRESULT, report.toString());
        finish(failed == 0 ? android.app.Activity.RESULT_OK : android.app.Activity.RESULT_CANCELED, result);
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

    /** One text's arguments to {@code TextLayouts.prepare}. */
    private static final class Text {
        final String text;
        float size = 15, lineHeight = 20, density = 2.625f, spacing, indent, shadow, shift;
        /** The paragraph's line height where it is not the run's own; negative: the run's. */
        float strutLineHeight = -1;
        float[] attachments = new float[0];
        /** The paragraph's strut where it is not the run's own style. */
        float strutSize;
        int strutWeight = 400;
        int weight = 400, flags, color = 0xff203040, align, maxLines, ellipsize;
        String features, axes, family;

        Text(String text) {
            this.text = text;
        }

        Object prepare(boolean runs) {
            java.util.ArrayList<String> strings = new java.util.ArrayList<>();
            int[] ints = {0, text.length(), weight, flags, color, 0, index(strings, family), index(strings, features), 0, 0, 0,
                    index(strings, axes)};
            float[] floats = {size, lineHeight, spacing, 0, 0, 0, 0, 0, shift};
            String[] names = strings.toArray(new String[0]);
            int shade = shadow > 0 ? 0x80ff0000 : 0;
            float strut = strutLineHeight < 0 ? lineHeight : strutLineHeight;
            return runs
                    ? TextLayouts.prepareRuns(text, ints, floats, names, align, maxLines, ellipsize, density, indent, shade,
                            1, 2, shadow, attachments, family,
                            strutSize > 0 ? strutWeight : weight, (flags & 1) != 0, strutSize > 0 ? strutSize : size,
                            strut)
                    : TextLayouts.prepare(text, ints, floats, names, align, maxLines, ellipsize, density, indent, shade,
                            1, 2, shadow, attachments, family,
                            strutSize > 0 ? strutWeight : weight, (flags & 1) != 0, strutSize > 0 ? strutSize : size,
                            strut);
        }

        private static int index(java.util.List<String> strings, String s) {
            if (s == null) return -1;
            strings.add(s);
            return strings.size() - 1;
        }

        @Override
        public String toString() {
            return "\"" + text + "\" " + size + "/" + lineHeight + " at " + density + ", weight " + weight + ", flags " + flags
                    + ", align " + align + ", lines " + maxLines + ", ellipsis " + ellipsize;
        }
    }

    /** Every text that can be a plain line, on as many lines as it can be one. */
    private static java.util.List<Text> plain() {
        java.util.List<Text> all = new java.util.ArrayList<>();
        for (String text : PLAIN) all.add(new Text(text));
        for (String text : WRAPS) {
            Text t = new Text(text);
            t.maxLines = 1;
            all.add(t);
        }
        return all;
    }

    private static float width(long size) {
        return Float.intBitsToFloat((int) (size >>> 32));
    }

    /** What differs between {@code t} prepared plainly and from its runs, in a box {@code extra} dp wider than it. */
    private static String compare(Text t, float extra, boolean pixels) {
        Object plain = t.prepare(false), runs = t.prepare(true);
        long size = TextLayouts.measure(plain, Float.NaN), expected = TextLayouts.measure(runs, Float.NaN);
        if (size != expected) return t + ": measures " + size(size) + ", not " + size(expected);
        float box = width(size) + extra;
        size = TextLayouts.measure(plain, box);
        expected = TextLayouts.measure(runs, box);
        if (size != expected) return t + ": measures " + size(size) + " in " + box + ", not " + size(expected);
        Layout a = (Layout) TextLayouts.layout(plain, box, 100), b = (Layout) TextLayouts.layout(runs, box, 100);
        if (a instanceof StaticLayout) return t + ": is not a plain line";
        return compare(t, a, b, box, pixels);
    }

    /** What differs between its layouts {@code a} and {@code b} in a box {@code box} dp wide. */
    private static String compare(Text t, Layout a, Layout b, float box, boolean pixels) {
        float d = t.density;
        float[] line = TextLayouts.lines(a, d), other = TextLayouts.lines(b, d);
        if (!Arrays.equals(line, other)) return t + ": line " + Arrays.toString(line) + ", not " + Arrays.toString(other);
        int length = t.text.length();
        for (int i = 0; i <= length; i++) {
            float[] x = TextLayouts.caretRect(a, i, false, d), y = TextLayouts.caretRect(b, i, false, d);
            if (!near(x, y)) return t + ": caret " + i + " at " + Arrays.toString(x) + ", not " + Arrays.toString(y);
        }
        for (float x = -5; x < box + 5; x += 3.7f) {
            long x1 = TextLayouts.hitTest(a, x, 8, d), x2 = TextLayouts.hitTest(b, x, 8, d);
            if (x1 != x2) return t + ": " + x + " hits " + TextLayouts.hitOffset(x1) + ", not " + TextLayouts.hitOffset(x2);
        }
        float[] r1 = TextLayouts.rangeRects(a, 0, length, d), r2 = TextLayouts.rangeRects(b, 0, length, d);
        if (!near(r1, r2)) return t + ": range " + Arrays.toString(r1) + ", not " + Arrays.toString(r2);
        float[] k1 = TextBox.ink(a, TextLayouts.drawLayout(a), 1), k2 = TextBox.ink(b, TextLayouts.drawLayout(b), 1);
        if (!Arrays.equals(k1, k2)) return t + ": ink " + Arrays.toString(k1) + ", not " + Arrays.toString(k2);
        if (TextLayouts.shownLines(a) != TextLayouts.shownLines(b)) return t + ": shows " + TextLayouts.shownLines(a) + " lines";
        if (!pixels) return null;
        for (int start = 0; start < length; start++) {
            r1 = TextLayouts.rangeRects(a, start, Math.min(length, start + 2), d);
            r2 = TextLayouts.rangeRects(b, start, Math.min(length, start + 2), d);
            if (!near(r1, r2)) return t + ": range from " + start + " " + Arrays.toString(r1) + ", not " + Arrays.toString(r2);
        }
        if (!draw(a, false).sameAs(draw(b, false))) return t + ": other pixels";
        return draw(a, true).sameAs(draw(b, true)) ? null : t + ": covers other pixels";
    }

    private static boolean near(float[] a, float[] b) {
        if (a.length != b.length) return false;
        for (int i = 0; i < a.length; i++) if (Math.abs(a[i] - b[i]) > 0.001f) return false;
        return true;
    }

    private static String size(long size) {
        return width(size) + "x" + Float.intBitsToFloat((int) size);
    }

    private static android.graphics.Bitmap draw(Layout l, boolean coverage) {
        android.graphics.Bitmap b = android.graphics.Bitmap.createBitmap(700, 160, android.graphics.Bitmap.Config.ARGB_8888);
        android.graphics.Canvas canvas = new android.graphics.Canvas(b);
        canvas.translate(20, 30);
        if (coverage) TextLayouts.drawCoverage(TextLayouts.drawLayout(l), canvas);
        else TextLayouts.drawLayout(l).draw(canvas);
        return b;
    }

    private static String sameAsRuns() {
        for (Text plain : plain()) for (float density : new float[] {2, 2.625f, 2.75f, 3.5f}) {
            for (float size : new float[] {9.5f, 12, 15, 17.3f, 28}) for (float height : new float[] {0, 0.8f, 1.2f, 1.47f}) {
                for (int align : ALIGNS) {
                    Text t = new Text(plain.text);
                    t.maxLines = plain.maxLines;
                    t.density = density;
                    t.size = size;
                    t.lineHeight = size * height;
                    t.align = align;
                    String problem = compare(t, 0, false);
                    if (problem == null) problem = compare(t, 31.3f, density == 2.625f);
                    if (problem != null) return problem;
                }
            }
        }
        return null;
    }

    private static String styles() {
        for (Text plain : plain()) for (int weight : new int[] {100, 400, 500, 700, 900}) for (int italic = 0; italic < 2; italic++) {
            for (int style = 0; style < 11; style++) {
                Text t = new Text(plain.text);
                t.maxLines = plain.maxLines;
                t.weight = weight;
                t.flags = italic;
                t.align = TextLayouts.ALIGN_RIGHT;
                if (style == 1) t.shadow = 3;
                if (style == 2) t.features = "'tnum' 1";
                if (style == 3) t.family = "serif";
                if (style == 4) t.color = 0x40ff0000;
                if (style == 5) t.maxLines = 1;
                if (style == 6) t.strutSize = 11.3f;
                if (style == 7) {
                    t.strutSize = 24;
                    t.strutWeight = 700;
                }
                // The run's line height alone, the paragraph's alone, and both.
                if (style == 8) t.strutLineHeight = 0;
                if (style == 9) {
                    t.lineHeight = 0;
                    t.strutLineHeight = 26;
                }
                if (style == 10) t.strutLineHeight = 26;
                String problem = compare(t, 20, true);
                if (problem != null) return "style " + style + ": " + problem;
            }
        }
        return null;
    }

    private static String doesNotFit() {
        for (String text : PLAIN) for (int maxLines = 0; maxLines < 3; maxLines++) for (int ellipsize = 0; ellipsize < 4; ellipsize++) {
            for (int align : ALIGNS) for (float share : new float[] {0.98f, 0.7f, 0.4f, 0}) {
                Text t = new Text(text);
                t.maxLines = maxLines;
                t.ellipsize = ellipsize;
                t.align = align;
                Object plain = t.prepare(false), runs = t.prepare(true);
                float box = width(TextLayouts.measure(plain, Float.NaN)) * share;
                TextLayouts.measure(runs, Float.NaN);
                if (TextLayouts.measure(plain, box) != TextLayouts.measure(runs, box)) return t + ": measures otherwise in " + box;
                Layout a = (Layout) TextLayouts.layout(plain, box, 100), b = (Layout) TextLayouts.layout(runs, box, 100);
                // A box lands on whole pixels: one a hair narrower than the text holds it.
                boolean holds = Math.ceil(box * t.density - 1e-3f) >= Math.round(width(TextLayouts.measure(plain, Float.NaN)) * t.density);
                if ((holds || cuts(t)) == a instanceof StaticLayout) return t + ": " + a.getClass() + " in " + box;
                if (!holds && !Arrays.equals(TextLayouts.lines(a, t.density), TextLayouts.lines(b, t.density))) return t + ": other lines in " + box;
                // And fits again.
                if (TextLayouts.layout(plain, 300, 100) instanceof StaticLayout) return t + ": not a plain line again";
            }
        }
        return null;
    }

    /** Whether a plain line cuts {@code t} where it does not fit. */
    private static boolean cuts(Text t) {
        char last = t.text.charAt(t.text.length() - 1);
        return t.maxLines == 1 && t.ellipsize == 0 && t.text.length() <= 64 && t.text.indexOf('\u00ad') < 0
                && !Character.isWhitespace(last) && !Character.isSpaceChar(last);
    }

    private static String cut() {
        java.util.List<String> texts = new java.util.ArrayList<>(Arrays.asList(PLAIN));
        texts.addAll(Arrays.asList(WRAPS));
        texts.addAll(Arrays.asList(CUT));
        int all = 0, spaces = 0;
        for (String text : texts) for (int style = 0; style < 7; style++) {
            Text t = new Text(text);
            t.maxLines = 1;
            t.align = ALIGNS[style % 4];
            if (!cuts(t)) continue;
            // Sizes that are whole pixels and that are not, an ellipsis of another size than the text's.
            t.size = new float[] {15, 12, 17.3f, 9.5f, 13, 28, 14}[style];
            t.density = new float[] {2.625f, 3, 2.75f, 2, 3.5f, 2.625f, 3}[style];
            t.lineHeight = style == 1 ? 0 : t.size * 1.47f;
            if (style == 2) t.flags = 1;
            if (style == 3) t.weight = 700;
            if (style == 4) t.features = "'tnum' 1";
            if (style == 5) t.shadow = 3;
            if (style == 6) {
                t.family = "serif";
                t.strutSize = 18;
                t.strutLineHeight = 30;
            }
            Object plain = t.prepare(false), runs = t.prepare(true);
            long whole = TextLayouts.measure(plain, Float.NaN), wholeRuns = TextLayouts.measure(runs, Float.NaN);
            if (whole != wholeRuns) return t + ": measures " + size(whole) + ", not " + size(wholeRuns);
            int natural = Math.round(width(whole) * t.density);
            // Every width in pixels, from none to the text's own, where it is whole. Of a long text the ends and a part.
            for (int w = 0; w <= natural; w += natural > 600 && w > 100 && w < natural - 100 ? 11 : 1) {
                float box = w / t.density;
                long size = TextLayouts.measure(plain, box), expected = TextLayouts.measure(runs, box);
                if (size != expected) return t + ": measures " + size(size) + " in " + w + " px, not " + size(expected);
                Layout a = (Layout) TextLayouts.layout(plain, box, 100), b = (Layout) TextLayouts.layout(runs, box, 100);
                if (a instanceof StaticLayout) return t + ": is not a plain line in " + w + " px";
                // In the box it measures it may be cut again. The first is still there, and what it measures.
                Object inner = TextLayouts.layout(plain, width(size), 100);
                if (w < natural && (TextLayouts.layout(plain, box, 100) != a || TextLayouts.layout(plain, width(size), 100) != inner)) {
                    return t + ": laid out again in " + w + " px";
                }
                if (TextLayouts.measure(plain, box) != size) return t + ": measures otherwise the second time in " + w + " px";
                int start = a.getEllipsisStart(0), count = a.getEllipsisCount(0);
                if (start != b.getEllipsisStart(0) || count != b.getEllipsisCount(0)) {
                    return t + ": cut at " + start + " (" + count + ") in " + w + " px, not at " + b.getEllipsisStart(0) + " ("
                            + b.getEllipsisCount(0) + ")";
                }
                if (!a.getText().toString().equals(b.getText().toString())) return t + ": shows " + a.getText() + " in " + w + " px";
                if (w < natural) {
                    all++;
                    if (text.charAt(start) == ' ') spaces++;
                }
                // The narrowest boxes too: at the right and in the middle the ellipsis sticks out of them.
                if (w > 1 && w % 7 != style) continue;
                String problem = compare(t, a, b, box, w < 2 || w % 3 == 0);
                if (problem != null) return problem + ", in " + w + " px";
            }
        }
        return all > 10000 && spaces > 100 ? null : "only " + all + " cuts, " + spaces + " before a space: the check proves nothing";
    }

    private static String otherTexts() {
        for (String text : LONG) if (!fromRuns(new Text(text))) return "\"" + text + "\" is a plain line";
        for (String text : RUNS) for (int lines = 0; lines < 2; lines++) {
            Text t = new Text(text);
            t.maxLines = lines;
            if (!fromRuns(t)) return t + " is a plain line";
        }
        for (String text : WRAPS) for (int lines = 0; lines < 3; lines++) for (int ellipsize = 0; ellipsize < 4; ellipsize++) {
            Text t = new Text(text);
            t.maxLines = lines;
            t.ellipsize = ellipsize;
            if (fromRuns(t) == (lines == 1 && ellipsize == 0)) return t + (fromRuns(t) ? " is not a plain line" : " is a plain line");
        }
        Text leftToRight = new Text("Two_words");
        leftToRight.align = 1 << 4;
        if (fromRuns(leftToRight)) return "a text written from left to right is not a plain line";
        for (int style = 0; style < 12; style++) {
            Text t = new Text("Two_words");
            if (style == 0) t.spacing = 1;
            if (style == 1) t.indent = 4;
            if (style == 2) t.flags = 2;
            if (style == 3) t.flags = 32;
            if (style == 4) t.align = TextLayouts.ALIGN_JUSTIFY;
            if (style == 5) t.align = 2 << 4;
            if (style == 6) t.align = 0x100;
            if (style == 7) t.axes = "'wdth' 80";
            if (style == 8) t.flags = 4;
            if (style == 9) t.flags = 16;
            if (style == 10) t.shift = 4;
            if (style == 11) t.attachments = new float[] {0, 10, 10, 0, -1, 0};
            if (!fromRuns(t)) return "style " + style + " is a plain line";
        }
        // Texts too long to be plain lines but for being cut.
        String letters = "A text of sixty-five characters, one more than a plain line cuts.";
        Text cut = new Text(letters.substring(1));
        cut.maxLines = 1;
        if (letters.length() != 65 || fromRuns(cut)) return "a text of 64 characters is not cut";
        for (int style = 0; style < 9; style++) {
            Text t = new Text(style == 0 ? letters : style < 5 ? "A name of twenty letters" + " \u00a0\u3000\u2003".charAt(style - 1)
                    : style == 5 ? "A name of twenty let\u00adters" : "A name of twenty letters");
            t.maxLines = style == 6 ? 2 : 1;
            t.ellipsize = style > 6 ? style - 6 : 0;
            if (!fromRuns(t)) return t + " is a plain line";
        }
        // Two runs, and one that ends before the text.
        int[] run = {0, 9, 400, 0, 0xff203040, 0, -1, -1, 0, 0, 0, -1}, two = Arrays.copyOf(run, 24);
        System.arraycopy(run, 0, two, 12, 12);
        two[1] = two[12] = 3;
        if (!fromRuns(two)) return "two runs are a plain line";
        run[1] = 3;
        return fromRuns(run) ? null : "a run that ends before the text is a plain line";
    }

    private static boolean fromRuns(int[] runs) {
        float[] floats = new float[runs.length / 12 * 9];
        for (int i = 0; i < floats.length; i += 9) floats[i] = 15;
        return TextLayouts.prepare("Two_words", runs, floats, new String[0], TextLayouts.ALIGN_LEFT, 0, 0, 2.625f, 0, 0, 0,
                0, 0, new float[0], null, 400, false, 15, 0) instanceof TextLayouts.Prepared;
    }

    private static boolean fromRuns(Text t) {
        return t.prepare(false) instanceof TextLayouts.Prepared;
    }
}
