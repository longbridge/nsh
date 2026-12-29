package com.longbridge.nsh;

/**
 * The navigation bar comes back when the app shows it again ({@link NavigationBar}). Plain JDK, no Android APIs:
 *
 * <pre>
 * javac -d target/java-tests \
 *   crates/nsh-platform-android/java/com/longbridge/nsh/NavigationBar.java \
 *   crates/nsh-platform-android/tests/java/com/longbridge/nsh/NavigationBarTest.java
 * java -cp target/java-tests com.longbridge.nsh.NavigationBarTest
 * </pre>
 */
public final class NavigationBarTest {
    /** An activity's window with a dialog's over it, and a web view whose page can take the screen. */
    private static final class Screen implements NavigationBar.Windows {
        final NavigationBar bar = new NavigationBar(this);
        boolean activity;
        boolean dialog;
        int sets;
        private boolean shownBefore;

        @Override
        public boolean hidden() {
            return activity;
        }

        @Override
        public void set(boolean hidden) {
            sets++;
            activity = dialog = hidden;
        }

        /** As {@code WebBox.enterFullScreen} and {@code SystemUi.hideBars}. */
        void pageTakesTheScreen() {
            bar.hold(true);
            shownBefore = !activity;
            activity = true;
        }

        /** As {@code WebBox.endFullScreen} and {@code SystemUi.restoreBars}, which shows only what it hid. */
        void pageGivesItBack() {
            if (shownBefore) activity = false;
            bar.hold(false);
        }

        void check(String what, boolean hidden) {
            NavigationBarTest.check(what, activity == hidden && dialog == hidden);
        }
    }

    public static void main(String[] args) {
        Screen screen = new Screen();
        screen.bar.apply();
        check("an app that asks for nothing changes nothing", screen.sets == 0);
        screen.bar.hide(false);
        check("nor one that shows what is shown", screen.sets == 0);
        screen.bar.hide(true);
        screen.check("the app hides it", true);
        screen.dialog = false;
        screen.bar.apply();
        screen.check("also in a window that came since", true);
        screen.bar.hide(false);
        screen.check("and shows it again", false);

        // Shown again while a page has the screen: the page found it hidden, and leaves it so.
        screen.bar.hide(true);
        screen.pageTakesTheScreen();
        screen.bar.hide(false);
        check("the page's screen keeps it hidden", screen.activity);
        screen.pageGivesItBack();
        screen.check("shown during a page's full screen, it is back after it", false);

        // Hidden while a page has the screen: the page shows it as it leaves.
        screen.pageTakesTheScreen();
        screen.bar.hide(true);
        screen.pageGivesItBack();
        screen.check("hidden during a page's full screen, it is hidden after it", true);

        // Nothing asked meanwhile.
        screen.pageTakesTheScreen();
        screen.pageGivesItBack();
        screen.check("a page's full screen leaves a hidden one hidden", true);
        screen.pageTakesTheScreen();
        screen.bar.hide(false);
        screen.bar.hide(true);
        screen.pageGivesItBack();
        screen.check("the last the app asked for counts", true);
        screen.bar.hide(false);
        screen.check("and it is back in the end", false);
        screen.pageTakesTheScreen();
        screen.pageGivesItBack();
        screen.check("a page's full screen leaves a shown one shown", false);

        // Embedded in an activity that has none itself.
        Screen immersive = new Screen();
        immersive.activity = immersive.dialog = true;
        immersive.bar.hide(true);
        immersive.bar.hide(false);
        immersive.check("an activity without one stays without it", true);
        System.out.println("NavigationBarTest: ok");
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
