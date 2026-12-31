package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.os.Bundle;
import android.widget.FrameLayout;
import java.lang.reflect.Field;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/**
 * Cards that blur their own content in a scrolling page (#9269). What is behind each moves with it, so while only
 * the page scrolls their recordings stay as they are ({@code Backdrop.carrier}). Whatever else changes must
 * still show: each check compares the window with what it shows once every backdrop recorded anew.
 */
public final class BackdropCardsRegression extends Instrumentation {
    private static final int FRAMES = 20, STEP = 7;

    private HostActivity host;
    /** How far the page is scrolled (px). */
    private int at;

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
            settle();
            int still = scroll(FRAMES);
            result.putString("measure", FRAMES + " frames of scrolling recorded " + still + " backdrops of " + host.blurs.length + "\n");
            same("a scrolled page");
            require(still <= 2 * host.blurs.length, FRAMES + " frames of scrolling recorded " + still + " backdrops");

            change("a card's content", () -> { host.rows[0].decor.fill = Color.BLUE; host.rows[0].invalidate(); });
            change("a card's content, inside its bounds", () -> { host.rows[1].decor.fill = Color.CYAN; host.rows[1].invalidateInside(); });
            change("a row that moves", () -> host.rows[0].setTranslationX(host.px(90)));
            change("a row that fades", () -> host.rows[1].setAlpha(0.3f));
            change("the page's color", () -> { host.page.decor.fill = Color.rgb(255, 210, 120); host.page.invalidate(); });
            change("a page that does not cover the window", () -> { host.page.decor.fill = Color.argb(90, 0, 200, 0); host.page.invalidate(); });
            change("an opaque page again", () -> { host.page.decor.fill = Color.WHITE; host.page.invalidate(); });
            change("a blur of another radius", () -> host.blurs[0].decor.setBlur(host.blurs[0], host.px(4)));
            change("a view behind the page's scroll view", () -> host.behind.setVisibility(android.view.View.VISIBLE));
            require(scroll(4) >= 4, "a view the page scrolls over must show in the blur where it is");
            change("nothing behind the scroll view", () -> host.behind.setVisibility(android.view.View.INVISIBLE));
            change("a card that is moved in the page", () -> host.cards[0].setTranslationX(host.px(12)));

            // The lower part of the last card is off screen, and changes there.
            int last = host.cards.length - 1;
            to(host.cards[last].getTop() - host.scroll.getHeight() + host.px(60));
            settle();
            scroll(3);
            onMain(() -> { host.rows[2 * last + 1].decor.fill = Color.MAGENTA; host.rows[2 * last + 1].invalidateInside(); });
            settle();
            to(at + host.px(130));
            settle();
            same("a change off screen");

