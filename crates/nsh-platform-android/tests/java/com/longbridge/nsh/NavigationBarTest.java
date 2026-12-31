package com.longbridge.nsh;

/**
 * The navigation bar comes back when the apps show it again, as the host had it ({@link NavigationBar},
 * {@link NavigationBars}). Plain JDK, no Android APIs:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/NavigationBar.java \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/NavigationBars.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/NavigationBarTest.java
 * java -cp target/java-tests com.longbridge.nsh.NavigationBarTest
 * </pre>
 */
public final class NavigationBarTest {
    /** What a hidden bar does on a swipe: the host's, and what hiding it sets ({@code SystemUi.navigationBar}). */
    private static final int HOST_SWIPE = 1, TRANSIENT_SWIPE = 2;

    /**
     * An activity's window, with the apps in it ({@code HostStatusBar}). It tells what it hides a moment after it
     * changed, where it {@link #lags}.
     */
    private static final class Activity implements NavigationBars.Window {
        final NavigationBars<App> bars = new NavigationBars<>();
        /** What it hides, and what it tells. */
        boolean hidden, told;
        boolean lags;
        /** The time (ms). */
        long clock;
        int swipe = HOST_SWIPE;
        /** What a swipe did when the first app was about to hide the bar. */
        int swipeBefore;
        int sets;

        @Override
        public boolean hidden() {
            return told;
        }

        @Override
        public void set(boolean hidden) {
            sets++;
            this.hidden = hidden;
            if (hidden) swipe = TRANSIENT_SWIPE;
            if (!lags) told = hidden;
        }

        @Override
        public void before() {
            swipeBefore = swipe;
        }

        @Override
        public long now() {
            return clock;
        }

        /** The host hides its own bar, or shows it. */
        void host(boolean hidden) {
            this.hidden = told = hidden;
        }

        /** The moment passed. */
        void settle() {
            told = hidden;
            bars.told(told, clock);
        }
    }

    /** An app in the activity, with a dialog of its own while one is open. */
    private static final class App implements NavigationBar.Windows {
        final Activity activity;
        final NavigationBar bar = new NavigationBar(this);
        /** Whether its dialog hides the bar; null: none is open. */
        Boolean dialog;
        /** What a swipe does over its dialog. */
        int dialogSwipe;
        private boolean shownBefore;

        App(Activity activity) {
            this.activity = activity;
        }

        /** As {@code Mounter}'s windows. */
        @Override
        public void hide(boolean hidden) {
            activity.bars.hide(this, hidden, activity);
            if (dialog == null) return;
            Boolean bar = activity.bars.forDialog(activity);
            if (bar == null) {
                // {@code ModalHost.matchNavigationBar}.
                dialog = activity.told;
                if (activity.told) dialogSwipe = activity.swipe;
            } else {
                dialogBar(bar);
            }
        }

        /** As {@code ModalHost.present} takes the bar from the activity's window, then {@code Mounter}. */
        void open() {
            dialog = activity.told;
            dialogSwipe = activity.told ? activity.swipe : 0;
            Boolean bar = activity.bars.forDialog(activity);
            if (bar != null) dialogBar(bar);
        }

        /** {@code ModalHost.navigationBar}. */
        private void dialogBar(boolean hidden) {
            dialog = hidden;
            if (hidden) dialogSwipe = TRANSIENT_SWIPE;
        }

        /** As {@code WebBox.enterFullScreen} and {@code SystemUi.hideBars}. */
        void pageTakesTheScreen() {
            activity.bars.read(activity);
            bar.hold(true);
            shownBefore = !activity.told;
            activity.host(true);
        }

        /** As {@code WebBox.endFullScreen} and {@code SystemUi.restoreBars}, which shows only what it hid. */
        void pageGivesItBack() {
            if (shownBefore) activity.host(false);
            bar.hold(false);
            activity.bars.forgetUnused();
        }

        void check(String what, boolean hidden) {
            NavigationBarTest.check(what, activity.hidden == hidden && (dialog == null || dialog == hidden));
        }
    }

