package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.text.Editable;
import android.text.Layout;
import android.text.SpannableString;
import android.text.Spanned;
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
import java.util.Arrays;
import java.util.Comparator;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Native instrumentation: a multiline {@link InputBox} with an explicit {@code lineHeight} lays out its text,
 * placeholder and caret identically to {@link TextLayouts} across whole-pixel loose ({@code setMinimumFontMetrics} on
 * API 35+, {@code setLineSpacing} + constant padding on API 28–34), fractional loose, and tight line heights; rounds
 * font sizes to whole pixels like {@link TextLayouts}; keeps chunked spans coalesced and drift-free through typing,
 * Enter, paste, {@code maxLength}, undo and IME composition; reports accurate {@code onCaretMove} across forward
 * Delete, multiline lines and dynamic toggles (firing {@code onChange} before {@code onCaretMove} in
 * {@code afterTextChanged}); and leaves single-line inputs untouched.
 */
public final class InputLineHeightRegression extends Instrumentation {
    private static final int CHUNK_MAX_PARAGRAPHS = 16;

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
                fractionalFontSizeRoundingParity(host, report);
                emptyFieldAndCaretAlignment(host, report);
                trailingNewlineCaretPosition(host, report);
                singleLineUntouchedAndToggleClears(host);
                dynamicChangesAndReset(host);
                editingAndReflowStayExact(host, report);
                typedLinesCoalesceIntoChunks(host, report);
                fractionalEditsDoNotDrift(host, report);
                pasteSelectionAndMaxLengthStayExact(host, report);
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

    /** Rounds {@code dp} to whole pixels at {@code density}, matching {@code AndroidTextEngine.round_input_line_height}. */
    private static float wholePxDp(float dp, float density) {
        return Math.max(1, Math.round(dp * density)) / density;
    }

    private static int totalEditHeight(InputBox box) {
        Layout l = box.edit.getLayout();
        return (l == null ? 0 : l.getHeight()) + box.edit.getPaddingTop() + box.edit.getPaddingBottom();
    }

    private static void matchesTextLayouts(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(2000 * density);

        StringBuilder lines32 = new StringBuilder();
        for (int i = 1; i <= 32; i++) {
            if (i > 1) lines32.append('\n');
            lines32.append("Line ").append(i).append(" 中文测试 😀 hello world");
        }
        String[][] cases = {
            {"32lines", lines32.toString()},
            {"blankMid", "Line 1\n\n\nLine 4"},
            {"wrapCJK", "This is a long multiline paragraph intended to wrap across several visual lines inside a narrow Android EditText container while checking whether every wrapped line follows exact lineHeight metrics including 中文字符 and punctuation."},
            {"cjkOnly", "这是一段较长的中文翻译测试文本，用来验证在多行输入框开启显式行高之后，每一行的基线和总高度是否与核心布局引擎完全一致。\n\n第二段继续测试空行与自动换行行为。"},
            {"scripts", "Line 1 กี้ปู่ مرحبا नमस्ते\nLine 2 ÉÅÜ ∑∫∏ emoji 🎉🚀"},
        };

        float whole20 = wholePxDp(20f, density);
        float whole24 = wholePxDp(24f, density);
        for (float lh : new float[] {0f, whole20, 22.75f, whole24, 14f, wholePxDp(14f, density)}) {
            for (String[] pair : cases) {
                Layout core = coreLayout(pair[1], 15f, lh, density, widthPx);
                InputBox box = freshBox(host, widthPx, tallPx);
                configure(box, 15f, true, true, "", lh);
                box.setValue(pair[1], 0);
                layoutBox(box, widthPx, tallPx);
                assertEditMatchesCore(pair[0] + " lh=" + lh, box, core, 0);
                assertSpanInvariant(box, lh);
                if (pair[0].equals("32lines") && lh == whole24) {
                    report.append("32lines whole24: core=").append(core.getHeight())
                            .append("px editTotal=").append(totalEditHeight(box))
                            .append("px spans=").append(lineHeightSpanCount(box.edit.getText()))
                            .append(" spacing=").append(box.edit.getLineSpacingExtra())
                            .append(" pad=(").append(box.edit.getPaddingTop()).append(',')
                            .append(box.edit.getPaddingBottom()).append(")\n");
                }
            }
        }
    }

    /**
     * Simulates 420 dpi ({@code 15 * 2.625 = 39.375 px}) on any device density: {@link TextLayouts} rounds font sizes
     * via {@code AbsoluteSizeSpan(Math.round(size))} to 39 px (46 px/line), so {@link InputBox} must round too rather
     * than laying out 39.375 px (47 px/line, 1504 vs 1472 px over 32 lines) or shifting baselines by 1 px.
     */
    private static void fractionalFontSizeRoundingParity(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        float fontSizeDp = 39.375f / density;
        float lh24Dp = 63f / density;
        int widthPx = Math.round(320 * 2.625f);
        int tallPx = Math.round(2000 * 2.625f);
        StringBuilder lines32 = new StringBuilder();
        for (int i = 1; i <= 32; i++) {
            if (i > 1) lines32.append('\n');
            lines32.append("Line ").append(i).append(" 中文测试 😀 hello world");
        }
        String text = lines32.toString();

        for (float lh : new float[] {0f, lh24Dp}) {
            Layout core = coreLayout(text, fontSizeDp, lh, density, widthPx);
            InputBox box = freshBox(host, widthPx, tallPx);
            configure(box, fontSizeDp, true, true, "", lh);
            box.setValue(text, 0);
            layoutBox(box, widthPx, tallPx);
            assertEditMatchesCore("sim2.625 lh=" + lh, box, core, 0);
        }
        // Letter spacing must divide pixel spacing by the rounded textSizePx (39 px), matching TextLayouts.FontSpan.
        float letterSpacingDp = (2f * 2.625f) / density;
        String wrapped = "mmmmmmmmmm wwwwwwwwww mmmmmmmmmm wwwwwwwwww mmmmmmmmmm wwwwwwwwww";
        Layout coreSpaced = coreLayoutWithSpacing(wrapped, fontSizeDp, lh24Dp, letterSpacingDp, density, widthPx);
        InputBox spacedBox = freshBox(host, widthPx, tallPx);
        configureFull(spacedBox, fontSizeDp, true, true, "", lh24Dp, -1, false, 0, letterSpacingDp);
        spacedBox.setValue(wrapped, 0);
        layoutBox(spacedBox, widthPx, tallPx);
        float expectedLs = TextLayouts.letterSpacing(letterSpacingDp * density, 39f);
        check(Math.abs(spacedBox.edit.getLetterSpacing() - expectedLs) < 1e-6f,
                "letterSpacing " + spacedBox.edit.getLetterSpacing() + " != rounded-denominator " + expectedLs);
        assertEditMatchesCore("sim2.625 letterSpacing=5.25px", spacedBox, coreSpaced, 0);
        report.append("fontSize 39.375px->39px + letterSpacing parity (lh=0 & lh=63px): exact 0px\n");
    }

