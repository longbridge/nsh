package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.RectF;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.SystemClock;
import android.view.PixelCopy;
import android.view.View;
import android.widget.FrameLayout;
import java.io.File;
import java.io.FileOutputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

/**
 * The heroes of an `animation="shared"` page fly back into the views they came from while the stack pops the page
 * itself: with the back gesture's progress (the page fading with the finger), on from where the finger let go, back
 * onto the page when the gesture is given up, and with the back button. The real views stay hidden meanwhile, so
 * nothing shows twice, whatever alpha the mounter sets on them. Before, the page slid 40% with the finger and the
 * hero with it, jumped back into place when the finger let go and faded, and the core moved the source again only
 * after the app took the page out.
 */
public final class HeroFlightRegression extends Instrumentation {
    private static final int STACK = 2, LIST = 3, PAGE = 4, DETAIL = 5;
    /** On the list: the sources (C lies below the stack's bottom, as a row scrolled away). */
    private static final int SOURCE_A = 10, SOURCE_B = 11, SOURCE_C = 12;
    /** On the page: the heroes. */
    private static final int HERO_A = 20, HERO_B = 21, HERO_C = 22;
    private static final int BLUE = 0xff1e88e5, YELLOW = 0xfffdd835, MAGENTA = 0xffd81b60;
    private HostActivity host;
    private HandlerThread copies;
    private File frames;
    /** What each frame drawn while a released pop went on showed: the page's alpha and offset, hero A's bounds. */
    private final StringBuilder releaseFrames = new StringBuilder();

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        List<String> passed = new ArrayList<>();
        copies = new HandlerThread("pixel copies");
        copies.start();
        try {
            frames = getTargetContext().getExternalFilesDir(null);
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            host = (HostActivity) startActivitySync(intent);
            await(() -> host.stack.getWidth() > 0);
            onMain(host::build);
            waitForIdleSync();
            routes(LIST);
            settled(LIST);

            midGesture();
            passed.add("mid gesture");
            cancelled();
            passed.add("cancel");
            released();
            passed.add("release");
            backButton();
            passed.add("back button");
            appPopsDuringBackButtonFlight();
            passed.add("app pops the page while the back button's flight runs");
            appPopsDuringGesture(false);
            passed.add("app pops during the gesture, finger gives up");
            appPopsDuringGesture(true);
            passed.add("app pops during the gesture, finger lets go");
            appPopsFurtherDuringGesture();
            passed.add("app pops two pages during the gesture");
            appChangesDeeperPagesDuringGesture();
            passed.add("app changes the pages under the gesture's");
            result.putString("stream", "HeroFlightRegression: PASS (" + String.join(", ", passed) + ")\n"
                    + releaseFrames);
        } catch (Throwable error) {
            result.putString("stream", "HeroFlightRegression: FAIL after " + passed + " "
                    + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
            copies.quitSafely();
        }
        finish(status, result);
    }