    public static void main(String[] args) {
        Activity activity = new Activity();
        App app = new App(activity);
        app.bar.apply();
        check("an app that asks for nothing changes nothing", activity.sets == 0);
        app.bar.hide(false);
        check("nor one that shows what is shown", activity.sets == 0);
        app.open();
        app.bar.hide(true);
        app.check("the app hides it", true);
        app.dialog = false;
        app.bar.apply();
        app.check("also in a window that came since", true);
        app.bar.hide(false);
        app.check("and shows it again", false);
        app.dialog = null;

        // Shown again while a page has the screen: the page found it hidden, and leaves it so.
        app.bar.hide(true);
        app.pageTakesTheScreen();
        app.bar.hide(false);
        check("the page's screen keeps it hidden", activity.hidden);
        app.pageGivesItBack();
        app.check("shown during a page's full screen, it is back after it", false);

        // Hidden while a page has the screen: the page shows it as it leaves.
        app.pageTakesTheScreen();
        app.bar.hide(true);
        app.pageGivesItBack();
        app.check("hidden during a page's full screen, it is hidden after it", true);

        // Nothing asked meanwhile.
        app.pageTakesTheScreen();
        app.pageGivesItBack();
        app.check("a page's full screen leaves a hidden one hidden", true);
        app.pageTakesTheScreen();
        app.bar.hide(false);
        app.bar.hide(true);
        app.pageGivesItBack();
        app.check("the last the app asked for counts", true);
        app.bar.hide(false);
        app.check("and it is back in the end", false);
        app.pageTakesTheScreen();
        app.pageGivesItBack();
        app.check("a page's full screen leaves a shown one shown", false);
        activity.settle();
        check("nothing is kept once the apps gave it back", activity.bars.unused());

        // Embedded in an activity that has none itself.
        Activity immersive = new Activity();
        immersive.host(true);
        App inside = new App(immersive);
        inside.bar.hide(true);
        inside.bar.hide(false);
        inside.check("an activity without one stays without it", true);

        hostChangesItsOwn();
        twoApps();
        swipeBeforeAnyChange();
        dialogInTheSameMoment();
        dialogKeepsTheHostsSwipe();
        hostHidesItRightAfter();
        System.out.println("NavigationBarTest: ok");
    }

    /** The host hides its own bar after an app gave it back: the app shows that one no more. */
    private static void hostChangesItsOwn() {
        Activity activity = new Activity();
        App app = new App(activity);
        app.bar.hide(true);
        app.bar.hide(false);
        app.check("the app gives it back", false);
        activity.settle();
        activity.host(true);
        app.bar.hide(true);
        app.bar.hide(false);
        app.check("the host's own hidden bar stays hidden", true);
        activity.settle();
        activity.host(false);
        app.bar.hide(true);
        app.bar.hide(false);
        app.check("and its shown one shown", false);
    }

    /** Two apps in one activity: the bar is hidden while one of them hides it. */
    private static void twoApps() {
        Activity activity = new Activity();
        App a = new App(activity), b = new App(activity);
        a.bar.hide(true);
        b.bar.hide(true);
        a.bar.hide(false);
        b.check("one app shows it, the other still hides it", true);
        a.open();
        a.check("a dialog of the one that shows it has it hidden too", true);
        // As an appearance change has the app apply its bars again.
        b.bar.apply();
        b.bar.hide(false);
        b.check("the last app shows it", false);
        activity.settle();
        check("nothing is kept", activity.bars.unused());
    }

    /** What a swipe does is the host's when the first app is about to hide the bar, for the host to have it back. */
    private static void swipeBeforeAnyChange() {
        Activity activity = new Activity();
        App app = new App(activity);
        app.bar.hide(true);
        check("hiding it set what a swipe does", activity.swipe == TRANSIENT_SWIPE);
        check("the host's was read before", activity.swipeBefore == HOST_SWIPE);
    }

    /**
     * The app shows the bar and opens a dialog in one handler, as a player does at the end of a video: the window
     * still tells it hidden, and the dialog shows it all the same. A bar the host hides is hidden under a dialog.
     */
    private static void dialogInTheSameMoment() {
        Activity activity = new Activity();
        activity.lags = true;
        App app = new App(activity);
        app.bar.hide(true);
        activity.settle();
        app.bar.hide(false);
        check("the window still tells it hidden", activity.told);
        app.open();
        app.check("the dialog shows it", false);
        activity.settle();
        app.dialog = null;
        app.open();
        app.check("and so once the window tells it", false);
        app.dialog = null;
        activity.host(true);
        app.open();
        app.check("a bar the host hid itself is hidden under a dialog", true);
    }

    /** A bar the host hides itself is hidden under a dialog with what a swipe does in the host, apps or not. */
    private static void dialogKeepsTheHostsSwipe() {
        Activity activity = new Activity();
        activity.host(true);
        App app = new App(activity);
        app.open();
        app.check("the host's hidden bar is hidden under a dialog", true);
        check("with what a swipe does in the host", app.dialogSwipe == HOST_SWIPE);
        app.bar.apply();
        check("an app that asks for nothing leaves it so", app.dialogSwipe == HOST_SWIPE);
    }

    /**
     * The host hides its bar right after the app gave it back, before its window told it shown: what the window tells
     * is the host's once it took longer than a window does.
     */
    private static void hostHidesItRightAfter() {
        Activity activity = new Activity();
        activity.lags = true;
        App app = new App(activity);
        app.bar.hide(true);
        activity.settle();
        app.bar.hide(false);
        activity.host(true);
        activity.clock += NavigationBars.LAG_MS;
        app.open();
        app.check("a dialog has the host's hidden bar", true);
        app.dialog = null;
        app.bar.hide(true);
        app.bar.hide(false);
        app.check("the host's hidden bar stays hidden", true);
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
