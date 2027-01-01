package com.longbridge.nsh;

import android.annotation.TargetApi;
import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.Choreographer;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.inspector.WindowInspector;
import android.widget.LinearLayout;
import java.io.File;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.concurrent.atomic.AtomicReference;

/**
 * The status bar an embedded app asked for goes with the app: the host has its own back once the view is destroyed, or
 * another app that asks for none runs in it, and an app loaded again shows no other bar in between. The navigation bar
 * an app hides ({@code systemBarsHidden}) is hidden while any app hides it, and comes back as the host has it then. Runs
 * above and below API 30, where the bars are set in different ways.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/host-status-bar/run.py
 * </pre>
 */
public final class HostStatusBarRegression extends Instrumentation {
    /** The hosts' own bars, as {@link #bar} writes them. */
    private static final String SHOWN = "dark icons, shown", HIDDEN = "light icons, hidden";
    private static final String APP_HIDDEN = "light icons, hidden", APP_DARK = "dark icons, shown";
    private final StringBuilder failures = new StringBuilder();
    private HostActivity host;
    private File bundle, broken;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        try {
            for (String name : new String[] {"bundle.js", "capabilities.json"}) {
                try (InputStream in = getTargetContext().getAssets().open(name)) {
                    Files.copy(in, file(name).toPath(), StandardCopyOption.REPLACE_EXISTING);
                }
            }
            bundle = file("bundle.js");
            broken = file("broken.js");
            Files.write(broken.toPath(), "throw new Error('broken on purpose')".getBytes());

            check("destroyed", SHOWN, () -> {
                run(host.app, "hidden", APP_HIDDEN);
                onMain(host.app::destroy);
                expect(SHOWN);
            });
            check("destroyed, over a hidden bar", HIDDEN, () -> {
                run(host.app, "dark", APP_DARK);
                onMain(host.app::destroy);
                expect(HIDDEN);
            });
            check("an app without a status bar", SHOWN, () -> {
                run(host.app, "hidden", APP_HIDDEN);
                run(host.app, "none", SHOWN);
            });
            check("an app without a status bar, over a hidden bar", HIDDEN, () -> {
                run(host.app, "dark", APP_DARK);
                run(host.app, "none", HIDDEN);
                run(host.app, "dark", APP_DARK);
                onMain(host.app::destroy);
                expect(HIDDEN);
            });
            check("the same app again", SHOWN, () -> {
                run(host.app, "hidden", APP_HIDDEN);
                Set<String> seen = watch(() -> run(host.app, "hidden", APP_HIDDEN));
                require(seen.equals(Set.of(APP_HIDDEN)), "it showed " + seen);
            });
            check("the default after an app dark by itself", SHOWN, () -> {
                run(host.app, "night", "light icons, shown");
                run(host.app, "auto", APP_DARK);
            });
            check("an app that does not start", SHOWN, () -> {
                run(host.app, "hidden", APP_HIDDEN);
                onMain(() -> host.app.loadBundleFile(broken));
                expect(SHOWN);
            });
            check("a dialog of an app without a status bar", SHOWN, () -> {
                // `WindowInspector` finds the dialog's window.
                if (Build.VERSION.SDK_INT < 29) return;
                run(host.app, "hidden", APP_HIDDEN);
                onMain(() -> load(host.app, "dialog"));
                View[] dialog = new View[1];
                await(() -> {
                    List<View> windows = WindowInspector.getGlobalWindowViews();
                    dialog[0] = windows.get(windows.size() - 1);
                    return windows.size() == 2 && dialog[0].hasWindowFocus();
                }, "no dialog");
                SystemClock.sleep(800);
                onMain(() -> require(!hidden(dialog[0]), "the status bar is hidden over the dialog"));
                expect(SHOWN);
            });
            check("a host that sets its icons with a view flag", SHOWN, () -> {
                // As `windowLightStatusBar` of a theme does. The controller does not tell these, only what it was given.
                if (Build.VERSION.SDK_INT < 30) return;
                HostActivity other = startHost();
                try {
                    onMain(() -> flag(other.getWindow()));
                    host = other;
                    run(host.app, "light", "light icons, shown");
                    onMain(host.app::destroy);
                    expect(SHOWN);
                } finally {
                    runOnMainSync(other::finish);
                }
            });
            check("a host that hides the bar later", SHOWN, () -> {
                run(host.app, "light", "light icons, shown");
                onMain(() -> own(host.getWindow(), false, true));
                expect(HIDDEN);
                onMain(host.app::destroy);
                expect("dark icons, hidden");
            });
            check("two views, the last to ask goes first", SHOWN, () -> {
                run(host.app, "hidden", APP_HIDDEN);
                run(host.second, "dark", APP_DARK);
                onMain(host.second::destroy);
                expect(APP_HIDDEN);
                onMain(host.app::destroy);
                expect(SHOWN);
            });
            check("two views, the first to ask goes first", SHOWN, () -> {
                run(host.app, "hidden", APP_HIDDEN);
                run(host.second, "light", "light icons, shown");
                onMain(host.app::destroy);
                expect("light icons, shown");
                onMain(host.second::destroy);
                expect(SHOWN);
            });
            // The first command of the app hides the navigation bar before the status bar: what a swipe does is the
            // host's again once the app is gone (`check`).
            check("an app that fills the screen", SHOWN, () -> {
                run(host.app, "player", SHOWN);
                bars(host.app, "hide");
                expectNavigation(true);
                bars(host.app, "show");
                expectNavigation(false);
                onMain(host.app::destroy);
                expect(SHOWN);
            });
            check("a host that hides its navigation bar after the app gave it back", SHOWN, () -> {
                run(host.app, "player", SHOWN);
                bars(host.app, "hide");
                bars(host.app, "show");
                expectNavigation(false);
                onMain(() -> ownNavigation(host.getWindow(), true));
                expectNavigation(true);
                bars(host.app, "hide");
                bars(host.app, "show");
                expectNavigation(true);
                onMain(host.app::destroy);
                expectNavigation(true);
                onMain(() -> ownNavigation(host.getWindow(), false));
            });
            check("two views that hide the navigation bar", SHOWN, () -> {
                run(host.app, "player", SHOWN);
                run(host.second, "player", SHOWN);
                bars(host.app, "hide");
                bars(host.second, "hide");
                expectNavigation(true);
                bars(host.app, "show");
                expectNavigation(true);
                // As an appearance change has it apply its bars again.
                onMain(host.second.mounter()::applySystemBars);
                bars(host.second, "show");
                expectNavigation(false);
                onMain(host.app::destroy);
                onMain(host.second::destroy);
                expect(SHOWN);
            });
            require(failures.length() == 0, failures.toString());
            result.putString("stream", "HostStatusBarRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "HostStatusBarRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        }
        finish(status, result);
    }

