package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;
import android.text.Spanned;
import android.text.TextPaint;
import android.text.style.MetricAffectingSpan;
import android.util.TypedValue;
import android.view.View;
import android.view.ViewGroup;
import android.widget.EditText;
import android.widget.TextView;
import java.io.File;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.Predicate;
import java.util.function.Supplier;

/**
 * Each text and input is as large as a {@code TextView} of its size at every font size the system offers: from Android 14
 * on, large text grows less than small text. The text size an embedding app sets grows all of it as much.
 */
public final class FontScaleRegression extends Instrumentation {
    private static final String SETTING = "font_scale";
    private static final int[] SIZES = {10, 14, 17, 24, 30, 48};

    private HostActivity host;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        String before = "1.0";
        try {
            before = shell("settings get system " + SETTING);
            shell("settings put system " + SETTING + " 1.0");
            File bundle = new File(getTargetContext().getFilesDir(), "bundle.js");
            try (InputStream asset = getTargetContext().getAssets().open("bundle.js")) {
                Files.copy(asset, bundle.toPath(), StandardCopyOption.REPLACE_EXISTING);
            }
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            host = (HostActivity) startActivitySync(intent);
            AtomicReference<String> failure = new AtomicReference<>();
            runOnMainSync(() -> {
                host.app = new NshView(host);
                host.app.setErrorListener(failure::set);
                host.setContentView(host.app);
                host.app.loadBundleFile(bundle);
            });
            await(() -> "the app did not show, error: " + failure.get(), () -> text("48") != null);

            StringBuilder seen = new StringBuilder();
            for (float scale : new float[] {1f, 1.15f, 1.3f, 1.5f, 2f, 1f}) {
                shell("settings put system " + SETTING + " " + scale);
                seen.append(follows(scale, size -> {
                    TextView view = new TextView(host);
                    view.setTextSize(TypedValue.COMPLEX_UNIT_SP, size);
                    return view.getTextSize();
                }));
            }
            shell("settings put system " + SETTING + " 2.0");
            float density = host.getResources().getDisplayMetrics().density;
            runOnMainSync(() -> host.app.setFontScale(1.5f));
            seen.append(" embedding app's").append(follows(1.5f, size -> size * 1.5f * density));
            result.putString("stream", "FontScaleRegression: PASS" + seen + "\n");
        } catch (Throwable error) {
            result.putString("stream", "FontScaleRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            try {
                shell("null".equals(before) ? "settings delete system " + SETTING : "settings put system " + SETTING + " " + before);
            } catch (Exception error) {
                result.putString("stream", result.getString("stream") + "the setting was not put back: " + error + "\n");
            }
            if (host != null) runOnMainSync(host::finish);
        }
        finish(status, result);
    }

    private interface Drawn {
        /** How large text of {@code size} is drawn, in pixels. */
        float at(int size);
    }

    /** Waits for every text to be as large as {@code drawn} says at the system's {@code scale}. */
    private String follows(float scale, Drawn drawn) throws Exception {
        AtomicReference<String> read = new AtomicReference<>("");
        String label = String.format(Locale.ROOT, "scale %.2f", scale);
        await(() -> "at " + label + ": " + read, () -> {
            StringBuilder all = new StringBuilder();
            boolean same = text(label) != null;
            for (int size : SIZES) {
                float expected = drawn.at(size), actual = size(String.valueOf(size));
                all.append(String.format(Locale.ROOT, " %d:%.1f/%.1f", size, actual, expected));
                same &= Math.abs(actual - expected) < 0.6f;
            }
            EditText field = (EditText) find(host.app, v -> v instanceof EditText);
            all.append(String.format(Locale.ROOT, " input 24:%.1f", field.getTextSize()));
            read.set(all.toString());
            return same && Math.abs(field.getTextSize() - drawn.at(24)) < 0.6f;
        });
        return " [" + label + read + "]";
    }

    /** The size the text {@code shown} is laid out at, in pixels. */
    private float size(String shown) {
        TextBox box = text(shown);
        if (box == null) return 0;
        TextPaint paint = new TextPaint();
        for (MetricAffectingSpan span : ((Spanned) box.layout().getText()).getSpans(0, 1, MetricAffectingSpan.class)) {
            span.updateMeasureState(paint);
        }
        return paint.getTextSize();
    }

    private TextBox text(String shown) {
        return (TextBox) find(host.app, v -> v instanceof TextBox && ((TextBox) v).layout() != null
                && shown.contentEquals(((TextBox) v).layout().getText()));
    }

    private static View find(View view, Predicate<View> wanted) {
        if (wanted.test(view)) return view;
        if (!(view instanceof ViewGroup)) return null;
        ViewGroup group = (ViewGroup) view;
        for (int i = 0; i < group.getChildCount(); i++) {
            View found = find(group.getChildAt(i), wanted);
            if (found != null) return found;
        }
        return null;
    }

    private String shell(String command) throws Exception {
        try (InputStream out = new ParcelFileDescriptor.AutoCloseInputStream(getUiAutomation().executeShellCommand(command))) {
            java.io.ByteArrayOutputStream all = new java.io.ByteArrayOutputStream();
            byte[] part = new byte[256];
            for (int n; (n = out.read(part)) > 0; ) all.write(part, 0, n);
            return all.toString("UTF-8").trim();
        }
    }

    private void await(Supplier<String> message, Supplier<Boolean> condition) throws Exception {
        long deadline = SystemClock.uptimeMillis() + 5000;
        AtomicReference<Boolean> done = new AtomicReference<>(false);
        do {
            runOnMainSync(() -> done.set(condition.get()));
            if (done.get()) return;
            Thread.sleep(50);
        } while (SystemClock.uptimeMillis() < deadline);
        throw new AssertionError(message.get());
    }

    /** Handles the setting's change itself, as a packaged app's activity does. */
    public static final class HostActivity extends Activity {
        NshView app;

        @Override protected void onDestroy() {
            if (app != null) app.destroy();
            super.onDestroy();
        }
    }
}