    /**
     * Halfway through a back gesture the page is half faded and not moved, both heroes that show fly between their
     * ends, the later link drawn over the earlier, and neither hero nor source shows in place, even after the
     * mounter sets their alpha. The hero whose source is off screen does not fly and stays on the page.
     */
    private void midGesture() throws Exception {
        routes(LIST, PAGE);
        settled(PAGE);
        onMain(() -> {
            host.stack.backStarted();
            host.stack.backProgressed(0.5f);
        });
        await(() -> host.stack.flight() != null && host.stack.flight().flying() > 0);
        onMain(() -> {
            HeroFlight f = host.stack.flight();
            require(f.flying() == 2, "the two heroes whose sources show fly, the third does not (" + f.flying() + ")");
            View page = host.screens[PAGE], list = host.screens[LIST];
            require(Math.abs(page.getAlpha() - 0.5f) < 0.01f, "a shared page fades with the finger (" + page.getAlpha() + ")");
            require(page.getTranslationX() == 0 && list.getTranslationX() == 0, "a shared page does not slide ("
                    + page.getTranslationX() + ", " + list.getTranslationX() + ")");
            for (int i = 0; i < 2; i++) {
                RectF at = f.bounds(i), from = f.from(i), to = f.to(i);
                require(near(at.left, mid(from.left, to.left)) && near(at.top, mid(from.top, to.top))
                        && near(at.width(), mid(from.width(), to.width())),
                        "hero " + i + " is halfway: " + at + " between " + from + " and " + to);
            }
            for (int id : new int[] {HERO_A, HERO_B, SOURCE_A, SOURCE_B}) {
                require(host.views[id].getTransitionAlpha() == 0, "view " + id + " is hidden while its hero flies");
            }
            require(host.views[HERO_C].getTransitionAlpha() == 1 && host.views[SOURCE_C].getTransitionAlpha() == 1,
                    "a hero whose source does not show stays on its page");
            // What a style or bound value would write: the hidden views stay hidden.
            host.views[SOURCE_A].setAlpha(1);
            host.views[HERO_A].setAlpha(1);
        });
        Bitmap shot = shot("mid-gesture-0.5");
        onMain(() -> {
            HeroFlight f = host.stack.flight();
            int[] origin = origin();
            RectF a = f.bounds(0), b = f.bounds(1);
            int flyingA = pixel(shot, origin, a.left + 8, a.centerY());
            require(isBlue(flyingA), "hero A shows where it flies (" + hex(flyingA) + ")");
            int flyingB = pixel(shot, origin, b.centerX(), b.centerY());
            require(Color.red(flyingB) > 150 && Color.blue(flyingB) < 150,
                    "the later link is drawn over the earlier (" + hex(flyingB) + ")");
            RectF source = f.to(0);
            int atSource = pixel(shot, origin, source.centerX(), source.bottom - 6);
            require(!isBlue(atSource), "source A does not show in place while its hero flies (" + hex(atSource) + ")");
            RectF hero = f.from(0);
            int atHero = pixel(shot, origin, hero.right - 6, hero.bottom - 6);
            require(!isBlue(atHero), "hero A does not show on the fading page (" + hex(atHero) + ")");
        });
    }

    /** Giving the gesture up takes the heroes back onto the page with it; then every view shows again. */
    private void cancelled() throws Exception {
        float[] last = {Float.MAX_VALUE};
        boolean[] backwards = {true};
        android.view.ViewTreeObserver.OnDrawListener record = () -> {
            HeroFlight f = host.stack.flight();
            if (f == null || f.flying() == 0) return;
            float top = f.bounds(0).top;
            if (top > last[0] + 1) backwards[0] = false;
            last[0] = top;
        };
        onMain(() -> {
            host.stack.getViewTreeObserver().addOnDrawListener(record);
            host.stack.backCancelled();
        });
        try {
            await(() -> host.stack.flight() == null && host.screens[PAGE].getAlpha() == 1);
        } finally {
            onMain(() -> host.stack.getViewTreeObserver().removeOnDrawListener(record));
        }
        settled(PAGE);
        onMain(() -> {
            require(backwards[0], "the hero goes back up to the page, never down");
            for (int id : new int[] {HERO_A, HERO_B, SOURCE_A, SOURCE_B}) {
                require(host.views[id].getTransitionAlpha() == 1, "view " + id + " shows again after a cancel");
            }
            require(host.stack.top() == host.screens[PAGE] && host.stack.popped.isEmpty(), "the page stays");
        });
    }

