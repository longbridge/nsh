package com.longbridge.nsh;

import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.content.Context;
import android.content.res.AssetFileDescriptor;
import android.graphics.BitmapFactory;
import android.net.Uri;
import java.io.File;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.List;
import java.util.Set;

/**
 * {@code Clipboard.readImage} / {@code readFiles}, and the text of a clip: what the clip's content
 * URIs hold. Android's clipboard has no image or file list of its own: apps
 * put {@code content:} URIs on it, which only the focused app may read. The
 * providers behind them are other apps' code: one that refuses or fails
 * leaves its item out.
 */
final class ClipboardReads {
    /** `nsh_core::platform::clipboard::MAX_IMAGE_BYTES`. */
    static final int MAX_IMAGE_BYTES = 48 << 20;

    private ClipboardReads() {}

    /** What is on the clipboard; null when it is empty or may not be read. */
    static ClipData clip(Context context) {
        ClipboardManager board = (ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
        try {
            return board == null ? null : board.getPrimaryClip();
        } catch (RuntimeException e) {
            // Android could not grant the clip's URIs: the app that set it may no longer read them itself.
            android.util.Log.w("nsh", "cannot read the clipboard", e);
            return null;
        }
    }

    /** The clip's {@link #readable} URIs, in order; empty when it holds none or may not be read. */
    private static List<Uri> uris(Context context) {
        List<Uri> out = new ArrayList<>();
        ClipData clip = clip(context);
        if (clip == null) return out;
        Set<String> own = ShareReceiver.ownAuthorities(context);
        for (int i = 0; i < clip.getItemCount(); i++) {
            Uri uri = clip.getItemAt(i).getUri();
            if (uri != null && readable(context, uri, own)) out.add(uri);
        }
        return out;
    }

    /**
     * Whether the app reads {@code uri} of a clip, which any app may have set: another app's content, never a path or
     * a file of the app's own provider ({@link ShareReceiver#foreign}, {@code own} its authorities) but the image the
     * app copied itself ({@link #writeImage}), so that it pastes back.
     */
    static boolean readable(Context context, Uri uri, Set<String> own) {
        if (ShareReceiver.foreign(uri, own)) return true;
        String path = uri.getLastPathSegment();
        return "content".equals(uri.getScheme()) && path != null
                && (context.getPackageName() + ".files").equals(uri.getAuthority())
                && FileRoots.under(new File(path), new File[] {written(context)}) != null;
    }

    /**
     * The text of {@code item}, as {@code coerceToText} gives it (its own, else what its URI holds, a link as it is),
     * but never of a URI that is not {@link #readable} ({@code own}: the app's authorities); null for none.
     */
    static CharSequence text(Context context, ClipData.Item item, Set<String> own) {
        if (item.getText() != null) return item.getText();
        Uri uri = item.getUri();
        String scheme = uri == null ? null : uri.getScheme();
        if ("file".equals(scheme) || "android.resource".equals(scheme)) return null;
        if (uri != null && !"content".equals(scheme)) return uri.toString();
        if (uri != null && !readable(context, uri, own)) return null;
        try {
            // Another app's provider, or its intent, whose extras may not unpack.
            return item.coerceToText(context);
        } catch (RuntimeException | StackOverflowError | OutOfMemoryError e) {
            android.util.Log.w("nsh", "cannot read a clip item's text", e);
            return null;
        }
    }

    /**
     * The text of {@code clip} without the items the app does not read, a line each as a paste has them; null when it
     * has none of those, so that an EditText, which asks any URI's provider for its text, may take the clip itself.
     */
    static String textIfRefused(Context context, ClipData clip) {
        Set<String> own = null;
        boolean refused = false;
        for (int i = 0; i < clip.getItemCount() && !refused; i++) {
            ClipData.Item item = clip.getItemAt(i);
            Uri uri = item.getUri();
            if (uri == null || item.getText() != null || !"content".equals(uri.getScheme())) continue;
            if (own == null) own = ShareReceiver.ownAuthorities(context);
            refused = !readable(context, uri, own);
        }
        if (!refused) return null;
        android.util.Log.w("nsh", "left out content that is not another app's");
        StringBuilder out = new StringBuilder();
        for (int i = 0; i < clip.getItemCount(); i++) {
            CharSequence text = text(context, clip.getItemAt(i), own);
            if (text == null || text.length() == 0) continue;
            if (out.length() > 0) out.append('\n');
            out.append(text);
        }
        return out.toString();
    }

    /** The folder {@link #writeImage} keeps its image in. */
    private static File written(Context context) {
        return new File(new File(context.getCacheDir(), "nsh-clipboard"), "write");
    }

    /** Whether the clip says it holds an image, without reading it. */
    static boolean hasImage(Context context) {
        ClipboardManager board = (ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
        if (board == null || !board.hasPrimaryClip()) return false;
        ClipDescription d = board.getPrimaryClipDescription();
        return d != null && d.hasMimeType("image/*");
    }

    /**
     * The clip's first image: {@code {uri, width, height}}, its {@code data:} URI; {@code {null, size}} when it is over
     * the limit, its size as its provider tells it, else what was read before it was given up; null when there is none.
     */
    static Object[] readImage(Context context) {
        ContentResolver resolver = context.getContentResolver();
        for (Uri uri : uris(context)) {
            String mime;
            try {
                mime = resolver.getType(uri);
            } catch (RuntimeException e) {
                continue;
            }
            if (mime == null || !mime.startsWith("image/")) continue;
            try (AssetFileDescriptor file = resolver.openAssetFileDescriptor(uri, "r")) {
                if (file == null) continue;
                byte[] bytes;
                try (InputStream in = file.createInputStream()) {
                    bytes = ImageBytes.read(in, MAX_IMAGE_BYTES, file.getLength(), read -> {});
                }
                BitmapFactory.Options bounds = new BitmapFactory.Options();
                bounds.inJustDecodeBounds = true;
                BitmapFactory.decodeByteArray(bytes, 0, bytes.length, bounds);
                // Not an image Android can decode: no image.
                if (bounds.outWidth <= 0 || bounds.outHeight <= 0) continue;
                boolean turned = Picker.turned(Picker.orientation(bytes));
                String data = "data:" + mime + ";base64,"
                        + android.util.Base64.encodeToString(bytes, android.util.Base64.NO_WRAP);
                return new Object[] {data, turned ? bounds.outHeight : bounds.outWidth,
                        turned ? bounds.outWidth : bounds.outHeight};
            } catch (ImageBytes.TooLarge e) {
                return new Object[] {null, e.size};
            } catch (Exception | OutOfMemoryError e) {
                // A provider that went away or refuses, or an image within the limit this device has no memory for:
                // the next item.
                android.util.Log.w("nsh", "cannot read the clipboard's image", e);
            }
        }
        return null;
    }

    /**
     * The clip's files, copied into the app's cache (one folder per read, as
     * picked files are): their paths, in the clip's order.
     */
    static List<String> readFiles(Context context) {
        List<String> paths = new ArrayList<>();
        List<Uri> uris = uris(context);
        if (uris.isEmpty()) return paths;
        ContentResolver resolver = context.getContentResolver();
        File dir = new File(new File(context.getCacheDir(), "nsh-clipboard"), Long.toString(System.nanoTime()));
        for (Uri uri : uris) {
            String name = Picker.displayName(resolver, uri);
            // Provider names are untrusted path components.
            if (name.isEmpty() || name.equals(".") || name.equals("..") || name.indexOf('/') >= 0
                    || name.indexOf('\\') >= 0) continue;
            File file = new File(new File(dir, Integer.toString(paths.size())), name);
            try (InputStream in = resolver.openInputStream(uri)) {
                if (in == null) continue;
                if (!file.getParentFile().isDirectory() && !file.getParentFile().mkdirs()) continue;
                PickedPaths.copy(in, file);
                paths.add(file.getPath());
            } catch (Exception e) {
                // Unreadable: left out.
            }
        }
        return paths;
    }

    /**
     * {@code Clipboard.writeImage}: the image of {@code dataUri} on the
     * clipboard, as a {@code content:} URI the app's {@link FilesProvider}
     * serves from its cache. False when it is no base64 image.
     */
    static boolean writeImage(Context context, String dataUri) {
        int comma = dataUri.indexOf(',');
        if (!dataUri.startsWith("data:image/") || comma < 0) return false;
        String head = dataUri.substring(5, comma);
        if (!head.endsWith(";base64")) return false;
        String mime = head.substring(0, head.length() - 7);
        String extension = android.webkit.MimeTypeMap.getSingleton().getExtensionFromMimeType(mime);
        byte[] bytes;
        try {
            bytes = android.util.Base64.decode(dataUri.substring(comma + 1), android.util.Base64.DEFAULT);
        } catch (IllegalArgumentException e) {
            return false;
        }
        File dir = written(context);
        File[] old = dir.listFiles();
        if (old != null) for (File f : old) f.delete();
        if (!dir.isDirectory() && !dir.mkdirs()) return false;
        File file = new File(dir, "image" + System.nanoTime() + "." + (extension != null ? extension : "png"));
        try (java.io.FileOutputStream out = new java.io.FileOutputStream(file)) {
            out.write(bytes);
        } catch (java.io.IOException e) {
            return false;
        }
        Uri uri = FilesProvider.uriFor(context, file);
        ClipboardManager board = (ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
        if (uri == null || board == null) return false;
        board.setPrimaryClip(ClipData.newUri(context.getContentResolver(), "image", uri));
        return true;
    }
}
