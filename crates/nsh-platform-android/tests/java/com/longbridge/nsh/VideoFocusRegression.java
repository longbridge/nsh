package com.longbridge.nsh;

import android.accessibilityservice.AccessibilityService;
import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;
import android.widget.FrameLayout;
import java.io.File;
import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

/**
 * A video whose {@code audioSession} is {@code playback} plays only with the audio focus: refused it, it stays paused
 * until it is played again; one whose focus another app has for a while plays on when it comes back; and it gives the
 * focus back as it pauses. The system refuses the focus for real: by the app's {@code TAKE_AUDIO_FOCUS} operation.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/video-focus/run.py
 * </pre>
 */
public final class VideoFocusRegression extends Instrumentation {
    private static final int DEFAULT = 0, PLAYBACK = 1, MIX = 2;

    private HostActivity host;
    private String clip;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        try {
            Intent intent = new Intent(getTargetContext(), HostActivity.class);
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            host = (HostActivity) startActivitySync(intent);
            File file = new File(getTargetContext().getFilesDir(), "tone.mp4");
            try (InputStream in = getTargetContext().getAssets().open("tone.mp4")) {
                Files.copy(in, file.toPath(), StandardCopyOption.REPLACE_EXISTING);
            }
            clip = file.getPath();
            check("granted", this::granted);
            check("refused", this::refused);
            check("opened", this::opened);
            check("controls", this::controls);
            check("interrupted", this::interrupted);
            check("changed", this::changed);
            check("called", this::called);
            check("ended", this::ended);
            check("background", this::background);
            if (failures.length() > 0) throw new AssertionError(failures.toString());
            result.putString("stream", "VideoFocusRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "VideoFocusRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (host != null) onMain(host::finish);
        }
        finish(status, result);
    }

    private final StringBuilder failures = new StringBuilder();
    private String checking;

    /** Runs one check on a page of its own, and goes on with the others when it fails. */
    private void check(String name, Runnable run) {
        checking = name;
        allow(true);
        try {
            run.run();
        } catch (AssertionError error) {
            expect(false, error.getMessage());
        }
        onMain(host::clear);
    }

    /** Plays, pauses and is destroyed, the focus coming and going with it. */
    private void granted() {
        Other other = new Other(AudioManager.AUDIOFOCUS_GAIN);
        VideoBox v = video(true, PLAYBACK);
        expect(!v.isPlaying() && other.has, "a paused video takes the focus");
        onMain(() -> host.configure(v, clip, false, PLAYBACK, 0.01f));
        waitUntil("the video plays and has the focus", () -> v.isPlaying() && v.getCurrentPosition() > 0 && !other.has);
        onMain(() -> host.configure(v, clip, true, PLAYBACK, 0.01f));
        waitUntil("the video pauses and gives the focus back", () -> !v.isPlaying() && other.has);
        onMain(v::start);
        waitUntil("the controls play it", () -> v.isPlaying() && !other.has);
        onMain(v::pause);
        waitUntil("the controls pause it", () -> !v.isPlaying() && other.has);
        onMain(v::start);
        waitUntil("it plays again", () -> v.isPlaying() && !other.has);
        onMain(host::clear);
        waitUntil("a destroyed video gives the focus back", () -> other.has);
        other.leave();
    }

    /** Refused the focus as the app plays it: it stays paused, and plays when it is asked again. */
    private void refused() {
        VideoBox playback = video(true, PLAYBACK), normal = video(true, DEFAULT), mix = video(true, MIX);
        allow(false);
        onMain(() -> {
            host.configure(playback, clip, false, PLAYBACK, 0.01f);
            expect(!playback.isPlaying(), "a video refused the focus starts");
            host.configure(normal, clip, false, DEFAULT, 0.01f);
            host.configure(mix, clip, false, MIX, 0.01f);
        });
        waitUntil("the videos that take no focus play", () -> normal.isPlaying() && mix.isPlaying());
        stays("a video refused the focus", playback);
        allow(true);
        // Another prop is no request to play.
        onMain(() -> host.configure(playback, clip, false, PLAYBACK, 0.02f));
        stays("a video refused the focus, as its volume changes,", playback);
        onMain(() -> {
            host.configure(playback, clip, true, PLAYBACK, 0.01f);
            host.configure(playback, clip, false, PLAYBACK, 0.01f);
        });
        waitUntil("the video plays once it is asked again", () -> playback.isPlaying() && playback.getCurrentPosition() > 0);
    }