    /**
     * The finger lets go at 40%: the page goes on fading from 60% and the hero from where it is, frame after frame,
     * without a jump (before, the page slid 40% and was put back in place to fade from there).
     */
    private void released() throws Exception {
        float[] steps = {0.1f, 0.2f, 0.3f, 0.4f};
        onMain(host.stack::backStarted);
        for (float p : steps) {
            onMain(() -> host.stack.backProgressed(p));
            await(() -> host.stack.flight() != null && host.stack.flight().flying() > 0);
            shot("release-gesture-" + p);
        }
        List<float[]> drawn = new ArrayList<>();
        android.view.ViewTreeObserver.OnDrawListener record = () -> {
            HeroFlight f = host.stack.flight();
            View page = host.screens[PAGE];
            if (f == null || f.flying() == 0) return;
            RectF b = f.bounds(0);
            drawn.add(new float[] {page.getAlpha(), page.getTranslationX(), b.left, b.top, b.width()});
        };
        float[] before = new float[3];
        onMain(() -> {
            View page = host.screens[PAGE];
            RectF b = host.stack.flight().bounds(0);
            before[0] = page.getAlpha();
            before[1] = b.top;
            before[2] = b.width();
            host.stack.getViewTreeObserver().addOnDrawListener(record);
            host.stack.pop();
            require(near(page.getAlpha(), before[0]) && page.getTranslationX() == 0,
                    "the page goes on from where the finger left it (" + page.getAlpha() + " after " + before[0] + ")");
            RectF now = host.stack.flight().bounds(0);
            require(near(now.top, before[1]) && near(now.width(), before[2]),
                    "the hero goes on from where the finger left it (" + now + ")");
        });
        for (int i = 0; i < 4; i++) {
            Thread.sleep(40);
            shot("release-after-" + i);
        }
        try {
            settled(LIST);
            await(() -> host.stack.flight() == null);
        } finally {
            onMain(() -> host.stack.getViewTreeObserver().removeOnDrawListener(record));
        }
        onMain(() -> {
            require(!drawn.isEmpty(), "frames were drawn while the pop went on");
            float alpha = before[0], top = before[1], width = before[2];
            releaseFrames.append(String.format(java.util.Locale.ROOT,
                    "at release: page alpha %.3f, hero A top %.0f, %.0f wide%n", alpha, top, width));
            for (float[] d : drawn) {
                releaseFrames.append(String.format(java.util.Locale.ROOT,
                        "released frame: page alpha %.3f offset %.0f, hero A at (%.0f, %.0f) %.0f wide%n",
                        d[0], d[1], d[2], d[3], d[4]));
                require(d[0] <= alpha + 0.01f, "the page never comes back (" + d[0] + " after " + alpha + ")");
                require(d[1] == 0, "the page never slides (" + d[1] + ")");
                require(d[3] >= top - 1 && d[4] <= width + 1, "the hero only goes on toward its source ("
                        + Arrays.toString(d) + " after top " + top + ", width " + width + ")");
                alpha = d[0];
                top = d[3];
                width = d[4];
            }
            for (int id : new int[] {SOURCE_A, SOURCE_B}) {
                require(host.views[id].getTransitionAlpha() == 1, "source " + id + " shows once its hero landed");
            }
            require(host.stack.popped.contains(PAGE), "the stack popped the page itself");
        });
        shot("release-landed");
    }

    /** The back button (or the toolbar's arrow, Android 13 and older) flies the heroes from the page on. */
    private void backButton() throws Exception {
        routes(LIST, PAGE);
        settled(PAGE);
        float[] first = {-1};
        android.view.ViewTreeObserver.OnDrawListener record = () -> {
            HeroFlight f = host.stack.flight();
            if (first[0] < 0 && f != null && f.flying() > 0) first[0] = f.bounds(0).top - f.from(0).top;
        };
        onMain(() -> {
            host.stack.getViewTreeObserver().addOnDrawListener(record);
            host.stack.pop();
            require(host.stack.flight() != null, "the back button flies the heroes");
        });
        try {
            settled(LIST);
            await(() -> host.stack.flight() == null);
        } finally {
            onMain(() -> host.stack.getViewTreeObserver().removeOnDrawListener(record));
        }
        onMain(() -> {
            require(first[0] >= 0, "a frame showed the hero flying");
            for (int id : new int[] {SOURCE_A, SOURCE_B}) {
                require(host.views[id].getTransitionAlpha() == 1, "source " + id + " shows once its hero landed");
            }
        });
    }

