package com.longbridge.nsh;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.ClipData;
import android.content.Intent;
import android.os.Build;

/**
 * The task of an app on its own: one activity runs the app there, whatever opens it.
 *
 * <p>The launch mode {@code singleTask} would see to that, but with it the system closes what is above the activity
 * whenever something starts it, also the app's icon: a sign-in page or a file picker was gone when the user came back.
 * So the activity is {@code singleTop}, and {@link OpenActivity} takes links, shares and files for it. Where the system
 * makes a second one all the same, that one leaves the app to the first ({@link #leavesToFirst}).
 */
final class AppTask {
    /** The extra of {@link #handOn}'s intent with what the app is opened with. */
    private static final String OPENED = "com.longbridge.nsh.OPENED";

    private AppTask() {}

    /**
     * Opens the app in its task with {@code intent}, which closes what is above it. {@code icon} is the intent of its
     * icon, and {@code intent} goes in its extras: the system knows a task by the intent that started it, and only
     * brings the task to the front, as the user left it, for the same one.
     */
    static void handOn(Activity from, Intent icon, Intent intent) {
        icon.setFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        try {
            Intent to = new Intent(icon).putExtra(OPENED, intent);
            if ((intent.getFlags() & Intent.FLAG_GRANT_READ_URI_PERMISSION) != 0) {
                // The sender lets only the activity it opened read its files. A clip hands that on, and has a share's
                // files already.
                to.setClipData(ShareReceiver.isShare(intent) ? intent.getClipData()
                        : ClipData.newRawUri(null, intent.getData()));
                to.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            }
            from.startActivity(to);
        } catch (RuntimeException | StackOverflowError | OutOfMemoryError e) {
            // Extras that cannot be handed on, or a file whose access the sender took back: the app could not read them
            // either (ShareReceiver), so it only shows.
            from.startActivity(icon);
        }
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
     * Whether {@code activity} is not the one that runs the app, and left it to that. The system starts such a one
     * <ul>
     * <li>in the app's task, when something is above the first and the intent is not the icon's: an SDK's, or a link's
     * that names the activity;
     * <li>in the task of another app that names the activity without asking for a new task;
     * <li>in a task of its own, if it is asked for one for a document or for many. The system brings neither the icon
     * nor an SDK's page to it.
     * </ul>
     */
    @SuppressWarnings("deprecation")
    static boolean leavesToFirst(Activity activity) {
        Intent intent = activity.getIntent();
        int flags = intent.getFlags();
        boolean handsOn = true;
        if ((flags & (Intent.FLAG_ACTIVITY_NEW_DOCUMENT | Intent.FLAG_ACTIVITY_MULTIPLE_TASK)) == 0) {
            boolean root = activity.isTaskRoot();
            if (root && (flags & Intent.FLAG_ACTIVITY_NEW_TASK) != 0) return false;
            boolean own = false;
            // Only the app's own tasks.
            for (ActivityManager.AppTask task : activity.getSystemService(ActivityManager.class).getAppTasks()) {
                ActivityManager.RecentTaskInfo info = task.getTaskInfo();
                if (info.id != activity.getTaskId()) continue;
                own = true;
                // Another activity of the app's own opened it.
                if (root || !activity.getComponentName().equals(info.baseActivity)) return false;
                // The icon's brings nothing: what is above the first shows again.
                handsOn = intent.getData() != null || intent.getExtras() != null || intent.getClipData() != null;
            }
            // Up to Android 10 another app's task may take the app's affinity: a start that asks for a new task comes
            // here again, so the app runs here.
            if (!own && (flags & Intent.FLAG_ACTIVITY_NEW_TASK) != 0) return false;
        }
        // Before the start: the system gives an intent to the activity in front, if that is the one it is for.
        // `finish` reads the extras, which may be of a class the app does not have.
        activity.setIntent(new Intent());
        activity.finish();
        if (handsOn) handOn(activity, Intent.makeMainActivity(activity.getComponentName()), intent);
        return true;
    }
}
