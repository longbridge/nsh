package com.longbridge.nsh;

import java.lang.ref.WeakReference;
import java.util.ArrayList;

/**
 * The navigation bar over one activity's window while apps in it hide it ({@code systemBarsHidden}): hidden while any of
 * them does, and the host's own again once none does. Kept by the window, next to its status bar
 * ({@link HostStatusBar}). Free of Android types so it is testable on a plain JDK. UI thread.
 *
 * <p>A window tells what it hides a moment after it changed. What the host has is read before the first app hides the
 * bar, and forgotten once the last one gives it back, as the host may hide or show its own bar meanwhile. A bar given
 * back is what it was given back as until the window tells so, {@link #LAG_MS} at most (the host may have hidden its
 * own again): a dialog that opens in the same moment has it too.
 *
 * @param <A> an app
 */
final class NavigationBars<A> {
    /** How long a window may take to tell the bar given back (ms): longer, what it tells is the host's. */
    static final long LAG_MS = 500;

    /** The window, while a call lasts: an entry holds none. */
    interface Window {
        /** Whether the bar is hidden over it now, as it tells a moment after it changed. */
        boolean hidden();

        void set(boolean hidden);

        /** The first app is about to hide the bar: what the window has until then is the host's. */
        void before();

        /** The time now (ms, a monotonic clock). */
        long now();
    }

    /** The apps that hide it. */
    private final ArrayList<WeakReference<A>> hiding = new ArrayList<>();
    /** The host's own, read before the first app hid it; null while it is not known. */
    private Boolean host;
    /** What it was given back as, until the window tells so; null: the window tells what it has. */
    private Boolean back;
    /** When it was given back ({@link #back}). */
    private long backAt;

    /** {@code app} hides the bar, or gives it back. */
    void hide(A app, boolean hide, Window window) {
        boolean hid = !hiding.isEmpty();
        hiding.removeIf(one -> one.get() == app || one.get() == null);
        if (hide) hiding.add(new WeakReference<>(app));
        if (!hiding.isEmpty()) {
            if (!hid) {
                boolean is = window.hidden();
                if (host == null) host = told(is, window.now()) ? back : is;
                back = null;
                window.before();
            }
            // Also over the windows that opened since.
            window.set(true);
        } else if (hid) {
            // A host without one keeps it hidden.
            if (Boolean.FALSE.equals(host)) {
                window.set(false);
                back = false;
                backAt = window.now();
            }
            host = null;
        }
    }

    /** A web view's page is about to hide the bars, for its full screen: what the window has is the host's. */
    void read(Window window) {
        if (!hiding.isEmpty() || host != null) return;
        boolean is = window.hidden();
        host = told(is, window.now()) ? back : is;
    }

    /** Forgets what {@link #read} read, if no app hid the bar since. */
    void forgetUnused() {
        if (hiding.isEmpty()) host = null;
    }

    /** Whether an app hides it. */
    boolean hides() {
        hiding.removeIf(one -> one.get() == null);
        return !hiding.isEmpty();
    }

    /**
     * What a dialog over the window is to do with the bar, beyond taking the host's as the window tells it (its
     * insets, with what a swipe does there): hide it as the apps do ({@code true}), or show it, given back while the
     * window still tells it hidden ({@code false}). Null: nothing, the bar is the host's.
     */
    Boolean forDialog(Window window) {
        if (hides()) return true;
        return told(window.hidden(), window.now()) ? back : null;
    }

    /**
     * The window tells that it hides the bar, or shows it, at {@code now}. Whether what it was given back as is still
     * to come: not once the window told so, nor after {@link #LAG_MS}.
     */
    boolean told(boolean hidden, long now) {
        if (back != null && (back == hidden || now - backAt >= LAG_MS)) back = null;
        return back != null;
    }

    /** Whether nothing is kept: no app hides the bar, and the window tells what it has. */
    boolean unused() {
        return !hides() && host == null && back == null;
    }
}
