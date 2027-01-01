package com.longbridge.nsh;

import android.app.Activity;
import android.app.Application;
import android.content.Intent;
import android.os.Bundle;
import android.util.Log;
import android.view.View;
import android.view.ViewGroup;
import java.lang.reflect.Field;
import java.util.List;

/**
 * The application of {@code tests/recents}: logs how many notification presses and links this process reported, and
 * how many apps it ran, each time an activity shows. No app loads, so the presses wait where its first listener would
 * take them, and the links are counted as the view sends them.
 */
public final class RecentsProbe extends Application implements Application.ActivityLifecycleCallbacks {
    /** Whether the activity made last was restored: the system kept it while its process was gone. */
    private boolean restored;
    /** The links the views of this process sent. */
    private int links;
    /** The views this process made, each of which runs the app. */
    private int apps;

    /** Another app's page that opens above the app's activity, such as a sign-in. */
    public static final class Page extends Activity {}

    /** Opens the app with the link it gets, as Recents does an app that a link started and that finished. */
    public static final class Again extends Activity {
        @Override protected void onCreate(Bundle state) {
            super.onCreate(state);
            startActivity(OpenActivity.handing(this, getIntent()).addFlags(Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY));
            finish();
        }
    }

    @Override public void onCreate() {
        super.onCreate();
        // The mark `run.py` puts in the presses it sends, in place of the random one NSH's first notification makes.
        getSharedPreferences("com.longbridge.nsh.notifications", MODE_PRIVATE).edit()
                .putString("mark", "recents").commit();
        registerActivityLifecycleCallbacks(this);
    }

    @Override public void onActivityResumed(Activity activity) {
        int presses;
        try {
            Field field = Notifications.class.getDeclaredField("presses");
            field.setAccessible(true);
            presses = ((List<?>) field.get(null)).size();
        } catch (ReflectiveOperationException e) {
            throw new AssertionError(e);
        }
        Log.i("nsh-recents", activity.getClass().getSimpleName() + " presses=" + presses
                + " links=" + links + " apps=" + apps + " restored=" + restored);
    }

    @Override public void onActivityCreated(Activity activity, Bundle state) {
        restored = state != null;
        // The activity makes its view, shows it and hands it the intent, all in `onCreate`: counts from when it shows.
        ViewGroup content = activity.findViewById(android.R.id.content);
        content.setOnHierarchyChangeListener(new ViewGroup.OnHierarchyChangeListener() {
            @Override public void onChildViewAdded(View parent, View child) {
                apps++;
                String link = "event 1 " + Native.URL_SCHEME;
                ((NshView) child).mounter().sends = what -> {
                    if (what.equals(link)) links++;
                };
            }

            @Override public void onChildViewRemoved(View parent, View child) {}
        });
    }

    @Override public void onActivityStarted(Activity activity) {}
    @Override public void onActivityPaused(Activity activity) {}
    @Override public void onActivityStopped(Activity activity) {}
    @Override public void onActivitySaveInstanceState(Activity activity, Bundle state) {}
    @Override public void onActivityDestroyed(Activity activity) {}
}
