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
 * placeholder and caret identically to {@link TextLayouts} across loose, fractional and tight line heights, uses
 * {@code setMinimumFontMetrics} on API 35+ (zero spans for whole-pixel loose heights) and empty-field top padding on
 * API &lt; 35, keeps chunked spans healthy through typing/Enter/paste/maxLength/undo/IME composition, and leaves
 * single-line inputs untouched.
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
                emptyFieldAndCaretAlignment(host, report);
                trailingNewlineCaretPosition(host, report);
                singleLineUntouchedAndToggleClears(host);
                dynamicChangesAndReset(host);
                editingAndReflowStayExact(host, report);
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

        for (float lh : new float[] {0f, 20f, 22.75f, 24f, 14f}) {
            for (String[] pair : cases) {
                Layout core = coreLayout(pair[1], 15f, lh, density, widthPx);
                InputBox box = freshBox(host, widthPx, tallPx);
                configure(box, 15f, true, true, "", lh);
                box.setValue(pair[1], 0);
                layoutBox(box, widthPx, tallPx);
                Layout edit = box.edit.getLayout();
                assertLayoutMatches(pair[0] + " lh=" + lh, core, edit);
                assertSpanInvariant(box, lh);
                if (pair[0].equals("32lines") && lh == 24f) {
                    report.append("32lines lh=24: core=").append(core.getHeight())
                            .append("px edit=").append(edit.getHeight())
                            .append("px spans=").append(lineHeightSpanCount(box.edit.getText())).append('\n');
                }
            }
        }
    }

    /**
     * Verifies empty-field caret and placeholder alignment (no baseline jump on typing the first character, caret
     * vertically aligned with placeholder, multi-line placeholder unbroken, and dynamic empty-field transitions).
     */
    private static void emptyFieldAndCaretAlignment(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(280 * density);
        int heightPx = Math.round(120 * density);

        for (float lh : new float[] {24f, 22.75f}) {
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

            // Type via Editable (exercises the real 0 -> 1 empty-padding transition).
            box.edit.getText().insert(0, "Hello");
            layoutBox(box, widthPx, heightPx);
            check(box.edit.getPaddingTop() == 0, "non-empty field kept top padding for lh=" + lh);
            Layout typedLayout = box.edit.getLayout();
            int typedBase = typedLayout.getLineBaseline(0);
            int[] typedInk = inkRows(box.edit, widthPx, heightPx, 0xff000000);

            check(hintInk[0] >= 0 && typedInk[0] >= 0, "placeholder or typed text drew no ink for lh=" + lh);
            check(Math.abs(hintInk[0] - typedInk[0]) <= 1 && Math.abs(hintInk[1] - typedInk[1]) <= 1,
                    "lh=" + lh + " placeholder ink [" + hintInk[0] + ".." + hintInk[1]
                            + "] != typed ink [" + typedInk[0] + ".." + typedInk[1] + "]");
            // Empty caret baseline must match typed baseline within <= 1 px (0 px on whole-px API 35+ & API < 35).
            check(Math.abs(emptyBase - typedBase) <= 1,
                    "lh=" + lh + " empty caret baseline " + emptyBase + " jumped to " + typedBase);
            // Empty caret span [emptyTop..emptyBot] must cover the placeholder ink vertically (never sitting above it).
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

            if (lh == 24f) {
                report.append("empty lh=24: hint=[").append(hintInk[0]).append("..").append(hintInk[1])
                        .append("] typed=[").append(typedInk[0]).append("..").append(typedInk[1])
                        .append("] caret=[").append(emptyTop).append("..").append(emptyBot)
                        .append("] base=").append(emptyBase).append("->").append(typedBase)
                        .append(" padTop=").append(padEmpty).append('\n');
            }
        }

        // Empty field WITHOUT placeholder: caret baseline must not jump on first character.
        InputBox noHint = freshBox(host, widthPx, heightPx);
        configure(noHint, 15f, true, true, "", 24f);
        layoutBox(noHint, widthPx, heightPx);
        int noHintEmptyBase = noHint.edit.getTotalPaddingTop() + noHint.edit.getLayout().getLineBaseline(0);
        noHint.edit.getText().insert(0, "A");
        layoutBox(noHint, widthPx, heightPx);
        int noHintTypedBase = noHint.edit.getTotalPaddingTop() + noHint.edit.getLayout().getLineBaseline(0);
        check(Math.abs(noHintEmptyBase - noHintTypedBase) <= 1,
                "no-hint empty baseline " + noHintEmptyBase + " jumped to " + noHintTypedBase);

        // Multi-line placeholder: both line 0 and line 1 ink must match typed two-line text without clipping.
        int twoLineH = coreLayout("Hello\nWorld", 15f, 24f, density, widthPx).getHeight();
        InputBox multiHint = freshBox(host, widthPx, twoLineH);
        configure(multiHint, 15f, true, true, "Hello\nWorld", 24f);
        layoutBox(multiHint, widthPx, twoLineH);
        int[] multiHintInk = inkRows(multiHint.edit, widthPx, twoLineH, 0xff0000ff);
        multiHint.setValue("Hello\nWorld", 0);
        layoutBox(multiHint, widthPx, twoLineH);
        int[] multiTypedInk = inkRows(multiHint.edit, widthPx, twoLineH, 0xff000000);
        check(Math.abs(multiHintInk[0] - multiTypedInk[0]) <= 1
                && Math.abs(multiHintInk[1] - multiTypedInk[1]) <= 1,
                "2-line placeholder ink [" + multiHintInk[0] + ".." + multiHintInk[1]
                        + "] != typed [" + multiTypedInk[0] + ".." + multiTypedInk[1] + "]");

        // Dynamic lineHeight changes on an empty field with placeholder (0 -> 24 -> 22.75 -> 14 -> 24 -> 0).
        InputBox dynEmpty = freshBox(host, widthPx, heightPx);
        configure(dynEmpty, 15f, true, true, "Hello", 0f);
        layoutBox(dynEmpty, widthPx, heightPx);
        int natEmptyBase = dynEmpty.edit.getTotalPaddingTop() + dynEmpty.edit.getLayout().getLineBaseline(0);
        configure(dynEmpty, 15f, true, true, "Hello", 24f);
        layoutBox(dynEmpty, widthPx, heightPx);
        int looseEmptyBase = dynEmpty.edit.getTotalPaddingTop() + dynEmpty.edit.getLayout().getLineBaseline(0);
        int expectedLooseBase = coreLayout("Hello", 15f, 24f, density, widthPx).getLineBaseline(0);
        check(Math.abs(looseEmptyBase - expectedLooseBase) <= 1,
                "empty 0->24 baseline " + looseEmptyBase + " != expected " + expectedLooseBase);
        configure(dynEmpty, 15f, true, true, "Hello", 14f);
        layoutBox(dynEmpty, widthPx, heightPx);
        check(dynEmpty.edit.getPaddingTop() == 0, "tight empty field must have 0 top padding");
        configure(dynEmpty, 15f, true, true, "Hello", 0f);
        layoutBox(dynEmpty, widthPx, heightPx);
        int resetEmptyBase = dynEmpty.edit.getTotalPaddingTop() + dynEmpty.edit.getLayout().getLineBaseline(0);
        check(resetEmptyBase == natEmptyBase,
                "empty 24->0 baseline " + resetEmptyBase + " != natural " + natEmptyBase);
    }

    /**
     * Checks caret geometry on the empty final line after a trailing {@code '\n'}.
     * On API 35+, {@code setMinimumFontMetrics} gives the empty trailing line full loose height; on API &lt; 35,
     * line 1 starts at the exact line-0 bottom and immediately takes exact height once a character is typed.
     */
    private static void trailingNewlineCaretPosition(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(280 * density);
        int heightPx = Math.round(200 * density);

        for (float lh : new float[] {24f, 22.75f}) {
            Layout core = coreLayout("Hello\n", 15f, lh, density, widthPx);
            InputBox box = freshBox(host, widthPx, heightPx);
            configure(box, 15f, true, true, "", lh);
            box.setValue("Hello\n", 0);
            layoutBox(box, widthPx, heightPx);
            Layout edit = box.edit.getLayout();
            check(edit.getLineCount() == 2, "trailing NL lineCount=" + edit.getLineCount());
            check(edit.getLineTop(1) == core.getLineTop(1),
                    "lh=" + lh + " trailing NL line 1 top " + edit.getLineTop(1) + " != " + core.getLineTop(1));
            int line1Top = edit.getLineTop(1);
            int line1Bot = edit.getLineBottom(1);
            int line1H = line1Bot - line1Top;
            if (Build.VERSION.SDK_INT >= 35) {
                int coreLine1H = core.getLineBottom(1) - core.getLineTop(1);
                check(Math.abs(line1H - coreLine1H) <= 1,
                        "API 35+ lh=" + lh + " trailing NL line 1 height " + line1H + " != core " + coreLine1H);
                check(Math.abs(edit.getHeight() - core.getHeight()) <= 1,
                        "API 35+ lh=" + lh + " trailing NL total height " + edit.getHeight() + " != " + core.getHeight());
            }
            // Typing on the trailing empty line must immediately match coreLayout to 0 px on every API.
            box.edit.getText().insert(box.edit.length(), "W");
            assertSpanInvariant(box, lh);
            assertLayoutMatches("trailingNL+type lh=" + lh,
                    coreLayout("Hello\nW", 15f, lh, density, widthPx), box.edit.getLayout());
            if (lh == 24f) {
                report.append("trailingNL lh=24: line1=[").append(line1Top).append("..")
                        .append(line1Bot).append("] h=").append(line1H)
                        .append(" coreH=").append(core.getLineBottom(1) - core.getLineTop(1)).append('\n');
            }
        }
    }

    private static void singleLineUntouchedAndToggleClears(HostActivity host) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int heightPx = Math.round(120 * density);

        for (float lh : new float[] {24f, 22.75f}) {
            InputBox box = freshBox(host, widthPx, heightPx);
            configure(box, 15f, false, true, "Hint", lh);
            box.setValue("Single line", 0);
            layoutBox(box, widthPx, heightPx);
            Layout natural = coreLayout("Single line", 15f, 0f, density, widthPx);
            check(box.edit.getLayout().getHeight() == natural.getHeight(),
                    "single-line input applied lineHeight=" + lh + ": "
                            + box.edit.getLayout().getHeight() + " vs " + natural.getHeight());
            check(lineHeightSpanCount(box.edit.getText()) == 0, "single-line input kept LineHeightSpan");
            check(box.edit.getPaddingTop() == 0, "single-line input kept top padding");

            // Multiline with lineHeight, then toggled back to single-line must strip spans, minFm, padding & hint span.
            configure(box, 15f, true, true, "Hint", lh);
            layoutBox(box, widthPx, heightPx);
            assertSpanInvariant(box, lh);
            configure(box, 15f, false, true, "Hint", lh);
            layoutBox(box, widthPx, heightPx);
            check(lineHeightSpanCount(box.edit.getText()) == 0, "switching to single-line leaked LineHeightSpan");
            check(box.edit.getPaddingTop() == 0, "switching to single-line leaked top padding");
            check(box.edit.getLayout().getHeight() == natural.getHeight(),
                    "switching to single-line did not restore natural height for lh=" + lh);
            check(box.edit.getHint() instanceof String, "switching to single-line kept styled hint span");

            // Empty field toggling multiline true -> false must clear emptyTopPad and API 35+ minFm.
            InputBox emptyToggle = freshBox(host, widthPx, heightPx);
            configure(emptyToggle, 15f, true, true, "Hint", lh);
            layoutBox(emptyToggle, widthPx, heightPx);
            configure(emptyToggle, 15f, false, true, "Hint", lh);
            layoutBox(emptyToggle, widthPx, heightPx);
            check(emptyToggle.edit.getPaddingTop() == 0, "empty multiline->single leaked top padding for lh=" + lh);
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

        InputBox box = freshBox(host, widthPx, tallPx);
        configure(box, 15f, true, true, "Hint", 24f);
        box.setValue(text, 0);
        layoutBox(box, widthPx, tallPx);
        assertLayoutMatches("initial 24", coreLayout(text, 15f, 24f, density, widthPx), box.edit.getLayout());
        assertSpanInvariant(box, 24f);

        configure(box, 15f, true, true, "Hint", 30f);
        layoutBox(box, widthPx, tallPx);
        assertLayoutMatches("updated 30", coreLayout(text, 15f, 30f, density, widthPx), box.edit.getLayout());
        assertSpanInvariant(box, 30f);

        configure(box, 15f, true, true, "Hint", 22.75f);
        layoutBox(box, widthPx, tallPx);
        assertLayoutMatches("fractional 22.75", coreLayout(text, 15f, 22.75f, density, widthPx), box.edit.getLayout());
        assertSpanInvariant(box, 22.75f);

        configure(box, 15f, true, true, "Hint", 14f);
        layoutBox(box, widthPx, tallPx);
        assertLayoutMatches("tight 14", coreLayout(text, 15f, 14f, density, widthPx), box.edit.getLayout());
        assertSpanInvariant(box, 14f);

        // Font size change while keeping lineHeight must recalculate baseline metrics and minFm.
        configure(box, 20f, true, true, "Hint", 28f);
        layoutBox(box, widthPx, tallPx);
        assertLayoutMatches("font 20 lh 28", coreLayout(text, 20f, 28f, density, widthPx), box.edit.getLayout());
        assertSpanInvariant(box, 28f);

        // Transition back to whole-px loose (on API 35+ drops spans cleanly) and then to 0.
        configure(box, 15f, true, true, "Hint", 24f);
        layoutBox(box, widthPx, tallPx);
        assertLayoutMatches("back to 24", coreLayout(text, 15f, 24f, density, widthPx), box.edit.getLayout());
        assertSpanInvariant(box, 24f);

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
            assertSpanInvariant(box, lh);

            // In-place edit on line 15 (tests DynamicLayout incremental reflow global `v` adjustment).
            int p15 = box.edit.getLayout().getLineStart(15);
            box.edit.getText().insert(p15 + 2, "X");
            assertSpanInvariant(box, lh);
            assertLayoutMatches("edit15 lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout());

            // Insert at paragraph start right after '\n' (chunk boundary!).
            int p16 = box.edit.getLayout().getLineStart(16);
            box.edit.getText().insert(p16, "Z");
            assertSpanInvariant(box, lh);
            assertLayoutMatches("paraStart lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout());

            // Cross-chunk newline deletion (deletes '\n' at end of chunk 2 / line 16).
            box.edit.getText().delete(p16 - 1, p16);
            assertSpanInvariant(box, lh);
            assertLayoutMatchesWithin("crossChunkDel lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout(), 1);
            box.edit.getText().insert(p16 - 1, "\n");
            assertSpanInvariant(box, lh);

            // 20 consecutive Enters in the same chunk must trigger a clean chunk split past CHUNK_MAX_PARAGRAPHS.
            // Unreflowed tail lines under fractional pixel heights can shift by up to 1 px phase + 1 px floor/ceil
            // swap until a full layout, after which every line matches coreLayout to 0 px.
            int splitAt = box.edit.getLayout().getLineStart(4);
            for (int k = 0; k < 20; k++) {
                box.edit.getText().insert(splitAt + k * 2, "a\n");
                assertSpanInvariant(box, lh);
            }
            Layout core20 = coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx);
            assertLayoutMatchesWithin("20Enters lh=" + lh, core20, box.edit.getLayout(), 2);
            box.edit.setBreakStrategy(box.edit.getBreakStrategy());
            layoutBox(box, widthPx, tallPx);
            assertLayoutMatches("20Enters-full lh=" + lh, core20, box.edit.getLayout());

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
            assertLayoutMatches("appendNL+del+type lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout());

            // Multi-line insertText, clear all, retype.
            box.edit.setSelection(0, box.edit.length());
            box.insertText("First\nSecond\nThird");
            assertSpanInvariant(box, lh);
            layoutBox(box, widthPx, tallPx);
            assertLayoutMatches("insertText lh=" + lh,
                    coreLayout("First\nSecond\nThird", 15f, lh, density, widthPx), box.edit.getLayout());

            box.edit.getText().delete(0, box.edit.length());
            assertSpanInvariant(box, lh);
            box.edit.getText().insert(0, "After clear\nNext line");
            assertSpanInvariant(box, lh);
            layoutBox(box, widthPx, tallPx);
            assertLayoutMatches("clear+retype lh=" + lh,
                    coreLayout("After clear\nNext line", 15f, lh, density, widthPx), box.edit.getLayout());
        }
        report.append("editing, chunk-split & DynamicLayout reflow: exact across 22.75 / 14 / 24\n");
    }

    /**
     * Tests the pre-spanned paste filter across mid-line pastes, chunk-boundary pastes, trailing-newline pastes,
     * large selection replacement, maxLength clipping, foreign-span stripping, and oversized wrapped paragraphs.
     */
    private static void pasteSelectionAndMaxLengthStayExact(HostActivity host, StringBuilder report) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int tallPx = Math.round(1200 * density);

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

        for (float lh : new float[] {22.75f, 24f}) {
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
            assertLayoutMatchesWithin("midPaste lh=" + lh, coreMid, box.edit.getLayout(), 2);
            box.edit.setBreakStrategy(box.edit.getBreakStrategy());
            layoutBox(box, widthPx, tallPx);
            assertLayoutMatches("midPaste-full lh=" + lh, coreMid, box.edit.getLayout());

            // 2. Replace a multi-chunk selection with a paste ending in '\n'.
            int selStart = box.edit.getLayout().getLineStart(20) + 3;
            int selEnd = box.edit.getLayout().getLineStart(95) + 4;
            box.edit.setSelection(selStart, selEnd);
            box.insertText(pasteWithTrail);
            assertSpanInvariant(box, lh);
            Layout coreSel = coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx);
            assertLayoutMatchesWithin("selReplacePaste lh=" + lh, coreSel, box.edit.getLayout(), 2);
            box.edit.setBreakStrategy(box.edit.getBreakStrategy());
            layoutBox(box, widthPx, tallPx);
            assertLayoutMatches("selReplacePaste-full lh=" + lh, coreSel, box.edit.getLayout());

            // 3. Paste ending in '\n' at EOF (assert incremental layout before setBreakStrategy, then full layout).
            box.edit.setSelection(box.edit.length());
            box.insertText(pasteWithTrail);
            assertSpanInvariant(box, lh);
            Layout coreEof = coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx);
            assertLayoutMatchesTrailingNewline("eofPaste lh=" + lh, coreEof, box.edit.getLayout(), 2);
            box.edit.setBreakStrategy(box.edit.getBreakStrategy());
            layoutBox(box, widthPx, tallPx);
            assertLayoutMatchesTrailingNewline("eofPaste-full lh=" + lh, coreEof, box.edit.getLayout(),
                    Build.VERSION.SDK_INT >= 35 ? 1 : 0);

            // 4. Delete a large multi-chunk selection (incremental + full layout).
            int dStart = box.edit.getLayout().getLineStart(10);
            int dEnd = box.edit.getLayout().getLineStart(130);
            box.edit.getText().delete(dStart, dEnd);
            assertSpanInvariant(box, lh);
            Layout coreDel = coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx);
            assertLayoutMatchesTrailingNewline("bigDel lh=" + lh, coreDel, box.edit.getLayout(), 2);
            box.edit.setBreakStrategy(box.edit.getBreakStrategy());
            layoutBox(box, widthPx, tallPx);
            assertLayoutMatchesTrailingNewline("bigDel-full lh=" + lh, coreDel, box.edit.getLayout(),
                    Build.VERSION.SDK_INT >= 35 ? 1 : 0);

            // 4b. Select-all (0..len) + large paste (>= 8 lines) without setBreakStrategy.
            box.edit.setSelection(0, box.edit.length());
            box.insertText(pasteNoTrail.toString());
            assertSpanInvariant(box, lh);
            assertLayoutMatchesWithin("selectAllPaste lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout(), 1);

            // 4c. Exact single-chunk selection replacement (lines 8..16) without setBreakStrategy.
            int cStart = box.edit.getLayout().getLineStart(8);
            int cEnd = box.edit.getLayout().getLineStart(16);
            box.edit.setSelection(cStart, cEnd);
            box.insertText("Replaced A\nReplaced B\n");
            assertSpanInvariant(box, lh);
            assertLayoutMatchesWithin("exactChunkReplace lh=" + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout(), 2);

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
            assertLayoutMatches("crossChunkReplaceUndo lh=" + lh,
                    coreLayout(undoBox.edit.getText().toString(), 15f, lh, density, widthPx), undoBox.edit.getLayout());
            undoBox.edit.setSelection(uStart, uEnd);
            undoBox.insertText("");
            assertSpanInvariant(undoBox, lh);
            undoBox.edit.onTextContextMenuItem(android.R.id.undo);
            assertSpanInvariant(undoBox, lh);
            layoutBox(undoBox, widthPx, tallPx);
            assertLayoutMatches("crossChunkDeleteUndo lh=" + lh,
                    coreLayout(undoBox.edit.getText().toString(), 15f, lh, density, widthPx), undoBox.edit.getLayout());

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
            assertLayoutMatches("maxLengthPaste lh=" + lh,
                    coreLayout(limited.edit.getText().toString(), 15f, lh, density, widthPx), limited.edit.getLayout());

            // 6. Foreign LineHeightSpan copied in-process from another InputBox must be stripped cleanly across
            // spanned (lh=14), unset (lh=0), single-line, and API 35+ zero-span (lh=24) targets.
            SpannableString foreign = new SpannableString(box.edit.getText().subSequence(0, Math.min(400, box.edit.length())));
            for (Object[] cfg : new Object[][] {
                    {"foreign->tight14", true, 14f},
                    {"foreign->unset0", true, 0f},
                    {"foreign->single", false, 24f},
                    {"foreign->loose24", true, 24f},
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
                    assertLayoutMatches(lbl,
                            coreLayout(target.edit.getText().toString(), 15f, targetLh, density, widthPx),
                            target.edit.getLayout());
                } else {
                    check(lineHeightSpanCount(target.edit.getText()) == 0, lbl + " leaked LineHeightSpan");
                }
            }

            // 6b. External rich-text LineHeightSpan.Standard(50dp) must be stripped when lineHeight > 0
            // (including API 35+ zero-span mode).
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
                assertLayoutMatches("richStandardPaste lh=" + lh,
                        coreLayout(richTarget.edit.getText().toString(), 15f, lh, density, widthPx),
                        richTarget.edit.getLayout());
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
        assertLayoutMatches("3longParas",
                coreLayout(threeLong, 15f, 22.75f, density, widthPx), prose.edit.getLayout());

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
        assertLayoutMatches("growNoNlSplit",
                coreLayout(grow.edit.getText().toString(), 15f, 22.75f, density, widthPx), grow.edit.getLayout());

        // Merge an 8-paragraph chunk down to 1 paragraph by deleting all '\n's, then grow > 2,048 chars:
        // singleParagraph flag must update to true so typing after 2,048 chars keeps the same span without thrashing.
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

        InputBox box = freshBox(host, widthPx, heightPx);
        configure(box, 15f, true, true, "Hint", 24f);
        layoutBox(box, widthPx, heightPx);
        InputConnection ic = box.edit.onCreateInputConnection(new EditorInfo());
        // Starts from empty (toggles API < 35 empty top padding 8 -> 0 while composing).
        ic.setComposingText("n", 1);
        check(box.edit.getTotalPaddingTop() == 0, "composing non-empty text kept empty padding");
        check(BaseInputConnection.getComposingSpanStart(box.edit.getText()) == 0
                && BaseInputConnection.getComposingSpanEnd(box.edit.getText()) == 1,
                "0->1 padding transition dropped IME composition");
        ic.setComposingText("ni", 1);
        // Switch across fractional <-> whole-px line heights during active composition.
        configure(box, 15f, true, true, "Hint", 22.75f);
        configure(box, 15f, true, true, "Hint", 28f);
        check(BaseInputConnection.getComposingSpanStart(box.edit.getText()) == 0
                && BaseInputConnection.getComposingSpanEnd(box.edit.getText()) == 2,
                "changing lineHeight dropped IME composition");
        // Delete back to empty and resume composing (exercises 1 -> 0 -> 1 empty padding toggle).
        ic.setComposingText("", 1);
        ic.setComposingText("h", 1);
        check(BaseInputConnection.getComposingSpanStart(box.edit.getText()) == 0
                && BaseInputConnection.getComposingSpanEnd(box.edit.getText()) == 1,
                "empty->composing resume dropped IME composition");
        ic.commitText("你好\n第二行", 1);
        layoutBox(box, widthPx, heightPx);
        assertSpanInvariant(box, 28f);
        assertLayoutMatches("after IME commit lh=28",
                coreLayout("你好\n第二行", 15f, 28f, density, widthPx), box.edit.getLayout());
    }

    private static void readonlyAndUndoKeepLineHeight(HostActivity host) {
        float density = host.surface.mounter().density;
        int widthPx = Math.round(320 * density);
        int heightPx = Math.round(300 * density);
        String text = "Read\nOnly\nLines";

        for (float lh : new float[] {24f, 22.75f}) {
            InputBox box = freshBox(host, widthPx, heightPx);
            configure(box, 15f, true, false, "", lh);
            box.setValue(text, 0);
            layoutBox(box, widthPx, heightPx);
            assertLayoutMatches("readonly " + lh, coreLayout(text, 15f, lh, density, widthPx), box.edit.getLayout());

            configure(box, 15f, true, true, "", lh);
            layoutBox(box, widthPx, heightPx);
            assertSpanInvariant(box, lh);
            assertLayoutMatches("readonly->editable " + lh,
                    coreLayout(text, 15f, lh, density, widthPx), box.edit.getLayout());

            // Type via insertText then undo; spans and layout must still match.
            box.edit.setSelection(box.edit.length());
            box.insertText("\nAdded");
            assertSpanInvariant(box, lh);
            box.edit.onTextContextMenuItem(android.R.id.undo);
            assertSpanInvariant(box, lh);
            layoutBox(box, widthPx, heightPx);
            assertLayoutMatches("after undo " + lh,
                    coreLayout(box.edit.getText().toString(), 15f, lh, density, widthPx), box.edit.getLayout());
        }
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
        report.append(String.format("400-para (%d lines, %d chunk spans) lh=22.75: h=%dpx exact, %.2fms/key\n",
                lines, spanCount, box.edit.getLayout().getHeight(), msPerKey));
    }

    /**
     * Full vertical slice: JS bundle -> nsh-core layout -> Rust encode::input -> JNI Mounter.input -> InputBox.
     * Verifies the multiline EditText rendered height matches the core-allocated InputBox frame 1:1 (no bottom void)
     * for both whole-pixel and fractional lineHeight, while a single-line Input keeps natural line metrics.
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
                + "    component(Input, { multiline: true, value: TEXT, style: { width: 320, fontSize: 15, lineHeight: 22.75 } }),\n"
                + "    component(Input, { value: \"Single line\", style: { width: 320, fontSize: 15, lineHeight: 24 } }),\n"
                + "    component(Input, { multiline: true, value: \"\", onCaretMove: () => {}, style: { width: 320, fontSize: 15, lineHeight: 24 } }),\n"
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
                if (boxes.size() < 4) return;
                List<InputBox> multis = new ArrayList<>();
                InputBox single = null;
                for (InputBox b : boxes) {
                    if (b.multiline()) multis.add(b);
                    else single = b;
                }
                if (multis.size() < 3 || single == null) return;
                InputBox m24 = multis.get(0), mFrac = multis.get(1), caretBox = multis.get(2);
                Layout ml24 = m24.edit.getLayout(), mlFrac = mFrac.edit.getLayout(), sl = single.edit.getLayout();
                if (ml24 == null || mlFrac == null || sl == null || m24.getHeight() <= 0 || ml24.getLineCount() < 32
                        || caretBox.edit.getLayout() == null) {
                    return;
                }
                check(ml24.getLineCount() == 32 && mlFrac.getLineCount() == 32,
                        "e2e multiline lineCounts=" + ml24.getLineCount() + "/" + mlFrac.getLineCount());
                check(Math.abs(m24.getHeight() - ml24.getHeight()) <= 1,
                        "e2e lh=24 frameH=" + m24.getHeight() + " != editH=" + ml24.getHeight());
                check(Math.abs(mFrac.getHeight() - mlFrac.getHeight()) <= 1,
                        "e2e lh=22.75 frameH=" + mFrac.getHeight() + " != editH=" + mlFrac.getHeight());
                // nsh-core scales JS fontSize/lineHeight by the device's fontScale curve, so lh=24 may resolve to
                // whole pixels (0 spans on API 35+) or fractional pixels (chunked spans) depending on device settings.
                if (lineHeightSpanCount(m24.edit.getText()) == 0) {
                    check(Build.VERSION.SDK_INT >= 35, "e2e lh=24 had 0 spans on API " + Build.VERSION.SDK_INT);
                } else {
                    assertChunkPartition(m24.edit.getText());
                }
                if (lineHeightSpanCount(mFrac.edit.getText()) == 0) {
                    check(Build.VERSION.SDK_INT >= 35, "e2e lh=22.75 had 0 spans on API " + Build.VERSION.SDK_INT);
                } else {
                    assertChunkPartition(mFrac.edit.getText());
                }
                check(lineHeightSpanCount(single.edit.getText()) == 0,
                        "e2e single-line should have 0 LineHeightSpans");

                // Verify onCaretMove updates after forward Delete (selection stays 0..0) and dynamic lineHeight
                // changes on a focused empty field: lh=24 exercises API < 35 emptyTopPad + onLayout, while lh=14
                // (tight) and lh=22.75 (fractional) also trigger in-place height changes -> afterTextChanged on API 35+.
                float d = caretBox.mounter.density;
                int cw = Math.round(320 * d), ch = Math.round(80 * d);
                caretBox.edit.requestFocus();
                check(caretBox.edit.hasFocus(), "caretBox failed to take focus");
                int empty24Y = 0, empty24H = 0;
                for (float caretLh : new float[] {14f, 22.75f, 24f}) {
                    configure(caretBox, 15f, true, true, "", caretLh);
                    caretBox.edit.setSelection(0);
                    layoutBox(caretBox, cw, ch);
                    int expectedEmptyY = caretBox.edit.getTotalPaddingTop() + caretBox.edit.getLayout().getLineTop(0);
                    int expectedEmptyH = caretBox.edit.getLayout().getLineBottom(0) - caretBox.edit.getLayout().getLineTop(0);
                    if (caretLh == 24f) {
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
                    int typedH = caretBox.edit.getLayout().getLineBottom(0) - caretBox.edit.getLayout().getLineTop(0);
                    check(Math.abs(caretBox.caret[1] * d) < 0.5f
                            && Math.abs(caretBox.caret[3] * d - typedH) < 0.5f,
                            "lh=" + caretLh + " 0->1 onCaretMove=(" + caretBox.caret[1] * d + ","
                                    + caretBox.caret[3] * d + ") != expected (0," + typedH + ")");
                    caretBox.edit.setSelection(0, 0);
                    caretBox.edit.getText().delete(0, 1);
                    // When DynamicLayout reflowed in place without nulling mLayout (tight/fractional without padding
                    // change), afterTextChanged must report the updated caret even before a new layout pass.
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

                // Dynamic lineHeight 24 -> 0 -> 24 while focused and empty (selection stays 0..0).
                configure(caretBox, 15f, true, true, "", 0f);
                layoutBox(caretBox, cw, ch);
                int natH = caretBox.edit.getLayout().getLineBottom(0) - caretBox.edit.getLayout().getLineTop(0);
                check(Math.abs(caretBox.caret[1] * d) < 0.5f
                        && Math.abs(caretBox.caret[3] * d - natH) < 0.5f,
                        "empty 24->0 onCaretMove=(" + caretBox.caret[1] * d + "," + caretBox.caret[3] * d
                                + ") != natural (0," + natH + ")");
                configure(caretBox, 15f, true, true, "", 24f);
                layoutBox(caretBox, cw, ch);
                check(Math.abs(caretBox.caret[1] * d - empty24Y) < 0.5f
                        && Math.abs(caretBox.caret[3] * d - empty24H) < 0.5f,
                        "empty 0->24 onCaretMove=(" + caretBox.caret[1] * d + "," + caretBox.caret[3] * d
                                + ") != expected (" + empty24Y + "," + empty24H + ")");

                done.set("e2e JS->Rust->Mounter->InputBox: lh=24 frameH=" + m24.getHeight()
                        + "px editH=" + ml24.getHeight() + "px spans=" + lineHeightSpanCount(m24.edit.getText())
                        + " | lh=22.75 frameH=" + mFrac.getHeight() + "px editH=" + mlFrac.getHeight()
                        + "px spans=" + lineHeightSpanCount(mFrac.edit.getText())
                        + " | onCaretMove(forwardDel 14/22.75/24 & 24<->0): PASS\n");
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
        configureFull(input, fontSizeDp, multiline, editable, placeholder, lineHeightDp, -1, false, 0);
    }

    private static void configureWithCaret(InputBox input, float fontSizeDp, boolean multiline, boolean editable,
                                           String placeholder, float lineHeightDp, int caretColor) {
        configureFull(input, fontSizeDp, multiline, editable, placeholder, lineHeightDp, -1, true, caretColor);
    }

    private static void configureWithMaxLength(InputBox input, float fontSizeDp, boolean multiline, boolean editable,
                                               String placeholder, float lineHeightDp, int maxLength) {
        configureFull(input, fontSizeDp, multiline, editable, placeholder, lineHeightDp, maxLength, false, 0);
    }

    private static void configureFull(InputBox input, float fontSizeDp, boolean multiline, boolean editable,
                                      String placeholder, float lineHeightDp, int maxLength,
                                      boolean hasCaretColor, int caretColor) {
        input.configure(fontSizeDp, 400, false, 0xff000000, null, 0, TextLayouts.ALIGN_AUTO,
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

    /** Matches all lines on API 35+, or all lines except the 0-char trailing-'\n' line on API &lt; 35. */
    private static void assertLayoutMatchesTrailingNewline(String label, Layout core, Layout edit, int tolPx) {
        check(edit != null, label + ": edit layout is null");
        check(core.getLineCount() == edit.getLineCount(),
                label + ": line count " + edit.getLineCount() + " != core " + core.getLineCount());
        if (Build.VERSION.SDK_INT >= 35) {
            assertLayoutMatchesWithin(label, core, edit, tolPx);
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

    /** Whether {@code box} should use chunked {@link LineHeightSpan}s rather than API 35+ zero-span {@code minFm}. */
    private static boolean expectsLineHeightSpans(InputBox box, float lineHeightDp) {
        if (!box.multiline() || lineHeightDp <= 0f) return false;
        float px = lineHeightDp * box.mounter.density;
        Paint.FontMetricsInt fm = box.edit.getPaint().getFontMetricsInt();
        int natural = fm.descent - fm.ascent;
        if (natural <= 0) return false;
        if (Build.VERSION.SDK_INT >= 35 && px >= natural - 1e-4f
                && Math.abs(px - Math.round(px)) < 1e-4f) {
            return false;
        }
        return true;
    }

    /**
     * Verifies either zero spans (API 35+ whole-pixel loose fast path / unset) or a contiguous, non-overlapping,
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
