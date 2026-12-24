package com.longbridge.nsh;

import android.app.Activity;
import android.app.Application;
import android.os.Bundle;
import android.util.Log;
import java.lang.reflect.Field;
import java.util.List;

/**
 * The application of {@code tests/notification-recents}: logs how many notification presses this process reported
 * each time an activity shows. No app loads, so the presses wait where its first listener would take them.
 */
public final class NotificationRecentsProbe extends Application implements Application.ActivityLifecycleCallbacks {
    /** Whether the activity made last was restored: the system kept it while its process was gone. */
    private boolean restored;

    @Override public void onCreate() {
        super.onCreate();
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
                + " restored=" + restored);
    }

    @Override public void onActivityCreated(Activity activity, Bundle state) {
        restored = state != null;
    }

    @Override public void onActivityStarted(Activity activity) {}
    @Override public void onActivityPaused(Activity activity) {}
    @Override public void onActivityStopped(Activity activity) {}
    @Override public void onActivitySaveInstanceState(Activity activity, Bundle state) {}
    @Override public void onActivityDestroyed(Activity activity) {}
}
