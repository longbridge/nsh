package com.longbridge.nsh;

/**
 * Coverage for {@link Audio.PauseState}: a {@code Pause} command reports
 * {@code "paused"} once for any prior {@code Resume} (even after load failure
 * or completion), while unsolicited OS pauses and repeated pauses never emit
 * spurious acknowledgements. Plain JDK, no Android APIs.
 */
public final class AudioPauseTest {
    public static void main(String[] args) {
        // 1. Idle command pause reports nothing.
        Audio.PauseState state = new Audio.PauseState();
        check("idle command pause does not report", !state.onPause(true, false));

        // 2. Resume followed by loading/playing command pause reports once, then idempotent.
        state = new Audio.PauseState();
        state.onResume();
        check("active command pause reports", state.onPause(true, true));
        check("repeated command pause is silent", !state.onPause(true, false));

        // 3. Resume followed by fail/ended (active = false) + command pause reports once.
        state = new Audio.PauseState();
        state.onResume();
        check("post-fail/ended command pause reports", state.onPause(true, false));
        check("repeated post-fail/ended command pause is silent", !state.onPause(true, false));

        // 4. Resume + OS transient focus pause (command = false, active = true) reports,
        //    then app command pause during the call (command = true, active = false) is silent.
        state = new Audio.PauseState();
        state.onResume();
        check("OS transient focus pause reports", state.onPause(false, true));
        check("app command pause during call is silent", !state.onPause(true, false));

        // 5. OS transient focus pause during call + headphone unplug NoisyAudio
        //    (command = false, active = false) is silent.
        state = new Audio.PauseState();
        state.onResume();
        check("OS transient focus pause reports before unplug", state.onPause(false, true));
        check("headphone unplug while already paused is silent", !state.onPause(false, false));

        // 6. OS focus-gain resume (onResume) + command pause reports.
        state = new Audio.PauseState();
        state.onResume();
        check("initial OS focus pause reports", state.onPause(false, true));
        state.onResume();
        check("command pause after OS focus-gain resume reports", state.onPause(true, true));
        check("subsequent command pause is silent", !state.onPause(true, false));

        System.out.println("AudioPauseTest: PASS");
    }

    private static void check(String what, boolean ok) {
        if (!ok) throw new AssertionError(what);
    }
}
