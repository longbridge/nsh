package com.longbridge.nsh;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/**
 * Shows a notification {@code Notifications.schedule} scheduled when its time comes, and arms every schedule again
 * after a reboot ({@link NotificationSchedules}). It is NSH's own, declared by {@code nsh package} for an app granted
 * {@code notifications}: an app needs no Java of its own for scheduled notifications.
 *
 * <p>Not exported: only the system's alarms and the boot broadcast reach it.
 */
public final class ScheduleReceiver extends BroadcastReceiver {
    /** The action of the alarm that shows a schedule. */
    static final String ACTION_SHOW = "com.longbridge.nsh.SCHEDULE";
    /** The extra of the app's id of the schedule. */
    static final String EXTRA = "com.longbridge.nsh.SCHEDULE_ID";

    /** Made by the system. */
    public ScheduleReceiver() {}

    @Override
    public void onReceive(Context context, Intent intent) {
        if (intent == null) return;
        if (Intent.ACTION_BOOT_COMPLETED.equals(intent.getAction())
                || Intent.ACTION_MY_PACKAGE_REPLACED.equals(intent.getAction())
                || "android.intent.action.QUICKBOOT_POWERON".equals(intent.getAction())) {
            NotificationSchedules.rearmAll(context);
            return;
        }
        String id = intent.getStringExtra(EXTRA);
        if (id != null) NotificationSchedules.fire(context, id);
    }
}
