package com.longbridge.nsh;

/**
 * Whether the app hides the navigation bar ({@code SystemBars.hide}), and what that did to the windows it is over. Free
 * of Android types so it is testable on a plain JDK.
 *
 * <p>What the app wants and what the windows show part while a web view's page has the screen, which hides the bars
 * itself: what the app asks for meanwhile is done as the page gives the screen back, be it to hide the bar or to show
 * one that was hidden before. UI thread.
 */
final class NavigationBar {
    /** The app's windows: the activity's and those of the dialogs over it. */
    interface Windows {
        /** Whether the navigation bar is hidden over the activity's window now. */
        boolean hidden();

        void set(boolean hidden);
    }

    private final Windows windows;
    /** The app hides it. */
    private boolean wanted;
    /** This hid it in the windows, and is to show it again. */
    private boolean applied;
    /** The activity's own, before this hid it ({@link #read}); null: not known yet. */
    private Boolean host;
    /** A page has the screen. */
    private boolean held;

    NavigationBar(Windows windows) {
        this.windows = windows;
    }

    /** Whether the windows hide it for the app; a window that opens has it as they do. */
    boolean hidden() {
        return applied;
    }

    /** The app hides the bar, or has it back as it was. */
    void hide(boolean hide) {
        wanted = hide;
        apply();
    }

    /** A page takes the screen, before it hides the bars, or gave it back. */
    void hold(boolean hold) {
        if (hold) read();
        held = hold;
        apply();
    }

    /** Brings the windows to what the app wants, also those that opened or changed since. */
    void apply() {
        if (held) return;
        if (wanted) {
            read();
            applied = true;
            windows.set(true);
        } else if (applied) {
            applied = false;
            // An activity without one keeps it hidden.
            if (!host) windows.set(false);
        }
    }

    /** Once: the windows tell what they hide a moment after it changed. */
    private void read() {
        if (host == null) host = windows.hidden();
    }
}