    /** Refused as it opens: it shows its first frame, and stops and goes as any other. */
    private void opened() {
        allow(false);
        VideoBox v = video(false, PLAYBACK);
        stays("a video refused the focus as it opens", v);
        onMain(() -> expect(host.drawn(v), "a video refused the focus as it opens shows no frame"));
        onMain(() -> {
            v.pause();
            v.silence();
            v.destroy();
            expect(!v.isPlaying(), "a destroyed video plays");
        });
    }

    /** Refused as the controls play it. */
    private void controls() {
        VideoBox v = video(true, PLAYBACK);
        allow(false);
        onMain(() -> {
            v.start();
            expect(!v.isPlaying(), "the controls start a video refused the focus");
        });
        stays("a video the controls play without the focus", v);
        allow(true);
        onMain(v::start);
        waitUntil("the controls play it with the focus", v::isPlaying);
    }

    /** Another app has the focus for a while. */
    private void interrupted() {
        VideoBox v = video(false, PLAYBACK);
        waitUntil("the video plays", v::isPlaying);
        Other other = new Other(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT);
        waitUntil("the video pauses for the other app", () -> !v.isPlaying());
        // Its volume changes meanwhile: it still waits for the focus.
        onMain(() -> host.configure(v, clip, false, PLAYBACK, 0.02f));
        other.leave();
        waitUntil("the video plays on when the focus comes back", v::isPlaying);

        Other again = new Other(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT);
        waitUntil("the video pauses for the other app again", () -> !v.isPlaying());
        onMain(v::pause);
        again.leave();
        stays("a video paused while another app had the focus", v);

        onMain(v::start);
        waitUntil("the video plays again", v::isPlaying);
        Other last = new Other(AudioManager.AUDIOFOCUS_GAIN);
        waitUntil("the video pauses as it loses the focus for good", () -> !v.isPlaying());
        last.leave();
        stays("a video that lost the focus for good", v);
    }

    /** Played while another app has the focus for a while: it takes the focus from it. */
    private void changed() {
        VideoBox v = video(false, PLAYBACK);
        waitUntil("the video plays", v::isPlaying);
        Other other = new Other(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT);
        waitUntil("the video pauses for the other app", () -> !v.isPlaying());
        onMain(v::start);
        waitUntil("the video takes the focus back", () -> v.isPlaying() && !other.has);
        onMain(v::pause);
        waitUntil("the other app gets the focus back", () -> !v.isPlaying() && other.has);
        other.leave();
    }

    /** Played while an app has the focus that gives it to nobody, as a call: it waits for the end of that. */
    private void called() {
        VideoBox v = video(false, PLAYBACK);
        waitUntil("the video plays", v::isPlaying);
        Other other = new Other(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT);
        waitUntil("the video pauses for the other app", () -> !v.isPlaying());
        allow(false);
        onMain(v::start);
        stays("a video refused the focus another app has", v);
        other.leave();
        waitUntil("the video plays when the focus comes back", v::isPlaying);
    }

    /** Played to its end it gives the focus back, and takes it again to play over. */
    private void ended() {
        Other other = new Other(AudioManager.AUDIOFOCUS_GAIN);
        VideoBox v = video(true, PLAYBACK);
        onMain(() -> {
            host.configure(v, clip, false, PLAYBACK, 0.01f, false);
            v.seek(v.getDuration() / 1000f - 0.5f);
        });
        waitUntil("the video plays and has the focus", () -> v.isPlaying() && !other.has);
        waitUntil("the video ends and gives the focus back", () -> !v.isPlaying() && other.has);
        onMain(() -> v.seek(0));
        waitUntil("the video plays over", () -> v.isPlaying() && !other.has);
        onMain(() -> v.seek(v.getDuration() / 1000f - 0.5f));
        waitUntil("the video ends again", () -> !v.isPlaying() && other.has);
        allow(false);
        onMain(() -> v.seek(0));
        stays("a video refused the focus as it plays over", v);
        other.leave();
    }