    /**
     * The app takes the page out itself while the back button's flight runs, before the core hears the heroes are
     * back: the core moves the sources from the heroes meanwhile. The hero lands, and the move it already showed
     * ends then instead of playing again.
     */
    private void appPopsDuringBackButtonFlight() throws Exception {
        routes(LIST, PAGE);
        settled(PAGE);
        onMain(() -> host.stack.pop());
        await(() -> host.stack.flight() != null && host.stack.flight().flying() > 0);
        // The core's move of the source from the hero's frame, as the app's pop sends it.
        android.animation.ValueAnimator move = android.animation.ValueAnimator.ofFloat(0, 1);
        onMain(() -> {
            move.setDuration(10000);
            move.start();
            layoutAnimators().put(SOURCE_A, move);
            // What the mounter does when the app takes the page out.
            host.stack.screens.remove((Integer) PAGE);
            host.stack.popped.remove((Integer) PAGE);
            host.stack.reconcile();
            require(host.stack.flight() != null, "the flight goes on after the app pops the page");
        });
        settled(LIST);
        await(() -> host.stack.flight() == null);
        onMain(() -> {
            boolean running = move.isRunning();
            move.cancel();
            layoutAnimators().remove(SOURCE_A);
            require(!running, "the core's move of the source ends when the hero lands");
            require(host.views[SOURCE_A].getTransitionAlpha() == 1, "the source shows once the hero landed");
        });
    }

    /** The mounter's running layout animations (the core's moves), by node id. */
    @SuppressWarnings("unchecked")
    private android.util.SparseArray<android.animation.Animator> layoutAnimators() {
        try {
            java.lang.reflect.Field field = Mounter.class.getDeclaredField("layoutAnimators");
            field.setAccessible(true);
            return (android.util.SparseArray<android.animation.Animator>) field.get(host.mounter);
        } catch (ReflectiveOperationException error) {
            throw new AssertionError(error);
        }
    }

    /**
     * The app takes the page out while the user drags it back: the hero goes on following the finger, and the pop
     * ends whether the finger lets go ({@code letGo}) or gives up; the page does not come back and nothing more pops.
     */
    private void appPopsDuringGesture(boolean letGo) throws Exception {
        routes(LIST, PAGE);
        settled(PAGE);
        onMain(() -> {
            host.stack.backStarted();
            host.stack.backProgressed(0.3f);
        });
        await(() -> host.stack.flight() != null && host.stack.flight().flying() > 0);
        float[] before = new float[1];
        onMain(() -> {
            before[0] = host.stack.flight().bounds(0).top;
            setRoutes(LIST);
            require(host.stack.flight() != null, "the flight goes on after the app pops the page");
            host.stack.backProgressed(0.6f);
            require(near(host.screens[PAGE].getAlpha(), 0.4f), "the page still follows the finger");
            require(host.stack.flight().bounds(0).top > before[0] + 1, "the hero still follows the finger");
            require(host.views[SOURCE_A].getTransitionAlpha() == 0, "the source stays hidden while the hero flies");
            if (letGo) require(host.stack.backInvoked(), "letting go ends the app's pop, nothing more pops");
            else host.stack.backCancelled();
        });
        settled(LIST);
        await(() -> host.stack.flight() == null);
        onMain(() -> {
            require(host.views[SOURCE_A].getTransitionAlpha() == 1, "the source shows once the hero landed");
            require(host.stack.top() == host.screens[LIST], "only the app's pop happened");
        });
    }

    /**
     * The app takes out the dragged page and the one under it while the user drags: the gesture is over, its
     * heroes show in place again, and letting go pops nothing more.
     */
    private void appPopsFurtherDuringGesture() throws Exception {
        routes(LIST, DETAIL, PAGE);
        settled(PAGE);
        onMain(() -> {
            host.stack.backStarted();
            host.stack.backProgressed(0.3f);
        });
        onMain(() -> {
            setRoutes(LIST);
            require(host.stack.flight() == null, "the gesture's flight ends with the gesture");
            require(host.stack.backInvoked(), "letting go pops nothing more");
        });
        settled(LIST);
        onMain(() -> {
            require(host.stack.top() == host.screens[LIST], "only the app's pop happened");
            for (int id : new int[] {HERO_A, HERO_B, SOURCE_A, SOURCE_B}) {
                require(host.views[id].getTransitionAlpha() == 1, "view " + id + " shows again");
            }
        });
    }

