package com.longbridge.nsh;

import android.Manifest;
import android.app.Activity;
import android.app.AlarmManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.media.AudioAttributes;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.service.notification.StatusBarNotification;
import android.util.Log;

import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.WeakHashMap;

/**
 * {@code Notifications} of {@code nsh}: the system's notifications. They show in one channel; a press opens the app's
 * launcher activity with the notification's id in an extra, which {@link #handleIntent} reports, so
 * {@link NshView#handleNotificationIntent} must get the activity's intents (the packaged and development activities do).
 *
 * <p>Android has no badge count to set: launchers mark an app that has notifications showing. The app's count goes with
 * the notifications shown after it ({@code Notification.Builder.setNumber}), which launchers that show numbers read.
 *
 * <p>Android 13 asks for {@code POST_NOTIFICATIONS}, which {@code nsh package} declares for apps granted
 * {@code notifications}. An embedding app that does not declare it gets {@code denied}, without a prompt.
 */
final class Notifications {
    private static final String TAG = "nsh";
    private static final String CHANNEL = "com.longbridge.nsh.notifications";
    private static final String EXTRA = "com.longbridge.nsh.NOTIFICATION";
    static final String ACTION_SCHEDULED = "com.longbridge.nsh.SCHEDULED_NOTIFICATION";
    static final String EXTRA_SCHEDULED_ID = "com.longbridge.nsh.SCHEDULED_ID";
    static final String EXTRA_SCHEDULED_TOKEN = "com.longbridge.nsh.SCHEDULED_TOKEN";
    private static final String PREFERENCES = "com.longbridge.nsh.notifications";
    private static final String ASKED = "asked";
    private static final String PREF_SCHEDULED = "scheduled";
    private static final Object SCHEDULE_LOCK = new Object();
    /** In-memory mirror of {@link #PREF_SCHEDULED} under {@link #SCHEDULE_LOCK} so UI-thread writes avoid blocking disk I/O. */
    private static List<ScheduledNotifications.Entry> cachedScheduled;
    /** The id of every notification, the app's id being its tag. */
    private static final int NOTIFICATION_ID = 1;
    /** The group of silent notifications, which has no summary to alert. */
    private static final String SILENT_GROUP = "com.longbridge.nsh.silent";

    /** The mounter that listens to presses, once the app does. UI thread. */
    private static Mounter listener;
    /** Presses before the app listens. UI thread. */
    private static final List<String> presses = new ArrayList<>();
    /** The count {@code setBadge} set. UI thread. */
    private static int badge;
    /** The permission requests waiting for the prompt showing: their mounters and ids. UI thread. */
    private static final List<Object[]> waiting = new ArrayList<>();
    /** The intents {@link #foreign} looked at, by identity, for as long as their activities keep them. UI thread. */
    private static final Set<Intent> foreignHandled = Collections.newSetFromMap(new WeakHashMap<>());

    private Notifications() {}

