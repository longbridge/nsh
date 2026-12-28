package com.longbridge.nsh;

import android.annotation.TargetApi;
import android.graphics.Paint;
import android.os.Build;
import android.text.Layout;
import android.text.PrecomputedText;
import android.text.Spanned;
import android.text.TextPaint;
import android.text.style.MetricAffectingSpan;
import android.text.style.ReplacementSpan;
import java.util.Arrays;

/**
 * Where a layout has its offsets: {@code getPrimaryHorizontal}, which walks a line's spans from its start for every
 * offset it is asked for. Asked for each of a line's runs, on every draw, that stalls the main thread on a long styled
 * line. Here a line's runs are walked once, or on the lines {@link #walk} leaves to Android each is asked for once, and
 * what is known is kept: one of these goes with one layout.
 */
final class LineXs {
    private static final TextPaint RUN = new TextPaint();

    final Layout layout;
    /** By offset; NaN: not known. */
    private final float[] xs;
    private final boolean[] walked;

    LineXs(Layout layout) {
        this.layout = layout;
        xs = new float[layout.getText().length() + 1];
        Arrays.fill(xs, Float.NaN);
        walked = new boolean[layout.getLineCount()];
    }

    /** {@code getPrimaryHorizontal(offset)}, for an offset of {@code line} before its end. On the UI thread only. */
    float x(int line, int offset) {
        if (!walked[line]) {
            walked[line] = true;
            if (Build.VERSION.SDK_INT >= 29) walk(line);
        }
        if (Float.isNaN(xs[offset])) xs[offset] = layout.getPrimaryHorizontal(offset);
        return xs[offset];
    }

    /** Finds where each run of one paint starts. Lines whose runs may not follow each other are left to Android. */
    @TargetApi(29)
    private void walk(int line) {
        if (!(layout.getText() instanceof Spanned) || TextLayouts.justified(layout)
                || layout.getParagraphDirection(line) != Layout.DIR_LEFT_TO_RIGHT
                // Not by its characters: a right to left run may go on to it from the line before.
                || layout.getLineDirections(line) != TextLayouts.PlainLine.LEFT_TO_RIGHT
                || layout.getLineContainsTab(line) || layout.getEllipsisCount(line) > 0) {
            return;
        }
        Spanned text = (Spanned) layout.getText();
        int start = layout.getLineStart(line), end = layout.getLineVisibleEnd(line);
        if (start == end) return;
        // Android leaves the measured widths alone on a line with a view in it, and shapes its runs again.
        boolean measured = text instanceof PrecomputedText
                && text.getSpans(start, layout.getLineEnd(line), ReplacementSpan.class).length == 0;
        // Half the letter spacing is left out at the ends of a line.
        boolean trims = Build.VERSION.SDK_INT >= 35 && !(text instanceof PrecomputedText);
        TextPaint tp = RUN;
        float x = layout.getPrimaryHorizontal(start);
        xs[start] = x;
        for (int at = start; ; ) {
            int next = text.nextSpanTransition(at, end, MetricAffectingSpan.class);
            if (next >= end) return;
            tp.set(layout.getPaint());
            ReplacementSpan replacement = null;
            for (MetricAffectingSpan span : text.getSpans(at, next, MetricAffectingSpan.class)) {
                if (span instanceof ReplacementSpan) replacement = (ReplacementSpan) span;
                else span.updateMeasureState(tp);
            }
            // Asked for an offset, Android takes the run before it for the line's last.
            float asked;
            if (replacement != null) {
                x += replacement.getSize(tp, text, at, next, null);
                asked = x;
            } else if (measured) {
                x += ((PrecomputedText) text).getWidth(at, next);
                asked = x;
            } else {
                float from = x;
                if (trims && at == start) tp.setFlags(tp.getFlags() | Paint.TEXT_RUN_FLAG_LEFT_EDGE);
                x += tp.getRunAdvance(text, at, next, at, next, false, next);
                asked = x;
                if (trims && tp.getLetterSpacing() != 0) {
                    // Measured: some scripts and characters keep the spacing.
                    tp.setFlags(tp.getFlags() | Paint.TEXT_RUN_FLAG_RIGHT_EDGE);
                    asked = from + tp.getRunAdvance(text, at, next, at, next, false, next);
                }
            }
            xs[next] = asked;
            at = next;
        }
    }
}
