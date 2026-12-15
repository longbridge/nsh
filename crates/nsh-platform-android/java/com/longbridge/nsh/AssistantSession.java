package com.longbridge.nsh;

import android.app.assist.AssistContent;
import android.app.assist.AssistStructure;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.service.voice.VoiceInteractionSession;
import android.util.Log;
import android.view.View;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * One invocation of the app as Android's digital assistant.
 *
 * <p>The system hands this session the screenshot ({@link #onHandleScreenshot})
 * and the assist structure ({@link #onHandleAssist}) of the app behind the
 * assistant, in either order and each only when the system gives it (a
 * screenshot the user turned off in the assist settings is never given).
 * Neither is shown here: the session buffers them, then opens the app's main
 * activity with them as extras and finishes, and the activity reports them
 * as {@code Application.on("assist")} ({@link NshView#openAssist}) whether the
 * app was running or is launched by the invocation.
 *
 * <p>The screenshot is copied to a file in the app's cache ({@code nsh-assist/},
 * as a share's files are to {@code nsh-shared-files/}): it exists only
 * because the user invoked the assistant, only in app-private storage, and
 * copies older than a day are deleted as a new one comes
 * ({@link #KEEP_MILLIS}). It is handed over as an absolute path; a cache the
 * system may clear is not a place to keep it.
 */
public final class AssistantSession extends VoiceInteractionSession {
    /** The intent extra of the screenshot file's absolute path. */
    static final String EXTRA_SCREENSHOT_PATH = "com.longbridge.nsh.extra.ASSIST_SCREENSHOT_PATH";

    /** The intent extra of the screen's visible text. */
    static final String EXTRA_TEXT = "com.longbridge.nsh.extra.ASSIST_TEXT";

    /** The intent extra of the screen's URL. */
    static final String EXTRA_URL = "com.longbridge.nsh.extra.ASSIST_URL";

    /** How long a half invocation waits for its other half (milliseconds). */
    private static final long DELIVER_DELAY_MS = 750;

    /** Copies older than this are deleted as a new one comes (milliseconds). */
    private static final long KEEP_MILLIS = 24L * 60 * 60 * 1000;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService worker = Executors.newSingleThreadExecutor();

    // All of this is touched only on the main thread (the callbacks post).
    private String screenshotPath;
    private String text;
    private String url;
    private boolean screenshotPending;
    private boolean screenshotDone;
    private boolean assistDone;
    private boolean delivered;
    private boolean closed;

    private final Runnable deliverTask = () -> {
        if (screenshotPending && !delivered) {
            schedule();
            return;
        }
        openApp();
    };

    public AssistantSession(Context context) {
        super(context);
    }

    // No overlay of its own: the app's own UI, opened with the invocation,
    // is the interface (the app hears "assist" and shows what it makes of
    // the screen).
    @Override
    public View onCreateContentView() {
        return null;
    }

    /** Whether {@code intent} carries an invocation this session handed over. */
    static boolean isAssist(Intent intent) {
        return intent != null && (intent.hasExtra(EXTRA_SCREENSHOT_PATH)
                || intent.hasExtra(EXTRA_TEXT) || intent.hasExtra(EXTRA_URL));
    }

    /** Hands the invocation {@code intent} carries to {@code view} ({@link NshView#openAssist}). */
    static void deliver(Intent intent, NshView view) {
        if (intent == null || view == null) return;
        view.openAssist(intent.getStringExtra(EXTRA_SCREENSHOT_PATH),
                intent.getStringExtra(EXTRA_TEXT), intent.getStringExtra(EXTRA_URL));
    }

    @Override
    public void onHandleScreenshot(Bitmap screenshot) {
        super.onHandleScreenshot(screenshot);
        if (screenshot == null) {
            Log.i("nsh", "assist screenshot unavailable");
            return;
        }
        main.post(() -> beginScreenshot(screenshot));
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onHandleAssist(Bundle data, AssistStructure structure, AssistContent content) {
        super.onHandleAssist(data, structure, content);
        main.post(() -> applyAssist(data, structure, content));
    }

    @Override
    public void onHide() {
        // Hidden without delivering (the system took the session back):
        // the invocation is dropped and its screenshot copy with it.
        if (!delivered) cancel();
        super.onHide();
    }

    @Override
    public void onDestroy() {
        if (!delivered) cancel();
        main.removeCallbacks(deliverTask);
        worker.shutdownNow();
        super.onDestroy();
    }

    private void beginScreenshot(Bitmap screenshot) {
        if (closed || delivered || screenshotDone || screenshotPending) return;
        screenshotPending = true;
        schedule();
        File root = new File(getContext().getCacheDir(), "nsh-assist");
        worker.execute(() -> {
            String path = writeScreenshot(screenshot, root);
            main.post(() -> {
                screenshotPending = false;
                if (closed) {
                    delete(path);
                    return;
                }
                screenshotPath = path;
                screenshotDone = true;
                maybeDeliver();
            });
        });
    }

    private void applyAssist(Bundle data, AssistStructure structure, AssistContent content) {
        if (closed || delivered || assistDone) return;
        StringBuilder found = new StringBuilder();
        String foundUrl = null;
        if (structure != null) {
            try {
                for (int i = 0; i < structure.getWindowNodeCount(); i++) {
                    AssistStructure.WindowNode window = structure.getWindowNodeAt(i);
                    if (window != null) traverse(window.getRootViewNode(), found);
                }
            } catch (RuntimeException e) {
                // A structure the system would not read out: what was
                // gathered before it stands.
                Log.w("nsh", "could not read assist structure: " + e.getMessage());
            }
        }
        if (content != null) {
            try {
                Uri web = content.getWebUri();
                if (web != null) foundUrl = web.toString();
            } catch (RuntimeException ignored) {
            }
            if (foundUrl == null) {
                try {
                    Intent intent = content.getIntent();
                    if (intent != null && intent.getData() != null) {
                        foundUrl = intent.getData().toString();
                    }
                } catch (RuntimeException ignored) {
                }
            }
            try {
                append(found, content.getStructuredData());
            } catch (RuntimeException ignored) {
            }
        }
        if (data != null) {
            try {
                append(found, data.getCharSequence(Intent.EXTRA_ASSIST_CONTEXT));
            } catch (RuntimeException ignored) {
            }
        }
        text = AssistText.text(found.toString());
        url = AssistText.url(foundUrl);
        assistDone = true;
        maybeDeliver();
    }

    private static void traverse(AssistStructure.ViewNode node, StringBuilder out) {
        if (node == null || out.length() >= AssistText.MAX_TEXT) return;
        append(out, node.getText());
        append(out, node.getContentDescription());
        append(out, node.getHint());
        append(out, node.getWebDomain());
        for (int i = 0; i < node.getChildCount() && out.length() < AssistText.MAX_TEXT; i++) {
            traverse(node.getChildAt(i), out);
        }
    }

    private static void append(StringBuilder out, CharSequence value) {
        if (value == null || out.length() >= AssistText.MAX_TEXT) return;
        String line = value.toString().trim();
        if (!line.isEmpty()) out.append(line).append('\n');
    }

    /** Both halves are in: deliver now. One half: wait a little for the other. */
    private void maybeDeliver() {
        if (closed || delivered) return;
        if (assistDone && screenshotDone) {
            openApp();
            return;
        }
        schedule();
    }

    private void schedule() {
        if (closed || delivered) return;
        main.removeCallbacks(deliverTask);
        main.postDelayed(deliverTask, DELIVER_DELAY_MS);
    }

    /**
     * Opens the app's main activity with whatever the system gave, so it
     * reports the invocation ({@code Application.on("assist")}) whether
     * the app was running or is launched by it, and finishes. An
     * invocation with none of the three still opens the app; no listener
     * is called for it.
     */
    private void openApp() {
        if (closed || delivered) return;
        delivered = true;
        main.removeCallbacks(deliverTask);
        try {
            Intent intent = getContext().getPackageManager()
                    .getLaunchIntentForPackage(getContext().getPackageName());
            if (intent == null) {
                Log.w("nsh", "assist invocation has no activity to open");
            } else {
                if (screenshotPath != null) intent.putExtra(EXTRA_SCREENSHOT_PATH, screenshotPath);
                if (text != null) intent.putExtra(EXTRA_TEXT, text);
                if (url != null) intent.putExtra(EXTRA_URL, url);
                intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
                        | Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
                getContext().startActivity(intent);
            }
        } catch (Throwable e) {
            Log.w("nsh", "could not open the app for the assist invocation: " + e.getMessage());
        } finally {
            finish();
        }
    }

    private void cancel() {
        closed = true;
        main.removeCallbacks(deliverTask);
        delete(screenshotPath);
        screenshotPath = null;
    }

    /** Copies {@code screenshot} to a new file under {@code root}; its absolute path, or null. */
    private static String writeScreenshot(Bitmap screenshot, File root) {
        prune(root);
        File dir = new File(root, UUID.randomUUID().toString());
        if (!dir.mkdirs()) return null;
        File file = new File(dir, "screenshot.png");
        try (OutputStream out = new FileOutputStream(file)) {
            if (!screenshot.compress(Bitmap.CompressFormat.PNG, 100, out)) {
                throw new IOException("screenshot did not compress");
            }
        } catch (IOException | RuntimeException e) {
            Log.w("nsh", "assist screenshot not saved: " + e.getMessage());
            file.delete();
            dir.delete();
            return null;
        }
        return file.getAbsolutePath();
    }

    /** Deletes the copies older than {@link #KEEP_MILLIS}, as a share's are deleted. */
    private static void prune(File root) {
        File[] dirs = root.listFiles();
        if (dirs == null) return;
        long limit = System.currentTimeMillis() - KEEP_MILLIS;
        for (File dir : dirs) {
            if (dir.lastModified() >= limit) continue;
            File[] files = dir.listFiles();
            if (files != null) {
                for (File file : files) file.delete();
            }
            dir.delete();
        }
    }

    /** Deletes a screenshot copy and, if it is now empty, its directory. */
    private static void delete(String path) {
        if (path == null) return;
        File file = new File(path);
        file.delete();
        File dir = file.getParentFile();
        if (dir != null) dir.delete();
    }
}
