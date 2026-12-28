package com.longbridge.nsh;

import android.animation.TimeInterpolator;
import android.animation.ValueAnimator;
import android.view.animation.AccelerateDecelerateInterpolator;
import android.view.animation.AnimationUtils;
import java.util.ArrayList;

/**
 * How the software keyboard moves, for what makes room for it ({@code LayoutCurve::Keyboard}, curve 5). From Android 11
 * on, where the system tells of each frame ({@link KeyboardAnimation}), the animators on its curve are where the
 * keyboard is: some systems move it on another curve, and for longer, than they say. Without that, they run on its curve
 * for its duration.
 */
final class KeyboardMotion {
    /** The keyboard's curve; while the keyboard moves, how far it has come, whatever the time. */
    static final class Curve implements TimeInterpolator {
        final TimeInterpolator timed;
        /** 0 to 1; negative: by the time. */
        private float moved = -1;
        /** The motion that this one, cancelled, went on with. */
        private Curve next;

        private Curve(TimeInterpolator timed) {
            this.timed = timed != null ? timed : new AccelerateDecelerateInterpolator();
        }

        @Override
        public float getInterpolation(float input) {
            if (next != null) return next.getInterpolation(input);
            return moved < 0 ? timed.getInterpolation(input) : input < 1 ? moved : 1;
        }
    }

    /** Of the last motion, or the one under way. */
    Curve curve = new Curve(null);
    long duration = 250;
    /** When it started ({@link AnimationUtils#currentAnimationTimeMillis}). */
    private long start = Long.MIN_VALUE;
    /** From {@link #prepare} to {@link #end}. */
    private boolean moving;
    /** From {@link #begin} on. */
    private boolean begun;
    /** Whether the keyboard comes, or goes. */
    private boolean comes;
    private ArrayList<ValueAnimator> followers = new ArrayList<>();
    /** What followed a motion that was cancelled, on which curve, how far that was, whether it had begun, and when. */
    private ArrayList<ValueAnimator> cut = new ArrayList<>();
    private Curve cutCurve;
    private float cutMoved;
    private boolean cutBegun;
    private long cutAt;
    /** Whether {@link #cut} waits for the motion under way to begin. */
    private boolean held;
    /** The system starts a motion over in the frame it cancels it, or the next (ms). */
    private static final long AT_ONCE = 50;

    /** The keyboard is about to move, a frame or more from now, on {@code timed} for {@code duration} ms. */
    void prepare(TimeInterpolator timed, long duration) {
        end();
        curve = new Curve(timed);
        curve.moved = 0;
        this.duration = duration;
        start = AnimationUtils.currentAnimationTimeMillis();
        moving = true;
        begun = false;
        held = cutCurve != null && start - cutAt < AT_ONCE;
        if (held) {
            cutCurve.moved = cutMoved;
            for (ValueAnimator a : cut) if (a.isRunning()) hold(a);
        } else {
            cutCurve = null;
            cut.clear();
        }
    }

    /**
     * The motion starts. The system may cancel one and start it over at once (a keyboard shown again): what followed the
     * first waits where it is, and goes on with the second.
     */
    void begin(boolean comes) {
        if (!moving) return;
        if (held && (!cutBegun || comes == this.comes)) {
            goOn();
        } else if (held) {
            // It turned around: what is on the way there has only the time to go by.
            held = false;
            cutCurve.moved = -1;
            for (ValueAnimator a : cut) if (a.isRunning()) align(a);
            cutCurve = null;
            cut.clear();
        }
        this.comes = comes;
        begun = true;
    }

    /** From {@link #prepare} to {@link #end}. */
    boolean moving() {
        return moving;
    }

    /** What waited follows the motion under way. Its curve leads to this one's: some are on this one already. */
    private void goOn() {
        held = false;
        cutCurve.next = curve;
        for (ValueAnimator a : cut) if (a.isRunning()) follow(a);
        cutCurve = null;
        cut.clear();
    }

    /**
     * A frame of the motion: the keyboard has come {@code moved} (0 to 1) of its way. The system tells after the frame's
     * animators ran, so they run again.
     */
    void move(float moved) {
        if (!moving) return;
        if (curve.moved == 0) start = AnimationUtils.currentAnimationTimeMillis();
        curve.moved = Math.max(0, Math.min(moved, 1));
        for (int i = followers.size() - 1; i >= 0; i--) {
            if (followers.get(i).isRunning()) hold(followers.get(i));
            else followers.remove(i);
        }
    }

    /** Puts {@code a} where its curve is, its own time starting over: it must not end before the keyboard does. */
    private static void hold(ValueAnimator a) {
        a.setCurrentPlayTime(0);
    }

    /** The keyboard is there, or its motion was cancelled. */
    void end() {
        if (!moving) return;
        if (held) goOn();
        moving = false;
        ArrayList<ValueAnimator> left = followers;
        followers = new ArrayList<>();
        if (curve.moved > 0.999f) {
            for (ValueAnimator a : left) if (a.isRunning()) a.end();
        } else {
            // They have only the time to go by.
            cutMoved = curve.moved;
            curve.moved = -1;
            for (ValueAnimator a : left) if (a.isRunning()) align(a);
            cut = left;
            cutCurve = curve;
            cutBegun = begun;
            cutAt = AnimationUtils.currentAnimationTimeMillis();
        }
        curve = new Curve(curve.timed);
    }

    /**
     * {@code a}, on {@link #curve} and just started, moves with the keyboard, or as if it had started when the keyboard
     * did: the engine thread answers the insets a frame or more after the system dispatched them.
     */
    void follow(ValueAnimator a) {
        if (moving && a.getStartDelay() == 0) {
            followers.add(a);
            hold(a);
        } else {
            align(a);
        }
    }

    private void align(ValueAnimator a) {
        long elapsed = AnimationUtils.currentAnimationTimeMillis() - start - a.getStartDelay();
        if (elapsed > 0 && elapsed < a.getDuration()) a.setCurrentPlayTime(elapsed);
    }
}
