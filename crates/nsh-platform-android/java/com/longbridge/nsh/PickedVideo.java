package com.longbridge.nsh;

import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.res.AssetFileDescriptor;
import android.media.MediaMetadataRetriever;
import android.net.Uri;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.os.ext.SdkExtensions;
import android.provider.MediaStore;
import android.util.Log;
import java.util.List;
import java.util.Locale;

/**
 * A video the user picks for Rust code ({@code nsh::picked_video}): the picker's intent, the video it answers with
 * opened for Rust to copy, and what the system reads of the copy. Which app answers and what it says of the video is
 * not the app's to trust: its content is checked as every pick's ({@link Picker#picked}), and the size, duration and
 * type are read from the copy.
 */
final class PickedVideo {
    private static final String TAG = "nsh";

    private PickedVideo() {}

    /** The system's Photo Picker with one of the videos to pick, else a document picker for videos. */
    static Intent intent() {
        // Checked as Picker.show does, here where lint sees the guard.
        Intent intent = Build.VERSION.SDK_INT >= 33 || (Build.VERSION.SDK_INT >= 30
                && SdkExtensions.getExtensionVersion(Build.VERSION_CODES.R) >= 2)
                ? new Intent(MediaStore.ACTION_PICK_IMAGES)
                : new Intent(Intent.ACTION_GET_CONTENT).addCategory(Intent.CATEGORY_OPENABLE);
        return intent.setType("video/*");
    }

    /**
     * Opens the video the picker answered {@code data} with: {@code [name, AssetFileDescriptor, int[] {descriptor},
     * long[] {offset, length}, directory]}, its length -1 when its provider tells none, and the directory for the copy.
     * The caller closes it ({@link #close}). {@code [why]} when there is none. Not on the UI thread: a provider may
     * fetch the video first.
     */
    static Object[] open(Intent data) {
        Context context = Permissions.application();
        if (context == null) return new Object[] {"no NshView was made yet"};
        try {
            List<Uri> uris = Picker.picked(context, Picker.uris(data));
            if (uris.isEmpty()) return new Object[] {"the picker gave no video the app may read"};
            ContentResolver resolver = context.getContentResolver();
            Uri uri = uris.get(0);
            String name = Picker.displayName(resolver, uri);
            AssetFileDescriptor file = resolver.openAssetFileDescriptor(uri, "r");
            if (file == null) return new Object[] {"its provider gave no file"};
            return new Object[] {name, file, new int[] {file.getParcelFileDescriptor().getFd()},
                    new long[] {file.getStartOffset(), file.getDeclaredLength()},
                    context.getCacheDir().getAbsolutePath()};
        } catch (Exception e) {
            // The provider's own errors cross to this app too.
            Log.w(TAG, "cannot open the picked video", e);
            return new Object[] {"its provider cannot open it: " + e.getMessage()};
        }
    }

    /** Closes {@code file} once it is read: why its provider could not give all of it, or null. */
    static String close(AssetFileDescriptor file) {
        try (file) {
            // A provider that writes to a pipe can say that it failed; the pipe just ends.
            file.getParcelFileDescriptor().checkError();
            return null;
        } catch (java.io.IOException e) {
            Log.w(TAG, "the picked video was not read whole", e);
            return "its provider failed: " + e.getMessage();
        }
    }

    /**
     * The video in the open file {@code fd}: {@code [type, long[] {width, height, milliseconds}]}, its size as it shows
     * and 0 for a duration the file does not tell; null when the system finds no video in it. Any thread but the UI
     * thread.
     */
    static Object[] measure(int fd) {
        MediaMetadataRetriever video = new MediaMetadataRetriever();
        try (ParcelFileDescriptor file = ParcelFileDescriptor.fromFd(fd)) {
            video.setDataSource(file.getFileDescriptor());
            long width = number(video, MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH);
            long height = number(video, MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT);
            if (width <= 0 || height <= 0) return null;
            boolean turned = number(video, MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION) % 180 != 0;
            String type = video.extractMetadata(MediaMetadataRetriever.METADATA_KEY_MIMETYPE);
            return new Object[] {type != null ? type.toLowerCase(Locale.ROOT) : "",
                    new long[] {turned ? height : width, turned ? width : height,
                            Math.max(0, number(video, MediaMetadataRetriever.METADATA_KEY_DURATION))}};
        } catch (Exception e) {
            Log.w(TAG, "cannot read the picked video", e);
            return null;
        } finally {
            try {
                video.release();
            } catch (Exception e) {
                Log.w(TAG, "cannot release the reader of a picked video", e);
            }
        }
    }

    /** The number {@code key} of {@code video} says; 0 when it says none. */
    private static long number(MediaMetadataRetriever video, int key) {
        String value = video.extractMetadata(key);
        try {
            return value != null ? Long.parseLong(value) : 0;
        } catch (NumberFormatException e) {
            return 0;
        }
    }
}
