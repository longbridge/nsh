package com.longbridge.nsh;

import android.content.ComponentName;
import android.service.voice.VoiceInteractionService;
import android.util.Log;

/**
 * The top-level service Android keeps alive while the app is the selected
 * digital assistant (`android.assistant` in nsh.json).
 *
 * <p>The service itself is intentionally empty: the assistant gesture is
 * turned into an {@link AssistantSession} by {@link AssistantSessionService}.
 * Keeping this class tiny also matters because the system holds it for the
 * whole boot.
 */
public final class AssistantService extends VoiceInteractionService {
    /** Created by the system from the manifest. */
    public AssistantService() {}

    @Override
    public void onReady() {
        super.onReady();
        boolean active = false;
        try {
            active = isActiveService(this, new ComponentName(this, AssistantService.class));
        } catch (Throwable ignored) {
        }
        Log.i("nsh", "voice interaction service ready (active=" + active + ")");
    }
}
