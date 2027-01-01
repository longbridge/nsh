package com.longbridge.nsh;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.Intent;

/**
 * The task of an app on its own: one activity runs the app there, whatever starts it.
 *
 * <p>The launch mode {@code singleTask} would see to that, but with it the system closes what is above the activity
 * whenever something starts it, also the app's icon: a sign-in page or a file picker was gone when the user came back.
 * So the activity is {@code singleTop}, and the system makes a second one where it does not reach the first. That one
 * hands on what it was opened with ({@link #leavesToFirst}).
 */
final class AppTask {
    private static final int GRANTS = Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION;

    private AppTask() {}

    /**
     * Whether {@code activity} is not the one that runs the app, and left it to that. The system starts such a one
     * <ul>
     * <li>in the app's task, when something is above the first and the intent is not the one the task started with: a
     * link's, an SDK's, or the icon's in a task that one of those started;
     * <li>in the task of another app that opens a link, a file or a share without asking for a new one;
     * <li>up to Android 11, in a task for a document, which the share sheet asks for. The system brings neither the
     * icon nor an SDK's page to such a task.
     * </ul>
     */
    @SuppressWarnings("deprecation")
    static boolean leavesToFirst(Activity activity) {
        Intent intent = activity.getIntent();
        int flags = intent.getFlags();
        boolean handsOn = true;
        if ((flags & Intent.FLAG_ACTIVITY_NEW_DOCUMENT) == 0) {
            boolean root = activity.isTaskRoot();
            if (root && (flags & Intent.FLAG_ACTIVITY_NEW_TASK) != 0) return false;
            // Only the app's own tasks.
            for (ActivityManager.AppTask task : activity.getSystemService(ActivityManager.class).getAppTasks()) {
                ActivityManager.RecentTaskInfo info = task.getTaskInfo();
                if (info.id != activity.getTaskId()) continue;
                // Another activity of the app's own opened it.
                if (root || !activity.getComponentName().equals(info.baseActivity)) return false;
                // The icon brings nothing: what is above the first shows again.
                handsOn = intent.getData() != null || intent.getExtras() != null || intent.getClipData() != null;
            }
        }
        // Before the start: the system gives an intent to the activity in front, if that is the one it is for.
        activity.finish();
        if (handsOn) {
            activity.startActivity(new Intent(intent).setFlags((flags & GRANTS) | Intent.FLAG_ACTIVITY_NEW_TASK
                    | Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP));
        }
        return true;
    }
}
