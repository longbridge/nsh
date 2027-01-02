package com.longbridge.nsh;

import android.app.Activity;
import android.app.ActivityManager;
import android.app.Application;
import android.content.ClipData;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.os.Parcel;
import android.os.Parcelable;
import android.util.Log;
import android.view.View;
import android.view.ViewGroup;
import java.io.File;
import java.io.IOException;
import java.lang.reflect.Field;
import java.util.List;

/**
 * The application of {@code tests/recents}: logs how many notification presses, links and shared texts this process
 * reported, and how many apps it ran, each time an activity shows. No app loads, so the presses wait where its first
 * listener would take them, and the others are counted as the view sends them.
 */
public final class RecentsProbe extends Application implements Application.ActivityLifecycleCallbacks {
    /** Whether the activity made last was restored: the system kept it while its process was gone. */
    private boolean restored;
    /** The links the views of this process sent, a shared file's too. */
    private int links;
    /** The shared texts they sent. */
    private int shares;
    /** The views this process made, each of which runs the app. */
    private int apps;
    /** The activity made last that runs the app. */
    private Activity app;

    /** Another app's page that opens above the app's activity, such as a sign-in. */
    public static final class Page extends Activity {}

    /** Opens {@link Page} from the app's activity, as the app does: in its task. */
    public static final class Above extends Activity {
        @Override protected void onCreate(Bundle state) {
            super.onCreate(state);
            Activity app = ((RecentsProbe) getApplication()).app;
            app.startActivity(new Intent(app, Page.class));
            finish();
        }
    }

    /** Finishes the app's activity and opens its task again, as the user does from Recents. */
    public static final class Again extends Activity {
        @Override protected void onCreate(Bundle state) {
            super.onCreate(state);
            Activity app = ((RecentsProbe) getApplication()).app;
            for (ActivityManager.AppTask task : getSystemService(ActivityManager.class).getAppTasks()) {
                if (task.getTaskInfo().id != app.getTaskId()) continue;
                app.finish();
                task.moveToFront();
            }
            finish();
        }
    }

    /** Makes the app's activity again, as the system does for a configuration change it does not take. */
    public static final class Anew extends Activity {
        @Override protected void onCreate(Bundle state) {
            super.onCreate(state);
            ((RecentsProbe) getApplication()).app.recreate();
            finish();
        }
    }

    /** Another app's activity ({@code SenderManifest.xml}), which passes on what it gets, with the flags it is told. */
    public static final class Sender extends Activity {
        @Override protected void onCreate(Bundle state) {
            super.onCreate(state);
            Intent intent = new Intent(getIntent())
                    .setClassName("com.longbridge.nsh.recentschecks", getIntent().getStringExtra("opens"))
                    .setFlags(getIntent().getIntExtra("flags", 0));
            if ("image/png".equals(intent.getType())) {
                File picture = new File(getCacheDir(), "picture.png");
                try {
                    picture.createNewFile();
                } catch (IOException e) {
                    throw new AssertionError(e);
                }
                // Only the activity it opens may read it.
                Uri uri = FilesProvider.uriFor(this, picture);
                if (intent.hasExtra("clip")) {
                    // No extras either: the clip is all it brings.
                    intent.replaceExtras((Bundle) null).setClipData(ClipData.newRawUri(null, uri));
                } else {
                    intent.putExtra(Intent.EXTRA_STREAM, uri);
                }
                intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            }
            if (intent.hasExtra("strange")) intent.putExtra(Intent.EXTRA_STREAM, new Strange());
            startActivity(intent);
            if (intent.hasExtra("twice")) startActivity(new Intent(intent).setData(Uri.parse("recents://two")));
            // Before the activity it opens runs.
            if (intent.hasExtra("revokes")) {
                revokeUriPermission(intent.getParcelableExtra(Intent.EXTRA_STREAM),
                        Intent.FLAG_GRANT_READ_URI_PERMISSION);
            }
            if (intent.hasExtra("finishes")) finish();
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
        if (activity instanceof OpenActivity || activity instanceof Above) return; // They show nothing.
        int presses;
        try {
            Field field = Notifications.class.getDeclaredField("presses");
            field.setAccessible(true);
            presses = ((List<?>) field.get(null)).size();
        } catch (ReflectiveOperationException e) {
            throw new AssertionError(e);
        }
        Log.i("nsh-recents", activity.getClass().getSimpleName() + " presses=" + presses
                + " links=" + links + " shares=" + shares + " apps=" + apps + " restored=" + restored);
    }

    @Override public void onActivityCreated(Activity activity, Bundle state) {
        restored = state != null;
        // The activity makes its view, shows it and hands it the intent, all in `onCreate`: counts from when it shows.
        ViewGroup content = activity.findViewById(android.R.id.content);
        content.setOnHierarchyChangeListener(new ViewGroup.OnHierarchyChangeListener() {
            @Override public void onChildViewAdded(View parent, View child) {
                apps++;
                app = activity;
                ((NshView) child).mounter().sends = what -> {
                    if (what.equals("event 1 " + Native.SHARE_TEXT)) shares++;
                    if (!what.equals("event 1 " + Native.URL_SCHEME)) return;
                    links++;
                    // A file's comes once the file is read.
                    Log.i("nsh-recents", "link");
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

/** A class the app does not have: {@code run.py} packages it with the sender alone. */
final class Strange implements Parcelable {
    public static final Creator<Strange> CREATOR = new Creator<Strange>() {
        @Override public Strange createFromParcel(Parcel parcel) { return new Strange(); }
        @Override public Strange[] newArray(int size) { return new Strange[size]; }
    };

    @Override public int describeContents() { return 0; }
    @Override public void writeToParcel(Parcel parcel, int flags) {}
}
