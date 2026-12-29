package com.longbridge.nsh;

/**
 * Predictive-back preview for a modal window: how far its panel follows
 * the back gesture under way. The system reports the gesture's
 * {@code progress} (0 to 1); the panel moves down and shrinks a little
 * as it nears completion, so a released gesture reads as the close it is
 * about to run, and a cancelled one settles back ({@link #release}). The
 * backdrop behind the panel does not follow (see {@link #panels}).
 *
 * <p>The mapping is the reference sheet preview's: the travel is eased by
 * a square root of the progress, reaching {@link #TRAVEL_DP}dp down at
 * full progress, shrunk by {@link #SHRINK}, dimmed by {@link #DIM}. A fade
 * presentation (a centered card, `ModalHost` animation 1) travels
 * {@link #FADE_TRAVEL} as far and does not shrink.
 *
 * <p>Plain values, no Android types, so the mapping is tested without a
 * device ({@code ModalBackPreviewTest}).
 */
final class ModalBackPreview {
    /** How far the content follows the finger down, in dp, at full progress. */
    static final float TRAVEL_DP = 58f;
    /** A fade presentation's share of the travel (a card moves less). */
    static final float FADE_TRAVEL = 0.4f;
    /** How far the content shrinks at full progress (about its bottom edge). */
    static final float SHRINK = 0.05f;
    /** How far the content dims at full progress. */
    static final float DIM = 0.10f;

    /** How long a gesture's end takes to settle back to rest, in ms. */
    static final long SETTLE_MS = 200;
    /**
     * How long a completed gesture's panel stays where the finger left it for
     * the app to close it, in ms: the press goes to the app and the exit comes
     * back a few frames later. Also how long after the exit's last move.
     */
    static final long HOLD_MS = 100;

    private float eased;
    /** The follow the settle starts from, when it starts, and how long it waits. */
    private float from;
    private long settleAt, hold;
    private boolean leaving;

    /** The gesture started or moved: follow it at `progress` (clamped to 0..1). */
    void follow(float progress) {
        float p = progress < 0 ? 0 : progress > 1 ? 1 : progress;
        eased = (float) Math.sqrt(p);
    }

    /** The eased follow: 0 at rest, 1 at full progress. */
    float eased() {
        return eased;
    }

    /** The gesture ended: from `now` (ms) the follow stays for `hold` ms, then settles to rest. */
    void release(long now, long hold) {
        from = eased;
        settleAt = now + hold;
        this.hold = hold;
        leaving = false;
    }

    /**
     * The core moved a panel itself while the released follow shows over it.
     * Down after a completed gesture is a sheet's exit: it goes on from where
     * the sheet shows, so the follow stays as it is. Any other way (a side
     * sheet's exit, a sheet opened again) the follow settles meanwhile, as
     * after a cancelled gesture.
     */
    void moved(long now, boolean down) {
        if (down && hold > 0) {
            release(now, hold);
            leaving = true;
        } else {
            settleAt = Math.min(settleAt, now);
            leaving = false;
        }
    }

    /** Whether the panel is on its way out, from where the follow holds it. */
    boolean leaving() {
        return leaving;
    }

    /** The follow at `now` (ms) after its release; false once it is at rest. */
    boolean settle(long now) {
        if (now < settleAt) return true;
        float t = Math.min(1f, (now - settleAt) / (float) SETTLE_MS);
        // Slow at both ends, as a ValueAnimator's default.
        eased = t == 1f ? 0 : from * (float) (0.5 + Math.cos(t * Math.PI) / 2);
        return t < 1f;
    }

    /** Whether nothing follows: at rest, nothing to settle. */
    boolean atRest() {
        return eased == 0;
    }

    /** Back to rest at once. */
    void reset() {
        eased = 0;
        leaving = false;
    }

    /** How far down the content sits, in px at `density`, for this follow. */
    float translationY(float density, boolean fade) {
        return TRAVEL_DP * (fade ? FADE_TRAVEL : 1f) * eased * density;
    }

    /** How far the content shrinks: a fade presentation does not shrink. */
    float scale(boolean fade) {
        return fade ? 1f : 1f - SHRINK * eased;
    }

    /** The panel's alpha under this follow. */
    float alpha() {
        return 1f - DIM * eased;
    }

    /**
     * One property of a panel while the preview shows over it: the value the
     * panel has without the preview (a sheet resting at a detent is held there
     * by its translation), and the one the preview last wrote. A value other
     * than the one written came from the core, and is the panel's own from
     * there: the preview goes on from it, and leaves it as it ends.
     */
    static final class Held {
        private float rest;
        private float written;

        /** The property is at `now`, with no preview over it. */
        Held(float now) {
            rest = now;
            written = now;
        }

        /** The panel's own value, as last asked. */
        float rest() {
            return rest;
        }

        /** The panel's own value, the property being at `now`. */
        float rest(float now) {
            if (now != written) rest = written = now;
            return rest;
        }

        /** The preview writes `value`. */
        float write(float value) {
            written = value;
            return value;
        }

        /** Whether the core has written the property since the preview last did. */
        boolean takenOver(float now) {
            return now != written;
        }
    }

    /**
     * Which of the modal root's children the preview transforms, given each
     * child's bounds against the root's (`rootW` by `rootH`). The presented
     * layers put the full-bounds backdrop first, behind the panel
     * (`vec![backdrop, panel]` in Sheet and Dialog alike), so it stays fixed
     * and everything after it follows; with no such first child the content
     * itself follows; a lone full-bounds child is ambiguous — a backdrop with
     * nothing over it, or full-screen content -- so nothing follows rather
     * than moving a scrim by itself.
     *
     * <p>Panels anchored to a side (starting at the top edge and touching
     * exactly one horizontal side) or to the top edge (starting at the top
     * edge, full width, and ending above the bottom) get no downward preview,
     * so drawers, side sheets, and top sheets are neither pulled down nor
     * overwritten at rest.
     */
    static boolean[] panels(int[] left, int[] top, int[] right, int[] bottom, int rootW, int rootH) {
        int n = left.length;
        boolean[] panels = new boolean[n];
        if (n == 0 || rootW <= 0 || rootH <= 0) return panels;
        boolean firstFull = left[0] <= 0 && top[0] <= 0 && right[0] >= rootW && bottom[0] >= rootH;
        if (n == 1 && firstFull) return panels;
        int first = firstFull ? 1 : 0;
        for (int i = first; i < n; i++) {
            boolean sidePanel = top[i] <= 0 && (left[i] <= 0) != (right[i] >= rootW);
            boolean topPanel = top[i] <= 0 && bottom[i] < rootH && left[i] <= 0 && right[i] >= rootW;
            panels[i] = !sidePanel && !topPanel;
        }
        return panels;
    }
}
