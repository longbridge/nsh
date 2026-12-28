package com.longbridge.nsh;

import android.annotation.TargetApi;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsAnimation;
import java.util.List;

/**
 * The keyboard's motion for Android 11+ (only loaded there, so that
 * {@code NshView} verifies without these types on older versions). The
 * system tells it to the window the keyboard is over alone: the app's, or a
 * dialog's ({@link ModalHost}).
 */
@TargetApi(30)
final class KeyboardAnimation {
    private KeyboardAnimation() {}

    static void install(View view, Mounter mounter) {
        view.setWindowInsetsAnimationCallback(new WindowInsetsAnimation.Callback(
                WindowInsetsAnimation.Callback.DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
            /** The motion {@code mounter} was told of. */
            private WindowInsetsAnimation moving;
            /** The keyboard's height at its two ends (px), and whether it comes or goes. */
            private int hidden, shown;
            private boolean started, comes;

            @Override
            public void onPrepare(WindowInsetsAnimation animation) {
                // Before the end state's insets are applied.
                if ((animation.getTypeMask() & WindowInsets.Type.ime()) == 0) return;
                // A move a gesture drives has no duration (-1): the back
                // swipe that dismisses the keyboard (predictive back). The
                // last timed move's curve and duration stay: an animator
                // given -1 throws.
                if (animation.getDurationMillis() < 0) return;
                mounter.host.keyboardDuration = animation.getDurationMillis();
                mounter.keyboardMotion.prepare(animation.getInterpolator(), mounter.host.keyboardDuration);
                moving = animation;
                mounter.keyboardMotionIn = view;
                mounter.keyboardComing = 0;
            }

            @Override
            public WindowInsetsAnimation.Bounds onStart(WindowInsetsAnimation animation, WindowInsetsAnimation.Bounds bounds) {
                if (animation == moving) {
                    hidden = bounds.getLowerBound().bottom;
                    shown = bounds.getUpperBound().bottom;
                    started = false;
                }
                return bounds;
            }

            @Override
            public WindowInsets onProgress(WindowInsets insets, List<WindowInsetsAnimation> running) {
                if (moving != null && running.contains(moving) && shown > hidden) {
                    float up = (insets.getInsets(WindowInsets.Type.ime()).bottom - hidden) / (float) (shown - hidden);
                    if (!started) {
                        started = true;
                        // From where it starts: the insets' own word on it can be a step behind.
                        comes = up < 0.5f;
                        mounter.keyboardMotion.begin(comes);
                    }
                    mounter.keyboardMotion.move(comes ? up : 1 - up);
                }
                return insets;
            }

            @Override
            public void onEnd(WindowInsetsAnimation animation) {
                if (animation != moving) return;
                moving = null;
                mounter.keyboardMotion.end();
                if (mounter.keyboardDoubted) {
                    mounter.keyboardDoubted = false;
                    view.requestApplyInsets();
                }
            }
        });
    }
}