    /**
     * The app takes out a page under the two the gesture moves: the gesture and its heroes go on, and giving it up
     * brings the page back with them.
     */
    private void appChangesDeeperPagesDuringGesture() throws Exception {
        routes(DETAIL, LIST, PAGE);
        settled(PAGE);
        onMain(() -> {
            host.stack.backStarted();
            host.stack.backProgressed(0.3f);
        });
        await(() -> host.stack.flight() != null && host.stack.flight().flying() > 0);
        onMain(() -> {
            float top = host.stack.flight().bounds(0).top;
            setRoutes(LIST, PAGE);
            require(host.stack.flight() != null, "the flight goes on");
            require(host.stack.indexOfChild(host.screens[DETAIL]) < 0, "the page the app took out left");
            host.stack.backProgressed(0.6f);
            require(near(host.screens[PAGE].getAlpha(), 0.4f), "the page still follows the finger");
            require(host.stack.flight().bounds(0).top > top + 1, "the hero still follows the finger");
            host.stack.backCancelled();
        });
        settled(PAGE);
        await(() -> host.stack.flight() == null);
        onMain(() -> require(host.views[SOURCE_A].getTransitionAlpha() == 1
                && host.views[HERO_A].getTransitionAlpha() == 1, "the views show again"));
    }

    // --- Helpers ----------------------------------------------------------------

    private static float mid(float a, float b) {
        return (a + b) / 2;
    }

    private static boolean near(float a, float b) {
        return Math.abs(a - b) <= 2;
    }

    /** Blue shows there, even at half alpha over white (the page background is white, the yellow red-heavy). */
    private static boolean isBlue(int c) {
        return Color.blue(c) - Color.red(c) > 60;
    }

    private static String hex(int c) {
        return String.format("#%08x", c);
    }

    /** Where the stack is in the window. */
    private int[] origin() {
        int[] at = new int[2];
        host.stack.getLocationInWindow(at);
        return at;
    }

    private static int pixel(Bitmap shot, int[] origin, float x, float y) {
        int px = Math.max(0, Math.min(shot.getWidth() - 1, Math.round(origin[0] + x)));
        int py = Math.max(0, Math.min(shot.getHeight() - 1, Math.round(origin[1] + y)));
        return shot.getPixel(px, py);
    }

    /** The window as the display shows it, once the frames already asked for are drawn; kept as `name`.png. */
    private Bitmap shot(String name) throws Exception {
        Thread.sleep(200);
        waitForIdleSync();
        AtomicReference<Bitmap> bitmap = new AtomicReference<>();
        int[] result = {-1};
        CountDownLatch done = new CountDownLatch(1);
        onMain(() -> {
            View decor = host.getWindow().getDecorView();
            Bitmap b = Bitmap.createBitmap(decor.getWidth(), decor.getHeight(), Bitmap.Config.ARGB_8888);
            bitmap.set(b);
            PixelCopy.request(host.getWindow(), b, r -> {
                result[0] = r;
                done.countDown();
            }, new Handler(copies.getLooper()));
        });
        require(done.await(5, TimeUnit.SECONDS) && result[0] == PixelCopy.SUCCESS, "the window could be copied (" + result[0] + ")");
        if (frames != null) {
            try (FileOutputStream out = new FileOutputStream(new File(frames, name + ".png"))) {
                bitmap.get().compress(Bitmap.CompressFormat.PNG, 100, out);
            }
        }
        return bitmap.get();
    }

    private void routes(Integer... screens) {
        onMain(() -> setRoutes(screens));
    }

    private void setRoutes(Integer... screens) {
        host.stack.screens.clear();
        host.stack.screens.addAll(Arrays.asList(screens));
        host.stack.popped.clear();
        host.stack.reconcile();
    }