            // A picture leaves out a filter: one that is still off screen has to be seen before it scrolls in.
            to(host.cards[last].getTop() - host.scroll.getHeight() - host.px(40));
            onMain(() -> {
                host.filtered.setRenderEffect(android.graphics.RenderEffect.createColorFilterEffect(
                        new android.graphics.PorterDuffColorFilter(Color.BLUE, android.graphics.PorterDuff.Mode.SRC_IN)));
                host.filtered.setTag(tag(), true); // As `Effects` marks a view with a filter.
            });
            settle();
            scroll(25);
            to(at + host.px(200));
            settle();
            same("a filter scrolled in");
            result.putString("stream", "BackdropCardsRegression: PASS (" + FRAMES + " frames of scrolling recorded " + still
                    + " backdrops of " + host.blurs.length + ")\n");
        } catch (Throwable error) {
            result.putString("stream", "BackdropCardsRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    /** Scrolls {@code frames} frames and says how many backdrops recorded in them. */
    private int scroll(int frames) throws Exception {
        int before = recordings();
        for (int i = 0; i < frames; i++) {
            to(at + STEP);
            frame();
        }
        int recorded = recordings() - before;
        settle();
        return recorded;
    }

    private void to(int y) {
        at = y;
        onMain(() -> host.scroll.scrollToPx(0, y, false));
    }

    /** Changes something while the recordings move with the page, then scrolls on. */
    private void change(String what, Runnable change) throws Exception {
        scroll(3);
        onMain(change);
        settle();
        same(what);
        scroll(3);
        same(what + ", scrolled");
    }

    /** The window shows the same once each backdrop recorded anew. */
    private void same(String what) throws Exception {
        Bitmap now = shot();
        onMain(() -> {
            for (Box blur : host.blurs) {
                set(blur.decor.backdrop, "carrier", null);
                set(blur.decor.backdrop, "stale", true);
                blur.invalidate();
            }
        });
        settle();
        Bitmap anew = shot();
        int[] place = new int[2];
        int most = 0;
        String where = "";
        for (Box blur : host.blurs) {
            onMain(() -> blur.getLocationOnScreen(place));
            // Where the window ends, a recording of what shows in it fades out, one of the whole card does not.
            int bottom = Math.min(place[1] + blur.getHeight(), now.getHeight() - host.px(40));
            for (int y = Math.max(place[1], host.px(80)); y < bottom; y += 3) {
                for (int x = place[0] + 2; x < place[0] + blur.getWidth() - 2; x += 5) {
                    int a = now.getPixel(x, y), b = anew.getPixel(x, y);
                    int apart = Math.max(Math.abs(Color.red(a) - Color.red(b)),
                            Math.max(Math.abs(Color.green(a) - Color.green(b)), Math.abs(Color.blue(a) - Color.blue(b))));
                    if (apart > most) {
                        most = apart;
                        where = x + ", " + y + ": " + Integer.toHexString(a) + ", recorded anew " + Integer.toHexString(b);
                    }
                }
            }
        }
        now.recycle();
        anew.recycle();
        require(most <= 3, what + " must show in the blur: " + where);
    }

    private Bitmap shot() {
        Bitmap image = getUiAutomation().takeScreenshot();
        require(image != null, "OS screenshot unavailable");
        return image;
    }

    private static int tag() {
        try {
            Field field = Effects.class.getDeclaredField("R_EFFECT");
            field.setAccessible(true);
            return field.getInt(null);
        } catch (ReflectiveOperationException error) {
            throw new AssertionError(error);
        }
    }

    private static int recordings() throws Exception {
        Field field = Backdrop.class.getDeclaredField("recordings");
        field.setAccessible(true);
        return field.getInt(null);
    }

    private static void set(Backdrop backdrop, String name, Object value) {
        try {
            Field field = Backdrop.class.getDeclaredField(name);
            field.setAccessible(true);
            field.set(backdrop, value);
        } catch (NoSuchFieldException missing) {
            // Before #9269 there was no carrier.
        } catch (ReflectiveOperationException error) {
            throw new AssertionError(error);
        }
    }

    private void frame() throws Exception {
        CountDownLatch frame = new CountDownLatch(1);
        onMain(() -> host.page.postOnAnimation(() -> host.page.postOnAnimation(frame::countDown)));
        require(frame.await(5, TimeUnit.SECONDS), "window did not produce a frame");
    }

    private void settle() throws Exception {
        for (int i = 0; i < 3; i++) frame();
        waitForIdleSync();
        android.os.SystemClock.sleep(80);
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    /** A page of one color with a scroll view of cards, each of two colored rows under a blur of the card's size. */
    public static final class HostActivity extends Activity {
        final Box[] cards = new Box[6], blurs = new Box[6], rows = new Box[12];
        NshView owner;
        Box page, behind, filtered;
        ScrollBox scroll;

        int px(int points) {
            return Math.round(points * getResources().getDisplayMetrics().density);
        }

        private Box box(ViewGroupLike parent, int id, int fill, int left, int top, int width, int height) {
            Box box = new Box(this, owner.mounter(), id);
            box.decor.fill = fill;
            Box.Frame frame = Box.frame(box);
            frame.left = left; frame.top = top; frame.right = left + width; frame.bottom = top + height;
            parent.add(box, frame);
            return box;
        }

        private interface ViewGroupLike { void add(Box box, Box.Frame frame); }

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            owner = new NshView(this);
            int width = getResources().getDisplayMetrics().widthPixels, height = getResources().getDisplayMetrics().heightPixels;
            page = new Box(this, owner.mounter(), 1);
            page.decor.fill = Color.WHITE;
            behind = box(page::addView, 2, Color.BLACK, 0, height / 3, width, px(30));
            behind.setVisibility(android.view.View.INVISIBLE);
            scroll = new ScrollBox(this, owner.mounter(), 3);
            Box.Frame full = Box.frame(scroll);
            full.right = width; full.bottom = height;
            page.addView(scroll, full);
            int card = px(180), gap = px(20), wide = width - 2 * gap;
            for (int i = 0; i < cards.length; i++) {
                // No fill of its own: the page's color shows between the rows.
                cards[i] = box(scroll.content::addView, 10 + i, 0, gap, gap + i * (card + gap), wide, card);
                rows[2 * i] = box(cards[i]::addView, 20 + i, Color.RED, 0, px(20), wide / 2, px(50));
                rows[2 * i + 1] = box(cards[i]::addView, 30 + i, Color.rgb(20, 120, 60), wide / 3, px(110), wide / 2, px(50));
                blurs[i] = box(cards[i]::addView, 40 + i, Color.argb(40, 255, 255, 255), 0, 0, wide, card);
                blurs[i].decor.setBlur(blurs[i], px(12));
            }
            // Deeper than what the backdrop draws itself, which is drawn without its render node and so without its filter.
            filtered = box(rows[rows.length - 1]::addView, 50, Color.YELLOW, 0, 0, wide / 2, px(50));
            scroll.content.contentWidth = width;
            scroll.content.contentHeight = gap + cards.length * (card + gap) + px(300);
            setContentView(page, new FrameLayout.LayoutParams(-1, -1));
        }

        @Override protected void onDestroy() {
            for (Box blur : blurs) blur.decor.setBlur(blur, 0);
            if (owner != null) owner.destroy();
            super.onDestroy();
        }
    }
}
