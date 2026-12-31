package com.longbridge.nsh;

import android.app.Activity;
import android.view.View;
import android.view.ViewTreeObserver;
import android.view.Window;
import java.lang.ref.WeakReference;
import java.util.ArrayList;
import java.util.WeakHashMap;

/**
 * The system bars of a host activity's window while embedded apps set them, and what they were before. The status bar
 * is the one of the app that asked last; one that stops takes back only its own. The navigation bar is hidden while any
 * app hides it ({@link NavigationBars}). What the host has is read before an app changes either bar, or what a swipe
 * does, and with the last app the host's bars come back. The status bar of an app that owns its activity's bars
 * ({@link Mounter#ownsSystemBars}) is not in here, its navigation bar is. UI thread.
 */
final class HostStatusBar {
    /** By the activity's window. Nothing in an entry holds the window. */
    private static final WeakHashMap<Window, HostStatusBar> BARS = new WeakHashMap<>();

    /** The host's own ({@link SystemUi#statusBarOf}). */
    private final int[] host;
    /** The apps that set it, the last to ask at the end. */
    private final ArrayList<WeakReference<Mounter>> asked = new ArrayList<>();
    /** What the window was last given. */
    private boolean darkIcons, hidden;
    /** An app hid a bar, which also sets what a swipe does. */
    private boolean hid;
    private final NavigationBars<Mounter> navigation = new NavigationBars<>();

    private HostStatusBar(Window window) {
        host = SystemUi.statusBarOf(window);
        darkIcons = host[0] != 0;
        hidden = host[1] != 0;
    }

    private static Window window(Mounter app) {
        Activity activity = SystemUi.activity(app.context);
        return activity == null ? null : activity.getWindow();
    }

    /** The entry of {@code window}, made with what the host has before an app changes anything. */
    private static HostStatusBar of(Window window) {
        HostStatusBar bar = BARS.get(window);
        if (bar == null) BARS.put(window, bar = new HostStatusBar(window));
        return bar;
    }

    /** Reads the host's bars, if they are not known yet, before a web page's full screen hides them. */
    static void read(Mounter app) {
        Window window = window(app);
        if (window == null) return;
        HostStatusBar bar = of(window);
        bar.navigation.read(bar.navigation(window, app));
    }

    /** Forgets what {@link #read} read when no app has set the bars. */
    static void forgetUnused(Mounter app) {
        Window window = window(app);
        HostStatusBar bar = BARS.get(window);
        if (bar == null) return;
        bar.navigation.forgetUnused();
        release(window, bar);
    }

    /** Hides the navigation bar over {@code app}'s activity, or gives it back: hidden while any app hides it. */
    static void navigationBar(Mounter app, boolean hidden) {
        Window window = window(app);
        if (window == null) return;
        HostStatusBar bar = of(window);
        bar.navigation.hide(app, hidden, bar.navigation(window, app));
        release(window, bar);
    }

    /**
     * What a dialog of {@code app} is to do with the navigation bar beyond taking the host's
     * ({@link NavigationBars#forDialog}): as the apps want it, not as the window tells it in the moment after it
     * changed. Null: the host's, which the dialog has from the activity's window with what a swipe does there.
     */
    static Boolean navigationBarOfDialogs(Mounter app) {
        Window window = window(app);
        HostStatusBar bar = window == null ? null : BARS.get(window);
        if (bar == null) return null;
        return bar.navigation.forDialog(bar.navigation(window, app));
    }

    /** The navigation bar of {@code window}, for {@link NavigationBars} while a call lasts. */
    private NavigationBars.Window navigation(Window window, Mounter app) {
        return new NavigationBars.Window() {
            @Override
            public boolean hidden() {
                return SystemUi.navigationBarHidden(window.getDecorView());
            }

            @Override
            public void set(boolean hidden) {
                SystemUi.navigationBar(window, hidden);
                if (!hidden) watch(window);
            }

            @Override
            public void before() {
                // What a swipe does is the app's own where it owns the bars.
                if (!app.ownsSystemBars) hid = true;
            }

            @Override
            public long now() {
                return android.os.SystemClock.uptimeMillis();
            }
        };
    }

    /** Until {@code window} tells it shows the navigation bar given back, which dialogs opening meanwhile have too. */
    private static void watch(Window window) {
        View decor = window.getDecorView();
        decor.getViewTreeObserver().addOnGlobalLayoutListener(new ViewTreeObserver.OnGlobalLayoutListener() {
            @Override
            public void onGlobalLayout() {
                HostStatusBar bar = BARS.get(window);
                boolean hidden = SystemUi.navigationBarHidden(decor);
                if (bar != null && bar.navigation.told(hidden, android.os.SystemClock.uptimeMillis())) return;
                decor.getViewTreeObserver().removeOnGlobalLayoutListener(this);
                if (bar != null) release(window, bar);
            }
        });
    }

    /** Gives the host its bars back once no app has set them, and forgets them. */
    private static void release(Window window, HostStatusBar bar) {
        if (bar.last() != null || !bar.navigation.unused()) return;
        BARS.remove(window);
        SystemUi.restoreStatusBar(window, bar.host, bar.darkIcons, bar.hidden, bar.hid);
    }

    /** Shows {@code app}'s bar, unless another app asked after it did; {@code asks}: it asks now. */
    static void set(Mounter app, boolean asks) {
        Window window = window(app);
        if (window == null) return;
        HostStatusBar bar = of(window);
        if (asks || !bar.has(app)) {
            bar.remove(app);
            bar.asked.add(new WeakReference<>(app));
        }
        if (bar.last() == app) bar.show(window, app);
    }

    /** {@code app} has no status bar any more: the one of the app that asked before it comes back, or the host's. */
    static void giveBack(Mounter app) {
        Window window = window(app);
        HostStatusBar bar = BARS.get(window);
        if (bar == null || !bar.has(app)) return;
        boolean shown = bar.last() == app;
        bar.remove(app);
        Mounter next = bar.last();
        if (next == null) {
            // The status bar now, if an app still hides the navigation bar; the rest with the last one.
            if (shown) SystemUi.restoreStatusBar(window, bar.host, bar.darkIcons, bar.hidden, false);
            bar.darkIcons = bar.host[0] != 0;
            bar.hidden = bar.host[1] != 0;
            release(window, bar);
        } else if (shown) {
            bar.show(window, next);
        }
    }

    /** Whether the bar is hidden once {@code app} gives it back. */
    static boolean hiddenWithout(Mounter app) {
        HostStatusBar bar = BARS.get(window(app));
        if (bar == null) return false;
        for (int i = bar.asked.size() - 1; i >= 0; i--) {
            Mounter other = bar.asked.get(i).get();
            if (other != null && other != app) return other.statusBarHidden();
        }
        return bar.host[1] != 0;
    }

    private void show(Window window, Mounter app) {
        darkIcons = app.statusBarDark();
        hidden = app.statusBarHidden();
        hid |= hidden;
        SystemUi.statusBar(window, darkIcons, hidden);
    }

    private boolean has(Mounter app) {
        for (WeakReference<Mounter> one : asked) if (one.get() == app) return true;
        return false;
    }

    /** Takes {@code app} out, and the views that went without {@link NshView#destroy}. */
    private void remove(Mounter app) {
        asked.removeIf(one -> one.get() == app || one.get() == null);
    }

    private Mounter last() {
        for (int i = asked.size() - 1; i >= 0; i--) {
            Mounter app = asked.get(i).get();
            if (app != null) return app;
        }
        return null;
    }
}
