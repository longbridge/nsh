package com.longbridge.nsh;

import android.text.Layout;

/**
 * A text laid out at the width it measures stays on one line, whatever part of a pixel it ends in: with a first line
 * indent (`textIndent`), which its line takes in whole pixels, and with letter spacing, whose part at the line's edges
 * a negative one gives back, and with tabs, which reach to their stops. An indent is counted once, in a text of several
 * paragraphs too.
 *
 * <p>An instrumentation on a device or emulator, built and run as {@link SelectionGeometryTest} (package
 * {@code com.longbridge.nsh.naturalwidthtest}). It prints {@code PASS} or {@code FAIL} per check and {@code ok} when all
 * pass.
 */
public final class NaturalWidthTest extends android.app.Instrumentation {
    private static final String[] TEXTS = {"A short line", "Hello world", "Two words", "+1,234.56 USD", "One more line of text",
            // Long enough for the rounding of its advances to add up.
            "A line of text with many more words in it than the others have, so that its width is the sum of over a hundred advances",
            "a\tb", "\tx", "name\tprice\tchange", "长桥\t100.00\t+2%"};

    @Override
    public void onCreate(android.os.Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override
    public void onStart() {
        super.onStart();
        StringBuilder report = new StringBuilder("API ").append(android.os.Build.VERSION.SDK_INT).append('\n');
        int wrapped = 0, all = 0;
        String first = null;
        float[] densities = {2, 2.625f, 2.75f, 3}, spacings = {0, 1.5f, -0.3f, -0.5f, -1};
        for (float density : densities) for (float spacing : spacings) for (String text : TEXTS) {
            for (float size = 11; size <= 20; size += 0.5f) for (float indent = 0; indent <= 16; indent++) {
                Object p = prepare(text, size, spacing, indent, density);
                float width = Float.intBitsToFloat((int) (TextLayouts.measure(p, Float.NaN) >>> 32));
                Layout l = (Layout) TextLayouts.layout(p, width, 100);
                all++;
                if (l.getLineCount() == 1) continue;
                wrapped++;
                if (first == null) first = "\"" + text + "\" at " + size + "dp, letter spacing " + spacing + "dp, indent "
                        + indent + "dp, density " + density;
            }
        }
        report.append(wrapped == 0 ? "PASS " : "FAIL ").append("a line fits the width it measures");
        if (wrapped > 0) report.append(": ").append(wrapped).append(" of ").append(all).append(" wrap, as ").append(first);
        report.append('\n');
        // The second paragraph is the shorter one: it leaves the width as it is.
        int wide = 0;
        for (float density : densities) for (String text : TEXTS) for (float indent = 0; indent <= 16; indent++) {
            float one = natural(text, indent, density), two = natural(text + "\nb", indent, density);
            if (Math.abs(one - two) * density > 1.01f) wide++;
        }
        report.append(wide == 0 ? "PASS " : "FAIL ").append("a second paragraph does not widen the text");
        if (wide > 0) report.append(": ").append(wide).append(" are of another width");
        int failed = (wrapped > 0 ? 1 : 0) + (wide > 0 ? 1 : 0);
        report.append('\n').append(failed == 0 ? "ok" : failed + " failed").append('\n');
        android.os.Bundle result = new android.os.Bundle();
        result.putString(android.app.Instrumentation.REPORT_KEY_STREAMRESULT, report.toString());
        finish(failed == 0 ? android.app.Activity.RESULT_OK : android.app.Activity.RESULT_CANCELED, result);
    }

    private static float natural(String text, float indent, float density) {
        return Float.intBitsToFloat((int) (TextLayouts.measure(prepare(text, 14, 0, indent, density), Float.NaN) >>> 32));
    }

    private static Object prepare(String text, float size, float spacing, float indent, float density) {
        int[] ints = {0, text.length(), 400, 0, 0xff000000, 0, -1, -1, 0, 0, 0, -1};
        float[] floats = {size, 24, spacing, 0, 0, 0, 0, 0, 0};
        return TextLayouts.prepare(text, ints, floats, new String[0], TextLayouts.ALIGN_LEFT, 0, 0, density, indent, 0, 0,
                0, 0, new float[0], null, 400, false, size, 24);
    }
}
