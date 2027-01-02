package com.longbridge.nsh;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ContentResolver;
import android.content.Context;
import android.content.ContextWrapper;
import android.database.Cursor;
import android.net.Uri;
import android.provider.OpenableColumns;
import android.util.Log;
import android.view.DragAndDropPermissions;
import android.view.DragEvent;
import android.view.View;
import android.view.ViewParent;
import android.webkit.MimeTypeMap;

import java.io.File;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.List;

/**
 * Files dragged in from other apps (`onFileDragEnter`, `onFileDragLeave`,
 * `onFileDrop`), as another app in split screen or a freeform window drags
 * them (`View.DRAG_FLAG_GLOBAL`), and text dragged in from another app or
 * from the app's own text (`TextDrop`, a Rust component's such as
 * `RichEditor`'s).
 *
 * <p>A text drag goes to the inputs under it, which take text themselves;
 * where none is, the closest view around the drop that listens to text drops
 * and is enabled hears the text, and its HTML when the drag has some, as on
 * iOS. It has no enter or leave.
 *
 * <p>Android sends a drag's events to the views under it that took interest
 * when it started; the root of each window (the surface's view, and a modal's
 * content in its dialog) takes drags that offer content rather
 * than text, and its inputs leave them to it ({@link #offersFiles}). The
 * destination is the closest view under the drag, by the touch hit testing
 * ({@link TouchTracker#deepest}), that listens to `onFileDrop` and is enabled.
 * Moving between
 * destinations leaves one and enters the other; leaving the view, ending the
 * drag and dropping clear it.
 *
 * <p>Android opens a drag's data only at the drop, and only as content URIs
 * readable while the drop's permissions are held: the enter carries no URLs,
 * and the drop is delivered once each file is copied into the app's cache
 * (as the picker's paths are), as {@code file:} URLs with the provider's
 * names, so the names' MIME types hold. The destination hears its leave after
 * its drop, as on the other platforms.
 *
 * <p>What another app drags is only its own content: the app may read a
 * dropped file from then on, so a URI of the app's own provider and a {@code
 * file:} path, which may name the app's private files, are left out, as from a
 * share ({@link ShareReceiver#foreign}). A drag that started in this window
 * with a local state ({@link DragEvent#getLocalState}) keeps both; without one,
 * or in another window of the app, it cannot be told from another app's.
 */
final class FileDrops implements View.OnDragListener {
    private static final String TAG = "nsh";
    /** At most this many files are accepted in one drop ({@code nsh_core::picker::MAX_PICKED}). */
    private static final int MAX_FILES = 100;
    /** Cumulative byte budget across one drop ({@code nsh_core::picker::MAX_PICKED_FILE_BYTES}). */
    private static final long MAX_BYTES = 512L * 1024 * 1024;

    private final Mounter mounter;
    private final View root;
    /** The destination under the drag, 0 when none. */
    private int target;
    /** Where {@code target} last heard the drag is, in the root's pixels; NaN before it heard any. */
    private float overX = Float.NaN, overY = Float.NaN;
    /** The drag in progress offers files. */
    private boolean files;
    /** The drag in progress offers text only. */
    private boolean text;

    FileDrops(Mounter mounter, View root) {
        this.mounter = mounter;
        this.root = root;
    }

    /** Whether a drag offers content rather than text: text drags stay the inputs'. */
    static boolean offersFiles(ClipDescription description) {
        if (description == null) return false;
        for (int i = 0; i < description.getMimeTypeCount(); i++) {
            if (!description.getMimeType(i).startsWith("text/")) return true;
        }
        return false;
    }

    /** Whether a drag offers text (plain or HTML). */
    static boolean offersText(ClipDescription description) {
        return description != null && (description.hasMimeType(ClipDescription.MIMETYPE_TEXT_PLAIN)
                || description.hasMimeType(ClipDescription.MIMETYPE_TEXT_HTML));
    }

    @Override
    public boolean onDrag(View v, DragEvent e) {
        switch (e.getAction()) {
            case DragEvent.ACTION_DRAG_STARTED:
                // A dialog closed under the last drag heard no end of it.
                target = 0;
                files = offersFiles(e.getClipDescription());
                text = !files && offersText(e.getClipDescription());
                return files || text;
            case DragEvent.ACTION_DRAG_ENTERED:
                return true;
            case DragEvent.ACTION_DRAG_LOCATION:
                setTarget(files ? targetAt(e.getX(), e.getY()) : 0, true);
                over(e.getX(), e.getY());
                return true;
            case DragEvent.ACTION_DRAG_EXITED:
                setTarget(0, true);
                return true;
            case DragEvent.ACTION_DROP:
                return text ? dropText(e) : drop(e);
            case DragEvent.ACTION_DRAG_ENDED:
                setTarget(0, true);
                files = false;
                text = false;
                return true;
            default:
                return false;
        }
    }

    /** The destination at ({@code x}, {@code y}) of the root, 0 when none. */
    private int targetAt(float x, float y) {
        return targetAt(mounter, root, x, y);
    }