    private void settled(int top) throws Exception {
        await(() -> {
            int n = host.stack.getChildCount();
            return n == host.stack.screens.size() - host.stack.popped.size() && n > 0
                    && host.stack.getChildAt(n - 1) == host.screens[top]
                    && host.screens[top].getVisibility() == View.VISIBLE
                    && host.screens[top].getTranslationX() == 0
                    && host.screens[top].getAlpha() == 1;
        });
    }

    private void await(BooleanSupplier condition) throws Exception {
        long deadline = SystemClock.uptimeMillis() + 10000;
        AtomicBoolean done = new AtomicBoolean();
        do {
            onMain(() -> done.set(condition.getAsBoolean()));
            if (done.get()) return;
            Thread.sleep(20);
        } while (SystemClock.uptimeMillis() < deadline);
        throw new AssertionError("native condition timed out");
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    /** A stack as the core builds one: a list with three sources, a shared page with their heroes, a plain page. */
    public static final class HostActivity extends Activity {
        NshView owner;
        Mounter mounter;
        StackBox stack;
        final StackBox.ScreenBox[] screens = new StackBox.ScreenBox[DETAIL + 1];
        final View[] views = new View[HERO_C + 1];

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            owner = new NshView(this);
            mounter = owner.mounter();
            FrameLayout root = new FrameLayout(this);
            stack = new StackBox(this, mounter, STACK);
            mounter.views.put(STACK, stack);
            root.addView(stack, new FrameLayout.LayoutParams(-1, -1));
            for (int id = LIST; id <= DETAIL; id++) {
                screens[id] = new StackBox.ScreenBox(this, mounter, id);
                mounter.views.put(id, screens[id]);
            }
            setContentView(root);
        }

        /** Lays the pages out at the stack's size, as the core would, and links the heroes to their sources. */
        void build() {
            int w = stack.getWidth(), h = stack.getHeight();
            for (int id = LIST; id <= DETAIL; id++) frame(screens[id].root, 0, 0, w, h);
            Box list = screens[LIST].root, page = screens[PAGE].root;
            box(list, SOURCE_A, w / 10, h * 6 / 10, w * 3 / 10, w * 3 / 10, BLUE, 24);
            box(list, SOURCE_B, w * 15 / 100, h * 6 / 10 + w / 20, w / 5, w / 5, YELLOW, 12);
            box(list, SOURCE_C, w * 6 / 10, h + 100, w / 5, w / 5, MAGENTA, 0);
            box(page, HERO_A, w / 20, h * 15 / 100, w * 9 / 10, w * 6 / 10, BLUE, 0);
            box(page, HERO_B, w * 3 / 10, h * 15 / 100 + w / 10, w * 4 / 10, w * 4 / 10, YELLOW, 0);
            box(page, HERO_C, w * 6 / 10, h / 2 + w / 5, w / 5, w / 5, MAGENTA, 0);
            screens[PAGE].animation = 1;
            // hero, source, bounds, the hero's and the source's resize (0 layout, 1 clip, 2 scale).
            screens[PAGE].heroLinks = new int[] {
                HERO_A, SOURCE_A, 0, 0, 0,
                HERO_B, SOURCE_B, 1, 1, 2,
                HERO_C, SOURCE_C, 0, 2, 2,
            };
        }

        private void box(Box parent, int id, int x, int y, int w, int h, int color, float radius) {
            Box b = new Box(this, mounter, id);
            mounter.views.put(id, b);
            views[id] = b;
            b.decor.fill = color;
            Arrays.fill(b.decor.radii, radius);
            frame(b, x, y, w, h);
            parent.addView(b);
        }

        private static void frame(View v, int x, int y, int w, int h) {
            Box.Frame f = Box.frame(v);
            f.left = x;
            f.top = y;
            f.right = x + w;
            f.bottom = y + h;
            f.width = w;
            f.height = h;
            v.setLayoutParams(f);
        }

        @Override protected void onDestroy() {
            if (owner != null) owner.destroy();
            super.onDestroy();
        }
    }
}
