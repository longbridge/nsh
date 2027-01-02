package com.longbridge.nsh;

import java.nio.ByteBuffer;
import java.util.Arrays;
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
    static final int ARTWORK_MAX_SIDE = 512;

    static final class Artwork {
        final String src;
        final String sizes;
        final String type;

        Artwork(String src, String sizes, String type) {
            this.src = src;
            this.sizes = sizes;
            this.type = type;
        }

        @Override
        public boolean equals(Object other) {
            if (this == other) return true;
            if (!(other instanceof Artwork)) return false;
            Artwork o = (Artwork) other;
            return Objects.equals(src, o.src)
                    && Objects.equals(sizes, o.sizes)
                    && Objects.equals(type, o.type);
        }

        @Override
        public int hashCode() {
            return Objects.hash(src, sizes, type);
        }
    }

    private static final String[] NO_ACTIONS = new String[0];
    private static final Artwork[] NO_ARTWORK = new Artwork[0];

    String title;
    String artist;
    String album;
    Artwork[] artwork = NO_ARTWORK;
    String selectedArtworkSrc;
    int playbackState = STATE_NONE;
    boolean canPlay;
    boolean canPause;
    boolean canStop;
    boolean canSkipNext;
    boolean canSkipPrevious;

    /**
     * Reads one sub-command after opcode 71 ({@code encode.rs} {@code Command::MediaSession}) and returns whether the
     * session state changed.
     */
    boolean apply(ByteBuffer b, Object[] objects) {
        switch (b.getInt()) {
            case 0: {
                if (title == null && artist == null && album == null && artwork.length == 0) return false;
                title = null;
                artist = null;
                album = null;
                artwork = NO_ARTWORK;
                selectedArtworkSrc = null;
                return true;
            }
            case 1: {
                String nextTitle = (String) objects[b.getInt()];
                String nextArtist = optString(b, objects);
                String nextAlbum = optString(b, objects);
                int count = Math.max(0, b.getInt());
                Artwork[] nextArtwork = count == 0 ? NO_ARTWORK : new Artwork[count];
                for (int i = 0; i < count; i++) {
                    String src = (String) objects[b.getInt()];
                    String sizes = optString(b, objects);
                    String type = optString(b, objects);
                    nextArtwork[i] = new Artwork(src, sizes, type);
                }
                if (Objects.equals(title, nextTitle)
                        && Objects.equals(artist, nextArtist)
                        && Objects.equals(album, nextAlbum)
                        && Arrays.equals(artwork, nextArtwork)) {
                    return false;
                }
                title = nextTitle;
                artist = nextArtist;
                album = nextAlbum;
                artwork = nextArtwork;
                selectedArtworkSrc = selectArtwork(nextArtwork, ARTWORK_MAX_SIDE);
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
                if (canPlay == nextPlay && canPause == nextPause && canStop == nextStop
                        && canSkipNext == nextSkipNext && canSkipPrevious == nextSkipPrevious) return false;
                canPlay = nextPlay;
                canPause = nextPause;
                canStop = nextStop;
                canSkipNext = nextSkipNext;
                canSkipPrevious = nextSkipPrevious;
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
        artwork = NO_ARTWORK;
        selectedArtworkSrc = null;
        playbackState = STATE_NONE;
        canPlay = false;
        canPause = false;
        canStop = false;
        canSkipNext = false;
        canSkipPrevious = false;
    }

    /**
     * Picks the best non-empty artwork URI for a {@code targetPx} square slot, matching
     * {@code nsh_core::media_session::select_artwork}.
     */
    static String selectArtwork(Artwork[] entries, int targetPx) {
        Artwork bestCovering = null;
        int bestCoveringSide = Integer.MAX_VALUE;
        Artwork bestAny = null;
        Artwork bestSmaller = null;
        int bestSmallerSide = 0;
        Artwork firstUnsized = null;

        for (Artwork entry : entries) {
            if (entry.src == null || entry.src.trim().isEmpty()) continue;
            boolean sawSize = false;
            if (entry.sizes != null) {
                for (String token : entry.sizes.trim().split("\\s+")) {
                    if (token.isEmpty()) continue;
                    if ("any".equalsIgnoreCase(token)) {
                        sawSize = true;
                        if (bestAny == null) bestAny = entry;
                        continue;
                    }
                    int x = token.indexOf('x');
                    if (x < 0) x = token.indexOf('X');
                    if (x > 0 && x + 1 < token.length()) {
                        try {
                            int w = Integer.parseInt(token.substring(0, x));
                            int h = Integer.parseInt(token.substring(x + 1));
                            if (w > 0 && h > 0) {
                                sawSize = true;
                                int side = Math.max(w, h);
                                if (side >= targetPx) {
                                    if (side < bestCoveringSide) {
                                        bestCoveringSide = side;
                                        bestCovering = entry;
                                    }
                                } else if (side > bestSmallerSide) {
                                    bestSmallerSide = side;
                                    bestSmaller = entry;
                                }
                            }
                        } catch (NumberFormatException ignored) {
                        }
                    }
                }
            }
            if (!sawSize && firstUnsized == null) firstUnsized = entry;
        }
        if (bestCovering != null) return bestCovering.src;
        if (bestAny != null) return bestAny.src;
        if (bestSmaller != null) return bestSmaller.src;
        return firstUnsized != null ? firstUnsized.src : null;
    }

    /** Whether the app currently claims an OS {@code MediaSession}. */
    boolean active() {
        return title != null || playbackState != STATE_NONE || canPlay || canPause || canStop
                || canSkipNext || canSkipPrevious;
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
        return false;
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