    private interface Steps {
        void run() throws Exception;
    }

    /** Runs {@code steps} in a new host whose own bar is {@code own}, and goes on with the others when one fails. */
    private void check(String name, String own, Steps steps) {
        HostActivity first = null;
        try {
            first = startHost();
            host = first;
            onMain(() -> own(host.getWindow(), own.equals(SHOWN), own.equals(HIDDEN)));
            expect(own);
            int swipe = swipe();
            steps.run();
            // An app that hides the bar also sets what a swipe does.
            if (bar().equals(own)) require(swipe() == swipe, "a swipe does " + swipe() + ", not " + swipe);
        } catch (Throwable error) {
            Throwable why = error.getCause() != null ? error.getCause() : error;
            failures.append('\n').append(name).append(": ").append(why.getMessage());
        } finally {
            if (first != null) runOnMainSync(first::finish);
            waitForIdleSync();
        }
    }

    private HostActivity startHost() throws Exception {
        Intent intent = new Intent(getTargetContext(), HostActivity.class);
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_MULTIPLE_TASK);
        HostActivity started = (HostActivity) startActivitySync(intent);
        await(() -> started.app.hasWindowFocus(), "the host has no focus");
        return started;
    }

    @SuppressWarnings("deprecation")
    private static void flag(Window window) {
        window.getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR);
    }

    private File file(String name) {
        return new File(getTargetContext().getFilesDir(), name);
    }

    private void load(NshView view, String page) {
        view.setParams(Map.of("page", page));
        require(view.loadBundleFile(bundle), "the bundle loads");
    }

    /** Runs the app's {@code page} in {@code view}, until it draws and {@code bar} is what the window has. */
    private void run(NshView view, String page, String bar) throws Exception {
        View before = page(view);
        onMain(() -> load(view, page));
        await(() -> page(view) != null && page(view) != before, page + " does not draw");
        expect(bar);
    }

    private static View page(NshView view) {
        ViewGroup root = view.mounter().root;
        return root.getChildCount() == 0 ? null : root.getChildAt(root.getChildCount() - 1);
    }

    /** The bars the window had in the frames while {@code steps} ran. */
    private Set<String> watch(Steps steps) throws Exception {
        Set<String> seen = new TreeSet<>();
        Choreographer.FrameCallback[] each = new Choreographer.FrameCallback[1];
        each[0] = at -> {
            seen.add(barNow());
            Choreographer.getInstance().postFrameCallback(each[0]);
        };
        runOnMainSync(() -> Choreographer.getInstance().postFrameCallback(each[0]));
        steps.run();
        runOnMainSync(() -> Choreographer.getInstance().removeFrameCallback(each[0]));
        return seen;
    }

    /** {@code view}'s app, on its {@code player} page, hides the bars, or shows them ({@code systemBarsHidden}). */
    private void bars(NshView view, String bars) {
        onMain(() -> view.send("bars", bars));
    }

    /** Once it has settled, the window's navigation bar is {@code hidden}, or shown. */
    private void expectNavigation(boolean hidden) {
        SystemClock.sleep(600);
        boolean[] now = new boolean[1];
        runOnMainSync(() -> now[0] = navigationHidden(host.getWindow().getDecorView()));
        require(now[0] == hidden, "the navigation bar is " + (now[0] ? "hidden" : "shown"));
    }

    @SuppressWarnings("deprecation")
    private static boolean navigationHidden(View decor) {
        if (Build.VERSION.SDK_INT < 30) {
            return (decor.getWindowSystemUiVisibility() & View.SYSTEM_UI_FLAG_HIDE_NAVIGATION) != 0;
        }
        return !decor.getRootWindowInsets().isVisible(WindowInsets.Type.navigationBars());
    }

    /** The host hides its own navigation bar, or shows it. */
    @SuppressWarnings("deprecation")
    private static void ownNavigation(Window window, boolean hidden) {
        if (Build.VERSION.SDK_INT < 30) {
            View decor = window.getDecorView();
            int flag = View.SYSTEM_UI_FLAG_HIDE_NAVIGATION;
            int flags = decor.getSystemUiVisibility();
            decor.setSystemUiVisibility(hidden ? flags | flag : flags & ~flag);
            return;
        }
        WindowInsetsController bars = window.getInsetsController();
        if (hidden) bars.hide(WindowInsets.Type.navigationBars());
        else bars.show(WindowInsets.Type.navigationBars());
    }

    /** Once it has settled, the window's status bar is {@code bar}. */
    private void expect(String bar) {
        SystemClock.sleep(600);
        String now = bar();
        require(now.equals(bar), "the bar has " + now + ", not " + bar);
    }

    private String bar() {
        AtomicReference<String> now = new AtomicReference<>();
        runOnMainSync(() -> now.set(barNow()));
        return now.get();
    }

    private String barNow() {
        View decor = host.getWindow().getDecorView();
        return (darkIcons(decor) ? "dark" : "light") + " icons, " + (hidden(decor) ? "hidden" : "shown");
    }

    private int swipe() {
        int[] now = new int[1];
        if (Build.VERSION.SDK_INT >= 30) runOnMainSync(() -> now[0] = behavior(host.getWindow()));
        return now[0];
    }

    @TargetApi(30)
    private static int behavior(Window window) {
        return window.getInsetsController().getSystemBarsBehavior();
    }

    @SuppressWarnings("deprecation")
    private static boolean darkIcons(View decor) {
        if (Build.VERSION.SDK_INT < 30) return (decor.getSystemUiVisibility() & View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR) != 0;
        return (decor.getWindowInsetsController().getSystemBarsAppearance()
                & WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS) != 0;
    }

    @SuppressWarnings("deprecation")
    private static boolean hidden(View window) {
        if (Build.VERSION.SDK_INT < 30) return (window.getSystemUiVisibility() & View.SYSTEM_UI_FLAG_FULLSCREEN) != 0;
        return !window.getRootWindowInsets().isVisible(WindowInsets.Type.statusBars());
    }

    /** What a host does by itself. */
    @SuppressWarnings("deprecation")
    private static void own(Window window, boolean darkIcons, boolean hidden) {
        if (Build.VERSION.SDK_INT < 30) {
            window.getDecorView().setSystemUiVisibility((darkIcons ? View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR : 0)
                    | (hidden ? View.SYSTEM_UI_FLAG_FULLSCREEN : 0));
            return;
        }
        WindowInsetsController bars = window.getInsetsController();
        int light = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS;
        bars.setSystemBarsAppearance(darkIcons ? light : 0, light);
        if (hidden) bars.hide(WindowInsets.Type.statusBars());
    }

    private interface Done {
        boolean now();
    }

    private void await(Done done, String otherwise) throws Exception {
        long end = SystemClock.uptimeMillis() + 15_000;
        boolean[] now = {false};
        while (true) {
            onMain(() -> now[0] = done.now());
            if (now[0]) return;
            require(SystemClock.uptimeMillis() < end, otherwise);
            SystemClock.sleep(30);
        }
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    private static void require(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    /** A host with two views, one above the other. */
    public static final class HostActivity extends Activity {
        NshView app, second;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            LinearLayout views = new LinearLayout(this);
            views.setOrientation(LinearLayout.VERTICAL);
            app = new NshView(this);
            second = new NshView(this);
            for (NshView view : new NshView[] {app, second}) {
                views.addView(view, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
            }
            setContentView(views);
        }

        @Override protected void onDestroy() {
            app.destroy();
            second.destroy();
            super.onDestroy();
        }
    }
}
