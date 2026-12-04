package com.longbridge.nsh;

import android.app.AlarmManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.Build;
import android.util.Log;

import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;

/**
 * The notifications {@code Notifications.schedule} scheduled, kept in the app's preferences and armed with the
 * system's {@link AlarmManager} so they show while the app does not run ({@link ScheduleReceiver} shows them).
 *
 * <p>A schedule is a one-shot alarm at its time; one that repeats arms its next time as it shows. The alarms do not
 * survive a reboot, so the receiver arms every schedule again on {@code BOOT_COMPLETED}, and again when the app sets
 * one.
 *
 * <p>Android 12 and later keep exact alarms behind a permission the user gives in the system's settings
 * ({@code SCHEDULE_EXACT_ALARM}, which {@code nsh package} declares): without it an alarm is inexact, and the answer
 * to the app says so ({@code Notifications.pending} reports it as {@code exact: false}).
 */
final class NotificationSchedules {
    private static final String TAG = "nsh";
    private static final String PREFERENCES = "com.longbridge.nsh.schedules";
    /** The key of a schedule's JSON, by the app's id. */
    private static final String KEY = "schedule:";

    private NotificationSchedules() {}

    /** A notification to show at a time, as the app scheduled it. */
    static final class Entry {
        String id;
        String title;
        String body;
        boolean silent;
        /** The Android raw resource name of its sound, "" for the default. */
        String sound;
        /** When it shows next, in epoch milliseconds. */
        long at;
        /** 0 every hour, 1 every day, 2 every week, -1 once (the app's `repeat`). */
        int repeat;
        /** Whether its time was asked to be exact. */
        boolean exact;

        Entry(String id, String title, String body, boolean silent, String sound, long at, int repeat,
                boolean exact) {
            this.id = id;
            this.title = title;
            this.body = body;
            this.silent = silent;
            this.sound = sound;
            this.at = at;
            this.repeat = repeat;
            this.exact = exact;
        }

        long period() {
            return ScheduleMath.period(repeat);
        }
    }

    /**
     * Schedules {@code entry}, replacing the one with its id, and answers whether its time is kept exactly: false when
     * it was not asked exactly, and when Android does not let the app keep exact alarms.
     */
    static boolean schedule(Context context, Entry entry) {
        // An embedding app that did not declare `ScheduleReceiver` cannot
        // show a schedule by itself: the core keeps it with its own timer.
        if (!declared(context)) return false;
        boolean exact = entry.exact && canScheduleExact(context);
        entry.exact = exact;
        save(context, entry);
        arm(context, entry, exact);
        return exact;
    }

    /** Stops scheduling the notification called {@code id}; one showing already stays. */
    static void cancel(Context context, String id) {
        alarms(context).cancel(alarm(context, id));
        preferences(context).edit().remove(KEY + id).apply();
    }

    /** Stops every schedule: `Notifications.closeAll` removes what waits to show too. */
    static void cancelAll(Context context) {
        for (Entry entry : all(context)) {
            alarms(context).cancel(alarm(context, entry.id));
        }
        preferences(context).edit().clear().apply();
    }

    static Entry load(Context context, String id) {
        String json = preferences(context).getString(KEY + id, null);
        if (json == null) return null;
        try {
            JSONObject object = new JSONObject(json);
            return new Entry(object.getString("id"), object.getString("title"), object.optString("body", ""),
                    object.optBoolean("silent", false), object.optString("sound", ""), object.getLong("at"),
                    object.optInt("repeat", -1), object.optBoolean("exact", false));
        } catch (JSONException e) {
            Log.w(TAG, "cannot read the schedule " + id + ": " + e.getMessage());
            return null;
        }
    }

    /** The schedules kept, in no particular order. */
    static List<Entry> all(Context context) {
        List<Entry> entries = new ArrayList<>();
        for (Map.Entry<String, ?> kept : preferences(context).getAll().entrySet()) {
            if (!kept.getKey().startsWith(KEY) || !(kept.getValue() instanceof String)) continue;
            Entry entry = load(context, kept.getKey().substring(KEY.length()));
            if (entry != null) entries.add(entry);
        }
        return entries;
    }

    /**
     * Shows the notification called {@code id} and, for one that repeats, arms its next time; UI thread (the receiver
     * runs on it). Called by {@link ScheduleReceiver}.
     */
    static void fire(Context context, String id) {
        Entry entry = load(context, id);
        if (entry == null) return;
        Notifications.show(context, entry.id, entry.title, entry.body, entry.silent, entry.sound);
        long period = entry.period();
        if (period > 0) {
            entry.at = ScheduleMath.nextAt(entry.at, period, System.currentTimeMillis());
            save(context, entry);
            arm(context, entry, entry.exact);
        } else {
            preferences(context).edit().remove(KEY + id).apply();
        }
    }

    /** Arms every schedule again: the alarms did not live through the reboot. Called by {@link ScheduleReceiver}. */
    static void rearmAll(Context context) {
        for (Entry entry : all(context)) {
            long now = System.currentTimeMillis();
            long period = entry.period();
            if (entry.at <= now) {
                if (period == 0) {
                    // Its time passed while the device was off: it shows at once, once.
                    arm(context, entry, entry.exact);
                    continue;
                }
                entry.at = ScheduleMath.nextAt(entry.at, period, now);
                save(context, entry);
            }
            arm(context, entry, entry.exact);
        }
    }

    private static void arm(Context context, Entry entry, boolean exact) {
        AlarmManager manager = alarms(context);
        PendingIntent intent = alarm(context, entry.id);
        manager.cancel(intent);
        try {
            if (exact) {
                manager.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, entry.at, intent);
            } else {
                manager.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, entry.at, intent);
            }
        } catch (SecurityException e) {
            // The exact-alarm permission went while the app ran: an inexact alarm still shows it.
            Log.w(TAG, "no exact alarm for the notification " + entry.id + ", using an inexact one", e);
            manager.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, entry.at, intent);
        }
    }

    private static PendingIntent alarm(Context context, String id) {
        Intent intent = new Intent(context, ScheduleReceiver.class)
                .setAction(ScheduleReceiver.ACTION_SHOW)
                .putExtra(ScheduleReceiver.EXTRA, id);
        return PendingIntent.getBroadcast(context, id.hashCode(), intent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    /** Whether the app's manifest declares {@link ScheduleReceiver}. */
    private static boolean declared(Context context) {
        try {
            android.content.Intent intent = new Intent(context, ScheduleReceiver.class).setAction(ScheduleReceiver.ACTION_SHOW);
            return !context.getPackageManager().queryBroadcastReceivers(intent, 0).isEmpty();
        } catch (RuntimeException e) {
            return false;
        }
    }

    private static boolean canScheduleExact(Context context) {
        if (Build.VERSION.SDK_INT < 31) return true;
        return alarms(context).canScheduleExactAlarms();
    }

    private static AlarmManager alarms(Context context) {
        return (AlarmManager) context.getSystemService(Context.ALARM_SERVICE);
    }

    private static void save(Context context, Entry entry) {
        JSONObject object = new JSONObject();
        try {
            object.put("id", entry.id);
            object.put("title", entry.title);
            object.put("body", entry.body);
            object.put("silent", entry.silent);
            object.put("sound", entry.sound);
            object.put("at", entry.at);
            object.put("repeat", entry.repeat);
            object.put("exact", entry.exact);
        } catch (JSONException e) {
            Log.w(TAG, "cannot write the schedule " + entry.id + ": " + e.getMessage());
            return;
        }
        preferences(context).edit().putString(KEY + entry.id, object.toString()).apply();
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }
}
