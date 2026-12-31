package com.longbridge.nsh;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.ClipData;
import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Intent;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

/**
 * What a pick ({@code Picker}) takes of the picker's answer. The picker is any app that takes the intent, so a URI that
 * names this app's files (a {@code file:} path, its own provider) or content of another app the picker did not grant is
 * left out, alone or among others. Content the picker grants is picked, and so is what the system records no grant for:
 * content anyone may read and, before Android 10, a photo once the app may read the photos. The answers are made up here
 * ({@link Instrumentation.ActivityMonitor}); the other app is the second package of {@code tests/picker-grants}.
 *
 * <pre>
 * python3 crates/nsh-platform-android/tests/picker-grants/run.py
 * </pre>
 */
public final class PickerGrantsRegression extends Instrumentation {
    private static final String OTHER = "content://com.longbridge.nsh.pickerchecks.other.";

    private final StringBuilder failures = new StringBuilder();
    /** What the picker answers with. */
    private volatile Intent answer;
    private HostActivity host;
    private Uri photo;

    @Override public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        int status = Activity.RESULT_OK;
        try {
            addMonitor(new ActivityMonitor() {
                @Override public ActivityResult onStartActivity(Intent intent) {
                    String action = String.valueOf(intent.getAction());
                    return action.contains("PICK") || action.contains("GET_CONTENT") || action.contains("OPEN_DOCUMENT")
                            ? new ActivityResult(Activity.RESULT_OK, answer) : null;
                }
            });
            host = (HostActivity) startActivitySync(new Intent(getTargetContext(), HostActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            waitForIdleSync();

            File secret = new File(getTargetContext().getFilesDir(), "own.txt");
            Files.write(secret.toPath(), "own".getBytes(StandardCharsets.UTF_8));
            Uri path = Uri.fromFile(secret);
            Uri own = FilesProvider.uriFor(getTargetContext(), secret);
            Uri granted = Uri.parse(OTHER + "granted/granted.txt");
            Uri guarded = Uri.parse(OTHER + "guarded/guarded.txt");
            Uri open = Uri.parse(OTHER + "public/public.txt");
            // The system records none of the second: the app may read it without one.
            for (Uri uri : new Uri[] {granted, open}) {
                getTargetContext().getContentResolver().call(open, "grant", uri.toString(), null);
            }

            photo = Build.VERSION.SDK_INT < 29 ? photo() : null;

            for (boolean files : new boolean[] {false, true}) {
                String kind = files ? "files: " : "images: ";
                expect(kind + "a file: path", files, single(path));
                expect(kind + "the app's own provider", files, single(own));
                expect(kind + "content the picker did not grant", files, single(guarded));
                expect(kind + "content the picker granted", files, single(granted), "granted.txt");
                expect(kind + "content anyone may read", files, single(open), "public.txt");
                if (photo != null) expect(kind + "a photo the app may read", files, single(photo), "nsh-pick.png");
                expect(kind + "several", files, clip(path, granted, own, open, guarded), "granted.txt", "public.txt");
                expect(kind + "an item without a URI", files, text(), new String[0]);
            }
            expectVideo("a file: path", single(path), null);
            expectVideo("the app's own provider", clip(own), null);
            expectVideo("content the picker did not grant", single(guarded), null);
            expectVideo("content the picker granted", clip(guarded, granted, open), "granted.txt");
            expectVideo("an answer without a URI", text(), null);
            expectVideo("no answer", null, null);
            if (failures.length() > 0) throw new AssertionError(failures.toString());
            result.putString("stream", "PickerGrantsRegression: PASS\n");
        } catch (Throwable error) {
            result.putString("stream", "PickerGrantsRegression: FAIL " + android.util.Log.getStackTraceString(error));
            status = Activity.RESULT_CANCELED;
        } finally {
            if (photo != null) getTargetContext().getContentResolver().delete(photo, null, null);
            if (host != null) runOnMainSync(host::finish);
        }
        finish(status, result);
    }

    /** A photo of the system's MediaStore, which the app may read and write here ({@code run.py} grants it). */
    private Uri photo() throws IOException {
        ContentValues values = new ContentValues();
        values.put(MediaStore.MediaColumns.DISPLAY_NAME, "nsh-pick.png");
        values.put(MediaStore.MediaColumns.MIME_TYPE, "image/png");
        Uri photo = getTargetContext().getContentResolver().insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values);
        try (OutputStream out = getTargetContext().getContentResolver().openOutputStream(photo)) {
            Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, out);
        }
        return photo;
    }

    private static Intent single(Uri uri) {
        return new Intent().setData(uri);
    }

    private static Intent clip(Uri... uris) {
        ClipData clip = ClipData.newRawUri(null, uris[0]);
        for (int i = 1; i < uris.length; i++) clip.addItem(new ClipData.Item(uris[i]));
        Intent intent = new Intent();
        intent.setClipData(clip);
        return intent;
    }

    private static Intent text() {
        Intent intent = new Intent();
        intent.setClipData(ClipData.newPlainText(null, "text"));
        return intent;
    }

    /** A pick the picker answers with {@code data} takes the files named {@code want}, in this order. */
    private void expect(String name, boolean files, Intent data, String... want) throws Exception {
        answer = data;
        for (File old : picks()) delete(old);
        AtomicInteger answers = new AtomicInteger();
        AtomicReference<Throwable> failed = new AtomicReference<>();
        runOnMainSync(() -> {
            try {
                host.view.mounter().sends = what -> answers.incrementAndGet();
                Picker.Request request = new Picker.Request();
                request.limit = 10;
                request.files = files;
                // Copies what it picks to the cache, where the test sees it.
                request.paths = host.view.mounter();
                request.view = host.view;
                Picker.show(host, request);
            } catch (Throwable error) {
                failed.set(error);
            }
        });
        if (failed.get() != null) throw new AssertionError(name, failed.get());
        long end = SystemClock.uptimeMillis() + 10_000;
        while (answers.get() == 0) {
            if (SystemClock.uptimeMillis() > end) throw new AssertionError(name + ": no answer");
            SystemClock.sleep(20);
        }
        List<String> got = new ArrayList<>();
        for (File pick : picks()) {
            File[] items = pick.listFiles();
            Arrays.sort(items);
            for (File item : items) {
                for (File file : item.listFiles()) got.add(file.getName());
            }
        }
        if (!got.equals(Arrays.asList(want))) {
            failures.append('\n').append(name).append(": picked ").append(got).append(", expected ").append(Arrays.asList(want));
        }
    }

    /** A pick of a video the picker answers with {@code data} opens the file named {@code want}, or none (null). */
    private void expectVideo(String name, Intent data, String want) {
        Object[] opened = PickedVideo.open(data);
        String got = opened.length > 1 ? (String) opened[0] : null;
        if (opened.length > 1) PickedVideo.close((android.content.res.AssetFileDescriptor) opened[1]);
        if (!java.util.Objects.equals(got, want)) {
            failures.append("\nvideo: ").append(name).append(": opened ").append(got).append(", expected ").append(want);
        }
    }

    private File[] picks() {
        File[] picks = getTargetContext().getCacheDir().listFiles((dir, name) -> name.startsWith("nsh-picked-"));
        return picks == null ? new File[0] : picks;
    }

    private static void delete(File file) {
        File[] children = file.listFiles();
        if (children != null) for (File child : children) delete(child);
        file.delete();
    }

    public static final class HostActivity extends Activity {
        NshView view;

        @Override public void onCreate(Bundle state) {
            super.onCreate(state);
            view = new NshView(this);
            setContentView(view);
        }

        @Override protected void onDestroy() {
            if (view != null) view.destroy();
            super.onDestroy();
        }
    }

    /** The other app's content: each URI is a file named by its last segment. */
    public static class OtherFiles extends ContentProvider {
        @Override public boolean onCreate() {
            return true;
        }

        /** Grants the caller the URI {@code uri} of this app. */
        @Override public Bundle call(String method, String uri, Bundle extras) {
            getContext().grantUriPermission(getCallingPackage(), Uri.parse(uri), Intent.FLAG_GRANT_READ_URI_PERMISSION);
            return null;
        }

        @Override public Cursor query(Uri uri, String[] projection, String selection, String[] args, String order) {
            MatrixCursor cursor = new MatrixCursor(new String[] {OpenableColumns.DISPLAY_NAME});
            cursor.addRow(new Object[] {uri.getLastPathSegment()});
            return cursor;
        }

        @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
            try {
                File file = new File(getContext().getCacheDir(), uri.getLastPathSegment());
                Files.write(file.toPath(), uri.toString().getBytes(StandardCharsets.UTF_8));
                return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY);
            } catch (IOException e) {
                throw new FileNotFoundException(e.toString());
            }
        }

        @Override public String getType(Uri uri) {
            return "text/plain";
        }

        @Override public Uri insert(Uri uri, ContentValues values) {
            return null;
        }

        @Override public int delete(Uri uri, String selection, String[] args) {
            return 0;
        }

        @Override public int update(Uri uri, ContentValues values, String selection, String[] args) {
            return 0;
        }
    }

    public static final class GuardedFiles extends OtherFiles {}

    public static final class PublicFiles extends OtherFiles {}
}