    /**
     * Verifies empty-field caret and placeholder alignment (no baseline jump on typing the first character, caret
     * vertically aligned with placeholder, multi-line placeholder unbroken, and dynamic empty-field transitions).
     */
    private static void emptyFieldAndCaretAlignment(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(280 * density);
        int heightPx = Math.round(140 * density);
        float whole24 = wholePxDp(24f, density);

        for (float lh : new float[] {whole24, 22.75f, wholePxDp(14f, density)}) {
            InputBox box = freshBox(host, widthPx, heightPx);
            configureWithCaret(box, 15f, true, true, "Hello", lh, 0xffff0000);
            layoutBox(box, widthPx, heightPx);
            box.edit.requestFocus();
            box.edit.setSelection(0);

            int padEmpty = box.edit.getTotalPaddingTop();
            Layout emptyLayout = box.edit.getLayout();
            check(emptyLayout != null, "empty layout null for lh=" + lh);
            int emptyTop = padEmpty + emptyLayout.getLineTop(0);
            int emptyBot = padEmpty + emptyLayout.getLineBottom(0);
            int emptyBase = padEmpty + emptyLayout.getLineBaseline(0);
            int[] hintInk = inkRows(box.edit, widthPx, heightPx, 0xff0000ff);
            int[] emptyCaretInk = inkRows(box.edit, widthPx, heightPx, 0xffff0000);

            // Type via Editable (exercises 0 -> 1 transition for both setLineSpacing+pad and span emptyTopPad).
            box.edit.getText().insert(0, "Hello");
            layoutBox(box, widthPx, heightPx);
            boolean usesSpacing = expectsLineSpacingMode(box, lh);
            if (!usesSpacing) {
                check(box.edit.getPaddingTop() == 0, "non-empty span/minFm field kept top padding for lh=" + lh);
            }
            Layout typedLayout = box.edit.getLayout();
            int typedBase = box.edit.getTotalPaddingTop() + typedLayout.getLineBaseline(0);
            int[] typedInk = inkRows(box.edit, widthPx, heightPx, 0xff000000);

            check(hintInk[0] >= 0 && typedInk[0] >= 0, "placeholder or typed text drew no ink for lh=" + lh);
            check(Math.abs(hintInk[0] - typedInk[0]) <= 1 && Math.abs(hintInk[1] - typedInk[1]) <= 1,
                    "lh=" + lh + " placeholder ink [" + hintInk[0] + ".." + hintInk[1]
                            + "] != typed ink [" + typedInk[0] + ".." + typedInk[1] + "]");
            check(Math.abs(emptyBase - typedBase) <= 1,
                    "lh=" + lh + " empty caret baseline " + emptyBase + " jumped to " + typedBase);
            check(emptyTop <= hintInk[0] + 1 && emptyBot >= hintInk[1] - 1,
                    "lh=" + lh + " empty caret [" + emptyTop + ".." + emptyBot
                            + "] misaligned with placeholder [" + hintInk[0] + ".." + hintInk[1] + "]");
            if (Build.VERSION.SDK_INT >= 29 && emptyCaretInk[0] >= 0) {
                check(emptyCaretInk[0] <= hintInk[0] + 2 && emptyCaretInk[1] >= hintInk[1] - 2,
                        "lh=" + lh + " drawn caret [" + emptyCaretInk[0] + ".." + emptyCaretInk[1]
                                + "] misaligned with placeholder [" + hintInk[0] + ".." + hintInk[1] + "]");
            }

            // Clearing back to empty must restore empty caret baseline & padding cleanly.
            box.edit.getText().delete(0, box.edit.length());
            layoutBox(box, widthPx, heightPx);
            int restoredBase = box.edit.getTotalPaddingTop() + box.edit.getLayout().getLineBaseline(0);
            check(restoredBase == emptyBase,
                    "lh=" + lh + " cleared baseline " + restoredBase + " != initial empty baseline " + emptyBase);
            assertSpanInvariant(box, lh);

            if (lh == whole24) {
                report.append("empty whole24: hint=[").append(hintInk[0]).append("..").append(hintInk[1])
                        .append("] typed=[").append(typedInk[0]).append("..").append(typedInk[1])
                        .append("] caret=[").append(emptyTop).append("..").append(emptyBot)
                        .append("] base=").append(emptyBase).append("->").append(typedBase)
                        .append(" padTop=").append(padEmpty).append('\n');
            }
        }

        // Empty field WITHOUT placeholder: caret baseline must not jump on first character.
        InputBox noHint = freshBox(host, widthPx, heightPx);
        configure(noHint, 15f, true, true, "", whole24);
        layoutBox(noHint, widthPx, heightPx);
        int noHintEmptyBase = noHint.edit.getTotalPaddingTop() + noHint.edit.getLayout().getLineBaseline(0);
        noHint.edit.getText().insert(0, "A");
        layoutBox(noHint, widthPx, heightPx);
        int noHintTypedBase = noHint.edit.getTotalPaddingTop() + noHint.edit.getLayout().getLineBaseline(0);
        check(Math.abs(noHintEmptyBase - noHintTypedBase) <= 1,
                "no-hint empty baseline " + noHintEmptyBase + " jumped to " + noHintTypedBase);

        // Multi-line placeholder: both line 0 and line 1 ink must match typed two-line text without clipping.
        int twoLineH = coreLayout("Hello\nWorld", 15f, whole24, density, widthPx).getHeight();
        InputBox multiHint = freshBox(host, widthPx, twoLineH);
        configure(multiHint, 15f, true, true, "Hello\nWorld", whole24);
        layoutBox(multiHint, widthPx, twoLineH);
        int[] multiHintInk = inkRows(multiHint.edit, widthPx, twoLineH, 0xff0000ff);
        multiHint.setValue("Hello\nWorld", 0);
        layoutBox(multiHint, widthPx, twoLineH);
        int[] multiTypedInk = inkRows(multiHint.edit, widthPx, twoLineH, 0xff000000);
        check(Math.abs(multiHintInk[0] - multiTypedInk[0]) <= 1
                && Math.abs(multiHintInk[1] - multiTypedInk[1]) <= 1,
                "2-line placeholder ink [" + multiHintInk[0] + ".." + multiHintInk[1]
                        + "] != typed [" + multiTypedInk[0] + ".." + multiTypedInk[1] + "]");

        // Dynamic lineHeight changes on an empty field with placeholder (0 -> whole24 -> 22.75 -> 14 -> whole24 -> 0).
        InputBox dynEmpty = freshBox(host, widthPx, heightPx);
        configure(dynEmpty, 15f, true, true, "Hello", 0f);
        layoutBox(dynEmpty, widthPx, heightPx);
        int natEmptyBase = dynEmpty.edit.getTotalPaddingTop() + dynEmpty.edit.getLayout().getLineBaseline(0);
        configure(dynEmpty, 15f, true, true, "Hello", whole24);
        layoutBox(dynEmpty, widthPx, heightPx);
        int looseEmptyBase = dynEmpty.edit.getTotalPaddingTop() + dynEmpty.edit.getLayout().getLineBaseline(0);
        int expectedLooseBase = coreLayout("Hello", 15f, whole24, density, widthPx).getLineBaseline(0);
        check(Math.abs(looseEmptyBase - expectedLooseBase) <= 1,
                "empty 0->whole24 baseline " + looseEmptyBase + " != expected " + expectedLooseBase);
        configure(dynEmpty, 15f, true, true, "Hello", 14f);
        layoutBox(dynEmpty, widthPx, heightPx);
        check(dynEmpty.edit.getPaddingTop() == 0 && dynEmpty.edit.getPaddingBottom() == 0,
                "tight empty field must have 0 vertical padding");
        check(dynEmpty.edit.getLineSpacingExtra() == 0f, "tight empty field leaked lineSpacingExtra");
        configure(dynEmpty, 15f, true, true, "Hello", 0f);
        layoutBox(dynEmpty, widthPx, heightPx);
        int resetEmptyBase = dynEmpty.edit.getTotalPaddingTop() + dynEmpty.edit.getLayout().getLineBaseline(0);
        check(resetEmptyBase == natEmptyBase,
                "empty whole24->0 baseline " + resetEmptyBase + " != natural " + natEmptyBase);
        check(dynEmpty.edit.getPaddingTop() == 0 && dynEmpty.edit.getPaddingBottom() == 0,
                "reset 0 leaked vertical padding");
        check(dynEmpty.edit.getLineSpacingExtra() == 0f, "reset 0 leaked lineSpacingExtra");
    }

    /**
     * Checks caret geometry and drawn caret / selection highlight on the empty final line after a trailing {@code '\n'}.
     * On API 28+ whole-pixel loose heights ({@code setMinimumFontMetrics} on API 35+, {@code setLineSpacing} +
     * constant padding on API 28–34), typing after a trailing {@code '\n'} produces zero caret jump and non-last vs
     * last lines share identical drawn caret and selection highlight heights.
     */
    private static void trailingNewlineCaretPosition(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(280 * density);
        int heightPx = Math.round(220 * density);
        float whole24 = wholePxDp(24f, density);

        for (float lh : new float[] {whole24, 22.75f, wholePxDp(14f, density)}) {
            Layout core = coreLayout("Hello\n", 15f, lh, density, widthPx);
            InputBox box = freshBox(host, widthPx, heightPx);
            configureWithCaret(box, 15f, true, true, "", lh, 0xffff0000);
            box.edit.setHighlightColor(0xff00ff00);
            box.setValue("Hello\n", 0);
            layoutBox(box, widthPx, heightPx);
            box.edit.requestFocus();
            box.edit.setSelection(6);
            Layout edit = box.edit.getLayout();
            check(edit.getLineCount() == 2, "trailing NL lineCount=" + edit.getLineCount());
            int trailBase = box.edit.getTotalPaddingTop() + edit.getLineBaseline(1);
            int[] trailCaretInk = inkRows(box.edit, widthPx, heightPx, 0xffff0000);
            int totalBefore = totalEditHeight(box);

            boolean zeroJumpPath = Build.VERSION.SDK_INT >= 35 || expectsLineSpacingMode(box, lh);
            if (zeroJumpPath) {
                check(Math.abs(totalBefore - core.getHeight()) <= 1,
                        "lh=" + lh + " trailing NL total height " + totalBefore + " != core " + core.getHeight());
            }

            // Typing on the trailing empty line must match coreLayout to 0 px on every API,
            // and produce 0 px caret jump on API 28+ whole-pixel loose heights & API 35+.
            box.edit.getText().insert(box.edit.length(), "W");
            layoutBox(box, widthPx, heightPx);
            assertSpanInvariant(box, lh);
            assertEditMatchesCore("trailingNL+type lh=" + lh, box,
                    coreLayout("Hello\nW", 15f, lh, density, widthPx), 0);

            int typedBase = box.edit.getTotalPaddingTop() + box.edit.getLayout().getLineBaseline(1);
            box.edit.setSelection(6);
            int[] line1CaretInk = inkRows(box.edit, widthPx, heightPx, 0xffff0000);
            box.edit.setSelection(0);
            int[] line0CaretInk = inkRows(box.edit, widthPx, heightPx, 0xffff0000);

            int clippedAbove = Math.max(0, -box.edit.getPaddingTop());
            if (zeroJumpPath) {
                check(Math.abs(trailBase - typedBase) <= 1,
                        "lh=" + lh + " trailing NL baseline jumped " + trailBase + " -> " + typedBase);
                if (Build.VERSION.SDK_INT >= 29 && trailCaretInk[0] >= 0 && line1CaretInk[0] >= 0) {
                    check(Math.abs(trailCaretInk[0] - line1CaretInk[0]) <= 1
                            && Math.abs(trailCaretInk[1] - line1CaretInk[1]) <= 1,
                            "lh=" + lh + " trailing NL caret jumped [" + trailCaretInk[0] + ".." + trailCaretInk[1]
                                    + "] -> [" + line1CaretInk[0] + ".." + line1CaretInk[1] + "]");
                }
                // Non-last line 0 and last line 1 must draw identical caret & selection highlight heights.
                if (Build.VERSION.SDK_INT >= 29 && line0CaretInk[0] >= 0 && line1CaretInk[0] >= 0) {
                    int h0 = line0CaretInk[1] - line0CaretInk[0];
                    int h1 = line1CaretInk[1] - line1CaretInk[0];
                    // A tight first line's caret starts above the field, which clips it.
                    check(Math.abs(h0 - h1) <= 1 + clippedAbove,
                            "lh=" + lh + " line0 caret height " + h0 + " != line1 caret height " + h1);
                }
                box.edit.setSelection(0, 5);
                int[] sel0 = inkRows(box.edit, widthPx, heightPx, 0xff00ff00);
                box.edit.setSelection(6, 7);
                int[] sel1 = inkRows(box.edit, widthPx, heightPx, 0xff00ff00);
                if (sel0[0] >= 0 && sel1[0] >= 0) {
                    int sh0 = sel0[1] - sel0[0];
                    int sh1 = sel1[1] - sel1[0];
                    check(Math.abs(sh0 - sh1) <= 1 + clippedAbove,
                            "lh=" + lh + " line0 selection height " + sh0 + " != line1 selection height " + sh1);
                }
            }
            if (lh == whole24) {
                report.append("trailingNL whole24: totalH=").append(totalBefore).append('/').append(core.getHeight())
                        .append(" base=").append(trailBase).append("->").append(typedBase)
                        .append(" caret=[").append(trailCaretInk[0]).append("..").append(trailCaretInk[1])
                        .append("]->[").append(line1CaretInk[0]).append("..").append(line1CaretInk[1]).append("]\n");
            }
        }
    }

    private static void singleLineUntouchedAndToggleClears(HostActivity host) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int heightPx = Math.round(120 * density);
        float whole24 = wholePxDp(24f, density);

