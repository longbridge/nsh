package com.longbridge.nsh;

import android.app.Activity;
import android.view.Window;
import java.lang.ref.WeakReference;
import java.util.ArrayList;
import java.util.WeakHashMap;

/**
 * The status bar of a host activity's window while embedded apps set it, and what it was before. The app that asked
 * last has it; one that stops takes back only its own, and with the last one the host's bar comes back. An app that
 * owns its activity's bars ({@link Mounter#ownsSystemBars}) is not in here. UI thread.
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
    /** An app hid it, which also sets what a swipe does. */
    private boolean hid;

    private HostStatusBar(Window window) {
        host = SystemUi.statusBarOf(window);
    }

    private static Window window(Mounter app) {
        Activity activity = SystemUi.activity(app.context);
        return activity == null ? null : activity.getWindow();
    }

    /** Reads the host's bar, if it is not known yet, before a web page's full screen hides it. */
    static void read(Mounter app) {
        Window window = window(app);
        if (window != null && BARS.get(window) == null) BARS.put(window, new HostStatusBar(window));
    }

    /** Forgets what {@link #read} read when no app has set the bar. */
    static void forgetUnused(Mounter app) {
        Window window = window(app);
        HostStatusBar bar = BARS.get(window);
        if (bar != null && bar.last() == null) BARS.remove(window);
    }

    /** Shows {@code app}'s bar, unless another app asked after it did; {@code asks}: it asks now. */
    static void set(Mounter app, boolean asks) {
        Window window = window(app);
        if (window == null) return;
        read(app);
        HostStatusBar bar = BARS.get(window);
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
            BARS.remove(window);
            SystemUi.restoreStatusBar(window, bar.host, bar.darkIcons, bar.hidden, bar.hid);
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