    /** The destination at ({@code x}, {@code y}) of {@code root}, 0 when none. */
    static int targetAt(Mounter mounter, View root, float x, float y) {
        for (View v = TouchTracker.target(root, x, y); v != null; ) {
            if (v instanceof Node) {
                int id = ((Node) v).nodeId();
                if (mounter.takesFileDrops(id)) return id;
            }
            if (v == root) break;
            ViewParent p = v.getParent();
            v = p instanceof View ? (View) p : null;
        }
        return 0;
    }

    /** The view at ({@code x}, {@code y}) of {@code root} that takes a drop of text, 0 when none. */
    static int textTargetAt(Mounter mounter, View root, float x, float y) {
        for (View v = TouchTracker.target(root, x, y); v != null; ) {
            if (v instanceof Node) {
                int id = ((Node) v).nodeId();
                if (mounter.takesTextDrops(id)) return id;
            }
            if (v == root) break;
            ViewParent p = v.getParent();
            v = p instanceof View ? (View) p : null;
        }
        return 0;
    }

    /**
     * A drop of text no input took: whether a view there takes it. Its plain text is each item's text, or what
     * its HTML reads as, joined by line breaks; its HTML the items' HTML, joined by {@code <br>}. Only text the drag
     * carries is read: an item that is a URI is no text here.
     */
    private boolean dropText(DragEvent e) {
        float x = e.getX(), y = e.getY();
        int id = textTargetAt(mounter, root, x, y);
        ClipData clip = e.getClipData();
        if (id == 0 || clip == null) return false;
        StringBuilder plain = new StringBuilder(), html = new StringBuilder();
        for (int i = 0; i < clip.getItemCount(); i++) {
            ClipData.Item item = clip.getItemAt(i);
            CharSequence itemText = item.getText();
            String itemHtml = item.getHtmlText();
            if (itemText == null && itemHtml != null) itemText = android.text.Html.fromHtml(itemHtml, 0).toString();
            if (itemText == null) continue;
            if (plain.length() > 0) plain.append('\n');
            plain.append(itemText);
            if (itemHtml != null) {
                if (html.length() > 0) html.append("<br>");
                html.append(itemHtml);
            }
        }
        if (plain.length() == 0 && html.length() == 0) return false;
        mounter.textDrop(id, plain.toString(), html.toString(), x, y);
        return true;
    }

    /** Makes {@code id} the destination; {@code leave}: the previous one hears it left. */
    private void setTarget(int id, boolean leave) {
        if (id == target) return;
        int previous = target;
        target = id;
        overX = overY = Float.NaN;
        if (leave && previous != 0 && mounter.wants(previous, Native.FILE_DRAG_LEAVE)) {
            mounter.event(previous, Native.FILE_DRAG_LEAVE);
        }
        if (id != 0 && mounter.wants(id, Native.FILE_DRAG_ENTER)) {
            mounter.fileDrop(id, Native.FILE_DRAG_ENTER, new String[0], 0, 0);
        }
    }

    /** The drag is at ({@code x}, {@code y}) of the root: its destination hears a move once, not a rest. */
    private void over(float x, float y) {
        if (target == 0 || (x == overX && y == overY)) return;
        overX = x;
        overY = y;
        over(mounter, root, target, x, y);
    }

    /**
     * {@code onFileDragOver} of {@code id}, if it listens: a drag of files is at ({@code x}, {@code y}) of
     * {@code root}. A {@link DragEvent} says neither the keys held nor what drags: no keys and a finger.
     */
    static void over(Mounter mounter, View root, int id, float x, float y) {
        View v = mounter.views.get(id);
        long handle = mounter.handle();
        if (v == null || handle == 0 || !mounter.wants(id, Native.FILE_DRAG_OVER)) return;
        float[] at = {x, y};
        TouchTracker.toLocal(root, v, at);
        float d = mounter.density;
        Native.mouse(handle, id, Native.FILE_DRAG_OVER, at[0] / d, at[1] / d, x / d, y / d, 0, 0);
    }

