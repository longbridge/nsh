package com.longbridge.nsh;

/**
 * Predictive-back preview for a modal window: how far its panel follows
 * the back gesture under way. The system reports the gesture's
 * {@code progress} (0 to 1); the panel moves down and shrinks a little
 * as it nears completion, so a released gesture reads as the close it is
 * about to run, and a cancelled one settles back (the host animates
 * {@link #setEased} from the gesture's end to rest). The backdrop behind
 * the panel does not follow (see {@link #panels}).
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

    private float eased;

    /** The gesture started or moved: follow it at `progress` (clamped to 0..1). */
    void follow(float progress) {
        float p = progress < 0 ? 0 : progress > 1 ? 1 : progress;
        eased = (float) Math.sqrt(p);
    }

    /** The eased follow: 0 at rest, 1 at full progress. */
    float eased() {
        return eased;
    }

    /** A settle frame's eased follow, on its way from the gesture's end to 0. */
    void setEased(float value) {
        eased = value;
    }

    /** Whether nothing follows: at rest, nothing to settle. */
    boolean atRest() {
        return eased == 0;
    }

    /** Back to rest at once. */
    void reset() {
        eased = 0;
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
     * child's bounds against the root's (`fullBounds[i]` when child <i>i</i>
     * covers the whole root). The presented layers put the full-bounds
     * backdrop first, behind the panel (`vec![backdrop, panel]` in Sheet
     * and Dialog alike), so it stays fixed and everything after it follows;
     * with no such first child the content itself follows; a lone
     * full-bounds child is ambiguous — a backdrop with nothing over it, or
     * full-screen content -- so nothing follows rather than moving a scrim
     * by itself.
     */
    static boolean[] panels(boolean[] fullBounds) {
        boolean[] panels = new boolean[fullBounds.length];
        if (fullBounds.length == 1 && fullBounds[0]) return panels;
        int first = fullBounds.length > 0 && fullBounds[0] ? 1 : 0;
        for (int i = first; i < panels.length; i++) panels[i] = true;
        return panels;
    }
}
