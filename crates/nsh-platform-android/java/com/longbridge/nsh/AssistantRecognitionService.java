package com.longbridge.nsh;

import android.content.Intent;
import android.speech.RecognitionService;
import android.speech.SpeechRecognizer;

/**
 * Placeholder speech recognizer named by the assistant metadata.
 *
 * <p>Android's assistant role validator requires the voice interaction
 * service XML to point at a {@code RecognitionService}; omitting it makes
 * some builds drop the app from the assistant picker entirely. An invocation
 * here is typed and screened, not spoken, so this forwards nothing and
 * reports that listening is unavailable instead of failing to bind.
 */
public final class AssistantRecognitionService extends RecognitionService {
    /** Created by the system from the manifest. */
    public AssistantRecognitionService() {}

    @Override
    protected void onStartListening(Intent recognizerIntent, Callback listener) {
        try {
            listener.error(SpeechRecognizer.ERROR_CLIENT);
        } catch (Throwable ignored) {
            // The client may already be gone.
        }
    }

    @Override
    protected void onStopListening(Callback listener) {
        // Nothing was started.
    }

    @Override
    protected void onCancel(Callback listener) {
        // Nothing was started.
    }
}
