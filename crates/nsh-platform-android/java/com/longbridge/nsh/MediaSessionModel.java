package com.longbridge.nsh;

import java.nio.ByteBuffer;
import java.util.Objects;

/**
 * The state {@code encode.rs} sends for {@code MediaSession} (command opcode 71), kept free of Android types so its
 * protocol decoding, compact action layout and teardown rules are tested on the plain JDK
 * ({@code MediaSessionModelTest}).
 */
final class MediaSessionModel {
    static final int STATE_NONE = 0;
    static final int STATE_PLAYING = 1;
    static final int STATE_PAUSED = 2;

    private static final String[] NO_ACTIONS = new String[0];

    String title;
    String artist;
    String album;
    int playbackState = STATE_NONE;
    boolean canPlay;
    boolean canPause;
    boolean canStop;
    boolean canSkipNext;
    boolean canSkipPrevious;
    boolean canSeekTo;
    boolean canSeekBackward;
    boolean canSeekForward;
    boolean hasPosition;
    double durationSec;
    double playbackRate = 1.0;
    double positionSec;

    /**
     * Reads one sub-command after opcode 71 ({@code encode.rs} {@code Command::MediaSession}) and returns whether the
     * session state changed.
     */
    boolean apply(ByteBuffer b, Object[] objects) {
        switch (b.getInt()) {
            case 0: {
                if (title == null && artist == null && album == null) return false;
                title = null;
                artist = null;
                album = null;
                return true;
            }
            case 1: {
                String nextTitle = (String) objects[b.getInt()];
                String nextArtist = optString(b, objects);
                String nextAlbum = optString(b, objects);
                if (Objects.equals(title, nextTitle)
                        && Objects.equals(artist, nextArtist)
                        && Objects.equals(album, nextAlbum)) {
                    return false;
                }
                title = nextTitle;
                artist = nextArtist;
                album = nextAlbum;
                return true;
            }
            case 2: {
                int next = b.getInt();
                if (next < STATE_NONE || next > STATE_PAUSED) next = STATE_NONE;
                if (playbackState == next) return false;
                playbackState = next;
                return true;
            }
            case 3: {
                boolean nextPlay = b.getInt() != 0;
                boolean nextPause = b.getInt() != 0;
                boolean nextStop = b.getInt() != 0;
                boolean nextSkipNext = b.getInt() != 0;
                boolean nextSkipPrevious = b.getInt() != 0;
                boolean nextSeekTo = b.getInt() != 0;
                boolean nextSeekBackward = b.getInt() != 0;
                boolean nextSeekForward = b.getInt() != 0;
                if (canPlay == nextPlay && canPause == nextPause && canStop == nextStop
                        && canSkipNext == nextSkipNext && canSkipPrevious == nextSkipPrevious
                        && canSeekTo == nextSeekTo && canSeekBackward == nextSeekBackward
                        && canSeekForward == nextSeekForward) return false;
                canPlay = nextPlay;
                canPause = nextPause;
                canStop = nextStop;
                canSkipNext = nextSkipNext;
                canSkipPrevious = nextSkipPrevious;
                canSeekTo = nextSeekTo;
                canSeekBackward = nextSeekBackward;
                canSeekForward = nextSeekForward;
                return true;
            }
            case 4: {
                if (!hasPosition) return false;
                hasPosition = false;
                durationSec = 0.0;
                playbackRate = 1.0;
                positionSec = 0.0;
                return true;
            }
            case 5: {
                double nextDuration = b.getDouble();
                double nextRate = b.getDouble();
                double nextPosition = b.getDouble();
                if (hasPosition
                        && Double.doubleToLongBits(durationSec) == Double.doubleToLongBits(nextDuration)
                        && Double.doubleToLongBits(playbackRate) == Double.doubleToLongBits(nextRate)
                        && Double.doubleToLongBits(positionSec) == Double.doubleToLongBits(nextPosition)) {
                    return false;
                }
                hasPosition = true;
                durationSec = nextDuration;
                playbackRate = nextRate;
                positionSec = nextPosition;
                return true;
            }
            default:
                return false;
        }
    }

