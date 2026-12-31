package com.longbridge.nsh;

/**
 * Whether the app hides the navigation bar (its page or dialog shown sets {@code systemBarsHidden}). The windows have it as all the apps in the
 * activity and its host want it ({@link NavigationBars}). Free of Android types so it is testable on a plain JDK.
 *
 * <p>What the app wants and what the windows show part while a web view's page has the screen, which hides the bars
 * itself: what the app asks for meanwhile is done as the page gives the screen back, be it to hide the bar or to show
 * one that was hidden before. UI thread.
 */
final class NavigationBar {
    /** The app's windows: the activity's and those of the dialogs over it. */
    interface Windows {
        /** Hides the bar over them for the app, or gives it back. */
        void hide(boolean hidden);
    }

    private final Windows windows;
    /** The app hides it. */
    private boolean wanted;
    /** The windows hide it for the app. */
    private boolean applied;
    /** A page has the screen. */
    private boolean held;

    NavigationBar(Windows windows) {
        this.windows = windows;
    }

    /** The app hides the bar, or has it back as it was. */
    void hide(boolean hide) {
        wanted = hide;
        apply();
    }

    /** A page takes the screen, before it hides the bars, or gave it back. */
    void hold(boolean hold) {
        held = hold;
        apply();
    }

    /** Brings the windows to what the app wants, also those that opened or changed since. */
    void apply() {
        if (held) return;
        if (wanted) {
            applied = true;
            windows.hide(true);
        } else if (applied) {
            applied = false;
            windows.hide(false);
        }
    }
}
