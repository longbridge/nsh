package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.accessibilityservice.AccessibilityService;
import android.content.Intent;
import android.os.Bundle;
import android.os.SystemClock;
import android.widget.FrameLayout;
import java.io.File;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

/**
 * A video whose {@code audioSession} is the default one waits while its activity is stopped (Home), and plays on once
 * it is back; {@code playback} and {@code mixWithOthers} are heard in the background, and so is a source without a
 * picture.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/video-background/run.py
 * </pre>
 */
public final class VideoBackgroundRegression extends Instrumentation {
    private static final int DEFAULT = 0, PLAYBACK = 1, MIX = 2;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        HostActivity host = null;
        try {
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            host = (HostActivity) startActivitySync(intent);
            background(host, asset("tone.mp4"), asset("tone.wav"));
            if (failures.length() > 0) throw new AssertionError(failures.toString());
            result.putString("stream", "VideoBackgroundRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "VideoBackgroundRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    private final StringBuilder failures = new StringBuilder();

    /** The path of a copy of an asset. */
    private String asset(String name) throws java.io.IOException {
        File file = new File(getTargetContext().getFilesDir(), name);
        try (InputStream in = getTargetContext().getAssets().open(name)) {
            Files.copy(in, file.toPath(), StandardCopyOption.REPLACE_EXISTING);
        }
        return file.getPath();
    }

    private void background(HostActivity h, String clip, String sound) {
        VideoBox[] v = new VideoBox[7];
        onMain(() -> {
            v[0] = h.video(0, clip, false, DEFAULT);
            v[1] = h.video(1, clip, false, PLAYBACK);
            v[2] = h.video(2, clip, false, MIX);
            v[3] = h.video(3, clip, true, DEFAULT);
            v[4] = h.video(4, clip, false, DEFAULT);
            v[6] = h.video(6, sound, false, DEFAULT);
        });
        waitUntil("the videos play", () -> v[0].isPlaying() && v[1].isPlaying() && v[2].isPlaying() && v[4].isPlaying()
                && v[6].isPlaying());

        getUiAutomation().performGlobalAction(AccessibilityService.GLOBAL_ACTION_HOME);
        waitUntil("the activity stops", () -> h.stopped);
        onMain(() -> {
            // The app goes on in the background: it opens a video, and pauses one.
            v[5] = h.video(5, clip, false, DEFAULT);
            h.configure(v[4], clip, true, DEFAULT);
        });
        SystemClock.sleep(1000);
        int[] at = new int[1];
        onMain(() -> at[0] = v[0].getCurrentPosition());
        SystemClock.sleep(500);
        onMain(() -> {
            expect(!v[0].isPlaying() && v[0].getCurrentPosition() == at[0], "a video plays on in the background");
            expect(!v[5].isPlaying(), "a video opened in the background plays there");
            expect(v[1].isPlaying(), "a playback video stops in the background");
            expect(v[2].isPlaying(), "a mixWithOthers video stops in the background");
            expect(v[6].isPlaying(), "a source without a picture stops in the background");
        });

        getUiAutomation().executeShellCommand("am start -n " + getTargetContext().getPackageName() + "/" + HostActivity.class.getName());
        waitUntil("the activity is back", () -> !h.stopped);
        SystemClock.sleep(700);
        onMain(() -> {
            expect(v[0].isPlaying() && v[0].getCurrentPosition() > at[0], "a video does not play on once the app is back");
            expect(v[5].isPlaying(), "a video opened in the background does not play once the app is back");
            expect(v[1].isPlaying() && v[2].isPlaying(), "a video heard in the background stops as the app is back");
            expect(!v[3].isPlaying(), "a paused video plays once the app is back");
            expect(!v[4].isPlaying(), "a video paused in the background plays once the app is back");
        });
    }

    private void expect(boolean condition, String what) {
        if (!condition) failures.append('\n').append(what);
    }

    private void waitUntil(String what, BooleanSupplier condition) {
        long end = SystemClock.uptimeMillis() + 8_000;
        boolean[] done = {false};
        while (!done[0]) {
            if (SystemClock.uptimeMillis() > end) throw new AssertionError("timed out: " + what);
            SystemClock.sleep(30);
            onMain(() -> done[0] = condition.getAsBoolean());
        }
    }

    private void onMain(Runnable action) {
        AtomicReference<Throwable> failure = new AtomicReference<>();
        runOnMainSync(() -> { try { action.run(); } catch (Throwable error) { failure.set(error); } });
        if (failure.get() != null) throw new AssertionError(failure.get());
    }

    public static final class HostActivity extends Activity {
        private NshView owner;
        private FrameLayout root;
        boolean stopped;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            root = new FrameLayout(this);
            owner = new NshView(this);
            root.addView(owner);
            setContentView(root);
        }

        VideoBox video(int n, String source, boolean paused, int audioSession) {
            VideoBox video = new VideoBox(this, owner.mounter(), owner, 10 + n);
            FrameLayout.LayoutParams at = new FrameLayout.LayoutParams(200, 200);
            at.topMargin = 200 + n * 220;
            root.addView(video, at);
            configure(video, source, paused, audioSession);
            return video;
        }

        void configure(VideoBox video, String source, boolean paused, int audioSession) {
            video.configure(source, null, paused, false, 0.01f, 1, true, 1, false, 250, audioSession);
        }

        @Override protected void onStart() {
            super.onStart();
            stopped = false;
        }

        @Override protected void onStop() {
            super.onStop();
            stopped = true;
        }

        @Override protected void onDestroy() {
            for (int i = 0; i < root.getChildCount(); i++) {
                if (root.getChildAt(i) instanceof VideoBox) ((VideoBox) root.getChildAt(i)).destroy();
            }
            owner.destroy();
            super.onDestroy();
        }
    }
}