    /** Refused in the background, as Android 15 does (not to an instrumented app): it plays once the app is back. */
    private void background() {
        VideoBox plays = video(true, PLAYBACK), pauses = video(true, PLAYBACK);
        allow(false);
        getUiAutomation().performGlobalAction(AccessibilityService.GLOBAL_ACTION_HOME);
        waitUntil("the activity stops", () -> host.stopped);
        SystemClock.sleep(1000);
        onMain(() -> {
            host.configure(plays, clip, false, PLAYBACK, 0.01f);
            host.configure(pauses, clip, false, PLAYBACK, 0.01f);
        });
        stays("a video refused the focus in the background", plays);
        onMain(() -> host.configure(pauses, clip, true, PLAYBACK, 0.01f));
        allow(true);
        shell("am start -n " + getTargetContext().getPackageName() + "/" + HostActivity.class.getName());
        waitUntil("the activity is back", () -> !host.stopped);
        waitUntil("the video plays once the app is back", plays::isPlaying);
        stays("a video paused in the background", pauses);
    }

    /** Another app's sound, as far as the system can tell: a focus request of its own. */
    private final class Other {
        final AudioManager manager = (AudioManager) getTargetContext().getSystemService(Context.AUDIO_SERVICE);
        final AudioFocusRequest request;
        volatile boolean has;

        Other(int gain) {
            request = new AudioFocusRequest.Builder(gain)
                    .setOnAudioFocusChangeListener(change -> has = change == AudioManager.AUDIOFOCUS_GAIN,
                            new android.os.Handler(getTargetContext().getMainLooper()))
                    .build();
            has = manager.requestAudioFocus(request) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
            expect(has, "the other app gets the focus");
        }

        void leave() {
            manager.abandonAudioFocusRequest(request);
        }
    }

    /** Whether the system grants the app the focus it asks for. */
    private void allow(boolean allowed) {
        shell("cmd appops set " + getTargetContext().getPackageName() + " TAKE_AUDIO_FOCUS " + (allowed ? "allow" : "ignore"));
    }

    /** Runs a command to its end. */
    private void shell(String command) {
        try (InputStream out = new ParcelFileDescriptor.AutoCloseInputStream(getUiAutomation().executeShellCommand(command))) {
            while (out.read() >= 0) { }
        } catch (java.io.IOException error) {
            throw new AssertionError(error);
        }
    }

    /** A video of the clip, once it is loaded. */
    private VideoBox video(boolean paused, int audioSession) {
        AtomicReference<VideoBox> video = new AtomicReference<>();
        onMain(() -> video.set(host.video(clip, paused, audioSession)));
        waitUntil("the video loads", () -> video.get().getDuration() > 0);
        return video.get();
    }

    /** Fails if the video plays within a moment. */
    private void stays(String what, VideoBox video) {
        int[] at = new int[1];
        SystemClock.sleep(300);
        onMain(() -> at[0] = video.getCurrentPosition());
        SystemClock.sleep(500);
        onMain(() -> expect(!video.isPlaying() && video.getCurrentPosition() == at[0],
                what + " plays: from " + at[0] + " to " + video.getCurrentPosition() + " ms"));
    }

    private void expect(boolean condition, String what) {
        if (!condition) failures.append('\n').append(checking).append(": ").append(what);
    }

    private void waitUntil(String what, BooleanSupplier condition) {
        long end = SystemClock.uptimeMillis() + 5_000;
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
        private int videos;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            root = new FrameLayout(this);
            owner = new NshView(this);
            root.addView(owner);
            setContentView(root);
        }

        VideoBox video(String source, boolean paused, int audioSession) {
            VideoBox video = new VideoBox(this, owner.mounter(), owner, 10 + videos++);
            FrameLayout.LayoutParams at = new FrameLayout.LayoutParams(200, 200);
            at.topMargin = 200 + (root.getChildCount() - 1) * 220;
            root.addView(video, at);
            configure(video, source, paused, audioSession, 0.01f);
            return video;
        }

        void configure(VideoBox video, String source, boolean paused, int audioSession, float volume) {
            configure(video, source, paused, audioSession, volume, true);
        }

        void configure(VideoBox video, String source, boolean paused, int audioSession, float volume, boolean repeat) {
            video.configure(source, null, paused, false, volume, 1, repeat, 1, true, 250, audioSession);
        }

        /** Whether the video's picture has a pixel that is not see-through. */
        boolean drawn(VideoBox video) {
            android.graphics.Bitmap picture = ((android.view.TextureView) video.getChildAt(0)).getBitmap();
            return picture != null && android.graphics.Color.alpha(picture.getPixel(100, 100)) != 0;
        }

        /** Destroys the videos of a check. */
        void clear() {
            for (int i = root.getChildCount() - 1; i > 0; i--) {
                ((VideoBox) root.getChildAt(i)).destroy();
                root.removeViewAt(i);
            }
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
            clear();
            owner.destroy();
            super.onDestroy();
        }
    }
}
