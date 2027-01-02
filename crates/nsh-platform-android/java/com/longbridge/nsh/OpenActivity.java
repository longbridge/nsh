package com.longbridge.nsh;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;

/**
 * Takes the links, shares and files other apps open the app with ({@code nsh package} writes the filters for them), and
 * hands each on to the activity that runs the app, its parent in the manifest ({@link AppTask}).
 */
public final class OpenActivity extends Activity {
    /** Created by the system from the manifest. */
    public OpenActivity() {}

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        handOn(getIntent());
    }

    /** Another one that comes before this ends, as while the process starts. */
    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        handOn(intent);
    }

    /** Not in {@link #onCreate}: the system gives a finished activity no more intents. */
    @Override
    protected void onResume() {
        super.onResume();
        finish();
    }

    private void handOn(Intent intent) {
        AppTask.handOn(this, getParentActivityIntent(), intent);
        // `finish` reads the extras, which may be of a class the app does not have.
        setIntent(new Intent());
    }
}
