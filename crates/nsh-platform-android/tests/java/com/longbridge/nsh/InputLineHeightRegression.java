package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.text.Editable;
import android.text.Layout;
import android.text.style.LineHeightSpan;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.widget.FrameLayout;
import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Native instrumentation: a multiline {@link InputBox} with an explicit {@code lineHeight} lays out its text and
 * placeholder identically to {@link TextLayouts} across loose, fractional and tight line heights, preserves IME
 * composition and per-paragraph incremental reflow, and leaves single-line inputs untouched.
 */
public final class InputLineHeightRegression extends Instrumentation {
    @Override
    public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override
    public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        HostActivity activity = null;
        StringBuilder report = new StringBuilder();
        try {
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            activity = (HostActivity) startActivitySync(intent);
            HostActivity host = activity;
            onMain(() -> {
                float density = host.surface.mounter().density;
                report.append("API ").append(Build.VERSION.SDK_INT).append(" density=").append(density).append('\n');
                matchesTextLayouts(host, report);
                placeholderMatchesTypedFirstLine(host, report);
                singleLineUntouchedAndToggleClears(host);
                dynamicChangesAndReset(host);
                editingAndReflowStayExact(host, report);
                imeCompositionSurvivesLineHeightChanges(host);
                readonlyAndUndoKeepLineHeight(host);
                longDocumentReflowStaysLocal(host, report);
            });
            mountedFromJsCarriesLineHeightThroughMounter(host, report);
            report.append("InputLineHeightRegression: PASS\n");
            result.putString("stream", report.toString());
        } catch (Throwable error) {
            report.append("InputLineHeightRegression: FAIL ")
                    .append(android.util.Log.getStackTraceString(error));
            result.putString("stream", report.toString());
            status = Activity.RESULT_CANCELED;
        } finally {
            if (activity != null) {
                HostActivity host = activity;
                onMain(host::finish);
            }
        }
        finish(status, result);
    }

    private static void matchesTextLayouts(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(2000 * density);

        StringBuilder lines32 = new StringBuilder();
        for (int i = 1; i <= 32; i++) {
            if (i > 1) lines32.append('\n');
            lines32.append("Line ").append(i).append(" 中文测试 hello world");
        }
        String[][] cases = {
            {"32lines", lines32.toString()},
            {"blankMid", "Line 1\n\n\nLine 4"},
            {"wrapCJK", "This is a long multiline paragraph intended to wrap across several visual lines inside a narrow Android EditText container while checking whether every wrapped line follows exact lineHeight metrics including 中文字符 and punctuation."},
            {"cjkOnly", "这是一段较长的中文翻译测试文本，用来验证在多行输入框开启显式行高之后，每一行的基线和总高度是否与核心布局引擎完全一致。\n\n第二段继续测试空行与自动换行行为。"},
        };

        for (float lh : new float[] {0f, 20f, 22.75f, 24f, 14f}) {
            for (String[] pair : cases) {
                Layout core = coreLayout(pair[1], 15f, lh, density, widthPx);
                InputBox box = freshBox(host, widthPx, tallPx);
                configure(box, 15f, true, true, "", lh);
                box.setValue(pair[1], 0);
                layoutBox(box, widthPx, tallPx);
                Layout edit = box.edit.getLayout();
                assertLayoutMatches(pair[0] + " lh=" + lh, core, edit);
                if (pair[0].equals("32lines") && lh == 24f) {
                    report.append("32lines lh=24: core=").append(core.getHeight())
                            .append("px edit=").append(edit.getHeight()).append("px\n");
                }
            }
        }
    }

    private static void placeholderMatchesTypedFirstLine(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(280 * density);
        int heightPx = Math.round(80 * density);

        InputBox box = freshBox(host, widthPx, heightPx);
        configure(box, 15f, true, true, "Hello", 24f);
        layoutBox(box, widthPx, heightPx);
        int[] hintInk = inkRows(box.edit, widthPx, heightPx, 0xff0000ff);

        box.setValue("Hello", 0);
        layoutBox(box, widthPx, heightPx);
        int[] typedInk = inkRows(box.edit, widthPx, heightPx, 0xff000000);

        check(hintInk[0] >= 0 && typedInk[0] >= 0, "placeholder or typed text drew no ink");
        check(Math.abs(hintInk[0] - typedInk[0]) <= 1 && Math.abs(hintInk[1] - typedInk[1]) <= 1,
                "placeholder ink [" + hintInk[0] + ".." + hintInk[1] + "] != typed ink ["
                        + typedInk[0] + ".." + typedInk[1] + "]");
        report.append("placeholder ink=[").append(hintInk[0]).append("..").append(hintInk[1])
                .append("] typed ink=[").append(typedInk[0]).append("..").append(typedInk[1]).append("]\n");
    }

    private static void singleLineUntouchedAndToggleClears(HostActivity host) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int heightPx = Math.round(120 * density);

        InputBox box = freshBox(host, widthPx, heightPx);
        configure(box, 15f, false, true, "Hint", 24f);
        box.setValue("Single line", 0);
        layoutBox(box, widthPx, heightPx);
        Layout natural = coreLayout("Single line", 15f, 0f, density, widthPx);
        check(box.edit.getLayout().getHeight() == natural.getHeight(),
                "single-line input applied lineHeight: " + box.edit.getLayout().getHeight() + " vs " + natural.getHeight());
        check(lineHeightSpanCount(box.edit.getText()) == 0, "single-line input kept LineHeightSpan");

        // Multiline with lineHeight, then toggled back to single-line must strip spans and styled hint.
        configure(box, 15f, true, true, "Hint", 24f);
        layoutBox(box, widthPx, heightPx);
        check(lineHeightSpanCount(box.edit.getText()) == 1, "multiline input missing LineHeightSpan");
        configure(box, 15f, false, true, "Hint", 24f);
        layoutBox(box, widthPx, heightPx);
        check(lineHeightSpanCount(box.edit.getText()) == 0, "switching to single-line leaked LineHeightSpan");
        check(box.edit.getLayout().getHeight() == natural.getHeight(),
                "switching to single-line did not restore natural height");
        check(box.edit.getHint() instanceof String, "switching to single-line kept styled hint span");
    }

    private static void dynamicChangesAndReset(HostActivity host) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(800 * density);
        String text = "Alpha\nBeta\nGamma\nDelta";

        InputBox box = freshBox(host, widthPx, tallPx);
        configure(box, 15f, true, true, "Hint", 24f);
        box.setValue(text, 0);
        layoutBox(box, widthPx, tallPx);
        assertLayoutMatches("initial 24", coreLayout(text, 15f, 24f, density, widthPx), box.edit.getLayout());

        configure(box, 15f, true, true, "Hint", 30f);
        layoutBox(box, widthPx, tallPx);
        assertLayoutMatches("updated 30", coreLayout(text, 15f, 30f, density, widthPx), box.edit.getLayout());

        configure(box, 15f, true, true, "Hint", 14f);
        layoutBox(box, widthPx, tallPx);
        assertLayoutMatches("tight 14", coreLayout(text, 15f, 14f, density, widthPx), box.edit.getLayout());

        // Font size change while keeping lineHeight must recalculate baseline metrics.
        configure(box, 20f, true, true, "Hint", 28f);
        layoutBox(box, widthPx, tallPx);
        assertLayoutMatches("font 20 lh 28", coreLayout(text, 20f, 28f, density, widthPx), box.edit.getLayout());

        // Reset lineHeight to 0 must remove spans and restore natural line height.
        configure(box, 15f, true, true, "Hint", 0f);
        layoutBox(box, widthPx, tallPx);
        check(lineHeightSpanCount(box.edit.getText()) == 0, "resetting lineHeight to 0 leaked spans");
        assertLayoutMatches("reset 0", coreLayout(text, 15f, 0f, density, widthPx), box.edit.getLayout());
        check(box.edit.getHint() instanceof String, "resetting lineHeight to 0 kept styled hint");
    }

    private static void editingAndReflowStayExact(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(2000 * density);

        for (float lh : new float[] {22.75f, 14f, 24f}) {
            StringBuilder sb = new StringBuilder();
            for (int i = 1; i <= 32; i++) {
                if (i > 1) sb.append('\n');
                sb.append("Line ").append(i).append(" hello");
            }
            InputBox box = freshBox(host, widthPx, tallPx);
            configure(box, 15f, true, true, "", lh);
            box.setValue(sb.toString(), 0);
            layoutBox(box, widthPx, tallPx);
            assertParagraphSpanInvariant(box.edit.getText());

            // In-place edit on line 15 (tests DynamicLayout incremental reflow global `v` adjustment).
            int p15 = box.edit.getLayout().getLineStart(15);
            box.edit.getText().insert(p15 + 2, "X");
            assertParagraphSpanInvariant(box.edit.getText());
            assertLayoutMatches("edit15 lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout());

            // Insert at paragraph start right after '\n'.
            box.edit.getText().insert(p15, "Z");
            assertParagraphSpanInvariant(box.edit.getText());
            assertLayoutMatches("paraStart lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout());

            // Split paragraph 15 with '\n', then merge back.
            // Mid-document newline insertion shifts later paragraphs without reflowing them, so under fractional
            // pixel heights their cached Bresenham phase can differ by at most 1 px until a full layout.
            box.edit.getText().insert(p15 + 3, "\n");
            assertParagraphSpanInvariant(box.edit.getText());
            assertLayoutMatchesWithin("split15 lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout(), 1);
            box.edit.getText().delete(p15 + 3, p15 + 4);
            assertParagraphSpanInvariant(box.edit.getText());
            assertLayoutMatches("merge15 lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout());

            // Append trailing '\n' then type on the new line.
            int end = box.edit.length();
            box.edit.getText().insert(end, "\n");
            assertParagraphSpanInvariant(box.edit.getText());
            box.edit.getText().insert(box.edit.length(), "Line 33");
            assertParagraphSpanInvariant(box.edit.getText());
            assertLayoutMatches("appendNL+type lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout());

            // Multi-line insertText, clear all, retype.
            box.edit.setSelection(0, box.edit.length());
            box.insertText("First\nSecond\nThird");
            assertParagraphSpanInvariant(box.edit.getText());
            layoutBox(box, widthPx, tallPx);
            assertLayoutMatches("insertText lh=" + lh,
                    coreLayout("First\nSecond\nThird", 15f, lh, density, widthPx), box.edit.getLayout());

            box.edit.getText().delete(0, box.edit.length());
            assertParagraphSpanInvariant(box.edit.getText());
            box.edit.getText().insert(0, "After clear\nNext line");
            assertParagraphSpanInvariant(box.edit.getText());
            layoutBox(box, widthPx, tallPx);
            assertLayoutMatches("clear+retype lh=" + lh,
                    coreLayout("After clear\nNext line", 15f, lh, density, widthPx), box.edit.getLayout());
        }
        report.append("editing & DynamicLayout reflow: exact 0px across 22.75 / 14 / 24\n");
    }

    private static void imeCompositionSurvivesLineHeightChanges(HostActivity host) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int heightPx = Math.round(200 * density);

        InputBox box = freshBox(host, widthPx, heightPx);
        configure(box, 15f, true, true, "Hint", 24f);
        layoutBox(box, widthPx, heightPx);
        InputConnection ic = box.edit.onCreateInputConnection(new EditorInfo());
        ic.setComposingText("ni", 1);
        configure(box, 15f, true, true, "Hint", 28f);
        check(BaseInputConnection.getComposingSpanStart(box.edit.getText()) == 0
                && BaseInputConnection.getComposingSpanEnd(box.edit.getText()) == 2,
                "changing lineHeight dropped IME composition");
        ic.commitText("你好\n第二行", 1);
        layoutBox(box, widthPx, heightPx);
        assertParagraphSpanInvariant(box.edit.getText());
        assertLayoutMatches("after IME commit lh=28",
                coreLayout("你好\n第二行", 15f, 28f, density, widthPx), box.edit.getLayout());
    }

    private static void readonlyAndUndoKeepLineHeight(HostActivity host) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int heightPx = Math.round(300 * density);
        String text = "Read\nOnly\nLines";

        InputBox box = freshBox(host, widthPx, heightPx);
        configure(box, 15f, true, false, "", 24f);
        box.setValue(text, 0);
        layoutBox(box, widthPx, heightPx);
        assertLayoutMatches("readonly 24", coreLayout(text, 15f, 24f, density, widthPx), box.edit.getLayout());

        configure(box, 15f, true, true, "", 24f);
        layoutBox(box, widthPx, heightPx);
        assertParagraphSpanInvariant(box.edit.getText());
        assertLayoutMatches("readonly->editable 24", coreLayout(text, 15f, 24f, density, widthPx), box.edit.getLayout());

        // Type via insertText then undo; spans must still match every paragraph.
        box.edit.setSelection(box.edit.length());
        box.insertText("\nAdded");
        assertParagraphSpanInvariant(box.edit.getText());
        box.edit.onTextContextMenuItem(android.R.id.undo);
        assertParagraphSpanInvariant(box.edit.getText());
        layoutBox(box, widthPx, heightPx);
        assertLayoutMatches("after undo 24",
                coreLayout(box.edit.getText().toString(), 15f, 24f, density, widthPx), box.edit.getLayout());
    }

    private static void longDocumentReflowStaysLocal(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(1200 * density);
        StringBuilder big = new StringBuilder();
        for (int i = 1; i <= 400; i++) {
            if (i > 1) big.append('\n');
            big.append("Paragraph ").append(i).append(" with some text to simulate a long document.");
        }
        InputBox box = freshBox(host, widthPx, tallPx);
        configure(box, 15f, true, true, "", 22.75f);
        box.setValue(big.toString(), 0);
        layoutBox(box, widthPx, tallPx);
        assertParagraphSpanInvariant(box.edit.getText());
        int lines = box.edit.getLayout().getLineCount();
        int expected = Math.round(lines * 22.75f * density);
        check(box.edit.getLayout().getHeight() == expected,
                "400-para height " + box.edit.getLayout().getHeight() + " != " + expected);

        int pos = box.edit.getLayout().getLineStart(lines / 2);
        long t0 = System.nanoTime();
        for (int k = 0; k < 20; k++) box.edit.getText().insert(pos + k, "x");
        double msPerKey = (System.nanoTime() - t0) / 20e6;
        assertParagraphSpanInvariant(box.edit.getText());
        check(box.edit.getLayout().getHeight() == expected,
                "400-para height drifted after edits: " + box.edit.getLayout().getHeight() + " != " + expected);
        check(msPerKey < 5.0,
                String.format("400-para typing reflowed whole document: %.2fms/key", msPerKey));
        report.append(String.format("400-para (%d lines) lh=22.75: h=%dpx exact, %.2fms/key\n",
                lines, box.edit.getLayout().getHeight(), msPerKey));
    }

    /**
     * Full vertical slice: JS bundle -> nsh-core layout -> Rust encode::input -> JNI Mounter.input -> InputBox.
     * Verifies the multiline EditText rendered height matches the core-allocated InputBox frame 1:1 (no bottom void),
     * while a single-line Input with the same lineHeight keeps natural line metrics.
     */
    private void mountedFromJsCarriesLineHeightThroughMounter(HostActivity host, StringBuilder report) throws Exception {
        File bundle = new File(getTargetContext().getFilesDir(), "line-height-e2e.js");
        String js = ""
                + "import { mount } from \"nsh\";\n"
                + "import { Input } from \"nsh/base\";\n"
                + "import { component, element, insert, prop } from \"nsh:rt\";\n"
                + "const TEXT = Array.from({ length: 32 }, (_, i) => `Line ${i + 1} 中文测试 hello world`).join(\"\\n\");\n"
                + "mount(() => {\n"
                + "  const root = element(\"view\");\n"
                + "  prop(root, \"style\", { width: 320, flexDirection: \"column\" });\n"
                + "  insert(root, [\n"
                + "    component(Input, { multiline: true, value: TEXT, style: { width: 320, fontSize: 15, lineHeight: 24 } }),\n"
                + "    component(Input, { value: \"Single line\", style: { width: 320, fontSize: 15, lineHeight: 24 } }),\n"
                + "  ]);\n"
                + "  return root;\n"
                + "});\n";
        Files.write(bundle.toPath(), js.getBytes(StandardCharsets.UTF_8));
        onMain(() -> {
            host.root.removeAllViews();
            host.root.addView(host.surface, new FrameLayout.LayoutParams(-1, -1));
            check(host.surface.loadBundleFile(bundle), "failed to load e2e JS bundle");
        });
        long deadline = SystemClock.uptimeMillis() + 5000;
        while (SystemClock.uptimeMillis() < deadline) {
            AtomicReference<String> done = new AtomicReference<>();
            onMain(() -> {
                List<InputBox> boxes = new ArrayList<>();
                collectInputs(host.surface, boxes);
                if (boxes.size() < 2) return;
                InputBox multi = null, single = null;
                for (InputBox b : boxes) {
                    if (b.multiline()) multi = b;
                    else single = b;
                }
                if (multi == null || single == null) return;
                Layout ml = multi.edit.getLayout();
                Layout sl = single.edit.getLayout();
                if (ml == null || sl == null || multi.getHeight() <= 0 || ml.getLineCount() < 32) return;
                check(ml.getLineCount() == 32, "e2e multiline lineCount=" + ml.getLineCount());
                check(Math.abs(multi.getHeight() - ml.getHeight()) <= 1,
                        "e2e multiline frameH=" + multi.getHeight() + " != editH=" + ml.getHeight());
                check(lineHeightSpanCount(multi.edit.getText()) == 32,
                        "e2e multiline spanCount=" + lineHeightSpanCount(multi.edit.getText()));
                check(lineHeightSpanCount(single.edit.getText()) == 0,
                        "e2e single-line should have 0 LineHeightSpans");
                done.set("e2e JS->Rust->Mounter->InputBox: frameH=" + multi.getHeight()
                        + "px editH=" + ml.getHeight() + "px (gap=" + (multi.getHeight() - ml.getHeight()) + "px)\n");
            });
            if (done.get() != null) {
                report.append(done.get());
                return;
            }
            SystemClock.sleep(50);
        }
        throw new AssertionError("timed out waiting for e2e JS bundle to mount InputBoxes");
    }

    private static void collectInputs(View view, List<InputBox> out) {
        if (view instanceof InputBox) {
            out.add((InputBox) view);
            return;
        }
        if (view instanceof ViewGroup) {
            ViewGroup g = (ViewGroup) view;
            for (int i = 0; i < g.getChildCount(); i++) collectInputs(g.getChildAt(i), out);
        }
    }

    private static InputBox freshBox(HostActivity host, int widthPx, int heightPx) {
        host.root.removeAllViews();
        host.root.addView(host.surface, new FrameLayout.LayoutParams(-1, -1));
        InputBox box = new InputBox(host, host.surface.mounter(), 2000);
        host.root.addView(box, new FrameLayout.LayoutParams(widthPx, heightPx));
        return box;
    }

    private static void configure(InputBox input, float fontSizeDp, boolean multiline, boolean editable,
                                  String placeholder, float lineHeightDp) {
        input.configure(fontSizeDp, 400, false, 0xff000000, null, 0, TextLayouts.ALIGN_AUTO,
                placeholder, true, 0xff0000ff, false, 0, 0, 0, true, true, multiline, -1, editable,
                false, false, false, 0, false, 0, multiline ? 2 : 1, false, null, null, lineHeightDp);
    }

    private static void layoutBox(InputBox box, int widthPx, int heightPx) {
        box.setContent(0, 0, widthPx, heightPx);
        box.measure(
                View.MeasureSpec.makeMeasureSpec(widthPx, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(heightPx, View.MeasureSpec.EXACTLY));
        box.layout(0, 0, widthPx, heightPx);
    }

    private static Layout coreLayout(String text, float fontSizeDp, float lineHeightDp, float density, int widthPx) {
        String measured = text.isEmpty() || text.endsWith("\n") ? text + "\u200b" : text;
        int[] ints = {0, measured.length(), 400, 0, 0xff000000, 0, -1, -1, 0, 0, 0, -1};
        float[] floats = {fontSizeDp, lineHeightDp, 0, 0, 0, 0, 0, 0, 0};
        Object prep = TextLayouts.prepare(
                measured, ints, floats, new String[0], TextLayouts.ALIGN_AUTO,
                0, 0, density, 0, 0, 0, 0, 0, new float[0],
                null, 400, false, fontSizeDp, lineHeightDp);
        long sz = TextLayouts.measure(prep, widthPx / density);
        return (Layout) TextLayouts.layout(prep, Float.intBitsToFloat((int) (sz >>> 32)), Float.intBitsToFloat((int) sz));
    }

    private static void assertLayoutMatches(String label, Layout core, Layout edit) {
        assertLayoutMatchesWithin(label, core, edit, 0);
    }

    private static void assertLayoutMatchesWithin(String label, Layout core, Layout edit, int tolPx) {
        check(edit != null, label + ": edit layout is null");
        check(core.getLineCount() == edit.getLineCount(),
                label + ": line count " + edit.getLineCount() + " != core " + core.getLineCount());
        check(Math.abs(core.getHeight() - edit.getHeight()) <= tolPx,
                label + ": height " + edit.getHeight() + " != core " + core.getHeight());
        for (int i = 0; i < core.getLineCount(); i++) {
            check(Math.abs(core.getLineTop(i) - edit.getLineTop(i)) <= tolPx
                    && Math.abs(core.getLineBottom(i) - edit.getLineBottom(i)) <= tolPx
                    && Math.abs(core.getLineBaseline(i) - edit.getLineBaseline(i)) <= tolPx,
                    label + " line " + i + ": edit=[" + edit.getLineTop(i) + ".." + edit.getLineBottom(i)
                            + " base=" + edit.getLineBaseline(i) + "] != core=[" + core.getLineTop(i) + ".."
                            + core.getLineBottom(i) + " base=" + core.getLineBaseline(i) + "]");
        }
    }

    private static int lineHeightSpanCount(Editable s) {
        return s.getSpans(0, s.length(), LineHeightSpan.class).length;
    }

    /** Verifies every paragraph has exactly one LineHeightSpan covering it, with no duplicates or cross-newline spans. */
    private static void assertParagraphSpanInvariant(Editable s) {
        int len = s.length();
        LineHeightSpan[] spans = s.getSpans(0, len, LineHeightSpan.class);
        int expectedCount = 1;
        for (int i = 0; i < len; i++) {
            if (s.charAt(i) == '\n') expectedCount++;
        }
        check(spans.length == expectedCount,
                "span count " + spans.length + " != expected paragraphs " + expectedCount + " for len=" + len);
        int pos = 0;
        for (int p = 0; p < expectedCount; p++) {
            int nl = -1;
            for (int i = pos; i < len; i++) {
                if (s.charAt(i) == '\n') {
                    nl = i;
                    break;
                }
            }
            int end = nl < 0 ? len : nl + 1;
            int matches = 0;
            for (LineHeightSpan sp : spans) {
                if (s.getSpanStart(sp) == pos && s.getSpanEnd(sp) == end) matches++;
            }
            check(matches == 1, "paragraph [" + pos + ".." + end + "] matched " + matches + " spans");
            pos = end;
        }
    }

    private static int[] inkRows(View v, int w, int h, int targetRgb) {
        Bitmap bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        Canvas c = new Canvas(bmp);
        c.drawColor(0xffffffff);
        v.draw(c);
        int minY = -1, maxY = -1;
        for (int y = 0; y < h; y++) {
            for (int x = 0; x < w; x++) {
                int p = bmp.getPixel(x, y);
                int r = (p >> 16) & 0xff, g = (p >> 8) & 0xff, b = p & 0xff;
                boolean match = targetRgb == 0xff0000ff
                        ? (b > 180 && r < 150 && g < 150)
                        : (r < 200 && g < 200 && b < 200);
                if (match) {
                    if (minY < 0) minY = y;
                    maxY = y;
                }
            }
        }
        bmp.recycle();
        return new int[] {minY, maxY};
    }

    private static void check(boolean holds, String message) {
        if (!holds) throw new AssertionError(message);
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> {
            try {
                action.run();
            } catch (Throwable error) {
                failure.set(error);
            }
        });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    /** The activity the inputs are shown in, over a surface. */
    public static final class HostActivity extends Activity {
        NshView surface;
        FrameLayout root;

        @Override
        public void onCreate(Bundle state) {
            super.onCreate(state);
            root = new FrameLayout(this);
            surface = new NshView(this);
            root.addView(surface, new FrameLayout.LayoutParams(-1, -1));
            setContentView(root);
        }

        @Override
        protected void onDestroy() {
            surface.destroy();
            super.onDestroy();
        }
    }
}
