package com.longbridge.nsh;

import android.os.Bundle;
import android.service.voice.VoiceInteractionSession;
import android.service.voice.VoiceInteractionSessionService;

/**
 * Creates one assist session per invocation. Android binds this service when
 * the user invokes the assistant; the returned session hands the invocation
 * to the app ({@code Application.on("assist")}).
 */
public final class AssistantSessionService extends VoiceInteractionSessionService {
    /** Created by the system from the manifest. */
    public AssistantSessionService() {}

    @Override
    public VoiceInteractionSession onNewSession(Bundle args) {
        return new AssistantSession(this);
    }
}
