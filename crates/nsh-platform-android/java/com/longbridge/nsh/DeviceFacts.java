package com.longbridge.nsh;

import android.app.Activity;
import android.content.Context;
import android.content.res.Configuration;
import android.graphics.Point;
import android.os.Build;
import android.os.Looper;
import android.util.Log;
import android.view.WindowManager;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.List;

/**
 * What the device is, for `foldState()`, `orientation()`, `foldable()` and `platform.deviceClass`.
 *
 * <p>The fold comes from the window manager's folding feature, through Window Extensions, the interface the system
 * ships (the shared library {@code androidx.window.extensions}, which the manifest names with
 * {@code android:required="false"}) and Jetpack's {@code androidx.window} wraps. It is read by reflection: NSH's
 * runtime depends on no AndroidX, and a device without the library (or an app whose manifest lacks the
 * {@code uses-library} line) reports no fold, as a phone does. A folding feature exists only while the window crosses
 * the fold, so a closed outer display and a window beside the fold read {@link #NONE}.
 *
 * <p>One per view, listening while the view is attached.
 */
final class DeviceFacts {
    /** {@code foldState()} as {@code Native.environment} takes it. */
    static final int NONE = 0, FOLDED = 1, HALF_OPEN = 2, OPEN = 3;

    private static final String TAG = "NshDeviceFacts";
    private static final String EXTENSIONS = "androidx.window.extensions.";
    /** {@code FoldingFeature.STATE_FLAT} and {@code STATE_HALF_OPENED}. */
    private static final int STATE_FLAT = 1, STATE_HALF_OPENED = 2;
    /** {@code PackageManager.FEATURE_SENSOR_HINGE_ANGLE} (API 30), a constant string a device below answers with no. */
    private static final String HINGE_ANGLE = "android.hardware.sensor.hinge_angle";

    /** A folding feature was reported once: the device folds (kept for the process). */
    private static volatile boolean foldSeen;

    private final NshView view;
    /** The fold now ({@link #NONE}...). */
    int fold = NONE;
    private Object component;
    private Object consumer;

    DeviceFacts(NshView view) {
        this.view = view;
    }

    /** Starts listening to {@code activity}'s window layout; a no-op without Window Extensions. */
    void attach(Activity activity) {
        if (consumer != null || activity == null) return;
        try {
            Class<?> extensions = Class.forName(EXTENSIONS + "WindowExtensions");
            Class<?> provider = Class.forName(EXTENSIONS + "WindowExtensionsProvider");
            Object all = provider.getMethod("getWindowExtensions").invoke(null);
            Object layout = extensions.getMethod("getWindowLayoutComponent").invoke(all);
            if (layout == null) return;
            Class<?> type = Class.forName(EXTENSIONS + "layout.WindowLayoutComponent");
            Method add = listenerMethod(type);
            if (add == null) {
                Log.w(TAG, "WindowLayoutComponent has no addWindowLayoutInfoListener(Activity, Consumer)");
                return;
            }
            Class<?> consumerType = add.getParameterTypes()[1];
            Object proxy = Proxy.newProxyInstance(NshView.class.getClassLoader(), new Class<?>[] {consumerType},
                    new InvocationHandler() {
                        @Override
                        public Object invoke(Object self, Method method, Object[] args) {
                            if (method.getName().equals("accept") && args != null && args.length == 1) {
                                changed(args[0]);
                            } else if (method.getName().equals("hashCode")) {
                                return System.identityHashCode(self);
                            } else if (method.getName().equals("equals")) {
                                return self == args[0];
                            }
                            return null;
                        }
                    });
            add.invoke(layout, activity, proxy);
            component = layout;
            consumer = proxy;
        } catch (ClassNotFoundException | NoSuchMethodException e) {
            // The device has no Window Extensions: nothing reports a fold.
        } catch (ReflectiveOperationException | RuntimeException | LinkageError e) {
            Log.w(TAG, "Window Extensions failed: " + e);
        }
    }

    /** Stops listening. */
    void detach() {
        Object layout = component, listener = consumer;
        component = null;
        consumer = null;
        if (layout == null) return;
        try {
            for (Method method : Class.forName(EXTENSIONS + "layout.WindowLayoutComponent").getMethods()) {
                if (method.getName().equals("removeWindowLayoutInfoListener") && method.getParameterTypes().length == 1) {
                    method.invoke(layout, listener);
                    return;
                }
            }
        } catch (ReflectiveOperationException | RuntimeException | LinkageError e) {
            Log.w(TAG, "Window Extensions failed: " + e);
        }
    }

    /** {@code addWindowLayoutInfoListener(Activity, Consumer)}: the Activity overload every version has. */
    private static Method listenerMethod(Class<?> type) {
        for (Method method : type.getMethods()) {
            Class<?>[] params = method.getParameterTypes();
            if (method.getName().equals("addWindowLayoutInfoListener") && params.length == 2
                    && params[0] == Activity.class && params[1].isInterface()) {
                return method;
            }
        }
        return null;
    }

    /** A {@code WindowLayoutInfo}: the fold is the state of its folding feature, none without one. */
    private void changed(Object info) {
        int next = NONE;
        try {
            Class<?> infoType = Class.forName(EXTENSIONS + "layout.WindowLayoutInfo");
            Class<?> folding = Class.forName(EXTENSIONS + "layout.FoldingFeature");
            List<?> features = (List<?>) infoType.getMethod("getDisplayFeatures").invoke(info);
            for (Object feature : features) {
                if (!folding.isInstance(feature)) continue;
                int state = (Integer) folding.getMethod("getState").invoke(feature);
                next = state == STATE_FLAT ? OPEN : state == STATE_HALF_OPENED ? HALF_OPEN : NONE;
                foldSeen = true;
                break;
            }
        } catch (ReflectiveOperationException | RuntimeException | LinkageError e) {
            Log.w(TAG, "Window Extensions failed: " + e);
            return;
        }
        int state = next;
        Runnable apply = () -> {
            if (state == fold) return;
            fold = state;
            view.deviceFactsChanged();
        };
        if (Looper.myLooper() == Looper.getMainLooper()) apply.run();
        else view.post(apply);
    }

    /**
     * Whether the device folds: it has a hinge angle sensor, or a folding feature was seen. Only {@code true} is
     * reliable: a foldable without the sensor reads {@code false} until its feature appears.
     */
    static boolean foldable(Context context) {
        return foldSeen || context.getPackageManager().hasSystemFeature(HINGE_ANGLE);
    }

    /**
     * An estimate of a tablet (Android reports no such thing): the largest window the display allows has a shorter
     * side of at least 600dp, and the device is not {@link #foldable}.
     */
    static boolean pad(Context context, float density) {
        if (foldable(context) || density <= 0) return false;
        WindowManager windows = context.getSystemService(WindowManager.class);
        if (windows == null) return false;
        int width, height;
        if (Build.VERSION.SDK_INT >= 30) {
            android.graphics.Rect bounds = windows.getMaximumWindowMetrics().getBounds();
            width = bounds.width();
            height = bounds.height();
        } else {
            Point size = new Point();
            windows.getDefaultDisplay().getRealSize(size);
            width = size.x;
            height = size.y;
        }
        return Math.min(width, height) / density >= 600;
    }

    /** {@code Configuration.orientation} as {@code Native.environment} takes it: 1 portrait, 2 landscape, 0 unknown. */
    static int orientation(Configuration config) {
        return config.orientation == Configuration.ORIENTATION_PORTRAIT ? 1
                : config.orientation == Configuration.ORIENTATION_LANDSCAPE ? 2 : 0;
    }
}