    /** A command, as {@code encode.rs} wrote it. UI thread. */
    static void command(Mounter mounter, ByteBuffer b, Object[] objects) {
        Context context = mounter.context;
        switch (b.getInt()) {
            case 0: {
                int request = b.getInt();
                boolean ask = b.getInt() != 0;
                if (ask && permission(context).equals("default")) {
                    Activity activity = SystemUi.activity(context);
                    if (activity != null) {
                        ask(activity, mounter, request);
                        return;
                    }
                }
                answerPermission(mounter, request);
                return;
            }
            case 1: {
                int request = b.getInt();
                String id = (String) objects[b.getInt()];
                String title = (String) objects[b.getInt()];
                String body = (String) objects[b.getInt()];
                boolean silent = b.getInt() != 0;
                String sound = (String) objects[b.getInt()];
                long at = b.getLong();
                boolean shown;
                if (at >= 0 && at > System.currentTimeMillis()) {
                    shown = schedule(context, id, title, body, silent, sound, at);
                } else {
                    cancelScheduled(context, id);
                    shown = show(context, id, title, body, silent, sound);
                }
                mounter.eventMap(1, Native.NOTIFICATION, new String[] {"id", "shown"}, new Object[] {(double) request, shown});
                return;
            }
            case 2: {
                String id = (String) objects[b.getInt()];
                cancelScheduled(context, id);
                manager(context).cancel(id, NOTIFICATION_ID);
                return;
            }
            case 3: {
                listener = mounter;
                List<String> waiting = new ArrayList<>(presses);
                presses.clear();
                for (String id : waiting) pressed(id);
                return;
            }
            case 4: {
                badge = b.getInt();
                return;
            }
            case 5: {
                // NSH's own, those an earlier run left included; an embedding app's notifications stay.
                cancelAllScheduled(context);
                NotificationManager manager = manager(context);
                for (StatusBarNotification n : manager.getActiveNotifications()) {
                    String channelId = n.getNotification().getChannelId();
                    if (n.getId() == NOTIFICATION_ID && n.getTag() != null && channelId != null
                            && (CHANNEL.equals(channelId) || channelId.startsWith(CHANNEL + ".sound."))) {
                        manager.cancel(n.getTag(), NOTIFICATION_ID);
                    }
                }
                return;
            }
            case 6: {
                int request = b.getInt();
                mounter.eventMap(1, Native.NOTIFICATION, new String[] {"id", "pending"},
                        new Object[] {(double) request, pendingJson(context)});
                return;
            }
            default:
        }
    }

    /** The mounter went: nothing is reported to it any more. UI thread. */
    static void forget(Mounter mounter) {
        if (listener == mounter) listener = null;
    }

    /**
     * Reports the press an activity's {@code intent} carries, if any: one of NSH's notifications to the app, one that
     * other code showed (an intent {@link ForeignIntents#isPress} takes for one) to the handler Rust code set
     * ({@code notifications.rs}). UI thread.
     */
    static void handleIntent(Intent intent) {
        if (intent == null) return;
        String id = intent.getStringExtra(EXTRA);
        if (id == null) {
            foreign(intent);
            return;
        }
        // Once: an activity recreated with the same intent has not been pressed again.
        intent.removeExtra(EXTRA);
        pressed(id);
    }

    /**
     * Hands {@code intent} to the handler of the notifications NSH did not show if it may be a press of one, once:
     * an activity recreated with the same intent object has not been pressed again. Its extras stay as they are for
     * the app's other code, such as the SDK that showed the notification. UI thread.
     */
    private static void foreign(Intent intent) {
        if (!foreignHandled.add(intent)) return;
        Bundle extras;
        Set<String> keys;
        try {
            extras = intent.getExtras();
            keys = extras == null ? null : extras.keySet();
        } catch (RuntimeException e) {
            // A value of a class this process cannot load fails the whole bundle on older Android versions.
            Log.w(TAG, "cannot read the extras of the activity's intent", e);
            return;
        }
        if (!ForeignIntents.isPress(intent.getAction(), intent.getFlags(), keys)) return;
        String action = intent.getAction();
        String data = intent.getDataString();
        nativeForeignPressed(ForeignIntents.json(plain(extras)), action == null ? "" : action, data == null ? "" : data);
    }

    /**
     * {@code extras} as plain Java values for {@link ForeignIntents#json}, without NSH's own: bundles as maps,
     * parcelable arrays and lists as lists. A value that cannot be read is {@code null}.
     */
    @SuppressWarnings("deprecation")
    private static Map<String, Object> plain(Bundle extras) {
        Map<String, Object> map = new LinkedHashMap<>();
        for (String key : extras.keySet()) {
            if (key == null || ForeignIntents.own(key)) continue;
            Object value;
            try {
                value = extras.get(key);
            } catch (RuntimeException e) {
                Log.w(TAG, "cannot read the extra " + key + " of the activity's intent", e);
                value = null;
            }
            map.put(key, plainValue(value));
        }
        return map;
    }

    private static Object plainValue(Object value) {
        if (value instanceof Bundle) return plain((Bundle) value);
        if (value instanceof Object[]) {
            List<Object> list = new ArrayList<>();
            for (Object item : (Object[]) value) list.add(plainValue(item));
            return list;
        }
        if (value instanceof List) {
            List<Object> list = new ArrayList<>();
            for (Object item : (List<?>) value) list.add(plainValue(item));
            return list;
        }
        return value;
    }

