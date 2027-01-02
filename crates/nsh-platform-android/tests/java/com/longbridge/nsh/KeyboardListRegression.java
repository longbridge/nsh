package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.ViewTreeObserver;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;

/**
 * A list at its end gets shorter under a layout animation, as the keyboard opens. The core leads its rows by what it
 * scrolls the list, which the list, still at its old height, cannot scroll yet: the rows must rise with the list's
 * bottom edge from the first frame, not drop by that much first (#9772). Each case sends the batches the core sends
 * (`a_list_that_shrinks_with_the_keyboard_leads_its_rows_by_the_scroll` checks them) and reads every frame drawn.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/keyboard-list/run.py
 * </pre>
 */
public final class KeyboardListRegression extends Instrumentation {
    private static final int INSERT = 1, FRAME = 4, LAYOUT_ANIMATION = 20;
    private static final int SCROLL_CONTENT = 10, SCROLL_BY = 11;
    private static final int ROOT = 1, LIST = 10, ROW = 20;
    private static final float HEIGHT = 400, KEYBOARD = 250, ROW_HEIGHT = 40, MOVE_MS = 800;
    /** Only an update phase, linear. */
    private static final int[] SLIDE = {LAYOUT_ANIMATION, 0, 1, 0, 0, 0, f(MOVE_MS), 0, 0};
    private HostActivity host;
    private final StringBuilder report = new StringBuilder();

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        try {
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            host = (HostActivity) startActivitySync(intent);
            waitForIdleSync();
            // Rows that just fit, then more than a screen of them.
            opensAndCloses(10);
            opensAndCloses(15);
            heldWhileItOpens();
            appendsWhileItOpens();
            result.putString("stream", report + "KeyboardListRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", report + "KeyboardListRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    /** The keyboard opens under a list of {@code count} rows at its end, and closes again. */
    private void opensAndCloses(int count) throws Exception {
        ScrollBox list = list(count);
        float end = Math.max(0, count * ROW_HEIGHT - HEIGHT), up = count * ROW_HEIGHT - (HEIGHT - KEYBOARD) - end;
        List<int[]> opening = record(list, count, () -> open(count, up));
        report(count + " rows, opening", opening);
        int[] first = opening.get(0), last = opening.get(opening.size() - 1);
        for (int i = 1; i < opening.size(); i++) {
            int[] was = opening.get(i - 1), now = opening.get(i);
            require(now[1] <= was[1] + 1, "the rows only rise: " + was[1] + " to " + now[1]);
            require(Math.abs(now[1] - now[0]) <= 2, "the last row ends where the list does: " + now[1] + ", " + now[0]);
        }
        require(first[1] - last[1] >= px(KEYBOARD) - 2, "the rows rise by the keyboard");
        List<int[]> closing = record(list, count, this::close);
        report(count + " rows, closing", closing);
        for (int i = 1; i < closing.size(); i++) {
            int[] was = closing.get(i - 1), now = closing.get(i);
            require(now[1] >= was[1] - 1, "the rows only go down: " + was[1] + " to " + now[1]);
        }
        require(Math.abs(closing.get(closing.size() - 1)[1] - first[1]) <= 2, "the rows are back");
        onMain(() -> host.owner.mounter().root.removeView(list));
    }

    /** A finger goes down on the list as the keyboard opens: the rows stay under it. */
    private void heldWhileItOpens() throws Exception {
        int count = 10;
        ScrollBox list = list(count);
        List<int[]> frames = record(list, count, () -> {
            open(count, KEYBOARD);
            long now = SystemClock.uptimeMillis();
            MotionEvent down = MotionEvent.obtain(now, now, MotionEvent.ACTION_DOWN, px(50), px(50), 0);
            list.dispatchTouchEvent(down);
            down.recycle();
        });
        report("held while opening", frames);
        for (int[] f : frames) require(Math.abs(f[1] - frames.get(0)[1]) <= 1, "the rows stay under the finger: " + f[1]);
        onMain(() -> host.owner.mounter().root.removeView(list));
    }

    /**
     * A row arrives at the end while the keyboard is on its way. The longer content lets the list pay some of what it
     * owes in that batch, which the rows were not led by: they stay where they show as they start to slide.
     */
    private void appendsWhileItOpens() throws Exception {
        int count = 15;
        float up = KEYBOARD;
        ScrollBox list = list(count);
        int[] owes = new int[1];
        onMain(() -> open(count, up));
        for (int i = 0; i < 100 && owes[0] < px(KEYBOARD) / 4; i++) {
            Thread.sleep(10);
            onMain(() -> owes[0] = px(HEIGHT) - list.getHeight());
        }
        List<int[]> at = new ArrayList<>();
        onMain(() -> {
            Mounter m = host.owner.mounter();
            require(Box.frame(list).mover != null, "the keyboard is on its way");
            m.views.put(ROW + count, new Box(host, m, ROW + count));
            at.add(ends(list, count));
            append(count);
            at.add(ends(list, count));
        });
        report("a row appended while opening", at);
        require(Math.abs(at.get(1)[1] - at.get(0)[1]) <= 2, "the rows start where they show: " + at.get(0)[1] + " to " + at.get(1)[1]);
        AtomicReference<Boolean> moving = new AtomicReference<>(true);
        for (int i = 0; i < 500 && moving.get(); i++) {
            Thread.sleep(20);
            onMain(() -> moving.set(Box.frame(list).mover != null || Box.frame(m(ROW)).mover != null));
        }
        onMain(() -> at.add(ends(list, count + 1)));
        int[] last = at.get(2);
        require(Math.abs(last[1] - last[0]) <= 2, "the new row ends where the list does: " + last[1] + ", " + last[0]);
        onMain(() -> host.owner.mounter().root.removeView(list));
    }

    private android.view.View m(int id) {
        return host.owner.mounter().view(id);
    }

    /** The core's batch as a row comes in after {@code count}: the list scrolls by its height to keep to its end. */
    private void append(int count) {
        List<int[]> items = new ArrayList<>();
        items.add(SLIDE);
        items.add(new int[] {INSERT, LIST, ROW + count, -1});
        items.add(new int[] {SCROLL_CONTENT, LIST, f(300), f((count + 1) * ROW_HEIGHT)});
        items.add(new int[] {LAYOUT_ANIMATION, 0, 0, 0});
        items.add(new int[] {FRAME, ROW + count, 0, f(count * ROW_HEIGHT), f(300), f(ROW_HEIGHT)});
        for (int i = 0; i < count; i++) items.add(new int[] {FRAME, ROW + i, 0, f((i + 1) * ROW_HEIGHT), f(300), f(ROW_HEIGHT)});
        items.add(new int[] {SCROLL_BY, LIST, 0, f(ROW_HEIGHT)});
        items.add(SLIDE);
        for (int i = 0; i < count; i++) items.add(new int[] {FRAME, ROW + i, 0, f(i * ROW_HEIGHT), f(300), f(ROW_HEIGHT)});
        send(items);
    }

    /** A list at its end, {@code HEIGHT} high, with {@code count} rows. */
    private ScrollBox list(int count) throws Exception {
        AtomicReference<ScrollBox> made = new AtomicReference<>();
        onMain(() -> {
            Mounter m = host.owner.mounter();
            ScrollBox list = new ScrollBox(host, m, LIST);
            m.views.put(LIST, list);
            apply(m, INSERT, ROOT, LIST, -1, FRAME, LIST, 0, 0, f(300), f(HEIGHT),
                    SCROLL_CONTENT, LIST, f(300), f(count * ROW_HEIGHT));
            for (int i = 0; i < count; i++) {
                m.views.put(ROW + i, new Box(host, m, ROW + i));
                apply(m, INSERT, LIST, ROW + i, -1, FRAME, ROW + i, 0, f(i * ROW_HEIGHT), f(300), f(ROW_HEIGHT));
            }
            apply(m, SCROLL_BY, LIST, 0, f(Math.max(0, count * ROW_HEIGHT - HEIGHT)));
            made.set(list);
        });
        waitForIdleSync();
        return made.get();
    }

    /** The core's batch as the keyboard opens: the list scrolls by {@code dy} to keep to its end. */
    private void open(int count, float dy) {
        int[] atOnce = {LAYOUT_ANIMATION, 0, 0, 0};
        List<int[]> items = new ArrayList<>();
        items.add(SLIDE);
        items.add(new int[] {FRAME, LIST, 0, 0, f(300), f(HEIGHT - KEYBOARD)});
        items.add(atOnce);
        for (int i = 0; i < count; i++) items.add(new int[] {FRAME, ROW + i, 0, f(i * ROW_HEIGHT + dy), f(300), f(ROW_HEIGHT)});
        items.add(new int[] {SCROLL_BY, LIST, 0, f(dy)});
        items.add(SLIDE);
        for (int i = 0; i < count; i++) items.add(new int[] {FRAME, ROW + i, 0, f(i * ROW_HEIGHT), f(300), f(ROW_HEIGHT)});
        send(items);
    }

    /** The core's batch as the keyboard closes: the list grows, its rows stay as they are. */
    private void close() {
        List<int[]> items = new ArrayList<>();
        items.add(SLIDE);
        items.add(new int[] {FRAME, LIST, 0, 0, f(300), f(HEIGHT)});
        send(items);
    }

    /** One batch of {@code items}. */
    private void send(List<int[]> items) {
        int words = 0;
        for (int[] item : items) words += item.length;
        int[] all = new int[words];
        int at = 0;
        for (int[] item : items) {
            System.arraycopy(item, 0, all, at, item.length);
            at += item.length;
        }
        apply(host.owner.mounter(), all);
    }

    /** Where the list and its last row end in the window, as it stands and then in each frame drawn after {@code change}. */
    private List<int[]> record(ScrollBox list, int count, Runnable change) throws Exception {
        List<int[]> frames = new ArrayList<>();
        ViewTreeObserver.OnPreDrawListener each = () -> {
            frames.add(ends(list, count));
            return true;
        };
        onMain(() -> {
            frames.add(ends(list, count));
            change.run();
            list.getViewTreeObserver().addOnPreDrawListener(each);
            list.invalidate();
        });
        AtomicReference<Boolean> moving = new AtomicReference<>(true);
        for (int i = 0; i < 500 && moving.get(); i++) {
            Thread.sleep(20);
            onMain(() -> moving.set(Box.frame(list).mover != null));
        }
        require(!moving.get(), "the list arrives");
        // The frame it arrives in is drawn too.
        waitForIdleSync();
        Thread.sleep(100);
        onMain(() -> frames.add(ends(list, count)));
        onMain(() -> list.getViewTreeObserver().removeOnPreDrawListener(each));
        require(frames.size() > 5, "the change is drawn in steps (is the animator duration scale 0?): " + frames.size());
        return frames;
    }

    private int[] ends(ScrollBox list, int count) {
        int[] at = new int[2];
        list.getLocationInWindow(at);
        int bottom = at[1] + list.getHeight();
        android.view.View row = host.owner.mounter().view(ROW + count - 1);
        row.getLocationInWindow(at);
        return new int[] {bottom, at[1] + row.getHeight()};
    }

    private void report(String name, List<int[]> frames) {
        report.append(name).append(", list end/last row end (px):");
        for (int[] f : frames) report.append(' ').append(f[0]).append('/').append(f[1]);
        report.append('\n');
    }

    private int px(float points) {
        return Math.round(points * host.getResources().getDisplayMetrics().density);
    }

    private static int f(float value) {
        return Float.floatToIntBits(value);
    }

    private static void apply(Mounter m, int... words) {
        ByteBuffer batch = ByteBuffer.allocate(words.length * 4).order(ByteOrder.LITTLE_ENDIAN);
        batch.asIntBuffer().put(words);
        m.apply(batch.array(), new Object[0], 0);
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    /** A host view with no engine: the test sends the batches the core would. */
    public static final class HostActivity extends Activity {
        NshView owner;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            owner = new NshView(this);
            owner.destroy();
            setContentView(owner);
        }

        @Override protected void onDestroy() {
            if (owner != null) owner.destroy();
            super.onDestroy();
        }
    }
}