    /**
     * The drop: whether a destination takes it. The files are copied away
     * from the main thread while the drop's permissions are held; the
     * destination then hears the drop and its leave.
     */
    private boolean drop(DragEvent e) {
        float x = e.getX(), y = e.getY();
        int id = files ? targetAt(x, y) : 0;
        ClipData clip = e.getClipData();
        List<Uri> uris = new ArrayList<>();
        if (clip != null) {
            for (int i = 0; i < clip.getItemCount(); i++) {
                Uri uri = clip.getItemAt(i).getUri();
                if (uri != null) uris.add(uri);
            }
        }
        if (id == 0 || uris.isEmpty()) {
            setTarget(0, true);
            return false;
        }
        setTarget(id, true);
        // The drop's leave follows its delivery.
        target = 0;
        Context context = root.getContext();
        Activity activity = activity(context);
        DragAndDropPermissions permissions = null;
        try {
            if (activity != null) permissions = activity.requestDragAndDropPermissions(e);
        } catch (RuntimeException refused) {
            // The app that drags may not grant what it named: what can be read without it is.
            Log.w(TAG, "no permission for the dropped files", refused);
        }
        DragAndDropPermissions held = permissions;
        boolean local = e.getLocalState() != null;
        ContentResolver resolver = context.getContentResolver();
        File cache = context.getCacheDir();
        new Thread(() -> {
            String[] copied;
            try {
                if (!local) {
                    java.util.Set<String> own = ShareReceiver.ownAuthorities(context);
                    if (uris.removeIf(uri -> !ShareReceiver.foreign(uri, own))) {
                        Log.w(TAG, "left out dropped files that are not the other app's content");
                    }
                }
                copied = uris.isEmpty() ? new String[0] : copy(resolver, uris, cache);
            } finally {
                if (held != null) held.release();
            }
            root.post(() -> deliver(id, copied, x, y));
        }, "nsh-file-drop").start();
        return true;
    }

    /** The drop of {@code uris} at ({@code x}, {@code y}) of the root reaches {@code id}, then its leave. */
    private void deliver(int id, String[] uris, float x, float y) {
        // Removed or disabled meanwhile: no drop.
        if (uris.length > 0 && mounter.takesFileDrops(id)) mounter.fileDrop(id, Native.FILE_DROP, uris, x, y);
        if (mounter.wants(id, Native.FILE_DRAG_LEAVE)) mounter.event(id, Native.FILE_DRAG_LEAVE);
    }

    /**
     * App-owned copies of up to {@link #MAX_FILES} of {@code uris}' contents within {@link #MAX_BYTES} total bytes,
     * as {@code file:} URLs; items that cannot be read or exceed the remaining budget are left out.
     */
    private static String[] copy(ContentResolver resolver, List<Uri> uris, File cache) {
        List<String> copied = new ArrayList<>();
        File directory = new File(cache, "nsh-dropped-" + java.util.UUID.randomUUID());
        if (!directory.mkdir()) {
            Log.w(TAG, "cannot create the dropped files' cache");
            return new String[0];
        }
        int limit = Math.min(uris.size(), MAX_FILES);
        if (uris.size() > MAX_FILES) {
            Log.w(TAG, "dropped " + uris.size() + " files; keeping at most " + MAX_FILES);
        }
        long remaining = MAX_BYTES;
        boolean usedDirectory = false;
        for (int i = 0; i < limit; i++) {
            Uri uri = uris.get(i);
            if ("file".equals(uri.getScheme())) {
                String path = uri.getPath();
                if (path == null) continue;
                File local = new File(path);
                if (local.isFile()) {
                    long length = local.length();
                    if (length > remaining) {
                        Log.w(TAG, "dropped file exceeds remaining byte budget: " + length + " > " + remaining);
                        continue;
                    }
                    remaining -= length;
                }
                copied.add(uri.toString());
                continue;
            }
            // Separate roots keep identical names from different providers.
            File parent = new File(directory, Integer.toString(i));
            File file = new File(parent, name(resolver, uri));
            boolean parentCreated = false;
            try (InputStream in = resolver.openInputStream(uri)) {
                if (!parent.mkdir()) throw new java.io.IOException("cannot create the dropped file's folder");
                parentCreated = true;
                long written = PickedPaths.copy(in, file, remaining);
                remaining -= written;
                copied.add(Uri.fromFile(file).toString());
                usedDirectory = true;
            } catch (Exception e) {
                if (parentCreated && !parent.delete()) parent.deleteOnExit();
                Log.w(TAG, "cannot copy a dropped file", e);
            }
        }
        if (!usedDirectory && !directory.delete()) directory.deleteOnExit();
        return copied.toArray(new String[0]);
    }

    /**
     * The file name for {@code uri}'s copy: the provider's, with the extension
     * of its type when it has none, so that the URL's MIME type holds.
     * Provider names are untrusted path components.
     */
    private static String name(ContentResolver resolver, Uri uri) {
        String name = null;
        try (Cursor c = resolver.query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) name = c.getString(0);
        } catch (Exception e) {
            // Some providers answer no queries.
        }
        if (name == null || name.isEmpty() || name.equals(".") || name.equals("..") || name.indexOf('/') >= 0
                || name.indexOf('\\') >= 0) {
            name = "file";
        }
        if (name.lastIndexOf('.') <= 0) {
            String type = null;
            try {
                type = resolver.getType(uri);
            } catch (RuntimeException e) {
                // Refused, or the provider failed: the copy says which.
            }
            String extension = type != null ? MimeTypeMap.getSingleton().getExtensionFromMimeType(type) : null;
            if (extension != null) name = name + "." + extension;
        }
        return name;
    }

    private static Activity activity(Context context) {
        while (context instanceof ContextWrapper) {
            if (context instanceof Activity) return (Activity) context;
            context = ((ContextWrapper) context).getBaseContext();
        }
        return null;
    }
}
