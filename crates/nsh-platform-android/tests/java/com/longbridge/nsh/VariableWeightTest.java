package com.longbridge.nsh;

import android.graphics.Typeface;
import android.widget.EditText;

/**
 * A registered variable font draws Text and Input at the requested weight, not its default instance (Android 12
 * failed), and with the axes `fontVariationSettings` sets. Built and run as {@link SelectionGeometryTest} (package {@code com.longbridge.nsh.weighttest}).
 */
public final class VariableWeightTest extends android.app.Instrumentation {
    /** {@code nsh-platform-web/tests/fonts/AdwaitaSans-Var-Subset.ttf}: an "H", {@code wght} 100 to 900. */
    private static final String FAMILY = "Adwaita Sans";

    private static final String FONT = "AAEAAAAPAIAAAwBwSFZBUtDmlDgAAAa4AAAAhU1WQVLbYRriAAAHQAAAAKhPUy8ycHZysgAAAbgAAABgYXZhcoAGdcsAAAigAAAA"
            + "NGNtYXAADACbAAACGAAAADRmdmFyARrubwAAB+gAAAC2Z2x5ZoIL+6gAAAD8AAAALmd2YXJV9oWIAAAI1AAAAKBoZWFkNPkK8QAA"
            + "AVQAAAA2aGhlYRaEEvAAAAGUAAAAJGhtdHgLMgH8AAABjAAAAAhsb2NhABcAAAAAAUwAAAAGbWF4cAAdAPYAAAEsAAAAIG5hbWWK"
            + "KqxpAAACTAAABEpwb3N0/qcAjAAABpgAAAAgAAEAtAAABT4F0gALAAAzETMRIREzESMRIRG0vgMOvr788gXS/XwChPouAqb9WgAA"
            + "AAEAAAACAIQADABwAAcAAQAAAAAAAAAAAAAAAAAHAAEAAAAAABcAAAABAAAABABCNT4WVF8PPPUAAwgAAAAAAONdlDIAAAAA48Ar"
            + "PPoX/WwUqgjdAAAAAwACAAAAAAAABUABSAXyALQAAQAAB8D+EgAAFXT6F/doFKoIAAAAAAAAAAAAAAAAAAAAAAIABAUfAZAABQAA"
            + "BTMEzQAAAJoFMwTNAAACzQCMAp8AAAIABQMAAAACAAQAAAABAAAAAAAAAAAAAAAAUlNNUwDAAEgASAfA/hIAAAfAAe4AAAABAAAA"
            + "AAReBdIAAAAgAAwAAAACAAAAAwAAABQAAwABAAAAFAAEACAAAAAEAAQAAQAAAEj//wAAAEj///+5AAEAAAAAAAAAFwEaAAMAAQQJ"
            + "AAEAGAAAAAMAAQQJAAIADgAYAAMAAQQJAA0BIAAmAAMAAQQJAQAAGAFGAAMAAQQJAQEADAFeAAMAAQQJAQIACAFqAAMAAQQJAQMA"
            + "JAFyAAMAAQQJAQQAFAGWAAMAAQQJAQUAMAGqAAMAAQQJAQYACgHaAAMAAQQJAQcAJgHkAAMAAQQJAQgADgAYAAMAAQQJAQkAGgIK"
            + "AAMAAQQJAQoADAIkAAMAAQQJAQsAKAIwAAMAAQQJAQwAEAJYAAMAAQQJAQ0ALAJoAAMAAQQJAQ4ACAKUAAMAAQQJAQ8AJAKcAAMA"
            + "AQQJARAAEgLAAAMAAQQJAREALgLSAAMAAQQJARIACgMAAAMAAQQJARMAJgMKAEEAZAB3AGEAaQB0AGEAIABTAGEAbgBzAFIAZQBn"
            + "AHUAbABhAHIAVABoAGkAcwAgAEYAbwBuAHQAIABTAG8AZgB0AHcAYQByAGUAIABpAHMAIABsAGkAYwBlAG4AcwBlAGQAIAB1AG4A"
            + "ZABlAHIAIAB0AGgAZQAgAFMASQBMACAATwBwAGUAbgAgAEYAbwBuAHQAIABMAGkAYwBlAG4AcwBlACwAIABWAGUAcgBzAGkAbwBu"
            + "ACAAMQAuADEALgAgAFQAaABpAHMAIABsAGkAYwBlAG4AcwBlACAAaQBzACAAYQB2AGEAaQBsAGEAYgBsAGUAIAB3AGkAdABoACAA"
            + "YQAgAEYAQQBRACAAYQB0ADoAIABoAHQAdABwADoALwAvAHMAYwByAGkAcAB0AHMALgBzAGkAbAAuAG8AcgBnAC8ATwBGAEwATwBw"
            + "AHQAaQBjAGEAbAAgAHMAaQB6AGUAVwBlAGkAZwBoAHQAVABoAGkAbgBJAG4AdABlAHIAVgBhAHIAaQBhAGIAbABlAC0AVABoAGkA"
            + "bgBFAHgAdAByAGEATABpAGcAaAB0AEkAbgB0AGUAcgBWAGEAcgBpAGEAYgBsAGUALQBFAHgAdAByAGEATABpAGcAaAB0AEwAaQBn"
            + "AGgAdABJAG4AdABlAHIAVgBhAHIAaQBhAGIAbABlAC0ATABpAGcAaAB0AEkAbgB0AGUAcgBWAGEAcgBpAGEAYgBsAGUATQBlAGQA"
            + "aQB1AG0ASQBuAHQAZQByAFYAYQByAGkAYQBiAGwAZQAtAE0AZQBkAGkAdQBtAFMAZQBtAGkAQgBvAGwAZABJAG4AdABlAHIAVgBh"
            + "AHIAaQBhAGIAbABlAC0AUwBlAG0AaQBCAG8AbABkAEIAbwBsAGQASQBuAHQAZQByAFYAYQByAGkAYQBiAGwAZQAtAEIAbwBsAGQA"
            + "RQB4AHQAcgBhAEIAbwBsAGQASQBuAHQAZQByAFYAYQByAGkAYQBiAGwAZQAtAEUAeAB0AHIAYQBCAG8AbABkAEIAbABhAGMAawBJ"
            + "AG4AdABlAHIAVgBhAHIAaQBhAGIAbABlAC0AQgBsAGEAYwBrAAAAAwAAAAAAAP6kAIwAAAAAAAAAAAAAAAAAAAAAAAAAAAABAAAA"
            + "AAAUAAAAfwAAAAAAAAAAAAEAAAAQAAIAAABQAAAAVgACAAUAAEAAQAAAAAAAAAAAAAAAAADAAMAAAAAAAAAAAAAAAEAAQAAAAEAA"
            + "QADAAMAAAAAAAEAAQAAAAEAAQAAAAQAAAAAAAQAAAAUAAAABAAIAAwAEuO4OyBgAAAACAAIAAAAAAQAAAAAACAAFADRzdHJvAAAA"
            + "AXN0cnMAAAACdW5kbwAAAAN1bmRzAAAAAnhoZ3QAAAAAAAEAAAAMAAEAAABMAAIABQAAQABAAAAAAAAAAAAAAAAAAMAAwAAAAAAA"
            + "AAAAAAAAQABAAAAAQABAAMAAwAAAAAAAQABAAAAAQABAAAAEAAEABQAAAAEAAgADAAT/wgAAAAD/2wAAAAAAAKJcABwAjNEuokoA"
            + "AQAAABAAAgACABQACQAOb3BzegAOAAAADgAAACAAAAAAAQB3Z2h0AGQAAAGQAAADhAAAAAABAQECAAAADgAAAGQAAAEDAQQAAAAO"
            + "AAAAyAAAAQUBBgAAAA4AAAEsAAABBwEIAAAADgAAAZAAAAEJAQoAAAAOAAAB9AAAAQsBDAAAAA4AAAJYAAABDQEOAAAADgAAArwA"
            + "AAEPARAAAAAOAAADIAAAAREBEgAAAA4AAAOEAAABEwAAAAEAAAAAAAIAA8AAwAAAAAAAQABAAAAHwADAAAAAAAAMzQuFGZoXCiZm"
            + "Io8zMzCkQABAAAABAAAAAgAAAAAAGgACAAAAAAAaAAAAAABDgAUALAAPgABAAAAAAA+AAAAAwAAAFYAAAABAAAAPgABAAMAAAA+A"
            + "AEAAQAAHBgECAgICAgIG4Nbi2OLWuIAA/YEABYEGNKRKukqk7oAAwoEAPIEArEAAggKMYoxBAIIADoAAToEAsIEG4Ore6N7qyIAA"
            + "A4EA+4EGECbyCPImGIAADIEA6oE=";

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
        TextLayouts.cacheDir = getContext().getCacheDir();
        String error = TextLayouts.registerFont(FAMILY, android.util.Base64.decode(FONT, 0), 100, 900, false);
        int failed = error == null ? 0 : 1;
        if (error != null) report.append("FAIL registering the font: ").append(error).append('\n');
        failed += run("Text draws each weight", () -> weights(FAMILY, this::textInk));
        failed += run("Input draws each weight", () -> weights(FAMILY, this::inputInk));
        failed += run("a fallback chain draws each weight", () -> weights(FAMILY + ", serif", this::textInk));
        failed += run("axes apply, a wght among them over the weight", () -> axes(FAMILY));
        failed += run("a fallback chain takes axes", () -> axes(FAMILY + ", serif"));
        failed += run("the system font takes the axes it has", VariableWeightTest::systemAxes);
        failed += run("each run has its own axes", VariableWeightTest::runs);
        failed += run("a run in another face has the same axes", VariableWeightTest::faces);
        failed += run("an input keeps its axes when its typeface is set again", this::inputAxes);
        report.append(failed == 0 ? "ok" : failed + " failed").append('\n');
        android.os.Bundle result = new android.os.Bundle();
        result.putString(android.app.Instrumentation.REPORT_KEY_STREAMRESULT, report.toString());
        finish(failed == 0 ? android.app.Activity.RESULT_OK : android.app.Activity.RESULT_CANCELED, result);
    }

    private interface Check {
        String run() throws Exception;
    }

    private interface Ink {
        int of(Typeface typeface);
    }

    private int run(String what, Check check) {
        String problem;
        try {
            problem = check.run();
        } catch (Throwable t) {
            problem = t.toString();
        }
        report.append(problem == null ? "PASS " : "FAIL ").append(what).append(problem == null ? "" : ": " + problem).append('\n');
        return problem == null ? 0 : 1;
    }

    /** Null when "H" darkens from 200 to 400 to 500 (all below synthetic bold). */
    private static String weights(String family, Ink ink) {
        int i200 = ink.of(TextLayouts.typeface(family, 200, false));
        int i400 = ink.of(TextLayouts.typeface(family, 400, false));
        int i500 = ink.of(TextLayouts.typeface(family, 500, false));
        return i200 < i400 && i400 < i500 ? null : "ink at 200/400/500: " + i200 + ", " + i400 + ", " + i500;
    }

    private String axes(String family) {
        int normal = textInk(TextLayouts.typeface(family, 400, false, null));
        int display = textInk(TextLayouts.typeface(family, 400, false, "'opsz' 32"));
        int bold = textInk(TextLayouts.typeface(family, 900, false, null));
        int wght = textInk(TextLayouts.typeface(family, 400, false, "'wght' 900"));
        int lacking = textInk(TextLayouts.typeface(family, 400, false, "'GRAD' 150"));
        return display != normal && bold > normal && wght == bold && lacking == normal ? null
                : "ink normal " + normal + ", opsz 32 " + display + ", weight 900 " + bold + ", wght 900 " + wght
                        + ", GRAD 150 " + lacking;
    }

    /** Roboto has a width axis since Android 12. */
    private static String systemAxes() {
        float normal = systemWidth(null), narrow = systemWidth("'wdth' 75"), again = systemWidth(null);
        boolean varies = android.os.Build.VERSION.SDK_INT < 31 || narrow < normal * 0.95f;
        return varies && normal == again ? null : "widths " + normal + ", " + narrow + ", " + again;
    }

    private static float systemWidth(String axes) {
        android.text.TextPaint paint = new android.text.TextPaint();
        paint.setTextSize(100);
        paint.setTypeface(TextLayouts.typeface(null, 400, false, axes));
        paint.setFontVariationSettings(TextLayouts.paintAxes(400, axes));
        return paint.measureText("Selected item");
    }

    /** "Selected" twice in the system font, the first with a width of 75: the second is as wide as without it. */
    private static String runs() {
        String word = "Selected";
        int n = word.length();
        float[] widths = new float[2];
        for (int i = 0; i < 2; i++) {
            int[] ints = {0, n, 400, 0, 0xff000000, 0, -1, -1, 0, 0, 0, i == 0 ? 0 : -1,
                          n, 2 * n, 400, 0, 0xff000000, 0, -1, -1, 0, 0, 0, -1};
            float[] floats = {24, 0, 0, 0, 0, 0, 0, 0, 0, 24, 0, 0, 0, 0, 0, 0, 0, 0};
            TextLayouts.Prepared text = (TextLayouts.Prepared) TextLayouts.prepare(word + word, ints, floats,
                    new String[] {"'wdth' 75"}, TextLayouts.ALIGN_LEFT, 0, 0, 2.5f, 0, 0, 0, 0, 0, new float[0], null,
                    400, false, 24, 0);
            widths[i] = text.desired();
        }
        // Half of the text narrows by up to a quarter.
        boolean varies = android.os.Build.VERSION.SDK_INT < 31
                || (widths[0] < widths[1] * 0.98f && widths[0] > widths[1] * 0.86f);
        return varies ? null : "widths " + widths[0] + ", " + widths[1];
    }

    /** "Selected" upright and italic in the system font, both with a width of 75, is as wide as the two alone. */
    private static String faces() {
        float upright = narrow(0), italic = narrow(1), both = narrow(0, 1);
        // Each width is rounded up to a pixel.
        return Math.abs(both - upright - italic) <= 2 ? null : "widths " + upright + ", " + italic + ", both " + both;
    }

    /** The width of "Selected" once for each of {@code flags}, with a width axis of 75. */
    private static float narrow(int... flags) {
        String word = "Selected";
        int n = word.length();
        int[] ints = new int[flags.length * 12];
        float[] floats = new float[flags.length * 9];
        StringBuilder text = new StringBuilder();
        for (int i = 0; i < flags.length; i++) {
            int[] run = {i * n, (i + 1) * n, 400, flags[i], 0xff000000, 0, -1, -1, 0, 0, 0, 0};
            System.arraycopy(run, 0, ints, i * 12, 12);
            floats[i * 9] = 24;
            text.append(word);
        }
        return ((TextLayouts.Prepared) TextLayouts.prepare(text.toString(), ints, floats, new String[] {"'wdth' 75"},
                TextLayouts.ALIGN_LEFT, 0, 0, 2.5f, 0, 0, 0, 0, 0, new float[0], null, 400, false, 24, 0)).desired();
    }

    /** As {@code InputBox.configure} sets them, twice, with the typeface set on the paint in between. */
    private String inputAxes() {
        float[] widths = new float[3];
        runOnMainSync(() -> {
            EditText edit = new EditText(new android.view.ContextThemeWrapper(getContext(),
                    android.R.style.Theme_Material_Light));
            String axes = "'wdth' 75";
            Typeface typeface = TextLayouts.typeface(null, 400, false, axes);
            edit.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX, 100);
            edit.setTypeface(TextLayouts.typeface(null, 400, false, null));
            widths[0] = edit.getPaint().measureText("Selected item");
            for (int i = 1; i < 3; i++) {
                edit.getPaint().setTypeface(typeface);
                InputBox.setPaintAxes(edit, TextLayouts.paintAxes(400, axes));
                widths[i] = edit.getPaint().measureText("Selected item");
            }
        });
        boolean varies = android.os.Build.VERSION.SDK_INT < 31 || widths[1] < widths[0] * 0.95f;
        return varies && widths[1] == widths[2] ? null : "widths " + widths[0] + ", " + widths[1] + ", " + widths[2];
    }

    private int textInk(Typeface typeface) {
        android.text.TextPaint paint = new android.text.TextPaint();
        paint.setTypeface(typeface);
        return ink(paint);
    }

    /** As {@code InputBox.configure} sets it. */
    private int inputInk(Typeface typeface) {
        int[] ink = new int[1];
        runOnMainSync(() -> {
            EditText edit = new EditText(new android.view.ContextThemeWrapper(getContext(),
                    android.R.style.Theme_Material_Light));
            edit.setInputType(android.text.InputType.TYPE_CLASS_TEXT);
            edit.setTypeface(typeface);
            ink[0] = ink(edit.getPaint());
        });
        return ink[0];
    }

    /** Opaque pixels of "H" at 100 px. */
    private static int ink(android.graphics.Paint paint) {
        android.graphics.Bitmap bitmap = android.graphics.Bitmap.createBitmap(200, 150, android.graphics.Bitmap.Config.ALPHA_8);
        paint.setTextSize(100);
        paint.setAntiAlias(false);
        new android.graphics.Canvas(bitmap).drawText("H", 20, 120, paint);
        int[] pixels = new int[200 * 150];
        bitmap.copy(android.graphics.Bitmap.Config.ARGB_8888, false).getPixels(pixels, 0, 200, 0, 0, 200, 150);
        int count = 0;
        for (int p : pixels) {
            if ((p >>> 24) != 0) count++;
        }
        return count;
    }
}
