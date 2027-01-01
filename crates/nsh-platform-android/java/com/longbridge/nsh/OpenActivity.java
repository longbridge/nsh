package com.longbridge.nsh;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.os.Bundle;

/**
 * Takes the links, shares and files other apps open the app with ({@code nsh package} writes the filters for them) and
 * hands each on to the app's activity, in the app's own task.
 *
 * <p>That activity does not take them itself. An app that opens one in its own task would get a second activity there,
 * running the app once more. Only the launch mode {@code singleTask} prevents that, and with it the system closes what
 * is above the activity whenever something starts it, also the app's icon: a sign-in page or a file picker was gone
 * when the user came back.
 */
public final class OpenActivity extends Activity {
    /** The extra of {@link #handing}'s intent with the one it hands on. */
    private static final String OPENED = "com.longbridge.nsh.OPENED";

    /** Created by the system from the manifest. */
    public OpenActivity() {}

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        startActivity(handing(this, getIntent()));
        finish();
    }

    /**
     * What hands {@code intent} to the app's activity, above which all closes. It is the intent of the app's icon with
     * {@code intent} in its extras: the system knows a task by the intent that started it, and only brings the task to
     * the front, as the user left it, for the same one.
     */
    static Intent handing(Context context, Intent intent) {
        Intent to = context.getPackageManager().getLaunchIntentForPackage(context.getPackageName())
                // The icon's names no package, which made it another intent until Android 11.
                .setPackage(null)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .putExtra(OPENED, intent);
        if ((intent.getFlags() & Intent.FLAG_GRANT_READ_URI_PERMISSION) != 0) {
            // The sender lets only the activity it opened read its files. A clip hands that on, and has a share's
            // files already.
            to.setClipData(ShareReceiver.isShare(intent) ? intent.getClipData()
                    : ClipData.newRawUri(null, intent.getData()));
            to.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        }
        return to;
    }

    /** What the app's activity was opened with: the intent {@code intent} hands on, else itself. */
    @SuppressWarnings("deprecation")
    static Intent opened(Intent intent) {
        // Recents opens a finished app again with the intent its task started with, which was handled then.
        if (intent == null || (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) return intent;
        try {
            Intent opened = Build.VERSION.SDK_INT >= 34
                    ? intent.getParcelableExtra(OPENED, Intent.class)
                    : (Intent) intent.getParcelableExtra(OPENED);
            return opened == null ? intent : opened;
        } catch (RuntimeException | StackOverflowError | OutOfMemoryError e) {
            // Any app can start the app's activity, with extras that cannot be read (Notifications.stringExtra).
            return intent;
        }
    }

    /**
     * Whether {@code activity} is a second one of the app's in its task, and left the app to the first. The system
     * starts one when something is above the first and the intent is not the one the task started with: an SDK makes
     * its own, and until Android 11 the installer's Open and the icon differ.
     */
    @SuppressWarnings("deprecation")
    static boolean leavesToFirst(Activity activity) {
        if (activity.isTaskRoot()) return false;
        for (ActivityManager.AppTask task : activity.getSystemService(ActivityManager.class).getAppTasks()) {
            ActivityManager.RecentTaskInfo info = task.getTaskInfo();
            if (info.id != activity.getTaskId()) continue;
            if (!activity.getComponentName().equals(info.baseActivity)) return false;
            activity.finish();
            Intent intent = activity.getIntent();
            // The icon's brings nothing: what is above the first activity shows again.
            if (intent.getData() != null || intent.getExtras() != null) {
                activity.startActivity(handing(activity, intent));
            }
            return true;
        }
        return false;
    }
}
