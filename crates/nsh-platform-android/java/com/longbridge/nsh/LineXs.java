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
import android.util.SparseArray;
import java.util.Arrays;

/**
 * Where a layout has its offsets: {@code getPrimaryHorizontal}, which walks a line's spans from its start for every
 * offset it is asked for. Asked for each of a line's runs, on every draw, that stalls the main thread on a long styled
 * line. Here a line's runs are walked once, as far as they are asked for. Android is asked once for each other offset: on
 * the lines {@link Line#walks} leaves to it, inside a run, and at a line's end. One of these goes with one layout.
 */
final class LineXs {
    private static final TextPaint RUN = new TextPaint();

    private final Layout layout;
    /** The lines asked for. */
    private final SparseArray<Line> lines = new SparseArray<>();

    LineXs(Layout layout) {
        this.layout = layout;
    }

    /** {@code getPrimaryHorizontal(offset)}, for an offset of {@code line} before its end. On the UI thread only. */
    float x(int line, int offset) {
        Line known = lines.get(line);
        if (known == null) lines.put(line, known = new Line(line));
        return known.x(offset);
    }

    private final class Line {
        /** What is known: offsets in order, and where each is. */
        private int[] offsets = new int[2];
        private float[] xs = new float[2];
        private int count;

        private final int start, end;
        /** The run the walk goes on from, and where it starts; {@link #end}: there is none. */
        private int at;
        private float atX;
        private boolean measured, trims;

        Line(int line) {
            start = layout.getLineStart(line);
            end = layout.getLineVisibleEnd(line);
            if (start == end || Build.VERSION.SDK_INT < 29 || !walks(line)) {
                at = end;
                return;
            }
            at = start;
            atX = layout.getPrimaryHorizontal(start);
            add(start, atX);
            Spanned text = (Spanned) layout.getText();
            // Android leaves the measured widths alone on a line with a view in it, and shapes its runs again.
            measured = text instanceof PrecomputedText
                    && text.getSpans(start, layout.getLineEnd(line), ReplacementSpan.class).length == 0;
            // Half the letter spacing is left out at the ends of a line.
            trims = Build.VERSION.SDK_INT >= 35 && !(text instanceof PrecomputedText);
        }

        /** Whether the line's runs follow each other from its left. */
        private boolean walks(int line) {
            return layout.getText() instanceof Spanned && !TextLayouts.justified(layout)
                    && layout.getParagraphDirection(line) == Layout.DIR_LEFT_TO_RIGHT
                    // Not by its characters: a right to left run may go on to it from the line before.
                    && layout.getLineDirections(line) == TextLayouts.PlainLine.LEFT_TO_RIGHT
                    && !layout.getLineContainsTab(line) && layout.getEllipsisCount(line) == 0;
        }

        float x(int offset) {
            int i = Arrays.binarySearch(offsets, 0, count, offset);
            // No run starts at the end of the line: the walk there would find nothing.
            if (i < 0 && at < offset && offset < end) {
                walk(offset);
                i = Arrays.binarySearch(offsets, 0, count, offset);
            }
            return i >= 0 ? xs[i] : add(offset, layout.getPrimaryHorizontal(offset));
        }

        /** Keeps the {@code x} of an offset not known yet, and returns it. */
        private float add(int offset, float x) {
            int i = ~Arrays.binarySearch(offsets, 0, count, offset);
            if (count == offsets.length) {
                offsets = Arrays.copyOf(offsets, count * 2);
                xs = Arrays.copyOf(xs, count * 2);
            }
            System.arraycopy(offsets, i, offsets, i + 1, count - i);
            System.arraycopy(xs, i, xs, i + 1, count - i);
            offsets[i] = offset;
            xs[i] = x;
            count++;
            return x;
        }

        /** Finds where each run of one paint starts, up to {@code offset}. */
        @TargetApi(29)
        private void walk(int offset) {
            Spanned text = (Spanned) layout.getText();
            TextPaint tp = RUN;
            while (at < offset) {
                int next = text.nextSpanTransition(at, end, MetricAffectingSpan.class);
                if (next >= end) {
                    at = end;
                    return;
                }
                if (next > offset) return;
                tp.set(layout.getPaint());
                ReplacementSpan replacement = null;
                for (MetricAffectingSpan span : text.getSpans(at, next, MetricAffectingSpan.class)) {
                    if (span instanceof ReplacementSpan) replacement = (ReplacementSpan) span;
                    else span.updateMeasureState(tp);
                }
                float from = atX;
                // Asked for an offset, Android takes the run before it for the line's last.
                float asked;
                if (replacement != null) {
                    asked = atX += replacement.getSize(tp, text, at, next, null);
                } else if (measured) {
                    asked = atX += ((PrecomputedText) text).getWidth(at, next);
                } else {
                    if (trims && at == start) tp.setFlags(tp.getFlags() | Paint.TEXT_RUN_FLAG_LEFT_EDGE);
                    asked = atX += tp.getRunAdvance(text, at, next, at, next, false, next);
                    if (trims && tp.getLetterSpacing() != 0) {
                        // Measured: some scripts and characters keep the spacing.
                        tp.setFlags(tp.getFlags() | Paint.TEXT_RUN_FLAG_RIGHT_EDGE);
                        asked = from + tp.getRunAdvance(text, at, next, at, next, false, next);
                    }
                }
                add(next, asked);
                at = next;
            }
        }
    }
}
