package com.longbridge.nsh;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/**
 * Delivers scheduled local notifications armed by {@link Notifications} when their alarm fires, even after the app
 * process was suspended or terminated, and re-arms pending alarms after package replacement (or device reboot when the
 * app declares {@code android.permission.RECEIVE_BOOT_COMPLETED}).
 */
public final class ScheduledNotificationReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        if (context == null || intent == null) return;
        Context app = context.getApplicationContext();
        if (app == null) app = context;
        String action = intent.getAction();
        if (Notifications.ACTION_SCHEDULED.equals(action)) {
            String id = intent.getStringExtra(Notifications.EXTRA_SCHEDULED_ID);
            String token = intent.getStringExtra(Notifications.EXTRA_SCHEDULED_TOKEN);
            if (id != null && !id.isEmpty()) {
                Notifications.fireScheduled(app, id, token);
            }
        } else if (Intent.ACTION_BOOT_COMPLETED.equals(action)
                || Intent.ACTION_MY_PACKAGE_REPLACED.equals(action)) {
            Notifications.rescheduleAll(app);
        }
    }
}