    private static String optString(ByteBuffer b, Object[] objects) {
        int i = b.getInt();
        return i >= 0 ? (String) objects[i] : null;
    }

    void clear() {
        title = null;
        artist = null;
        album = null;
        playbackState = STATE_NONE;
        canPlay = false;
        canPause = false;
        canStop = false;
        canSkipNext = false;
        canSkipPrevious = false;
        canSeekTo = false;
        canSeekBackward = false;
        canSeekForward = false;
        hasPosition = false;
        durationSec = 0.0;
        playbackRate = 1.0;
        positionSec = 0.0;
    }

    /** Whether the app currently claims an OS {@code MediaSession}. */
    boolean active() {
        return title != null || playbackState != STATE_NONE || hasPosition || canPlay || canPause
                || canStop || canSkipNext || canSkipPrevious || canSeekTo || canSeekBackward
                || canSeekForward;
    }

    /**
     * Whether the {@code Notification.MediaStyle} card should be posted: registering action handlers alone before any
     * metadata or playback state is set claims media buttons without showing a blank notification card.
     */
    boolean showsNotification() {
        return title != null || playbackState != STATE_NONE;
    }

    /** Whether {@code action} has a registered JS/Rust handler right now. */
    boolean accepts(String action) {
        if ("play".equals(action)) return canPlay;
        if ("pause".equals(action)) return canPause;
        if ("stop".equals(action)) return canStop;
        if ("nexttrack".equals(action)) return canSkipNext;
        if ("previoustrack".equals(action)) return canSkipPrevious;
        if ("seekto".equals(action)) return canSeekTo;
        if ("seekbackward".equals(action)) return canSeekBackward;
        if ("seekforward".equals(action)) return canSeekForward;
        return false;
    }

    /** Duration in milliseconds when position state is set, or {@code -1} when absent. */
    long durationMs() {
        return hasPosition ? Math.round(durationSec * 1000.0) : -1L;
    }

    /** Position in milliseconds when position state is set, or {@code -1} ({@code PLAYBACK_POSITION_UNKNOWN}). */
    long positionMs() {
        return hasPosition ? Math.round(positionSec * 1000.0) : -1L;
    }

    /** Playback speed for {@code PlaybackState.Builder.setState}. */
    float playbackSpeed(boolean playing) {
        if (!playing) return 0.0f;
        return hasPosition ? (float) playbackRate : 1.0f;
    }

    /** The notification's secondary line ({@code artist}, {@code album}, or {@code artist · album}), or {@code ""}. */
    String subtitle() {
        boolean hasArtist = artist != null && !artist.isEmpty();
        boolean hasAlbum = album != null && !album.isEmpty();
        if (hasArtist && hasAlbum) return artist + " \u00b7 " + album;
        if (hasArtist) return artist;
        if (hasAlbum) return album;
        return "";
    }

    /**
     * Compact view shows the first three actions. Keep stop last so it only moves to the expanded
     * view when previous, play/pause and next are all available.
     */
    String[] notificationActions() {
        String primary = null;
        if (playbackState == STATE_PLAYING) {
            if (canPause) primary = "pause";
            else if (canPlay) primary = "play";
        } else {
            if (canPlay) primary = "play";
            else if (canPause) primary = "pause";
        }
        int count = (canSkipPrevious ? 1 : 0) + (primary != null ? 1 : 0)
                + (canSkipNext ? 1 : 0) + (canStop ? 1 : 0);
        if (count == 0) return NO_ACTIONS;
        String[] actions = new String[count];
        int i = 0;
        if (canSkipPrevious) actions[i++] = "previoustrack";
        if (primary != null) actions[i++] = primary;
        if (canSkipNext) actions[i++] = "nexttrack";
        if (canStop) actions[i] = "stop";
        return actions;
    }
}