    /** The extras ({@code extras}, JSON), action and data URI ({@code ""} for none) of a press. UI thread. */
    private static native void nativeForeignPressed(String extras, String action, String data);

    private static void pressed(String id) {
        if (listener == null) {
            presses.add(id);
            return;
        }
        listener.eventMap(1, Native.NOTIFICATION, new String[] {"pressed"}, new Object[] {id});
    }

    private static void answerPermission(Mounter mounter, int request) {
        mounter.eventMap(1, Native.NOTIFICATION, new String[] {"id", "permission"},
                new Object[] {(double) request, permission(mounter.context)});
    }

    private static NotificationManager manager(Context context) {
        return (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
    }

    /** {@code NotificationPermission}'s name: `default` until the user was asked on Android 13. */
    private static String permission(Context context) {
        if (Build.VERSION.SDK_INT >= 33
                && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            boolean asked = preferences(context).getBoolean(ASKED, false);
            return asked || !Permissions.declared(context, Manifest.permission.POST_NOTIFICATIONS) ? "denied" : "default";
        }
        return manager(context).areNotificationsEnabled() ? "granted" : "denied";
    }

    private static SharedPreferences preferences(Context context) {
        return context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    @SuppressWarnings("deprecation")
    private static boolean show(Context context, String id, String title, String body, boolean silent, String sound) {
        if (!permission(context).equals("granted")) return false;
        NotificationManager manager = manager(context);
        // The app's sound, a raw resource `nsh package` added; none found plays the default.
        Uri soundUri = null;
        if (!silent && !sound.isEmpty()) {
            int res = context.getResources().getIdentifier(sound, "raw", context.getPackageName());
            if (res != 0) {
                soundUri = Uri.parse("android.resource://" + context.getPackageName() + "/" + res);
            } else {
                Log.w(TAG, "no raw resource for the notification sound " + sound);
            }
        }
        Notification.Builder builder;
        if (Build.VERSION.SDK_INT >= 26) {
            // A channel's sound is fixed once made, so each sound has its own channel.
            String channelId = soundUri == null ? CHANNEL : CHANNEL + ".sound." + sound;
            if (manager.getNotificationChannel(channelId) == null) {
                String name = soundUri == null ? "Notifications" : "Notifications (" + sound + ")";
                NotificationChannel channel = new NotificationChannel(channelId, name, NotificationManager.IMPORTANCE_HIGH);
                channel.setShowBadge(true);
                if (soundUri != null) {
                    channel.setSound(soundUri, new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_NOTIFICATION)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                            .build());
                }
                manager.createNotificationChannel(channel);
            }
            builder = new Notification.Builder(context, channelId);
        } else {
            builder = new Notification.Builder(context);
            builder.setPriority(Notification.PRIORITY_HIGH);
            if (soundUri != null) {
                builder.setDefaults(Notification.DEFAULT_LIGHTS | Notification.DEFAULT_VIBRATE);
                builder.setSound(soundUri);
            } else {
                builder.setDefaults(silent ? Notification.DEFAULT_LIGHTS : Notification.DEFAULT_ALL);
            }
        }
        if (silent && Build.VERSION.SDK_INT >= 26) {
            // The channel's sound and vibration are for every notification in it. A child of a group that alerts
            // only for its summary makes neither, as NotificationCompat's setSilent does it.
            builder.setGroup(SILENT_GROUP).setGroupAlertBehavior(Notification.GROUP_ALERT_SUMMARY);
        }
        int icon = context.getApplicationInfo().icon;
        builder.setSmallIcon(icon != 0 ? icon : android.R.drawable.ic_dialog_info)
                .setContentTitle(title)
                .setAutoCancel(true)
                .setShowWhen(true);
        if (!body.isEmpty()) builder.setContentText(body);
        if (badge > 0) builder.setNumber(badge);
        Intent launch = context.getPackageManager().getLaunchIntentForPackage(context.getPackageName());
        if (launch != null) {
            launch.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP);
            // Unique action per id avoids PendingIntent collisions on hash-colliding ids (e.g. "Aa" vs "BB")
            // without setting a custom data URI that URL-scheme handling would inspect.
            launch.setAction(ScheduledNotifications.pressAction(id));
            launch.putExtra(EXTRA, id);
            builder.setContentIntent(PendingIntent.getActivity(context, 0, launch,
                    PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
        }
        try {
            manager.notify(id, NOTIFICATION_ID, builder.build());
            return true;
        } catch (RuntimeException e) {
            Log.w(TAG, "cannot show a notification", e);
            return false;
        }
    }

    /**
     * Checks that {@link ScheduledNotificationReceiver} is declared and enabled in the host app's manifest.
     * Standalone apps packaged with {@code nsh package} declare it automatically when {@code notifications} is
     * granted; embedded/AAR hosts must opt in via their own {@code AndroidManifest.xml}.
     */
    private static boolean hasScheduledReceiver(Context context) {
        try {
            PackageManager pm = context.getPackageManager();
            if (pm == null) return false;
            ComponentName component = new ComponentName(context, ScheduledNotificationReceiver.class);
            int state = pm.getComponentEnabledSetting(component);
            if (state == PackageManager.COMPONENT_ENABLED_STATE_DISABLED
                    || state == PackageManager.COMPONENT_ENABLED_STATE_DISABLED_USER) {
                return false;
            }
            ActivityInfo info = pm.getReceiverInfo(component, 0);
            return info != null && (info.enabled || state == PackageManager.COMPONENT_ENABLED_STATE_ENABLED);
        } catch (PackageManager.NameNotFoundException | RuntimeException e) {
            return false;
        }
    }

    /**
     * Schedules a local notification via {@link AlarmManager}. Uses inexact {@code setAndAllowWhileIdle} by default
     * on Android 12+ so apps do not require Google Play restricted exact-alarm permissions; upgrades to exact
     * delivery only when {@code canScheduleExactAlarms()} already holds (or on Android 11 and earlier), with a
     * {@link SecurityException} fallback.
     */
    private static boolean schedule(
            Context context, String id, String title, String body, boolean silent, String sound, long at) {
        if (!permission(context).equals("granted")) return false;
        Context app = context.getApplicationContext();
        if (app == null) app = context;
        if (!hasScheduledReceiver(app)) {
            Log.w(TAG, "ScheduledNotificationReceiver is not declared in AndroidManifest.xml; "
                    + "declare it to enable scheduled notifications in embedded/AAR apps");
            return false;
        }
        AlarmManager alarmManager = (AlarmManager) app.getSystemService(Context.ALARM_SERVICE);
        if (alarmManager == null) return false;
        String token = UUID.randomUUID().toString();
        ScheduledNotifications.Entry entry =
                new ScheduledNotifications.Entry(id, title, body, silent, sound, at, token);
        List<ScheduledNotifications.Entry> previous;
        ScheduledNotifications.Entry replaced;
        synchronized (SCHEDULE_LOCK) {
            previous = readScheduledLocked(app);
            replaced = ScheduledNotifications.find(previous, id);
            writeScheduledAsyncLocked(app, ScheduledNotifications.upsert(previous, entry));
        }
        try {
            if (replaced != null) {
                cancelAlarmPendingIntent(app, alarmManager, replaced.id, replaced.token);
            }
            armAlarm(app, alarmManager, id, token, at);
            return true;
        } catch (RuntimeException e) {
            Log.w(TAG, "cannot schedule a notification", e);
            synchronized (SCHEDULE_LOCK) {
                writeScheduledAsyncLocked(app, previous);
            }
            return false;
        }
    }

    private static void armAlarm(Context context, AlarmManager alarmManager, String id, String token, long at) {
        PendingIntent pi = alarmPendingIntent(context, id, token, true);
        if (pi == null) throw new IllegalStateException("cannot create alarm PendingIntent");
        boolean exact = Build.VERSION.SDK_INT < 31 || alarmManager.canScheduleExactAlarms();
        try {
            if (exact) {
                if (Build.VERSION.SDK_INT >= 23) {
                    alarmManager.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi);
                } else {
                    alarmManager.setExact(AlarmManager.RTC_WAKEUP, at, pi);
                }
            } else {
                alarmManager.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi);
            }
        } catch (SecurityException e) {
            // Exact alarm permission revoked or undeclared: degrade safely to inexact wakeup.
            if (Build.VERSION.SDK_INT >= 23) {
                alarmManager.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pi);
            } else {
                alarmManager.set(AlarmManager.RTC_WAKEUP, at, pi);
            }
        }
    }

    private static PendingIntent alarmPendingIntent(Context context, String id, String token, boolean create) {
        Intent intent = new Intent(context, ScheduledNotificationReceiver.class);
        intent.setAction(ACTION_SCHEDULED);
        // Unique data URI per (id, token) prevents collisions and lets pending() verify the exact active generation.
        String safeToken = token == null ? "" : token;
        String uri = safeToken.isEmpty()
                ? "nsh-notification://scheduled/" + Uri.encode(id)
                : "nsh-notification://scheduled/" + Uri.encode(id) + "?t=" + Uri.encode(safeToken);
        intent.setData(Uri.parse(uri));
        intent.putExtra(EXTRA_SCHEDULED_ID, id);
        intent.putExtra(EXTRA_SCHEDULED_TOKEN, safeToken);
        int flags = create ? PendingIntent.FLAG_UPDATE_CURRENT : PendingIntent.FLAG_NO_CREATE;
        flags |= PendingIntent.FLAG_IMMUTABLE;
        return PendingIntent.getBroadcast(context, 0, intent, flags);
    }

    private static void cancelAlarmPendingIntent(Context context, AlarmManager alarmManager, String id, String token) {
        PendingIntent existing = alarmPendingIntent(context, id, token, false);
        if (existing != null) {
            if (alarmManager != null) alarmManager.cancel(existing);
            existing.cancel();
        }
    }

    private static void cancelScheduled(Context context, String id) {
        Context app = context.getApplicationContext();
        if (app == null) app = context;
        ScheduledNotifications.Entry removed;
        synchronized (SCHEDULE_LOCK) {
            List<ScheduledNotifications.Entry> entries = readScheduledLocked(app);
            removed = ScheduledNotifications.find(entries, id);
            if (removed != null) {
                writeScheduledAsyncLocked(app, ScheduledNotifications.remove(entries, id));
            }
        }
        AlarmManager alarmManager = (AlarmManager) app.getSystemService(Context.ALARM_SERVICE);
        if (removed != null) {
            cancelAlarmPendingIntent(app, alarmManager, removed.id, removed.token);
        }
        if (removed == null || !removed.token.isEmpty()) {
            // Also clear any legacy tokenless alarm for this id.
            cancelAlarmPendingIntent(app, alarmManager, id, "");
        }
    }

    private static void cancelAllScheduled(Context context) {
        Context app = context.getApplicationContext();
        if (app == null) app = context;
        List<ScheduledNotifications.Entry> entries;
        synchronized (SCHEDULE_LOCK) {
            entries = readScheduledLocked(app);
            if (!entries.isEmpty()) {
                writeScheduledAsyncLocked(app, Collections.emptyList());
            }
        }
        AlarmManager alarmManager = (AlarmManager) app.getSystemService(Context.ALARM_SERVICE);
        for (ScheduledNotifications.Entry entry : entries) {
            cancelAlarmPendingIntent(app, alarmManager, entry.id, entry.token);
        }
    }

    private static String pendingJson(Context context) {
        Context app = context.getApplicationContext();
        if (app == null) app = context;
        List<ScheduledNotifications.Entry> live = new ArrayList<>();
        synchronized (SCHEDULE_LOCK) {
            List<ScheduledNotifications.Entry> stored = readScheduledLocked(app);
            for (ScheduledNotifications.Entry entry : stored) {
                if (alarmPendingIntent(app, entry.id, entry.token, false) != null) {
                    live.add(entry);
                }
            }
            if (live.size() != stored.size()) {
                writeScheduledAsyncLocked(app, live);
            }
        }
        return ScheduledNotifications.formatPending(live);
    }

    /** Called by {@link ScheduledNotificationReceiver} when a scheduled alarm fires. */
    static void fireScheduled(Context context, String id, String token) {
        ScheduledNotifications.Entry entry;
        synchronized (SCHEDULE_LOCK) {
            List<ScheduledNotifications.Entry> stored = readScheduledLocked(context);
            entry = ScheduledNotifications.find(stored, id);
            if (!ScheduledNotifications.tokenMatches(entry, token)) return;
            writeScheduledSyncLocked(context, ScheduledNotifications.remove(stored, id));
        }
        show(context, entry.id, entry.title, entry.body, entry.silent, entry.sound);
    }

    /** Called by {@link ScheduledNotificationReceiver} after package replacement or reboot. */
    static void rescheduleAll(Context context) {
        AlarmManager alarmManager = (AlarmManager) context.getSystemService(Context.ALARM_SERVICE);
        if (alarmManager == null) return;
        ScheduledNotifications.Partition split;
        synchronized (SCHEDULE_LOCK) {
            List<ScheduledNotifications.Entry> stored = readScheduledLocked(context);
            if (stored.isEmpty()) return;
            split = ScheduledNotifications.partition(stored, System.currentTimeMillis());
            if (!split.due.isEmpty()) {
                writeScheduledSyncLocked(context, split.future);
            }
        }
        // Deliver overdue alarms rather than dropping reminders delayed across an update or reboot.
        for (ScheduledNotifications.Entry entry : split.due) {
            show(context, entry.id, entry.title, entry.body, entry.silent, entry.sound);
        }
        for (ScheduledNotifications.Entry entry : split.future) {
            try {
                armAlarm(context, alarmManager, entry.id, entry.token, entry.at);
            } catch (RuntimeException e) {
                Log.w(TAG, "cannot re-arm scheduled notification " + entry.id, e);
            }
        }
    }

    private static List<ScheduledNotifications.Entry> readScheduledLocked(Context context) {
        if (cachedScheduled == null) {
            cachedScheduled = ScheduledNotifications.parseStore(preferences(context).getString(PREF_SCHEDULED, "[]"));
        }
        return new ArrayList<>(cachedScheduled);
    }

    private static void writeScheduledAsyncLocked(Context context, List<ScheduledNotifications.Entry> entries) {
        cachedScheduled = new ArrayList<>(entries);
        preferences(context).edit().putString(PREF_SCHEDULED, ScheduledNotifications.formatStore(entries)).apply();
    }

    private static void writeScheduledSyncLocked(Context context, List<ScheduledNotifications.Entry> entries) {
        cachedScheduled = new ArrayList<>(entries);
        boolean ok = preferences(context).edit()
                .putString(PREF_SCHEDULED, ScheduledNotifications.formatStore(entries))
                .commit();
        if (!ok) {
            Log.w(TAG, "cannot commit scheduled notifications state");
        }
    }

    /**
     * Shows the system's prompt for request {@code request}, or joins the prompt already showing: each request waiting
     * gets the one answer. UI thread.
     */
    private static void ask(Activity activity, Mounter mounter, int request) {
        waiting.add(new Object[] {mounter, request});
        if (waiting.size() > 1) return;
        boolean asked = Permissions.ask(activity, new String[] {Manifest.permission.POST_NOTIFICATIONS}, results -> {
            // Empty: the prompt was cancelled, so the user can still be asked.
            if (results != null && results.length > 0) preferences(activity).edit().putBoolean(ASKED, true).apply();
            answerWaiting();
        });
        // In the background: answered with the state as it is, the user still to be asked.
        if (!asked) answerWaiting();
    }

    /** Answers every request waiting for the prompt with the permission's state now. UI thread. */
    private static void answerWaiting() {
        List<Object[]> answered = new ArrayList<>(waiting);
        waiting.clear();
        for (Object[] w : answered) answerPermission((Mounter) w[0], (Integer) w[1]);
    }
}
