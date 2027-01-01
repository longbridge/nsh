package com.longbridge.nsh;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Matrix;
import android.graphics.SurfaceTexture;
import android.graphics.drawable.Drawable;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaPlayer;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.TextureView;
import android.widget.ImageView;
import android.widget.MediaController;
import java.util.Objects;

/**
 * `<video>`: a {@code MediaPlayer} drawing into a {@code TextureView} (which,
 * unlike a SurfaceView, transforms, clips and animates like any view).
 * `controls` adds a control bar inside it ({@link VideoControls}).
 */
@SuppressLint("ViewConstructor")
final class VideoBox extends WidgetBox implements TextureView.SurfaceTextureListener,
        MediaController.MediaPlayerControl {
    private final TextureView texture;
    private final ImageView poster;
    private Images.Image posterImage;
    private final NshView host;
    private MediaPlayer player;
    /** What {@link #player} loads. */
    private MediaSources media;
    private Surface surface;
    private String source;
    private String posterSource;
    /** The poster has not been replaced by the video's first frame. */
    private boolean posterVisible;
    /** The video drew a frame since it was opened. */
    private boolean framed;
    private boolean prepared;
    /** Where the app last sought before the player was prepared, in milliseconds (-1: nowhere): it is done then. */
    private long pendingSeek = -1;
    private boolean paused, muted, repeat;
    /** It played to its end and stopped there, though the app has not paused it: until it plays again. */
    private boolean ended;
    /**
     * Its activity stopped as it played, or before it could ({@link #waits}, {@link #play}): it plays once the activity
     * is back.
     */
    private boolean waiting;
    /** Deleted, still drawn while its page leaves ({@link #silence}): it tells the app nothing more. */
    private boolean silenced;
    /** The `paused` prop last configured (the controller plays and pauses without it). */
    private boolean pausedProp;
    private float volume = 1, rate = 1;
    /** 0 cover, 1 contain, 2 stretch. */
    private int resizeMode = 1;
    private float progressInterval = 250;
    /** 0 default, 1 playback, 2 mix with others. */
    private int audioSession;
    /** Audio focus while a `playback` video plays ({@link #takeFocus}, {@link #releaseFocus}). */
    private AudioFocusRequest focusRequest;
    private boolean hasFocus;
    /** Another app has the focus for a while: this one stays paused, and plays on when it comes back. */
    private boolean interrupted;
    /** Pauses it, as the controller does, when its sound would move to the speaker. */
    private final NoisyAudio noisy;
    private int videoWidth, videoHeight;
    private VideoControls controller;
    private final Runnable progress = this::progress;

    VideoBox(Context context, Mounter mounter, NshView host, int id) {
        super(context, mounter, id, new TextureView(context));
        this.host = host;
        noisy = new NoisyAudio(context, this::pause);
        host.videos.add(this);
        texture = (TextureView) widget;
        // The system draws an opaque one without blending, so where a view around it hands its opacity to what is in
        // it (`Box.hasOverlappingRendering`: an outer shadow, an outline), the video fades to black, not to what is behind.
        texture.setOpaque(false);
        texture.setSurfaceTextureListener(this);
        poster = new ImageView(context);
        poster.setVisibility(GONE);
        addView(poster);
    }

    void configure(String source, String poster, boolean paused, boolean muted, float volume, float rate,
            boolean repeat, int resizeMode, boolean controls, float progressInterval, int audioSession) {
        // `paused` is acted on when it changes (or for a new source):
        // `start()` on a video that ended plays it over, and one the
        // controller paused would play on, whenever another prop (the
        // volume, say) changed.
        boolean toggled = paused != pausedProp || !Objects.equals(source, this.source);
        pausedProp = paused;
        if (toggled) this.paused = paused;
        this.muted = muted;
        this.volume = volume;
        this.rate = rate;
        this.repeat = repeat;
        this.progressInterval = progressInterval;
        // A player takes its audio attributes before it prepares: another
        // session opens the source again.
        boolean reopen = audioSession != this.audioSession && player != null;
        if (audioSession != this.audioSession) {
            this.audioSession = audioSession;
            if (focusRequest != null) {
                abandonFocus();
                focusRequest = null;
            }
        }
        if (resizeMode != this.resizeMode) {
            this.resizeMode = resizeMode;
            fit();
            applyPosterScale();
        }
        if (!Objects.equals(poster, posterSource)) {
            posterSource = poster;
            posterVisible = poster != null && !framed;
            showPoster();
        }
        if (controls && controller == null) {
            controller = new VideoControls(getContext(), this);
            container().addView(controller);
            controller.place(getWidth(), getHeight());
        } else if (!controls) {
            removeController();
        }
        if (!Objects.equals(source, this.source) || reopen) {
            // A seek is for the source it was asked of.
            if (!Objects.equals(source, this.source)) pendingSeek = -1;
            this.source = source;
            open();
        } else {
            apply(toggled);
        }
    }

    private void removeController() {
        if (controller == null) return;
        controller.remove();
        controller = null;
    }

    private void open() {
        release();
        framed = false;
        videoWidth = videoHeight = 0;
        posterVisible = posterSource != null;
        showPoster();
        if (source == null) return;
        media = host.media(source);
        if (mounter.wants(id, Native.LOAD_START)) mounter.event(id, Native.LOAD_START);
        load();
    }

    /** Makes the player of {@link #media}, in place of one that failed on its redirects. */
    private void load() {
        if (player != null) player.release();
        MediaPlayer p = new MediaPlayer();
        player = p;
        p.setOnPreparedListener(mp -> {
            if (mp != player || silenced) return;
            prepared = true;
            if (pendingSeek >= 0) {
                // Past its last frame a paused player draws nothing: stop just before the end, to show that frame.
                if (paused) pendingSeek = Math.max(0, Math.min(pendingSeek, mp.getDuration() - 100));
                if (seekable(mp)) mp.seekTo(pendingSeek, MediaPlayer.SEEK_CLOSEST);
                pendingSeek = -1;
            } else if (paused && seekable(mp)) {
                // A paused player draws nothing until it seeks: show the first frame.
                mp.seekTo(0);
            }
            mounter.eventMap(id, Native.LOAD, new String[] {"duration", "width", "height"},
                    new Object[] {mp.getDuration() / 1000.0, (double) mp.getVideoWidth(), (double) mp.getVideoHeight()});
            apply(true);
        });
        p.setOnVideoSizeChangedListener((mp, w, h) -> {
            videoWidth = w;
            videoHeight = h;
            fit();
            keepAwake();
            // A stream may be prepared before it is known to have a picture: only now is it one that waits.
            if (mp == player) stoppedChanged();
        });
        p.setOnCompletionListener(mp -> {
            if (mp != player || silenced) return;
            if (!repeat) {
                ended = true;
                removeCallbacks(progress);
                // The last one, at the end: what the player gives as its position from here on is not reliable.
                reportProgress(mp.getDuration(), mp.getDuration());
            }
            mounter.event(id, Native.END);
            if (repeat) {
                if (seekable(mp)) mp.seekTo(0);
                if (waits()) waiting = true;
                else if (!play(mp)) playingChanged();
            } else {
                // It stopped: the other apps' audio may play again.
                playingChanged();
            }
        });
        p.setOnInfoListener((mp, what, extra) -> {
            if (what == MediaPlayer.MEDIA_INFO_BUFFERING_START || what == MediaPlayer.MEDIA_INFO_BUFFERING_END) {
                if (mounter.wants(id, Native.BUFFER)) {
                    mounter.eventMap(id, Native.BUFFER, new String[] {"isBuffering"},
                            new Object[] {what == MediaPlayer.MEDIA_INFO_BUFFERING_START});
                }
            }
            return false;
        });
        p.setOnErrorListener((mp, what, extra) -> {
            if (mp != player) return true;
            String message = "media error " + what + " (" + extra + ")";
            if (!prepared && media.redirected(message, this::load, this::failed)) return true;
            failed(message);
            return true;
        });
        if (surface != null) p.setSurface(surface);
        AudioAttributes attributes = audioAttributes();
        if (attributes != null) p.setAudioAttributes(attributes);
        media.prepare(p, this::failed);
    }

    private void failed(String message) {
        // Of no more use, and released so it reports once: it can repeat the error for each track, and in its error state
        // asking it anything (its duration, for the progress) or playing it is an error of its own.
        release();
        if (!silenced) mounter.eventMap(id, Native.ERROR, new String[] {"message"}, new Object[] {message});
    }

    /**
     * Applies the playback properties to a prepared player; `toggled`: it
     * plays or pauses as `paused` says.
     */
    private void apply(boolean toggled) {
        MediaPlayer p = player;
        if (p == null || !prepared) return;
        float v = muted ? 0 : Math.max(0, Math.min(1, volume));
        p.setVolume(v, v);
        if (toggled) {
            waiting = !paused && waits();
            if (paused || waiting) {
                if (p.isPlaying()) p.pause();
            } else if (!p.isPlaying()) {
                play(p);
            }
        }
        applySpeed(p);
        removeCallbacks(progress);
        if (!paused && !ended && !waiting) postDelayed(progress, (long) progressInterval);
        playingChanged();
    }

    /**
     * Starts a prepared player, a `playback` one only with the audio focus: whether it plays. Android refuses the focus
     * during a call and, from Android 15, to an app that is in the background without a foreground service. Refused in
     * the background, the video plays once the activity is back; else it is paused as when it loses the focus.
     */
    private boolean play(MediaPlayer p) {
        if (audioSession == 1 && !takeFocus()) {
            // The request it was interrupted with stands: it plays when that focus comes back.
            if (interrupted) return false;
            if (host.stopped()) waiting = true;
            else paused = true;
            removeCallbacks(progress);
            // As for one the app paused: a player that has not played draws nothing until it seeks.
            if (!framed && seekable(p)) p.seekTo(p.getCurrentPosition(), MediaPlayer.SEEK_CLOSEST);
            return false;
        }
        p.start();
        ended = waiting = false;
        applySpeed(p);
        return true;
    }

    /**
     * Whether a prepared video does not play now though the app has not paused it: nobody sees its picture, as its
     * activity is stopped, and its session is not one whose sound goes on without it. As AVPlayer has it on iOS: there
     * {@code playback} and {@code mixWithOthers} alone let a video play on in the background, and a source without a
     * picture is not paused for want of one.
     */
    private boolean waits() {
        return audioSession == 0 && host.stopped() && player.getVideoWidth() > 0;
    }

    /** The activity stopped or started again ({@link NshView#stopped}). */
    void stoppedChanged() {
        if (player == null || !prepared) return;
        if (waits()) {
            if (!player.isPlaying()) return;
            player.pause();
            waiting = true;
            removeCallbacks(progress);
            playingChanged();
        } else if (waiting) {
            // Not where the user or the app paused it meanwhile.
            waiting = false;
            if (!paused) start();
        }
    }

    /** Sets `rate` on a player that plays: setting a speed starts playback. */
    private void applySpeed(MediaPlayer p) {
        if (p.isPlaying() && rate > 0 && p.getPlaybackParams().getSpeed() != rate) {
            p.setPlaybackParams(p.getPlaybackParams().setSpeed(rate));
        }
    }

    private void progress() {
        MediaPlayer p = player;
        if (p == null || !prepared || paused || ended) return;
        reportProgress(p.getCurrentPosition(), p.getDuration());
        postDelayed(progress, (long) Math.max(16, progressInterval));
    }

    private void reportProgress(int position, int duration) {
        if (!mounter.wants(id, Native.PROGRESS)) return;
        mounter.eventMap(id, Native.PROGRESS, new String[] {"currentTime", "duration"},
                new Object[] {position / 1000.0, duration / 1000.0});
    }

    /** Whether a prepared player can seek. A live stream has no duration: a seek is an error there, which ends it. */
    private static boolean seekable(MediaPlayer p) {
        return p.getDuration() >= 0;
    }

    /** Jumps to a time; from the end it plays on from there unless the app paused it, as on Apple platforms. */
    void seek(float seconds) {
        if (player == null) return;
        long to = (long) (seconds * 1000);
        if (!prepared) {
            pendingSeek = Math.max(0, to);
            return;
        }
        if (seekable(player)) player.seekTo(to, MediaPlayer.SEEK_CLOSEST);
        if (ended && !paused) start();
    }

    /** Scales the picture inside the view by `resizeMode`. */
    private void fit() {
        int w = texture.getWidth(), h = texture.getHeight();
        if (w == 0 || h == 0 || videoWidth == 0 || videoHeight == 0) return;
        Matrix m = new Matrix();
        if (resizeMode != 2) {
            // The texture stretches the picture to the view: undo, then fit.
            float sx = (float) videoWidth / w, sy = (float) videoHeight / h;
            float s = resizeMode == 0
                    ? Math.max((float) w / videoWidth, (float) h / videoHeight)
                    : Math.min((float) w / videoWidth, (float) h / videoHeight);
            m.setScale(sx * s, sy * s, w / 2f, h / 2f);
        }
        texture.setTransform(m);
        texture.invalidate();
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        fit();
        fillPoster(w, h);
        if (controller != null) controller.place(w, h);
        if (posterVisible && poster.getDrawable() == null) showPoster();
    }

    /** Shows `posterSource` under the video until its first frame. */
    private void showPoster() {
        setPoster(null);
        if (!posterVisible || posterSource == null) return;
        applyPosterScale();
        int maxPx = Math.max(getWidth(), getHeight());
        if (maxPx <= 0) return;
        String uri = posterSource;
        // A poster that fills the view decodes for the view's shape (`CoverDecode.side`).
        boolean cover = CoverDecode.fills(resizeMode);
        int coverWidth = cover ? getWidth() : 0, coverHeight = cover ? getHeight() : 0;
        Images.Image cached = mounter.images.request(uri, maxPx, coverWidth, coverHeight, 0, false, (image, error) -> {
            if (!posterVisible || !Objects.equals(uri, posterSource) || image == null) return;
            setPoster(image);
        });
        if (cached != null) setPoster(cached);
    }

    private void setPoster(Images.Image image) {
        if (image != null) image.retain();
        if (posterImage != null) posterImage.release();
        posterImage = image;
        if (image != null && image.content instanceof Bitmap) poster.setImageBitmap((Bitmap) image.content);
        else poster.setImageDrawable(image == null ? null : (Drawable) image.content);
        poster.setVisibility(image == null ? GONE : VISIBLE);
    }

    private void applyPosterScale() {
        poster.setScaleType(resizeMode == 0
                ? ImageView.ScaleType.CENTER_CROP
                : resizeMode == 2 ? ImageView.ScaleType.FIT_XY : ImageView.ScaleType.FIT_CENTER);
    }

    private void fillPoster(int w, int h) {
        Box.Frame f = Box.frame(poster);
        f.left = 0;
        f.top = 0;
        f.right = w;
        f.bottom = h;
        Box.place(poster);
    }

    void hidePoster() {
        posterVisible = false;
        setPoster(null);
    }

    @Override
    public boolean onTouchEvent(MotionEvent e) {
        if (controller != null && e.getActionMasked() == MotionEvent.ACTION_UP) {
            if (controller.isShowing()) controller.hide(); else controller.show();
            return true;
        }
        return super.onTouchEvent(e) || (controller != null && e.getActionMasked() == MotionEvent.ACTION_DOWN);
    }

    private void release() {
        removeCallbacks(progress);
        prepared = false;
        ended = false;
        waiting = false;
        if (media != null) {
            media.cancel();
            media = null;
        }
        if (player != null) {
            player.release();
            player = null;
        }
        playingChanged();
    }

    /**
     * The attributes of `audioSession`'s sound: speech, for `playback` and
     * `mixWithOthers`; none (the player's own) for `default`.
     */
    private AudioAttributes audioAttributes() {
        if (audioSession == 0) return null;
        return new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build();
    }

    /** The player may have started or stopped. */
    private void playingChanged() {
        noisy.heard((isPlaying() || resumes()) && !muted && volume > 0);
        releaseFocus();
        keepAwake();
        if (controller != null) controller.update();
    }

    /**
     * Keeps the screen on while a picture plays, as {@code VideoView} does and AVPlayer by default: the user watches
     * it without touching the screen. {@code MediaPlayer} does it itself only for a {@code SurfaceHolder}. The window
     * heeds a view it shows, so a video on a covered page keeps nothing on. In a hidden window the view lets go itself:
     * an activity that resumes with it set can take it for a flag of its window's own, which then stays for good.
     */
    private void keepAwake() {
        MediaPlayer p = player;
        texture.setKeepScreenOn(getWindowVisibility() == VISIBLE
                && p != null && prepared && videoWidth > 0 && p.isPlaying());
    }

    @Override
    protected void onWindowVisibilityChanged(int visibility) {
        super.onWindowVisibilityChanged(visibility);
        keepAwake();
    }

    /**
     * Holds audio focus while a `playback` video plays, and only then: other
     * apps pause while it plays and resume once it pauses, ends or goes
     * (`AUDIOFOCUS_GAIN_TRANSIENT`). Speech pauses rather than ducks when
     * another app takes the focus, and plays on when it comes back. Returns
     * whether it has the focus.
     */
    private boolean takeFocus() {
        if (hasFocus && !interrupted) return true;
        AudioManager manager = (AudioManager) getContext().getSystemService(Context.AUDIO_SERVICE);
        if (manager == null) return true;
        if (focusRequest == null) {
            focusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                    .setAudioAttributes(audioAttributes())
                    .setWillPauseWhenDucked(true)
                    .setOnAudioFocusChangeListener(this::focusChanged)
                    .build();
        }
        if (manager.requestAudioFocus(focusRequest) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) return false;
        hasFocus = true;
        interrupted = false;
        return true;
    }

    /** Whether it plays on once the focus another app has for a while comes back. */
    private boolean resumes() {
        return interrupted && prepared && !paused && !ended;
    }

    /** Gives the focus back once the video neither plays nor waits for it to come back. */
    private void releaseFocus() {
        if (hasFocus && !isPlaying() && !resumes()) abandonFocus();
    }

    private void focusChanged(int change) {
        MediaPlayer p = player;
        if (change == AudioManager.AUDIOFOCUS_GAIN) {
            hasFocus = true;
            interrupted = false;
            if (p != null && prepared && !paused && !p.isPlaying()) {
                p.start();
                applySpeed(p);
                playingChanged();
            }
        } else if (change == AudioManager.AUDIOFOCUS_LOSS) {
            // Gone for good: paused as by the controller, until the
            // `paused` prop changes or the controller plays it.
            hasFocus = false;
            interrupted = false;
            if (p != null && prepared && p.isPlaying()) p.pause();
            paused = true;
        } else {
            // Lost for a while (a call, a navigation prompt): back on GAIN.
            interrupted = true;
            if (p != null && prepared && p.isPlaying()) p.pause();
        }
        keepAwake();
    }

    private void abandonFocus() {
        if (focusRequest == null) return;
        hasFocus = false;
        interrupted = false;
        AudioManager manager = (AudioManager) getContext().getSystemService(Context.AUDIO_SERVICE);
        if (manager != null) manager.abandonAudioFocusRequest(focusRequest);
    }

    /**
     * Deleted while its page still shows leaving ({@link Mounter#dropKept}): it stays drawn until it is taken down,
     * stopped on the frame it shows and silent, as the app is done with it. One still loading stays as it is.
     */
    void silence() {
        silenced = true;
        removeCallbacks(progress);
        paused = true;
        muted = true;
        repeat = false;
        removeController();
        MediaPlayer p = player;
        if (p != null && prepared) {
            p.setVolume(0, 0);
            if (p.isPlaying()) p.pause();
        }
        playingChanged();
    }

    void destroy() {
        host.videos.remove(this);
        if (controller != null) controller.hide();
        release();
        abandonFocus();
        if (surface != null) {
            surface.release();
            surface = null;
        }
    }

    // --- TextureView.SurfaceTextureListener ------------------------------------

    @Override
    public void onSurfaceTextureAvailable(SurfaceTexture st, int width, int height) {
        surface = new Surface(st);
        if (player != null) player.setSurface(surface);
        fit();
    }

    @Override
    public void onSurfaceTextureSizeChanged(SurfaceTexture st, int width, int height) {
        fit();
    }

    @Override
    public boolean onSurfaceTextureDestroyed(SurfaceTexture st) {
        if (player != null) player.setSurface(null);
        if (surface != null) {
            surface.release();
            surface = null;
        }
        return true;
    }

    @Override
    public void onSurfaceTextureUpdated(SurfaceTexture st) {
        framed = true;
        if (posterVisible) hidePoster();
    }

    // --- MediaController.MediaPlayerControl ------------------------------------
    // The controller plays and pauses the player directly; JS learns about it
    // only through progress (like the native controls on Apple).

    @Override
    public void start() {
        if (player != null && prepared) {
            if (waits()) {
                paused = false;
                waiting = true;
                return;
            }
            paused = false;
            play(player);
            removeCallbacks(progress);
            if (!paused && !waiting) post(progress);
            playingChanged();
        }
    }

    @Override
    public void pause() {
        if (player != null && prepared) player.pause();
        paused = true;
        playingChanged();
    }

    @Override
    public int getDuration() {
        return player != null && prepared ? player.getDuration() : 0;
    }

    @Override
    public int getCurrentPosition() {
        return player != null && prepared ? player.getCurrentPosition() : 0;
    }

    @Override
    public void seekTo(int pos) {
        if (player != null && prepared && seekable(player)) player.seekTo(pos);
    }

    @Override
    public boolean isPlaying() {
        return player != null && prepared && player.isPlaying();
    }

    @Override
    public int getBufferPercentage() {
        return 0;
    }

    @Override
    public boolean canPause() {
        return true;
    }

    @Override
    public boolean canSeekBackward() {
        return true;
    }

    @Override
    public boolean canSeekForward() {
        return true;
    }

    @Override
    public int getAudioSessionId() {
        return player != null ? player.getAudioSessionId() : 0;
    }
}