        for (float lh : new float[] {whole24, 22.75f}) {
            InputBox box = freshBox(host, widthPx, heightPx);
            configure(box, 15f, false, true, "Hint", lh);
            box.setValue("Single line", 0);
            layoutBox(box, widthPx, heightPx);
            Layout natural = coreLayout("Single line", 15f, 0f, density, widthPx);
            check(box.edit.getLayout().getHeight() == natural.getHeight(),
                    "single-line input applied lineHeight=" + lh + ": "
                            + box.edit.getLayout().getHeight() + " vs " + natural.getHeight());
            check(lineHeightSpanCount(box.edit.getText()) == 0, "single-line input kept LineHeightSpan");
            check(box.edit.getPaddingTop() == 0 && box.edit.getPaddingBottom() == 0,
                    "single-line input kept vertical padding");
            check(box.edit.getLineSpacingExtra() == 0f, "single-line input kept lineSpacingExtra");

            // Multiline with lineHeight, then toggled back to single-line must strip spans, minFm, spacing & padding.
            configure(box, 15f, true, true, "Hint", lh);
            layoutBox(box, widthPx, heightPx);
            assertSpanInvariant(box, lh);
            configure(box, 15f, false, true, "Hint", lh);
            layoutBox(box, widthPx, heightPx);
            check(lineHeightSpanCount(box.edit.getText()) == 0, "switching to single-line leaked LineHeightSpan");
            check(box.edit.getPaddingTop() == 0 && box.edit.getPaddingBottom() == 0,
                    "switching to single-line leaked vertical padding");
            check(box.edit.getLineSpacingExtra() == 0f, "switching to single-line leaked lineSpacingExtra");
            check(box.edit.getLayout().getHeight() == natural.getHeight(),
                    "switching to single-line did not restore natural height for lh=" + lh);
            check(box.edit.getHint() instanceof String, "switching to single-line kept styled hint span");

            // Empty field toggling multiline true -> false must clear padding, lineSpacingExtra and minFm.
            InputBox emptyToggle = freshBox(host, widthPx, heightPx);
            configure(emptyToggle, 15f, true, true, "Hint", lh);
            layoutBox(emptyToggle, widthPx, heightPx);
            configure(emptyToggle, 15f, false, true, "Hint", lh);
            layoutBox(emptyToggle, widthPx, heightPx);
            check(emptyToggle.edit.getPaddingTop() == 0 && emptyToggle.edit.getPaddingBottom() == 0,
                    "empty multiline->single leaked padding for lh=" + lh);
            check(emptyToggle.edit.getLineSpacingExtra() == 0f, "empty multiline->single leaked lineSpacingExtra");
            check(lineHeightSpanCount(emptyToggle.edit.getText()) == 0, "empty multiline->single leaked span");
            check(emptyToggle.edit.getLayout().getHeight() == natural.getHeight(),
                    "empty multiline->single kept loose height " + emptyToggle.edit.getLayout().getHeight()
                            + " != natural " + natural.getHeight());
        }
    }

    private static void dynamicChangesAndReset(HostActivity host) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(800 * density);
        String text = "Alpha\nBeta\nGamma\nDelta";
        float whole24 = wholePxDp(24f, density);
        float whole30 = wholePxDp(30f, density);
        float whole28 = wholePxDp(28f, density);

        InputBox box = freshBox(host, widthPx, tallPx);
        configure(box, 15f, true, true, "Hint", whole24);
        box.setValue(text, 0);
        layoutBox(box, widthPx, tallPx);
        assertEditMatchesCore("initial whole24", box, coreLayout(text, 15f, whole24, density, widthPx), 0);
        assertSpanInvariant(box, whole24);

        configure(box, 15f, true, true, "Hint", whole30);
        layoutBox(box, widthPx, tallPx);
        assertEditMatchesCore("updated whole30", box, coreLayout(text, 15f, whole30, density, widthPx), 0);
        assertSpanInvariant(box, whole30);

        configure(box, 15f, true, true, "Hint", 22.75f);
        layoutBox(box, widthPx, tallPx);
        assertEditMatchesCore("fractional 22.75", box, coreLayout(text, 15f, 22.75f, density, widthPx), 0);
        assertSpanInvariant(box, 22.75f);

        configure(box, 15f, true, true, "Hint", 14f);
        layoutBox(box, widthPx, tallPx);
        assertEditMatchesCore("tight 14", box, coreLayout(text, 15f, 14f, density, widthPx), 0);
        assertSpanInvariant(box, 14f);

        // Font size change while keeping whole-px lineHeight must recalculate natural metrics, spacing & minFm.
        configure(box, 20f, true, true, "Hint", whole28);
        layoutBox(box, widthPx, tallPx);
        assertEditMatchesCore("font 20 lh whole28", box, coreLayout(text, 20f, whole28, density, widthPx), 0);
        assertSpanInvariant(box, whole28);

        // Transition back to whole-px loose (drops spans cleanly on API 28+) and then to 0.
        configure(box, 15f, true, true, "Hint", whole24);
        layoutBox(box, widthPx, tallPx);
        assertEditMatchesCore("back to whole24", box, coreLayout(text, 15f, whole24, density, widthPx), 0);
        assertSpanInvariant(box, whole24);

        configure(box, 15f, true, true, "Hint", 0f);
        layoutBox(box, widthPx, tallPx);
        check(lineHeightSpanCount(box.edit.getText()) == 0, "resetting lineHeight to 0 leaked spans");
        check(box.edit.getLineSpacingExtra() == 0f && box.edit.getPaddingTop() == 0
                && box.edit.getPaddingBottom() == 0, "resetting lineHeight to 0 leaked spacing or padding");
        assertEditMatchesCore("reset 0", box, coreLayout(text, 15f, 0f, density, widthPx), 0);
        check(box.edit.getHint() instanceof String, "resetting lineHeight to 0 kept styled hint");
    }

    private static void editingAndReflowStayExact(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(2000 * density);
        float whole24 = wholePxDp(24f, density);

        for (float lh : new float[] {22.75f, 14f, whole24, wholePxDp(14f, density)}) {
            StringBuilder sb = new StringBuilder();
            for (int i = 1; i <= 32; i++) {
                if (i > 1) sb.append('\n');
                sb.append("Line ").append(i).append(" hello");
            }
            InputBox box = freshBox(host, widthPx, tallPx);
            configure(box, 15f, true, true, "", lh);
            box.setValue(sb.toString(), 0);
            layoutBox(box, widthPx, tallPx);
            assertSpanInvariant(box, lh);

            // In-place edit on line 15 (tests DynamicLayout incremental reflow global `v` adjustment).
            int p15 = box.edit.getLayout().getLineStart(15);
            box.edit.getText().insert(p15 + 2, "X");
            assertSpanInvariant(box, lh);
            assertEditMatchesCore("edit15 lh=" + lh, box,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), 0);

            // Insert at paragraph start right after '\n' (chunk boundary!).
            int p16 = box.edit.getLayout().getLineStart(16);
            box.edit.getText().insert(p16, "Z");
            assertSpanInvariant(box, lh);
            assertEditMatchesCore("paraStart lh=" + lh, box,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), 0);

            // Cross-chunk newline deletion (deletes '\n' at end of chunk 2 / line 16).
            box.edit.getText().delete(p16 - 1, p16);
            assertSpanInvariant(box, lh);
            assertEditMatchesCore("crossChunkDel lh=" + lh, box,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), 1);
            box.edit.getText().insert(p16 - 1, "\n");
            assertSpanInvariant(box, lh);

            // 20 consecutive Enters in the same chunk must trigger a clean chunk split past CHUNK_MAX_PARAGRAPHS.
            int splitAt = box.edit.getLayout().getLineStart(4);
            for (int k = 0; k < 20; k++) {
                box.edit.getText().insert(splitAt + k * 2, "a\n");
                assertSpanInvariant(box, lh);
            }
            Layout core20 = coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx);
            assertEditMatchesCore("20Enters lh=" + lh, box, core20, 2);
            box.edit.setBreakStrategy(box.edit.getBreakStrategy());
            layoutBox(box, widthPx, tallPx);
            assertEditMatchesCore("20Enters-full lh=" + lh, box, core20, 0);

            // Append trailing '\n', type, then delete back onto the trailing '\n'.
            int end = box.edit.length();
            box.edit.getText().insert(end, "\n");
            assertSpanInvariant(box, lh);
            box.edit.getText().insert(box.edit.length(), "Last");
            assertSpanInvariant(box, lh);
            box.edit.getText().delete(box.edit.length() - 4, box.edit.length());
            assertSpanInvariant(box, lh);
            box.edit.getText().insert(box.edit.length(), "LineEnd");
            assertSpanInvariant(box, lh);
            layoutBox(box, widthPx, tallPx);
            assertEditMatchesCore("appendNL+del+type lh=" + lh, box,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), 0);

            // Multi-line insertText, clear all, retype.
            box.edit.setSelection(0, box.edit.length());
            box.insertText("First\nSecond\nThird");
            assertSpanInvariant(box, lh);
            layoutBox(box, widthPx, tallPx);
            assertEditMatchesCore("insertText lh=" + lh, box,
                    coreLayout("First\nSecond\nThird", 15f, lh, density, widthPx), 0);

            box.edit.getText().delete(0, box.edit.length());
            assertSpanInvariant(box, lh);
            box.edit.getText().insert(0, "After clear\nNext line");
            assertSpanInvariant(box, lh);
            layoutBox(box, widthPx, tallPx);
            assertEditMatchesCore("clear+retype lh=" + lh, box,
                    coreLayout("After clear\nNext line", 15f, lh, density, widthPx), 0);
        }
        report.append("editing, chunk-split & DynamicLayout reflow: exact across 22.75 / 14 / whole24\n");
    }

    /**
     * Regression for typed text coalescing into chunks: typing 400 lines one-by-one with Enter at the end in span mode
     * must coalesce into ~51 chunk spans instead of degenerating into 401 single-paragraph spans.
     */
    private static void typedLinesCoalesceIntoChunks(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(1200 * density);

        for (float lh : new float[] {22.75f, 14f}) {
            InputBox box = freshBox(host, widthPx, tallPx);
            configure(box, 15f, true, true, "", lh);
            layoutBox(box, widthPx, tallPx);
            Editable s = box.edit.getText();
            for (int i = 1; i <= 400; i++) {
                s.insert(s.length(), "Line " + i);
                s.insert(s.length(), "\n");
            }
            assertSpanInvariant(box, lh);
            int spans = lineHeightSpanCount(s);
            check(spans <= 60, "400 typed lines (lh=" + lh + ") did not coalesce: spans=" + spans);
            if (lh == 22.75f) {
                report.append("400 typed Enters (lh=22.75): spans=").append(spans).append(" (coalesced)\n");
            }

            // Backspacing the only character on the trailing line back to '\n' produces an empty repair zone
            // (repairStart == repairEnd == len): it must NOT tear down and recreate the preceding valid chunk.
            InputBox keepPrev = freshBox(host, widthPx, tallPx);
            configure(keepPrev, 15f, true, true, "", lh);
            keepPrev.setValue("Line 1\nLine 2\n", 0);
            layoutBox(keepPrev, widthPx, tallPx);
            Editable ks = keepPrev.edit.getText();
            ks.insert(ks.length(), "a");
            assertSpanInvariant(keepPrev, lh);
            LineHeightSpan[] beforeDel = ks.getSpans(0, ks.length(), LineHeightSpan.class);
            LineHeightSpan prevChunk = null;
            for (LineHeightSpan sp : beforeDel) {
                if (ks.getSpanStart(sp) == 0 && ks.getSpanEnd(sp) == "Line 1\nLine 2\n".length()) {
                    prevChunk = sp;
                }
            }
            check(prevChunk != null, "expected preceding chunk [0..14] before trailing backspace");
            ks.delete(ks.length() - 1, ks.length());
            assertSpanInvariant(keepPrev, lh);
            boolean keptSame = false;
            for (LineHeightSpan sp : ks.getSpans(0, ks.length(), LineHeightSpan.class)) {
                if (sp == prevChunk) keptSame = true;
            }
            check(keptSame, "empty trailing-newline repair unnecessarily replaced preceding chunk for lh=" + lh);
        }
    }

    /**
     * Regression for fractional line-height edit drift: 200 lines at exact half-pixel height (52.5 px) undergoing 40
     * mid-document insertions and deletions must clamp back toward the grid instead of accumulating tens of pixels of
     * drift.
     */
    private static void fractionalEditsDoNotDrift(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(1200 * density);
        float halfPxDp = 52.5f / density;

        StringBuilder sb = new StringBuilder();
        for (int i = 1; i <= 200; i++) {
            if (i > 1) sb.append('\n');
            sb.append("Row ").append(i);
        }
        InputBox box = freshBox(host, widthPx, tallPx);
        configure(box, 15f, true, true, "", halfPxDp);
        box.setValue(sb.toString(), 0);
        layoutBox(box, widthPx, tallPx);

        Editable s = box.edit.getText();
        for (int step = 0; step < 40; step++) {
            Layout l = box.edit.getLayout();
            int line = (step * 7 + 5) % Math.max(2, l.getLineCount() - 2);
            int start = l.getLineStart(line);
            if (step % 2 == 0) {
                s.insert(start, "Inserted " + step + "\n");
            } else {
                int end = l.getLineEnd(line);
                if (end > start) s.delete(start, end);
            }
            assertSpanInvariant(box, halfPxDp);
        }
        Layout edit = box.edit.getLayout();
        Layout core = coreLayout(s.toString(), 15f, halfPxDp, density, widthPx);
        check(edit.getLineCount() == core.getLineCount(),
                "52.5px 40-edit lineCount " + edit.getLineCount() + " != core " + core.getLineCount());
        int drift = Math.abs(edit.getHeight() - core.getHeight());
        int maxLineDrift = 0;
        for (int i = 0; i < core.getLineCount(); i++) {
            maxLineDrift = Math.max(maxLineDrift, Math.abs(edit.getLineTop(i) - core.getLineTop(i)));
        }
        check(drift <= 2 && maxLineDrift <= 2,
                "52.5px 40-edit drift=" + drift + "px maxLineDrift=" + maxLineDrift
                        + "px (edit=" + edit.getHeight() + " core=" + core.getHeight() + ")");
        report.append("52.5px 200-line 40 edits: editH=").append(edit.getHeight())
                .append(" coreH=").append(core.getHeight()).append(" drift=").append(drift)
                .append("px maxLineDrift=").append(maxLineDrift).append("px\n");
    }

    /**
     * Tests the pre-spanned paste filter across mid-line pastes, chunk-boundary pastes, trailing-newline pastes,
     * large selection replacement, maxLength clipping, foreign-span &amp; {@code LineHeightSpan.Standard} stripping,
     * oversized wrapped paragraphs, and non-newline multi-paragraph growth.
     */
    private static void pasteSelectionAndMaxLengthStayExact(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(1200 * density);
        float whole24 = wholePxDp(24f, density);

        StringBuilder doc = new StringBuilder();
        for (int i = 1; i <= 120; i++) {
            if (i > 1) doc.append('\n');
            doc.append("Base paragraph ").append(i).append(" text");
        }
        StringBuilder pasteNoTrail = new StringBuilder();
        for (int i = 1; i <= 80; i++) {
            if (i > 1) pasteNoTrail.append('\n');
            pasteNoTrail.append("Pasted paragraph ").append(i).append(" content");
        }
        String pasteWithTrail = pasteNoTrail + "\n";

        for (float lh : new float[] {22.75f, whole24}) {
            InputBox box = freshBox(host, widthPx, tallPx);
            configure(box, 15f, true, true, "", lh);
            box.setValue(doc.toString(), 0);
            layoutBox(box, widthPx, tallPx);
            assertSpanInvariant(box, lh);

            // 1. Mid-line paste without trailing '\n'.
            int mid = box.edit.length() / 2;
            box.edit.setSelection(mid);
            box.insertText(pasteNoTrail.toString());
            assertSpanInvariant(box, lh);
            Layout coreMid = coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx);
            assertEditMatchesCore("midPaste lh=" + lh, box, coreMid, 2);
            box.edit.setBreakStrategy(box.edit.getBreakStrategy());
            layoutBox(box, widthPx, tallPx);
            assertEditMatchesCore("midPaste-full lh=" + lh, box, coreMid, 0);

            // 2. Replace a multi-chunk selection with a paste ending in '\n'.
            int selStart = box.edit.getLayout().getLineStart(20) + 3;
            int selEnd = box.edit.getLayout().getLineStart(95) + 4;
            box.edit.setSelection(selStart, selEnd);
            box.insertText(pasteWithTrail);
            assertSpanInvariant(box, lh);
            Layout coreSel = coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx);
            assertEditMatchesCore("selReplacePaste lh=" + lh, box, coreSel, 2);
            box.edit.setBreakStrategy(box.edit.getBreakStrategy());
            layoutBox(box, widthPx, tallPx);
            assertEditMatchesCore("selReplacePaste-full lh=" + lh, box, coreSel, 0);

            // 3. Paste ending in '\n' at EOF (incremental layout before setBreakStrategy, then full layout).
            box.edit.setSelection(box.edit.length());
            box.insertText(pasteWithTrail);
            assertSpanInvariant(box, lh);
            Layout coreEof = coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx);
            assertEditMatchesTrailingNewline("eofPaste lh=" + lh, box, coreEof, 2);
            box.edit.setBreakStrategy(box.edit.getBreakStrategy());
            layoutBox(box, widthPx, tallPx);
            assertEditMatchesTrailingNewline("eofPaste-full lh=" + lh, box, coreEof,
                    (Build.VERSION.SDK_INT >= 35 || expectsLineSpacingMode(box, lh)) ? 1 : 0);

            // 4. Delete a large multi-chunk selection (incremental + full layout).
            int dStart = box.edit.getLayout().getLineStart(10);
            int dEnd = box.edit.getLayout().getLineStart(130);
            box.edit.getText().delete(dStart, dEnd);
            assertSpanInvariant(box, lh);
            Layout coreDel = coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx);
            assertEditMatchesTrailingNewline("bigDel lh=" + lh, box, coreDel, 2);
            box.edit.setBreakStrategy(box.edit.getBreakStrategy());
            layoutBox(box, widthPx, tallPx);
            assertEditMatchesTrailingNewline("bigDel-full lh=" + lh, box, coreDel,
                    (Build.VERSION.SDK_INT >= 35 || expectsLineSpacingMode(box, lh)) ? 1 : 0);

            // 4b. Select-all (0..len) + large paste (>= 8 lines) without setBreakStrategy.
            box.edit.setSelection(0, box.edit.length());
            box.insertText(pasteNoTrail.toString());
            assertSpanInvariant(box, lh);
            assertEditMatchesCore("selectAllPaste lh=" + lh, box,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), 1);

            // 4c. Exact single-chunk selection replacement (lines 8..16) without setBreakStrategy.
            int cStart = box.edit.getLayout().getLineStart(8);
            int cEnd = box.edit.getLayout().getLineStart(16);
            box.edit.setSelection(cStart, cEnd);
            box.insertText("Replaced A\nReplaced B\n");
            assertSpanInvariant(box, lh);
            assertEditMatchesCore("exactChunkReplace lh=" + lh, box,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), 2);

            // 4d. Cross-chunk multi-line delete & replace followed by undo must preserve spans and layout.
            InputBox undoBox = freshBox(host, widthPx, tallPx);
            configure(undoBox, 15f, true, true, "", lh);
            undoBox.setValue(doc.toString(), 0);
            layoutBox(undoBox, widthPx, tallPx);
            int uStart = undoBox.edit.getLayout().getLineStart(4) + 2;
            int uEnd = undoBox.edit.getLayout().getLineStart(28) + 3;
            undoBox.edit.setSelection(uStart, uEnd);
            undoBox.insertText("UndoOne\nUndoTwo");
            assertSpanInvariant(undoBox, lh);
            undoBox.edit.onTextContextMenuItem(android.R.id.undo);
            assertSpanInvariant(undoBox, lh);
            layoutBox(undoBox, widthPx, tallPx);
            assertEditMatchesCore("crossChunkReplaceUndo lh=" + lh, undoBox,
                    coreLayout(undoBox.edit.getText().toString(), 15f, lh, density, widthPx), 0);
            undoBox.edit.setSelection(uStart, uEnd);
            undoBox.insertText("");
            assertSpanInvariant(undoBox, lh);
            undoBox.edit.onTextContextMenuItem(android.R.id.undo);
            assertSpanInvariant(undoBox, lh);
            layoutBox(undoBox, widthPx, tallPx);
            assertEditMatchesCore("crossChunkDeleteUndo lh=" + lh, undoBox,
                    coreLayout(undoBox.edit.getText().toString(), 15f, lh, density, widthPx), 0);

            // 5. Paste clipped by maxLength must preserve valid chunks.
            InputBox limited = freshBox(host, widthPx, tallPx);
            configureWithMaxLength(limited, 15f, true, true, "", lh, 600);
            limited.setValue("Head line\nTail line", 0);
            layoutBox(limited, widthPx, tallPx);
            limited.edit.setSelection(5);
            limited.insertText(pasteWithTrail);
            check(Character.codePointCount(limited.edit.getText(), 0, limited.edit.length()) == 600,
                    "maxLength did not clip paste to 600 code points");
            assertSpanInvariant(limited, lh);
            layoutBox(limited, widthPx, tallPx);
            assertEditMatchesCore("maxLengthPaste lh=" + lh, limited,
                    coreLayout(limited.edit.getText().toString(), 15f, lh, density, widthPx), 0);

            // 6. Foreign LineHeightSpan copied in-process from another InputBox must be stripped cleanly across
            // spanned (lh=14), unset (lh=0), single-line, and zero-span (whole24) targets.
            SpannableString foreign = new SpannableString(box.edit.getText().subSequence(0, Math.min(400, box.edit.length())));
            for (Object[] cfg : new Object[][] {
                    {"foreign->tight14", true, 14f},
                    {"foreign->unset0", true, 0f},
                    {"foreign->single", false, whole24},
                    {"foreign->whole24", true, whole24},
            }) {
                String lbl = (String) cfg[0];
                boolean multi = (Boolean) cfg[1];
                float targetLh = (Float) cfg[2];
                InputBox target = freshBox(host, widthPx, tallPx);
                configure(target, 15f, multi, true, "", targetLh);
                target.setValue("Start", 0);
                layoutBox(target, widthPx, tallPx);
                target.edit.getText().insert(5, foreign);
                assertSpanInvariant(target, multi ? targetLh : 0f);
                layoutBox(target, widthPx, tallPx);
                if (multi) {
                    assertEditMatchesCore(lbl, target,
                            coreLayout(target.edit.getText().toString(), 15f, targetLh, density, widthPx), 0);
                } else {
                    check(lineHeightSpanCount(target.edit.getText()) == 0, lbl + " leaked LineHeightSpan");
                }
            }

            // 6b. External rich-text LineHeightSpan.Standard(50dp) must be stripped when lineHeight > 0
            // (including API 28-34 setLineSpacing and API 35+ setMinimumFontMetrics zero-span modes).
            if (Build.VERSION.SDK_INT >= 29) {
                SpannableString rich = new SpannableString("Rich line 1\nRich line 2\nRich line 3");
                rich.setSpan(new LineHeightSpan.Standard(Math.round(50f * density)),
                        0, rich.length(), Spanned.SPAN_INCLUSIVE_INCLUSIVE);
                InputBox richTarget = freshBox(host, widthPx, tallPx);
                configure(richTarget, 15f, true, true, "", lh);
                richTarget.setValue("Before\n", 0);
                layoutBox(richTarget, widthPx, tallPx);
                richTarget.edit.getText().insert(richTarget.edit.length(), rich);
                assertSpanInvariant(richTarget, lh);
                layoutBox(richTarget, widthPx, tallPx);
                assertEditMatchesCore("richStandardPaste lh=" + lh, richTarget,
                        coreLayout(richTarget.edit.getText().toString(), 15f, lh, density, widthPx), 0);
            }
        }

        // 7. Oversized paragraphs (> 1024 chars each) stay in separate chunks rather than bundling 8 giant paragraphs.
        StringBuilder longPara = new StringBuilder();
        for (int k = 0; k < 60; k++) longPara.append("Long wrapped prose sentence ");
        String threeLong = longPara + "\n" + longPara + "\n" + longPara;
        InputBox prose = freshBox(host, widthPx, tallPx);
        configure(prose, 15f, true, true, "", 22.75f);
        prose.setValue(threeLong, 0);
        layoutBox(prose, widthPx, tallPx);
        assertSpanInvariant(prose, 22.75f);
        check(lineHeightSpanCount(prose.edit.getText()) == 3,
                "3 oversized paragraphs should stay in 3 separate chunks, got " + lineHeightSpanCount(prose.edit.getText()));
        assertEditMatchesCore("3longParas", prose,
                coreLayout(threeLong, 15f, 22.75f, density, widthPx), 0);

        // 8. Non-newline insertion > 2,048 chars into a multi-paragraph chunk must auto-split it, while a single
        // merged oversized paragraph must stay one span without thrashing on subsequent keystrokes.
        InputBox grow = freshBox(host, widthPx, tallPx);
        configure(grow, 15f, true, true, "", 22.75f);
        grow.setValue("a\nb\nc\nd\ne\nf\ng\nh", 0);
        layoutBox(grow, widthPx, tallPx);
        check(lineHeightSpanCount(grow.edit.getText()) == 1, "8 short paras should start in 1 chunk");
        StringBuilder bigNoNl = new StringBuilder(3000);
        for (int k = 0; k < 300; k++) bigNoNl.append("0123456789");
        grow.edit.getText().insert(1, bigNoNl.toString());
        assertSpanInvariant(grow, 22.75f);
        check(lineHeightSpanCount(grow.edit.getText()) >= 2,
                "multi-paragraph chunk > 2048 chars should split without newline, got "
                        + lineHeightSpanCount(grow.edit.getText()));
        layoutBox(grow, widthPx, tallPx);
        assertEditMatchesCore("growNoNlSplit", grow,
                coreLayout(grow.edit.getText().toString(), 15f, 22.75f, density, widthPx), 0);

        InputBox merged = freshBox(host, widthPx, tallPx);
        configure(merged, 15f, true, true, "", 22.75f);
        merged.setValue("a\nb\nc\nd\ne\nf\ng\nh", 0);
        layoutBox(merged, widthPx, tallPx);
        for (int i = merged.edit.length() - 1; i >= 0; i--) {
            if (merged.edit.getText().charAt(i) == '\n') merged.edit.getText().delete(i, i + 1);
        }
        merged.edit.getText().insert(0, bigNoNl.toString());
        LineHeightSpan[] beforeTyping = merged.edit.getText().getSpans(0, merged.edit.length(), LineHeightSpan.class);
        check(beforeTyping.length == 1, "merged single paragraph should have 1 span, got " + beforeTyping.length);
        for (int k = 0; k < 5; k++) merged.edit.getText().insert(k, "z");
        LineHeightSpan[] afterTyping = merged.edit.getText().getSpans(0, merged.edit.length(), LineHeightSpan.class);
        check(afterTyping.length == 1 && afterTyping[0] == beforeTyping[0],
                "single oversized paragraph thrashed/recreated span during typing");
        assertSpanInvariant(merged, 22.75f);

        report.append("paste (mid/replace/EOF/selectAll/chunk/undo/maxLength/foreign/Standard/grow): PASS\n");
    }

    private static void imeCompositionSurvivesLineHeightChanges(HostActivity host) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int heightPx = Math.round(200 * density);
        float whole24 = wholePxDp(24f, density);
        float whole28 = wholePxDp(28f, density);

        InputBox box = freshBox(host, widthPx, heightPx);
        configure(box, 15f, true, true, "Hint", whole24);
        layoutBox(box, widthPx, heightPx);
        InputConnection ic = box.edit.onCreateInputConnection(new EditorInfo());
        // Starts from empty (exercises setLineSpacing+pad on API 28-34 and setMinimumFontMetrics on API 35+).
        ic.setComposingText("n", 1);
        check(BaseInputConnection.getComposingSpanStart(box.edit.getText()) == 0
                && BaseInputConnection.getComposingSpanEnd(box.edit.getText()) == 1,
                "0->1 transition dropped IME composition");
        ic.setComposingText("ni", 1);
        // Switch across fractional span mode <-> whole-px native mode during active composition.
        configure(box, 15f, true, true, "Hint", 22.75f);
        configure(box, 15f, true, true, "Hint", whole28);
        check(BaseInputConnection.getComposingSpanStart(box.edit.getText()) == 0
                && BaseInputConnection.getComposingSpanEnd(box.edit.getText()) == 2,
                "changing lineHeight dropped IME composition");
        // Delete back to empty and resume composing.
        ic.setComposingText("", 1);
        ic.setComposingText("h", 1);
        check(BaseInputConnection.getComposingSpanStart(box.edit.getText()) == 0
                && BaseInputConnection.getComposingSpanEnd(box.edit.getText()) == 1,
                "empty->composing resume dropped IME composition");
        ic.commitText("你好\n第二行", 1);
        layoutBox(box, widthPx, heightPx);
        assertSpanInvariant(box, whole28);
        assertEditMatchesCore("after IME commit lh=whole28", box,
                coreLayout("你好\n第二行", 15f, whole28, density, widthPx), 0);
    }

    private static void readonlyAndUndoKeepLineHeight(HostActivity host) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int heightPx = Math.round(300 * density);
        String text = "Read\nOnly\nLines";
        float whole24 = wholePxDp(24f, density);

        for (float lh : new float[] {whole24, 22.75f}) {
            InputBox box = freshBox(host, widthPx, heightPx);
            configure(box, 15f, true, false, "", lh);
            box.setValue(text, 0);
            layoutBox(box, widthPx, heightPx);
            assertEditMatchesCore("readonly " + lh, box, coreLayout(text, 15f, lh, density, widthPx), 0);

            configure(box, 15f, true, true, "", lh);
            layoutBox(box, widthPx, heightPx);
            assertSpanInvariant(box, lh);
            assertEditMatchesCore("readonly->editable " + lh, box, coreLayout(text, 15f, lh, density, widthPx), 0);

            // Type via insertText then undo; spans and layout must still match.
            box.edit.setSelection(box.edit.length());
            box.insertText("\nAdded");
            assertSpanInvariant(box, lh);
            box.edit.onTextContextMenuItem(android.R.id.undo);
            assertSpanInvariant(box, lh);
            layoutBox(box, widthPx, heightPx);
            assertEditMatchesCore("after undo " + lh, box,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), 0);
        }
    }

    private static void longDocumentReflowStaysLocal(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(1200 * density);
        float whole24 = wholePxDp(24f, density);
        StringBuilder big = new StringBuilder();
        for (int i = 1; i <= 400; i++) {
            if (i > 1) big.append('\n');
            big.append("Paragraph ").append(i).append(" with some text to simulate a long document.");
        }
        // 1. Whole-pixel loose (0 spans on API 28+).
        InputBox zeroSpan = freshBox(host, widthPx, tallPx);
        configure(zeroSpan, 15f, true, true, "", whole24);
        zeroSpan.setValue(big.toString(), 0);
        layoutBox(zeroSpan, widthPx, tallPx);
        assertSpanInvariant(zeroSpan, whole24);
        int linesW = zeroSpan.edit.getLayout().getLineCount();
        int expectedW = Math.round(linesW * whole24 * density);
        check(totalEditHeight(zeroSpan) == expectedW,
                "400-para whole24 height " + totalEditHeight(zeroSpan) + " != " + expectedW);

        // 2. Fractional fallback (chunked spans <= 60).
        InputBox box = freshBox(host, widthPx, tallPx);
        configure(box, 15f, true, true, "", 22.75f);
        box.setValue(big.toString(), 0);
        layoutBox(box, widthPx, tallPx);
        assertSpanInvariant(box, 22.75f);
        int spanCount = lineHeightSpanCount(box.edit.getText());
        check(spanCount <= 60, "400-para doc should be chunked (<= 60 spans), got " + spanCount);
        int lines = box.edit.getLayout().getLineCount();
        int expected = Math.round(lines * 22.75f * density);
        check(box.edit.getLayout().getHeight() == expected,
                "400-para height " + box.edit.getLayout().getHeight() + " != " + expected);

        int pos = box.edit.getLayout().getLineStart(lines / 2);
        long t0 = System.nanoTime();
        for (int k = 0; k < 20; k++) box.edit.getText().insert(pos + k, "x");
        double msPerKey = (System.nanoTime() - t0) / 20e6;
        assertSpanInvariant(box, 22.75f);
        check(box.edit.getLayout().getHeight() == expected,
                "400-para height drifted after edits: " + box.edit.getLayout().getHeight() + " != " + expected);
        check(msPerKey < 5.0,
                String.format("400-para typing reflowed whole document: %.2fms/key", msPerKey));
        report.append(String.format("400-para (%d lines): whole24 spans=%d exact | 22.75 spans=%d %.2fms/key\n",
                lines, lineHeightSpanCount(zeroSpan.edit.getText()), spanCount, msPerKey));
    }

    /**
     * Full vertical slice: JS bundle -> nsh-core (AndroidTextEngine.round_input_line_height) -> Rust encode::input ->
     * JNI Mounter.input -> InputBox. Verifies BOTH whole (24) and fractional (22.75) lineHeight resolve to whole
     * device pixels (0 spans on API 28+!) with 1:1 box-to-EditText height parity, single-line untouched, and accurate
     * JS-delivered {@code onChange} / {@code onCaretMove} across forward Delete, multiline lines, and dynamic toggles.
     */
    private void mountedFromJsCarriesLineHeightThroughMounter(HostActivity host, StringBuilder report) throws Exception {
        File bundle = new File(getTargetContext().getFilesDir(), "line-height-e2e.js");
        String js = ""
                + "import { mount, signal } from \"nsh\";\n"
                + "import { Input } from \"nsh/base\";\n"
                + "import { component, element, insert, prop } from \"nsh:rt\";\n"
                + "const TEXT = Array.from({ length: 32 }, (_, i) => `Line ${i + 1} 中文测试 hello world`).join(\"\\n\");\n"
                + "const log = signal(\"init\");\n"
                + "const push = (tag) => log.set(log() + \"|\" + tag);\n"
                + "mount(() => {\n"
                + "  const root = element(\"view\");\n"
                + "  prop(root, \"style\", { width: 320, flexDirection: \"column\" });\n"
                + "  const out = element(\"text\");\n"
                + "  insert(out, () => log());\n"
                + "  insert(root, [\n"
                + "    component(Input, { multiline: true, value: TEXT, style: { width: 320, fontSize: 15, lineHeight: 24 } }),\n"
                + "    component(Input, { multiline: true, value: TEXT, style: { width: 320, fontSize: 15, lineHeight: 22.75 } }),\n"
                + "    component(Input, { value: \"Single line\", style: { width: 320, fontSize: 15, lineHeight: 24 } }),\n"
                + "    component(Input, {\n"
                + "      multiline: true,\n"
                + "      defaultValue: \"x\",\n"
                + "      onChange: (e) => push(\"ch:\" + e.value.length),\n"
                + "      onCaretMove: (e) => push(\"cm:\" + Math.round(e.bounds.size.height)),\n"
                + "      style: { width: 320, fontSize: 15, lineHeight: 14 },\n"
                + "    }),\n"
                + "    component(Input, {\n"
                + "      multiline: true,\n"
                + "      defaultValue: \"ab\",\n"
                + "      onChange: (e) => push(\"och:\" + e.value.length),\n"
                + "      onCaretMove: (e) => push(\"ocm:\" + Math.round(e.bounds.origin.x)),\n"
                + "      style: { width: 320, fontSize: 15, lineHeight: 24, textAlign: \"right\" },\n"
                + "    }),\n"
                + "    out,\n"
                + "  ]);\n"
                + "  return root;\n"
                + "});\n";
        Files.write(bundle.toPath(), js.getBytes(StandardCharsets.UTF_8));
        onMain(() -> {
            host.root.removeAllViews();
            host.root.addView(host.surface, new FrameLayout.LayoutParams(-1, -1));
            check(host.surface.loadBundleFile(bundle), "failed to load e2e JS bundle");
        });
        AtomicReference<InputBox[]> mounted = new AtomicReference<>();
        long deadline = SystemClock.uptimeMillis() + 5000;
        while (SystemClock.uptimeMillis() < deadline) {
            onMain(() -> {
                List<InputBox> boxes = new ArrayList<>();
                collectInputs(host.surface, boxes);
                if (boxes.size() < 5) return;
                List<InputBox> multis = new ArrayList<>();
                InputBox single = null;
                for (InputBox b : boxes) {
                    if (b.multiline()) multis.add(b);
                    else single = b;
                }
                if (multis.size() < 4 || single == null) return;
                InputBox m24 = multis.get(0), mFrac = multis.get(1),
                        caretBox = multis.get(2), orderBox = multis.get(3);
                Layout ml24 = m24.edit.getLayout(), mlFrac = mFrac.edit.getLayout(), sl = single.edit.getLayout();
                String logStr = findLogText(host.surface);
                if (ml24 == null || mlFrac == null || sl == null || m24.getHeight() <= 0 || ml24.getLineCount() < 32
                        || caretBox.edit.getLayout() == null || orderBox.edit.getLayout() == null || logStr == null) {
                    return;
                }
                mounted.set(new InputBox[] {m24, mFrac, single, caretBox, orderBox});
            });
            if (mounted.get() != null) break;
            SystemClock.sleep(50);
        }
        check(mounted.get() != null, "timed out waiting for e2e JS bundle to mount InputBoxes");
        InputBox m24 = mounted.get()[0], mFrac = mounted.get()[1], single = mounted.get()[2],
                caretBox = mounted.get()[3], orderBox = mounted.get()[4];

        // 1. Focus caretBox ("x", lh=14) at (0, 0), wait for initial focus onCaretMove, then forward-delete (0, 1).
        // Selection stays (0, 0). With spans (API 26-27) line 0 reflows from tight 14dp to natural height, and JS must
        // receive both onChange("") and an updated onCaretMove; from API 28 on the caret stays as it is.
        onMain(() -> {
            caretBox.edit.requestFocus();
            check(caretBox.edit.hasFocus(), "caretBox failed to take focus");
            caretBox.edit.setSelection(0, 0);
        });
        AtomicReference<String> beforeDel = new AtomicReference<>();
        long focusDeadline = SystemClock.uptimeMillis() + 3000;
        while (SystemClock.uptimeMillis() < focusDeadline) {
            onMain(() -> {
                String logStr = findLogText(host.surface);
                if (logStr != null && logStr.contains("|cm:")) beforeDel.set(logStr);
            });
            if (beforeDel.get() != null) break;
            SystemClock.sleep(30);
        }
        check(beforeDel.get() != null, "timed out waiting for focus onCaretMove in JS log");
        String initialCm = beforeDel.get().substring(beforeDel.get().lastIndexOf("|cm:") + 4);
        int baseLen = beforeDel.get().length();
        onMain(() -> caretBox.edit.getText().delete(0, 1));
        AtomicReference<String> delTail = new AtomicReference<>();
        long delDeadline = SystemClock.uptimeMillis() + 3000;
        while (SystemClock.uptimeMillis() < delDeadline) {
            onMain(() -> {
                String logStr = findLogText(host.surface);
                if (logStr != null && logStr.length() > baseLen) {
                    String tail = logStr.substring(baseLen);
                    if (tail.contains("|ch:0") && (Build.VERSION.SDK_INT >= 28 || tail.contains("|cm:"))) delTail.set(tail);
                }
            });
            if (delTail.get() != null) break;
            SystemClock.sleep(30);
        }
        check(delTail.get() != null,
                "timed out waiting for onChange + onCaretMove after forward-delete; log="
                        + beforeDel.get());
        String rawAfterCm = !delTail.get().contains("|cm:") ? initialCm : delTail.get().substring(delTail.get().lastIndexOf("|cm:") + 4);
        int pipe = rawAfterCm.indexOf('|');
        String afterCm = pipe >= 0 ? rawAfterCm.substring(0, pipe) : rawAfterCm;
        check(afterCm.equals(initialCm) == (Build.VERSION.SDK_INT >= 28),
                "forward-delete onCaretMove height " + afterCm + " after tight " + initialCm
                        + "dp; tail=" + delTail.get());

        // 1b. Verify afterTextChanged fires onChange strictly BEFORE onCaretMove when an edit does not touch the
        // selection: right-aligned orderBox ("ab") with caret at (0, 0) inserts "cccc" at offset 2, shifting the
        // caret left without triggering onSelectionChanged.
        onMain(() -> {
            orderBox.edit.requestFocus();
            check(orderBox.edit.hasFocus(), "orderBox failed to take focus");
            orderBox.edit.setSelection(0, 0);
        });
        AtomicReference<String> beforeOrder = new AtomicReference<>();
        long oFocusDeadline = SystemClock.uptimeMillis() + 3000;
        while (SystemClock.uptimeMillis() < oFocusDeadline) {
            onMain(() -> {
                String logStr = findLogText(host.surface);
                if (logStr != null && logStr.contains("|ocm:")) beforeOrder.set(logStr);
            });
            if (beforeOrder.get() != null) break;
            SystemClock.sleep(30);
        }
        check(beforeOrder.get() != null, "timed out waiting for focus onCaretMove on orderBox");
        int orderBase = beforeOrder.get().length();
        onMain(() -> orderBox.edit.getText().insert(2, "cccc"));
        AtomicReference<String> orderTail = new AtomicReference<>();
        long orderDeadline = SystemClock.uptimeMillis() + 3000;
        while (SystemClock.uptimeMillis() < orderDeadline) {
            onMain(() -> {
                String logStr = findLogText(host.surface);
                if (logStr != null && logStr.length() > orderBase) {
                    String tail = logStr.substring(orderBase);
                    if (tail.contains("|och:6") && tail.contains("|ocm:")) orderTail.set(tail);
                }
            });
            if (orderTail.get() != null) break;
            SystemClock.sleep(30);
        }
        check(orderTail.get() != null,
                "timed out waiting for afterTextChanged onChange + onCaretMove; log=" + beforeOrder.get());
        int ochIdx = orderTail.get().indexOf("|och:6");
        int ocmIdx = orderTail.get().indexOf("|ocm:");
        check(ochIdx >= 0 && ocmIdx > ochIdx,
                "afterTextChanged must fire onChange before onCaretMove; got tail=" + orderTail.get());

        // 2. Verify mounted E2E parity, 0-span rounding, and full onCaretMove matrix.
        AtomicReference<String> summary = new AtomicReference<>();
        onMain(() -> {
            Layout ml24 = m24.edit.getLayout(), mlFrac = mFrac.edit.getLayout();
            int h24 = totalEditHeight(m24), hFrac = totalEditHeight(mFrac);
            check(ml24.getLineCount() == 32 && mlFrac.getLineCount() == 32,
                    "e2e multiline lineCounts=" + ml24.getLineCount() + "/" + mlFrac.getLineCount());
            check(Math.abs(m24.getHeight() - h24) <= 1,
                    "e2e lh=24 frameH=" + m24.getHeight() + " != editTotalH=" + h24);
            check(Math.abs(mFrac.getHeight() - hFrac) <= 1,
                    "e2e lh=22.75 frameH=" + mFrac.getHeight() + " != editTotalH=" + hFrac);
            // AndroidTextEngine rounds multiline lineHeight to whole pixels, so BOTH 24 and 22.75 use 0 spans on API 28+!
            if (Build.VERSION.SDK_INT >= 28) {
                check(lineHeightSpanCount(m24.edit.getText()) == 0,
                        "e2e lh=24 expected 0 spans on API " + Build.VERSION.SDK_INT + ", got "
                                + lineHeightSpanCount(m24.edit.getText()));
                check(lineHeightSpanCount(mFrac.edit.getText()) == 0,
                        "e2e lh=22.75 expected 0 spans on API " + Build.VERSION.SDK_INT + ", got "
                                + lineHeightSpanCount(mFrac.edit.getText()));
            } else {
                assertChunkPartition(m24.edit.getText());
                assertChunkPartition(mFrac.edit.getText());
            }
            check(lineHeightSpanCount(single.edit.getText()) == 0,
                    "e2e single-line should have 0 LineHeightSpans");

            // Verify onCaretMove across forward Delete (selection stays 0..0), multiline line0 vs line1
            // (setLineSpacing must subtract spacingExtra from non-last line0 height), and dynamic 24 <-> 0.
            float d = caretBox.mounter.density;
            int cw = Math.round(320 * d), ch = Math.round(120 * d);
            float whole24 = wholePxDp(24f, d);
            caretBox.edit.scrollTo(0, 0);
            caretBox.edit.requestFocus();
            check(caretBox.edit.hasFocus(), "caretBox failed to take focus");
            int empty24Y = 0, empty24H = 0;
            for (float caretLh : new float[] {14f, wholePxDp(14f, d), 22.75f, whole24}) {
                configure(caretBox, 15f, true, true, "", caretLh);
                caretBox.edit.setSelection(0);
                layoutBox(caretBox, cw, ch);
                int expectedEmptyY = caretBox.edit.getTotalPaddingTop() + caretBox.edit.getLayout().getLineTop(0);
                int expectedEmptyH = caretBox.edit.getLayout().getLineBottom(0) - caretBox.edit.getLayout().getLineTop(0);
                if (caretLh == whole24) {
                    empty24Y = expectedEmptyY;
                    empty24H = expectedEmptyH;
                }
                check(Math.abs(caretBox.caret[1] * d - expectedEmptyY) < 0.5f
                        && Math.abs(caretBox.caret[3] * d - expectedEmptyH) < 0.5f,
                        "lh=" + caretLh + " initial empty onCaretMove=(" + caretBox.caret[1] * d + ","
                                + caretBox.caret[3] * d + ") != expected (" + expectedEmptyY + "," + expectedEmptyH + ")");

                // 0 -> 1 then forward Delete with caret at (0, 0) (selection never changes during deletion).
                caretBox.edit.getText().insert(0, "a");
                layoutBox(caretBox, cw, ch);
                int typedY = caretBox.edit.getTotalPaddingTop() + caretBox.edit.getLayout().getLineTop(0);
                int typedH = caretBox.edit.getLayout().getLineBottom(0) - caretBox.edit.getLayout().getLineTop(0);
                check(Math.abs(caretBox.caret[1] * d - typedY) < 0.5f
                        && Math.abs(caretBox.caret[3] * d - typedH) < 0.5f,
                        "lh=" + caretLh + " 0->1 onCaretMove=(" + caretBox.caret[1] * d + ","
                                + caretBox.caret[3] * d + ") != expected (" + typedY + "," + typedH + ")");
                caretBox.edit.setSelection(0, 0);
                caretBox.edit.getText().delete(0, 1);
                if (caretBox.edit.getLayout() != null) {
                    check(Math.abs(caretBox.caret[1] * d - expectedEmptyY) < 0.5f
                            && Math.abs(caretBox.caret[3] * d - expectedEmptyH) < 0.5f,
                            "lh=" + caretLh + " in-place forward-delete onCaretMove=(" + caretBox.caret[1] * d + ","
                                    + caretBox.caret[3] * d + ") stayed stale before onLayout, expected ("
                                    + expectedEmptyY + "," + expectedEmptyH + ")");
                }
                layoutBox(caretBox, cw, ch);
                check(Math.abs(caretBox.caret[1] * d - expectedEmptyY) < 0.5f
                        && Math.abs(caretBox.caret[3] * d - expectedEmptyH) < 0.5f,
                        "lh=" + caretLh + " forward-delete onCaretMove=(" + caretBox.caret[1] * d + ","
                                + caretBox.caret[3] * d + ") stayed stale instead of ("
                                + expectedEmptyY + "," + expectedEmptyH + ")");
            }

            // Multi-line onCaretMove height under whole24: line 0 must match line 1 (no spacingExtra leak).
            caretBox.edit.getText().insert(0, "Hello\nWorld");
            layoutBox(caretBox, cw, ch);
            caretBox.edit.setSelection(0);
            float line0CaretH = caretBox.caret[3] * d;
            caretBox.edit.setSelection(6);
            float line1CaretH = caretBox.caret[3] * d;
            check(Math.abs(line0CaretH - line1CaretH) < 0.5f,
                    "whole24 onCaretMove line0 h=" + line0CaretH + " != line1 h=" + line1CaretH);
            caretBox.edit.getText().delete(0, caretBox.edit.length());
            layoutBox(caretBox, cw, ch);

            // Dynamic lineHeight whole24 -> 0 -> whole24 while focused and empty (selection stays 0..0).
            configure(caretBox, 15f, true, true, "", 0f);
            layoutBox(caretBox, cw, ch);
            int natH = caretBox.edit.getLayout().getLineBottom(0) - caretBox.edit.getLayout().getLineTop(0);
            check(Math.abs(caretBox.caret[1] * d) < 0.5f
                    && Math.abs(caretBox.caret[3] * d - natH) < 0.5f,
                    "empty whole24->0 onCaretMove=(" + caretBox.caret[1] * d + "," + caretBox.caret[3] * d
                            + ") != natural (0," + natH + ")");
            configure(caretBox, 15f, true, true, "", whole24);
            layoutBox(caretBox, cw, ch);
            check(Math.abs(caretBox.caret[1] * d - empty24Y) < 0.5f
                    && Math.abs(caretBox.caret[3] * d - empty24H) < 0.5f,
                    "empty 0->whole24 onCaretMove=(" + caretBox.caret[1] * d + "," + caretBox.caret[3] * d
                            + ") != expected (" + empty24Y + "," + empty24H + ")");

            summary.set("e2e JS->Rust->Mounter->InputBox: lh=24 frameH=" + m24.getHeight()
                    + "px editH=" + h24 + "px spans=" + lineHeightSpanCount(m24.edit.getText())
                    + " | lh=22.75 frameH=" + mFrac.getHeight() + "px editH=" + hFrac
                    + "px spans=" + lineHeightSpanCount(mFrac.edit.getText())
                    + " | jsCaret=" + initialCm + "->" + afterCm + "dp order=" + orderTail.get()
                    + " | onCaretMove(forwardDel 14/22.75/whole24, 2-line, 24<->0): PASS\n");
        });
        report.append(summary.get());
    }

    private static String findLogText(View view) {
        if (view instanceof TextBox) {
            Layout l = ((TextBox) view).layout();
            if (l != null && l.getText() != null) {
                String t = l.getText().toString();
                if (t.startsWith("init")) return t;
            }
            return null;
        }
        if (view instanceof ViewGroup) {
            ViewGroup g = (ViewGroup) view;
            for (int i = 0; i < g.getChildCount(); i++) {
                String found = findLogText(g.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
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
        configureFull(input, fontSizeDp, multiline, editable, placeholder, lineHeightDp, -1, false, 0, 0f);
    }

    private static void configureWithCaret(InputBox input, float fontSizeDp, boolean multiline, boolean editable,
                                           String placeholder, float lineHeightDp, int caretColor) {
        configureFull(input, fontSizeDp, multiline, editable, placeholder, lineHeightDp, -1, true, caretColor, 0f);
    }

    private static void configureWithMaxLength(InputBox input, float fontSizeDp, boolean multiline, boolean editable,
                                               String placeholder, float lineHeightDp, int maxLength) {
        configureFull(input, fontSizeDp, multiline, editable, placeholder, lineHeightDp, maxLength, false, 0, 0f);
    }

    private static void configureFull(InputBox input, float fontSizeDp, boolean multiline, boolean editable,
                                      String placeholder, float lineHeightDp, int maxLength,
                                      boolean hasCaretColor, int caretColor, float letterSpacingDp) {
        input.configure(fontSizeDp, 400, false, 0xff000000, null, letterSpacingDp, TextLayouts.ALIGN_AUTO,
                placeholder, true, 0xff0000ff, false, 0, 0, 0, true, true, multiline, maxLength, editable,
                false, false, false, 0, hasCaretColor, caretColor, multiline ? 2 : 1, false, null, null, lineHeightDp);
    }

    private static void layoutBox(InputBox box, int widthPx, int heightPx) {
        box.setContent(0, 0, widthPx, heightPx);
        box.measure(
                View.MeasureSpec.makeMeasureSpec(widthPx, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(heightPx, View.MeasureSpec.EXACTLY));
        box.layout(0, 0, widthPx, heightPx);
    }

    private static Layout coreLayout(String text, float fontSizeDp, float lineHeightDp, float density, int widthPx) {
        return coreLayoutWithSpacing(text, fontSizeDp, lineHeightDp, 0f, density, widthPx);
    }

    private static Layout coreLayoutWithSpacing(String text, float fontSizeDp, float lineHeightDp,
                                                float letterSpacingDp, float density, int widthPx) {
        String measured = text.isEmpty() || text.endsWith("\n") ? text + "\u200b" : text;
        int[] ints = {0, measured.length(), 400, 0, 0xff000000, 0, -1, -1, 0, 0, 0, -1};
        float[] floats = {fontSizeDp, lineHeightDp, letterSpacingDp, 0, 0, 0, 0, 0, 0};
        Object prep = TextLayouts.prepare(
                measured, ints, floats, new String[0], TextLayouts.ALIGN_AUTO,
                0, 0, density, 0, 0, 0, 0, 0, new float[0],
                null, 400, false, fontSizeDp, lineHeightDp);
        long sz = TextLayouts.measure(prep, widthPx / density);
        return (Layout) TextLayouts.layout(prep, Float.intBitsToFloat((int) (sz >>> 32)), Float.intBitsToFloat((int) sz));
    }

    /**
     * Verifies {@code box}'s drawn text matches {@code core} within {@code tolPx}: total height (including constant
     * {@code setLineSpacing} vertical padding when active), line count, and every line's visual baseline. Outside
     * {@code setLineSpacing} mode, also checks each line's {@code lineTop} and {@code lineBottom}.
     */
    private static void assertEditMatchesCore(String label, InputBox box, Layout core, int tolPx) {
        Layout edit = box.edit.getLayout();
        check(edit != null, label + ": edit layout is null");
        check(core.getLineCount() == edit.getLineCount(),
                label + ": line count " + edit.getLineCount() + " != core " + core.getLineCount());
        int totalH = totalEditHeight(box);
        check(Math.abs(core.getHeight() - totalH) <= tolPx,
                label + ": height " + totalH + " != core " + core.getHeight());
        int padTop = box.edit.getTotalPaddingTop();
        boolean spacingMode = box.edit.getLineSpacingExtra() != 0f;
        for (int i = 0; i < core.getLineCount(); i++) {
            int visBase = padTop + edit.getLineBaseline(i);
            check(Math.abs(core.getLineBaseline(i) - visBase) <= tolPx,
                    label + " line " + i + ": visual base=" + visBase + " != core base=" + core.getLineBaseline(i));
            if (!spacingMode) {
                check(Math.abs(core.getLineTop(i) - edit.getLineTop(i)) <= tolPx
                        && Math.abs(core.getLineBottom(i) - edit.getLineBottom(i)) <= tolPx,
                        label + " line " + i + ": edit=[" + edit.getLineTop(i) + ".." + edit.getLineBottom(i)
                                + "] != core=[" + core.getLineTop(i) + ".." + core.getLineBottom(i) + "]");
            }
        }
    }

    /** Matches all lines on API 35+ / {@code setLineSpacing} mode, or all non-trailing lines on API &lt; 35 span mode. */
    private static void assertEditMatchesTrailingNewline(String label, InputBox box, Layout core, int tolPx) {
        Layout edit = box.edit.getLayout();
        check(edit != null, label + ": edit layout is null");
        check(core.getLineCount() == edit.getLineCount(),
                label + ": line count " + edit.getLineCount() + " != core " + core.getLineCount());
        if (Build.VERSION.SDK_INT >= 35 || box.edit.getLineSpacingExtra() > 0f) {
            assertEditMatchesCore(label, box, core, tolPx);
            return;
        }
        int last = core.getLineCount() - 1;
        for (int i = 0; i < last; i++) {
            check(Math.abs(core.getLineTop(i) - edit.getLineTop(i)) <= tolPx
                    && Math.abs(core.getLineBottom(i) - edit.getLineBottom(i)) <= tolPx
                    && Math.abs(core.getLineBaseline(i) - edit.getLineBaseline(i)) <= tolPx,
                    label + " line " + i + ": edit=[" + edit.getLineTop(i) + ".." + edit.getLineBottom(i)
                            + " base=" + edit.getLineBaseline(i) + "] != core=[" + core.getLineTop(i) + ".."
                            + core.getLineBottom(i) + " base=" + core.getLineBaseline(i) + "]");
        }
        check(Math.abs(core.getLineTop(last) - edit.getLineTop(last)) <= tolPx,
                label + " trailing line " + last + " top " + edit.getLineTop(last) + " != " + core.getLineTop(last));
    }

    private static int lineHeightSpanCount(Editable s) {
        return s.getSpans(0, s.length(), LineHeightSpan.class).length;
    }

    /** Whether {@code box} should use API 28–34 zero-span {@code setLineSpacing} + constant padding mode. */
    private static boolean expectsLineSpacingMode(InputBox box, float lineHeightDp) {
        if (Build.VERSION.SDK_INT < 28 || !box.multiline() || lineHeightDp <= 0f) return false;
        float px = lineHeightDp * box.mounter.density;
        Paint.FontMetricsInt fm = box.edit.getPaint().getFontMetricsInt();
        int natural = fm.descent - fm.ascent;
        return natural > 0 && Math.abs(px - Math.round(px)) < 1e-3f
                && (Build.VERSION.SDK_INT < 35 || px < natural - 1e-3f);
    }

    /** Whether {@code box} should use chunked {@link LineHeightSpan}s rather than zero-span native metrics/spacing. */
    private static boolean expectsLineHeightSpans(InputBox box, float lineHeightDp) {
        if (!box.multiline() || lineHeightDp <= 0f) return false;
        float px = lineHeightDp * box.mounter.density;
        Paint.FontMetricsInt fm = box.edit.getPaint().getFontMetricsInt();
        int natural = fm.descent - fm.ascent;
        if (natural <= 0) return false;
        return Build.VERSION.SDK_INT < 28 || Math.abs(px - Math.round(px)) >= 1e-3f;
    }

    /**
     * Verifies either zero spans (API 28+ whole-pixel loose fast path / unset) or a contiguous, non-overlapping,
     * newline-aligned chunk partition covering {@code [0, len]} with exact flags, trailing anchor iff empty or ending
     * with {@code '\n'}, and at most {@value #CHUNK_MAX_PARAGRAPHS} paragraphs per chunk.
     */
    private static void assertSpanInvariant(InputBox box, float lineHeightDp) {
        Editable s = box.edit.getText();
        if (!expectsLineHeightSpans(box, lineHeightDp)) {
            int count = lineHeightSpanCount(s);
            check(count == 0,
                    "expected 0 LineHeightSpans for lh=" + lineHeightDp + " on API " + Build.VERSION.SDK_INT
                            + ", got " + count);
            return;
        }
        assertChunkPartition(s);
    }

    private static void assertChunkPartition(Editable s) {
        int len = s.length();
        LineHeightSpan[] spans = s.getSpans(0, len, LineHeightSpan.class);
        Arrays.sort(spans, Comparator.comparingInt(s::getSpanStart).thenComparingInt(s::getSpanEnd));
        int pos = 0;
        boolean sawTrailingAnchor = false;
        for (LineHeightSpan sp : spans) {
            int a = s.getSpanStart(sp), b = s.getSpanEnd(sp);
            int flags = s.getSpanFlags(sp) & Spanned.SPAN_POINT_MARK_MASK;
            check(a == pos, "gap/overlap in chunk spans: expected start " + pos + ", got [" + a + ".." + b + "]");
            if (a == b) {
                check(!sawTrailingAnchor && a == len && (len == 0 || s.charAt(len - 1) == '\n'),
                        "unexpected zero-length span at [" + a + ".." + b + "] for len=" + len);
                check(flags == Spanned.SPAN_INCLUSIVE_INCLUSIVE,
                        "trailing anchor has wrong flags " + flags);
                sawTrailingAnchor = true;
                continue;
            }
            check(a == 0 || s.charAt(a - 1) == '\n', "chunk [" + a + ".." + b + "] does not start after '\\n'");
            boolean endsWithNl = s.charAt(b - 1) == '\n';
            check(b == len || endsWithNl, "chunk [" + a + ".." + b + "] does not end on '\\n' or len");
            int expectedFlags = endsWithNl ? Spanned.SPAN_INCLUSIVE_EXCLUSIVE : Spanned.SPAN_INCLUSIVE_INCLUSIVE;
            check(flags == expectedFlags,
                    "chunk [" + a + ".." + b + "] flags " + flags + " != expected " + expectedFlags);
            int paras = 0;
            for (int i = a; i < b; i++) if (s.charAt(i) == '\n') paras++;
            if (!endsWithNl) paras++;
            check(paras >= 1 && paras <= CHUNK_MAX_PARAGRAPHS,
                    "chunk [" + a + ".." + b + "] has " + paras + " paragraphs (max " + CHUNK_MAX_PARAGRAPHS + ")");
            pos = b;
        }
        check(pos == len, "chunks ended at " + pos + " != len " + len);
        boolean needAnchor = len == 0 || s.charAt(len - 1) == '\n';
        check(sawTrailingAnchor == needAnchor,
                "trailing anchor mismatch: saw=" + sawTrailingAnchor + " need=" + needAnchor + " len=" + len);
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
                boolean match;
                if (targetRgb == 0xff0000ff) match = (b > 180 && r < 150 && g < 150);
                else if (targetRgb == 0xffff0000) match = (r > 180 && g < 150 && b < 150);
                else if (targetRgb == 0xff00ff00) match = (g > 180 && r < 150 && b < 150);
                else match = (r < 200 && g < 200 && b < 200);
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
