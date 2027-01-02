package com.longbridge.nsh;

import android.annotation.TargetApi;
import android.graphics.Canvas;
import android.graphics.ColorMatrixColorFilter;
import android.graphics.RecordingCanvas;
import android.graphics.RenderEffect;
import android.graphics.RenderNode;
import android.graphics.Shader;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;

/**
 * `backdrop-filter`, its blur and color filters (API 31+): before every frame what lies behind
 * the view is recorded into a render node (display lists only, nothing is
 * rasterized here): from the window's root down to the view, each
 * ancestor's background and the siblings drawn before the next ancestor.
 * The view, its children and everything above it stay out (recording the
 * whole window would make the node contain the view, which draws the
 * node). The node blurs, and the view's background draws it clipped to its
 * shape, under its own background and children, as CSS does.
 *
 * The node is recorded small and drawn stretched, filtered. Skia's GPU blur
 * scales its input down until the deviation is at most {@link #SIGMA} px
 * before it blurs, so a backdrop recorded at that size looks the same, and
 * its layer, which the whole backdrop is drawn into on every frame, has a
 * fraction of the pixels: a view of the screen's size blurred by 24 pt is
 * recorded at about a tenth of its width and height. A view nothing of which
 * is on screen records nothing.
 *
 * A backdrop records again only after something that may show in it changed
 * ({@link #changed}): every invalidation in a window of boxes reaches its
 * outermost box, which marks the backdrops it can reach. An animated canvas
 * elsewhere on the screen leaves them as they are, so the RenderThread
 * neither replays their recording nor blurs them again on its frames.
 *
 * The backdrop is drawn into a {@link android.graphics.Picture} and the
 * picture into the node, so the node holds no render nodes of the window:
 * the RenderThread would otherwise reach those nodes twice in a frame and,
 * when one of them changed (an animated canvas anywhere in a sibling drawn
 * whole), take the whole layer of every backdrop as damaged, replaying and
 * blurring each again (`RenderNode::prepareTreeImpl`). A picture is drawn in
 * software, which cannot draw a WebView, a video, a view with a render effect
 * or on a layer of its own, a scroll view while it is stretched past its end,
 * nor the blur of a backdrop over this one: when
 * the backdrop holds any of those ({@link #needsRenderNodes}), it is recorded
 * into the node directly, as it is every frame. So is a backdrop whatever is
 * behind it changes on frame after frame (an animation under it) when drawing
 * that in software is costly ({@link #costly}, a canvas of hundreds of shapes
 * under the blur): a picture would draw all of it again on each frame, while
 * the node only refers to the display lists the views already recorded, and
 * the layer is blurred again anyway. Content that is cheap for the views it
 * has (rows of text or cards scrolling under the blur) stays in pictures,
 * which hold only what is in the blur's reach, where the node would make the
 * RenderThread walk every view of the siblings it refers to, for each
 * backdrop. Once nothing behind it changed
 * for a frame, it is recorded into a picture again, which lets go of those
 * references; while it keeps changing, a picture is tried again after
 * {@link #RETRY} frames, and after four times as long for each try that was
 * still costly, the wait back to {@link #RETRY} once the picture is not costly
 * or the content stands still (three or more drawn backdrops keep
 * {@link #RETRY_MANY}), its cost having maybe been a first frame's (classes
 * loaded, code compiled) or what is behind having become cheaper to draw.
 *
 * A modal's content is in a dialog window of its own, whose tree holds
 * nothing of the app under it: a backdrop that reaches that window's root
 * draws first what shows under the window ({@link #under}: the app's view and
 * the windows of the dialogs shown under it), always through a picture, and
 * an invalidation in one of those windows makes it record again.
 */
@TargetApi(31)
final class Backdrop implements ViewTreeObserver.OnPreDrawListener, View.OnAttachStateChangeListener {
    /** Recording a backdrop (nested backdrops do not record meanwhile, nor ripples into a picture: {@link Ripple}). */
    static boolean recording;
    /** The backdrops in windows, which invalidations in the same window mark ({@link #changed}). */
    private static final java.util.ArrayList<Backdrop> attached = new java.util.ArrayList<>();
    /** The scroll views whose invalidation this frame's recordings took ({@link #owe}). */
    private static final java.util.ArrayList<ScrollBox> owed = new java.util.ArrayList<>();
    /** The box invalidating for a change inside its bounds ({@link Box#invalidateInside}), or null. */
    static View inside;
    private static final android.graphics.Rect changedRect = new android.graphics.Rect();

    private final View view;
    /** The root of the window the view is attached to, which only its invalidations reach. */
    private View window;
    final RenderNode node = new RenderNode("nsh-backdrop");
    private float blurPx;
    /** The color filters after the blur, as one matrix (`Effects.Filters.matrix`), or null. */
    private float[] matrix;
    /** The node's size, of the view's: its blur's deviation is at most {@link #SIGMA}. */
    private float scale = 1;
    /** The largest deviation Skia's GPU blur blurs by without scaling its input down (px). */
    private static final float SIGMA = 4;
    private final int[] at = new int[2], rootAt = new int[2];
    private final android.graphics.Rect visible = new android.graphics.Rect();
    private java.util.ArrayList<WebBox> webViews = new java.util.ArrayList<>();
    private java.util.ArrayList<WebBox> sampledWebViews = new java.util.ArrayList<>();
    /**
     * What the last recording drew under the view's window, bottom to top:
     * in a modal's dialog window, when nothing in it hides them, the app's
     * view and the windows of the dialogs under it ({@link ModalHost#under}).
     * Empty elsewhere.
     */
    private java.util.List<View> under = java.util.Collections.emptyList();
    /**
     * Whether something that may show in the backdrop changed since it was
     * recorded. Only a recording that starts inside a box ({@link #observed})
     * can rely on it: invalidations above the outermost box reach no box.
     */
    private boolean stale = true;
    /** Whether the last recording started below the window's outermost box. */
    private boolean observed;
    /**
     * Where changes show in the last recording: the view's visible box in the
     * window's root, widened by the blur's radius, which reaches it from
     * there. And what it was taken at: the view's place and size in the
     * window, its scale and the group it started at.
     */
    private final android.graphics.Rect recorded = new android.graphics.Rect();
    private final int[] recordedAt = new int[4];
    private View recordedFrom;
    private float recordedScale;
    /** Whether the last recording went through a picture (no render nodes of the window in it). */
    private boolean pictured;
    /**
     * The group the last recording moves with ({@link #carrier}), or null when it holds something that does not: a card
     * in a scrolling page moves with what is behind it, so its recording stays as it is while only the page scrolls.
     */
    private View carrier;
    /** What fills the window behind the {@link #carrier}, or 0 when the carrier covers the view itself. */
    private int fill;
    /** Where the view was in the {@link #carrier}. */
    private int carriedX, carriedY;
    /** Whether something in the {@link #carrier} that may show in the recording changed since. */
    private boolean carrierChanged;
    /** Whether the recording was used at another place in the window. */
    private boolean carried;
    /** Recordings to go before one that moves with a group is made again, after one that changed before it moved. */
    private int carryWait;
    /** How many: twice as many after each that was not used again, so no longer than what is behind kept changing. */
    private int carryRetry = 1;
    /** Whether something behind it had changed at the pre-draw before (it may be animating). */
    private boolean wasStale;
    /** How long drawing the last picture took, in nanoseconds. */
    private long pictureNanos;
    /** A picture slower than this to draw may not be drawn again on every frame ({@link #costly}). */
    private static final long COSTLY = 1_000_000;
    /**
     * What the RenderThread takes to walk one view one backdrop's node refers to, at the
     * least (ns). Each backdrop in the window makes that walk again, and backdrops that
     * draw one another repeat it; {@link #costly} uses this for up to two backdrops
     * attached to the window and drawn (have a display list; hidden screens keep their
     * backdrops attached without one).
     */
    private static final long WALK = 2_500;
    /** What it takes to walk a view when several backdrops are drawn: the estimate before scaling. */
    private static final long WALK_MANY = 20_000;
    /** Frames to record into the node in a row before a picture is tried again, for up to two backdrops. */
    private static final int RETRY = 120;
    /** The longest that wait grows to. */
    private static final int RETRY_MAX = 960;
    /** The wait for three or more drawn backdrops, as before this change. */
    private static final int RETRY_MANY = 30;
    /**
     * The most backdrops the RenderThread may visit to prepare one ({@link #walks}), and how many more for each time
     * it draws one: a bar over a list visits every card once, with the few in it, which does not double.
     * Past that a backdrop keeps the blur of one of those behind it and leaves out the others ({@link #bound}).
     */
    private static final int WALKS_MAX = 16, WALKS_EACH = 3;
    /**
     * With so many backdrops in windows nothing is counted: each drawing all before it, the last takes 65 thousand
     * visits, about 3 ms of the RenderThread, while counting took the UI thread 0.3 ms a frame of a moving list.
     * Boxes that draw a backdrop in {@link Box#PIECES} pieces multiply by eight: with one, fewer are free.
     */
    private static final int WALKS_FREE = 17, WALKS_FREE_IN_PIECES = 5;
    /** Whether a box around any of them draws its children in pieces ({@link #counts}). */
    private static boolean inPieces;
    /**
     * How many backdrops preparing this one's node visits, itself included. The RenderThread walks
     * what a node refers to again for every reference (`RenderNode::prepareTreeImpl`), and lists the
     * images it meets there each time, so backdrops that each draw the ones before double it every
     * time: twenty-four on a page took half a gigabyte (#8715). {@link #WALKS_FLAT} when there would be
     * too many: the node is {@link #flat} then, and so is any over it.
     */
    private int walks = 1;
    private static final int WALKS_FLAT = 1 << 20;
    /**
     * As {@link #walks}, but what a {@link #flat} node really visits, without the blurs it leaves out.
     * A scroll view behind a flat one is drawn with the blurs in it while that stays under {@link #VISITS_MAX}: only a new picture of it
     * every frame would leave them out, which costs the UI thread more than the visits cost the RenderThread (50 us).
     */
    private int visits = 1;
    private static final int VISITS_MAX = 1024;
    /** The frame ({@link View#getDrawingTime}) one over it had it recorded in before its turn ({@link #findBehind}). */
    private long early = -1;
    /** While {@link #findBehind} runs: the place of the backdrop whose turn it is, those after it not recorded yet. */
    private static int turn = -1;
    /** Whether the node leaves out the blur of the backdrops behind it, all but {@link #kept}. */
    private boolean flat;
    /** The views from the window's root down to this one, at its last pre-draw. */
    private View[] path;
    /** While it is recorded: the backdrops it draws, and where their paths part from its own ({@link #findBehind}). */
    private final java.util.ArrayList<Backdrop> behind = new java.util.ArrayList<>();
    private int[] parts = {};
    /** What {@link #bound} found of the recording under way: views behind that do not show in this one. */
    private static final java.util.ArrayList<View> beyond = new java.util.ArrayList<>();
    /** While a {@link #flat} one is recorded: the views behind that blur, and those they are in. */
    private static final java.util.Set<View> blurring = java.util.Collections.newSetFromMap(new java.util.IdentityHashMap<>());
    /** Those of {@link #blurring} in a group behind that is no box: left alone up to {@link #VISITS_MAX}. */
    private static final java.util.Set<View> held = java.util.Collections.newSetFromMap(new java.util.IdentityHashMap<>());
    /** The one behind a {@link #flat} backdrop that covers most of it, which it draws with its blur. */
    private static Backdrop kept;
    /** Whether {@link #bound} left anything out of the recording under way: otherwise nothing below looks for it. */
    static boolean flattening;
    /** The view being drawn without the blur behind it, into the node of a {@link #flat} backdrop. */
    private static View unblurred;
    /** Frames recorded into the node in a row because a picture was costly. */
    private int costlyFrames;
    /** Frames to go on recording into the node before a picture is tried again; grows after each try. */
    private int retry = RETRY;

    Backdrop(View view) {
        this.view = view;
        node.setPivotX(0);
        node.setPivotY(0);
        view.addOnAttachStateChangeListener(this);
        if (view.isAttachedToWindow()) onViewAttachedToWindow(view);
    }

    /** What is behind the view shows blurred by {@code px} (0: sharp), its colors through {@code matrix} (null: as they are). */
    void setFilters(float px, float[] matrix) {
        if (px == blurPx && java.util.Arrays.equals(matrix, this.matrix)) return;
        blurPx = px;
        this.matrix = matrix;
        stale = true;
        // The deviation of a blur radius, as hwui converts it (`Blur::convertRadiusToSigma`).
        float sigma = 0.57735f * px + 0.5f;
        scale = px > 0 && sigma > SIGMA ? SIGMA / sigma : 1;
        float radius = scale < 1 ? (SIGMA - 0.5f) / 0.57735f : px;
        RenderEffect effect = px > 0 ? RenderEffect.createBlurEffect(radius, radius, Shader.TileMode.CLAMP) : null;
        if (matrix != null) {
            ColorMatrixColorFilter colors = new ColorMatrixColorFilter(matrix);
            effect = effect == null ? RenderEffect.createColorFilterEffect(colors) : RenderEffect.createColorFilterEffect(colors, effect);
        }
        node.setRenderEffect(effect);
        view.invalidate();
    }

    /** Stops recording (the view no longer blurs its backdrop). */
    void release() {
        attached.remove(this);
        Box.piecesStale = true;
        view.removeOnAttachStateChangeListener(this);
        view.getViewTreeObserver().removeOnPreDrawListener(this);
        repayAll();
        node.discardDisplayList();
        carrier = null;
        releaseWebViews();
        under = java.util.Collections.emptyList();
    }

    @Override
    public void onViewAttachedToWindow(View v) {
        v.getViewTreeObserver().addOnPreDrawListener(this);
        window = v.getRootView();
        if (!attached.contains(this)) attached.add(this);
        Box.piecesStale = true;
        stale = true;
    }

    @Override
    public void onViewDetachedFromWindow(View v) {
        v.getViewTreeObserver().removeOnPreDrawListener(this);
        repayAll();
        attached.remove(this);
        Box.piecesStale = true;
        window = null;
        path = null;
        early = -1;
        node.discardDisplayList();
        carrier = null;
        releaseWebViews();
        under = java.util.Collections.emptyList();
    }

    /**
     * The scroller of `box` was recorded into the node of a backdrop, which took its invalidation and skipped its
     * {@code computeScroll()}. {@link #repay} makes up for both once every backdrop of the window has recorded:
     * before that, each later one would record the scroller anew.
     */
    static void owe(ScrollBox box) {
        if (!owed.contains(box)) owed.add(box);
    }

    /** Whether its pre-draw is the last of the window's backdrops: they run in the order the views were attached. */
    private boolean last() {
        for (int i = attached.size() - 1; i >= 0; i--) {
            if (attached.get(i).window == window) return attached.get(i) == this;
        }
        return false;
    }

    /**
     * Runs what the recordings skipped, before the frame draws. Only a scroller still moving is drawn again: at rest,
     * dragged or held past an end, the frame shows the display list the backdrops recorded.
     */
    private void repay() {
        for (int i = owed.size() - 1; i >= 0; i--) {
            // A scroll listener may have taken others out.
            if (i >= owed.size()) continue;
            ScrollBox box = owed.get(i);
            // Another window's stay until its own backdrops recorded.
            if (box.getRootView() != window && box.isAttachedToWindow()) continue;
            owed.remove(i);
            if (box.step()) box.scroller().invalidate();
        }
    }

    /** One left before the frame drew: it may have been the last of its window. */
    private static void repayAll() {
        for (int i = owed.size() - 1; i >= 0; i--) owed.remove(i).scroller().invalidate();
    }

    /**
     * Something in a window of boxes invalidated (`target`, a descendant of
     * its outermost box `outer`, or `outer` itself is not reported): each
     * backdrop it may show in records again before its next frame. A change of
     * what a box draws inside its bounds ({@link Box#invalidateInside}) marks
     * only the backdrops over those bounds; any other (a move, a new child, a
     * background, a scroll) may show anywhere and marks every backdrop but
     * those it lies in, whose recordings never hold what is in them. A
     * backdrop in a dialog whose recording holds this window ({@link #under})
     * records again too, its view invalidated: nothing else draws the dialog
     * again for a change in another window.
     */
    static void changed(View outer, View target) {
        if (attached.isEmpty()) return;
        boolean bounded = target == inside && target.getGlobalVisibleRect(changedRect);
        boolean hidden = target == inside && !bounded; // Nothing of it is on screen.
        View window = outer.getRootView();
        for (int i = 0; i < attached.size(); i++) {
            Backdrop backdrop = attached.get(i);
            if (backdrop.carrier != null && !backdrop.carrierChanged && backdrop.window == window) {
                backdrop.carrierChanged = backdrop.changedInCarrier(target);
            }
            if (hidden || backdrop.stale) continue;
            if (backdrop.window != window) {
                if (backdrop.drawsUnder(window)) {
                    backdrop.stale = true;
                    backdrop.view.invalidate();
                }
                continue;
            }
            if (target != backdrop.view && within(target, backdrop.view, outer)) continue;
            if (!bounded || android.graphics.Rect.intersects(changedRect, backdrop.recorded)) backdrop.stale = true;
        }
    }

    /**
     * Whether a change of {@code target} may show in a recording that moves with the {@link #carrier}, on screen or
     * not: what is off screen now may be scrolled in without another recording.
     */
    private boolean changedInCarrier(View target) {
        // Not behind the view: where it is itself is compared on every frame.
        if (target == view || within(target, view, null)) return false;
        if (target != carrier && !within(target, carrier, null)) return false;
        if (target != inside) return true;
        for (View v = target; v != carrier; v = (View) v.getParent()) {
            if (!onlyMoves(v)) return true;
        }
        // Both where they are now: the window may have scrolled since the recording.
        view.getLocationInWindow(at);
        target.getLocationInWindow(groupAt);
        return near(target, groupAt[0], groupAt[1], 0);
    }

    /** Whether the last recording drew `window` (a root view) under the view's window. */
    private boolean drawsUnder(View window) {
        for (int i = 0; i < under.size(); i++) {
            if (under.get(i).getRootView() == window) return true;
        }
        return false;
    }

    /**
     * Whether any view blurs its backdrop. A blur draws what is behind it from beyond its bounds and on the
     * RenderThread, so a change inside a box's bounds may show anywhere over the blur ({@link BackdropWatch}).
     */
    static boolean any() {
        return !attached.isEmpty();
    }

    /** Whether `view` is a descendant of `group`, both under `outer` (null: anywhere). */
    private static boolean within(View view, View group, View outer) {
        for (android.view.ViewParent p = view.getParent(); p instanceof View; p = p.getParent()) {
            if (p == group) return true;
            if (p == outer) return false;
        }
        return false;
    }

    @Override
    public boolean onPreDraw() {
        record();
        if (!owed.isEmpty() && last()) repay();
        return true;
    }

    /** Records what is behind the view, unless what it recorded still holds. */
    private void record() {
        View root = view.getRootView();
        int w = view.getWidth(), h = view.getHeight();
        if (recording) return;
        if (early != -1) {
            boolean done = early == view.getDrawingTime() && !stale;
            early = -1;
            if (done) return;
        }
        if (!(root instanceof ViewGroup) || root == view || w == 0 || h == 0) {
            releaseWebViews();
            return;
        }
        // The chain from the root down to the view.
        java.util.ArrayList<View> chain = new java.util.ArrayList<>();
        for (View v = view; v != null; v = v.getParent() instanceof View ? (View) v.getParent() : null) {
            chain.add(0, v);
        }
        if (chain.get(0) != root) {
            releaseWebViews();
            return;
        }
        // Off screen (a pager's other pages, a drawer slid out), the node would still be drawn into
        // its layer and blurred on every frame.
        if (!view.isShown() || !view.getGlobalVisibleRect(visible)) {
            node.discardDisplayList();
            releaseWebViews();
            return;
        }
        view.getLocationInWindow(at);
        root.getLocationInWindow(rootAt);
        int reach = (int) Math.ceil(blurPx) + 1;
        boolean moved = recordedAt[0] != at[0] || recordedAt[1] != at[1];
        int carries = -1;
        if (carrier != null) {
            if (!carrierChanged && node.hasDisplayList() && scale == recordedScale && recordedAt[2] == w && recordedAt[3] == h) {
                int fill = this.fill;
                carries = carrier(chain);
                if (carries >= 0 && chain.get(carries) == carrier && fill == this.fill && inCarrier()) {
                    // The page scrolled, and what is behind the view with it.
                    carried |= moved;
                    stale = wasStale = false;
                    retry = RETRY;
                    costlyFrames = 0;
                    recordedAt[0] = at[0];
                    recordedAt[1] = at[1];
                    recorded.set(visible);
                    recorded.inset(-reach, -reach);
                    return;
                }
            }
            if (carried) carryRetry = 1;
            waitToCarry(!carried);
            carrier = null;
        }
        int from = coveredFrom(chain);
        under = from == 0 ? ModalHost.under(chain) : java.util.Collections.emptyList();
        // Nothing that shows in the backdrop changed since it was recorded, which only boxes can tell.
        View start = chain.get(from);
        boolean observed = from > 0 && start instanceof Box && chain.get(from - 1) instanceof Box;
        boolean changing = stale && wasStale && costly(chain, from);
        int backdrops = drawn();
        boolean animating = changing && costlyFrames < (backdrops > 2 ? RETRY_MANY : retry);
        if (animating) {
            costlyFrames++;
        } else {
            retry = !changing ? RETRY : backdrops > 2 ? RETRY_MANY : Math.min(retry * 4, RETRY_MAX);
            costlyFrames = 0;
        }
        wasStale = stale;
        if (pictured && observed && this.observed && !stale && node.hasDisplayList() && start == recordedFrom
                && scale == recordedScale && recordedAt[0] == at[0] && recordedAt[1] == at[1]
                && recordedAt[2] == w && recordedAt[3] == h) {
            return;
        }
        int sw = Math.max(1, (int) Math.ceil(w * scale)), sh = Math.max(1, (int) Math.ceil(h * scale));
        node.setPosition(0, 0, sw, sh);
        // Stretched by the node, not by the view's display list: an older backdrop's pre-draw can
        // record the view before this one records the node at another size (#2101).
        node.setScaleX((float) w / sw);
        node.setScaleY((float) h / sh);
        // An older backdrop's pre-draw can build this view's display list before this node has one
        // (#2101): the view drew nothing and stays clean, so redraw it once the node has content.
        boolean had = node.hasDisplayList();
        recorded.set(visible);
        recorded.inset(-reach, -reach);
        // Not what a view just mounted has behind it: the page is still being built.
        carries = (moved || !had) && recordedAt[2] != 0 && --carryWait < 0 ? carrier(chain) : -1;
        boolean counts = counts();
        if (counts) {
            path = chain.toArray(new View[0]);
            findBehind(from);
        }
        recordings++;
        walks = visits = 1;
        flat = false;
        if (carries >= 0) {
            // All of the view, not only what shows of it now.
            recorded.set(at[0], at[1], at[0] + w, at[1] + h);
            recorded.inset(-reach, -reach);
            whole = true;
            if (needsRenderNodes(chain, carries) || plays(chain, carries)) {
                carries = -1;
                waitToCarry(true);
                recordings++;
            }
            whole = false;
            recorded.set(visible);
            recorded.inset(-reach, -reach);
        }
        pictured = carries >= 0 || !animating && !needsRenderNodes(chain, from);
        if (carries >= 0) {
            carrier = chain.get(carries);
            carrierChanged = carried = false;
            under = java.util.Collections.emptyList();
            carrier.getLocationInWindow(groupAt);
            carriedX = at[0] - groupAt[0];
            carriedY = at[1] - groupAt[1];
        }
        if (pictured) {
            long started = System.nanoTime();
            android.graphics.Picture picture = new android.graphics.Picture();
            Canvas own = picture.beginRecording(sw, sh);
            if (carries >= 0 && fill != 0) own.drawColor(fill);
            record(own, chain, carries >= 0 ? carries : from, sw, sh, w, h, null);
            picture.endRecording();
            pictureNanos = System.nanoTime() - started;
            RecordingCanvas canvas = node.beginRecording(sw, sh);
            canvas.drawPicture(picture);
            node.endRecording();
        } else {
            if (counts) bound();
            RecordingCanvas canvas = node.beginRecording(sw, sh);
            try {
                record(canvas, chain, from, sw, sh, w, h, this);
            } finally {
                node.endRecording();
                if (flattening) {
                    flattening = false;
                    beyond.clear();
                    blurring.clear();
                    held.clear();
                    kept = null;
                    unblurred = null;
                }
            }
        }
        if (counts) behind.clear();
        this.observed = observed;
        stale = false;
        recordedAt[0] = at[0];
        recordedAt[1] = at[1];
        recordedAt[2] = w;
        recordedAt[3] = h;
        recordedFrom = start;
        recordedScale = scale;
        for (WebBox web : webViews) {
            if (!sampledWebViews.contains(web)) web.releaseCaptureLayer();
        }
        java.util.ArrayList<WebBox> previous = webViews;
        webViews = sampledWebViews;
        sampledWebViews = previous;
        sampledWebViews.clear();
        if (!had) {
            // Only what it draws in its bounds: a card scrolled in changes nothing behind the others.
            if (view instanceof Box) ((Box) view).invalidateInside();
            else view.invalidate();
        }
    }

    /** The next recordings do not move with a group, or from now on may again. */
    private void waitToCarry(boolean waits) {
        carryWait = waits ? carryRetry : 0;
        if (waits) carryRetry = Math.min(carryRetry * 2, RETRY_MAX);
    }

    /** Whether the view is where it was in the {@link #carrier} when it was recorded. */
    private boolean inCarrier() {
        carrier.getLocationInWindow(groupAt);
        return at[0] - groupAt[0] == carriedX && at[1] - groupAt[1] == carriedY;
    }

    /**
     * The group of {@code chain} that all behind the view moves with: the deepest one that hides everything before it,
     * or the content of a scroll view with nothing but one color behind it where the view is ({@link #fill}). -1: none.
     */
    private int carrier(java.util.List<View> chain) {
        fill = 0;
        for (View v : chain) {
            if (!onlyMoves(v)) return -1;
        }
        int found = -1;
        boolean scrolls = false;
        for (int k = chain.size() - 2; k >= 0 && fill == 0; k--) {
            ViewGroup group = (ViewGroup) chain.get(k);
            if (!scrolls && opaque(group)) {
                group.getLocationInWindow(groupAt);
                if (at[0] >= groupAt[0] && at[1] >= groupAt[1] && at[0] + view.getWidth() <= groupAt[0] + group.getWidth()
                        && at[1] + view.getHeight() <= groupAt[1] + group.getHeight()) {
                    found = k;
                    break;
                }
            }
            if (group instanceof android.widget.ScrollView || group instanceof android.widget.HorizontalScrollView) {
                scrolls = true;
                if (found < 0) found = k + 1;
            }
            if (found < 0) continue;
            int color = color(group);
            if (color != 0 && fills(group)) fill = color;
            else if (drawsItself(group)) found = -1;
            if (found >= 0 && !nothingBefore(group, chain.get(k + 1))) {
                found = -1;
                fill = 0;
            }
        }
        if (found < 0 || scrolls && fill == 0) return -1;
        boolean reported = false;
        for (int k = 0; k <= found; k++) {
            // What is around it would show through it.
            if (chain.get(k).getAlpha() < 1) return -1;
            // Its own changes are reported by a box around it ({@link #changed}), those in it by itself.
            if (k < found) reported |= chain.get(k) instanceof Box;
        }
        return reported && chain.get(found) instanceof Box ? found : -1;
    }

    /** Whether {@code group} is behind all that shows of the view or blurs into that, and is in the window. */
    private boolean fills(View group) {
        int reach = (int) Math.ceil(blurPx) + 1;
        nestedRect.set(at[0], at[1], at[0] + view.getWidth(), at[1] + view.getHeight());
        if (!nestedRect.intersect(visible.left - reach, visible.top - reach, visible.right + reach, visible.bottom + reach)
                || !nestedRect.intersect(rootAt[0], rootAt[1], rootAt[0] + window.getWidth(), rootAt[1] + window.getHeight())) {
            return false;
        }
        group.getLocationInWindow(groupAt);
        return nestedRect.left >= groupAt[0] && nestedRect.top >= groupAt[1]
                && nestedRect.right <= groupAt[0] + group.getWidth() && nestedRect.bottom <= groupAt[1] + group.getHeight();
    }

    /** Whether no child of {@code group} before {@code next} shows where the view is. */
    private boolean nothingBefore(ViewGroup group, View next) {
        if (group.getChildAt(0) == next) return true;
        group.getLocationInWindow(groupAt);
        int x = groupAt[0] - group.getScrollX(), y = groupAt[1] - group.getScrollY();
        for (int i = 0; i < group.getChildCount(); i++) {
            View child = group.getChildAt(i);
            if (child == next) break;
            if (child.getVisibility() == View.VISIBLE && !onlyBlurs(child) && shows(child, x, y)) return false;
        }
        return true;
    }

    /** Whether {@code group} draws anything but its children. */
    private static boolean drawsItself(ViewGroup group) {
        android.graphics.drawable.Drawable background = Decor.under(group);
        return background != null && !(background instanceof Decor && !((Decor) background).hasAnyDecoration())
                || group instanceof Box && ((Box) group).hasShader();
    }

    /** The one opaque color {@code group} fills its box with, or 0. */
    private static int color(ViewGroup group) {
        if (!opaque(group)) return 0;
        android.graphics.drawable.Drawable background = Decor.under(group);
        if (background instanceof android.graphics.drawable.ColorDrawable) {
            return ((android.graphics.drawable.ColorDrawable) background).getColor();
        }
        return ((Decor) background).onlyFills() && !((Box) group).hasShader() ? ((Decor) background).fill : 0;
    }

    /** Whether an animated image plays behind the view in {@code chain[from]}: it changes with no report. */
    private static boolean plays(java.util.List<View> chain, int from) {
        for (int depth = from; depth + 1 < chain.size(); depth++) {
            if (BackdropWatch.playsBefore((ViewGroup) chain.get(depth), chain.get(depth + 1))) return true;
        }
        return false;
    }

    /**
     * Whether drawing the last picture took longer than the node would take
     * instead: what it costs the RenderThread to walk the views behind, again
     * for every backdrop and every frame. A canvas of hundreds of shapes is a
     * single view; cards with shadows scrolling under several blurs are
     * hundreds, and a picture of them takes a millisecond or two.
     */
    private boolean costly(java.util.List<View> chain, int from) {
        int backdrops = drawn();
        // Up to two drawn backdrops: the walk is made once per backdrop at WALK a view.
        // From three on, keep the estimate before scaling: scaling it down did not measure faster.
        long walk = backdrops <= 2 ? WALK * Math.max(1, backdrops) : WALK_MANY;
        return pictureNanos > COSTLY && pictureNanos > viewsBehind(chain, from) * walk;
    }

    /** How many backdrops attached to the window are drawn: they have a display list. */
    private int drawn() {
        int backdrops = 0;
        for (int i = 0; i < attached.size(); i++) {
            Backdrop b = attached.get(i);
            if (b.window == window && b.node.hasDisplayList()) backdrops++;
        }
        return backdrops;
    }

    /** The views from the window's root down to {@code view}. */
    private static View[] path(View view) {
        int depth = 0;
        for (android.view.ViewParent p = view.getParent(); p instanceof View; p = p.getParent()) depth++;
        View[] path = new View[depth + 1];
        path[depth] = view;
        while (depth-- > 0) path[depth] = (View) path[depth + 1].getParent();
        return path;
    }

    /**
     * Before recording into the node, of what {@link #findBehind} found: counts {@link #walks}, and keeps them
     * from doubling past {@link #WALKS_MAX}. The views behind that hold a backdrop but do not show in
     * this one are left out ({@link #beyond}): their walk is all they would add. When those that do
     * show take too many, the node is {@link #flat}: it draws the views behind without the blur of
     * what is behind them in turn, but for the one that covers most of this ({@link #kept}), so each
     * more adds one visit. The render nodes of those that blur, and of the views they are in, hold
     * their blur, so these are drawn without theirs ({@link #drawContent}).
     */
    private void bound() {
        beyond.clear();
        blurring.clear();
        held.clear();
        kept = null;
        boolean moves = true;
        for (int i = 0; i < path.length && moves; i++) moves = onlyMoves(path[i]);
        int most = 0, drawn = 0, all = 1, inHeld = 0;
        // Those in one child of a group come one after another.
        View last = null, located = null;
        boolean lost = false;
        for (int i = 0; i < behind.size(); i++) {
            Backdrop b = behind.get(i);
            // One without a display list is off screen: all behind have been recorded in this pre-draw.
            if (!b.node.hasDisplayList()) continue;
            int depth = parts[i];
            boolean keeps = moves, holds = false;
            int times = 1;
            if (depth < b.path.length) {
                View child = b.path[depth];
                if (child != last) {
                    last = child;
                    lost = beyond.contains(child);
                    if (!lost && moves) {
                        View group = path[depth - 1];
                        if (group != located) {
                            located = group;
                            group.getLocationInWindow(groupAt);
                        }
                        lost = !shows(child, groupAt[0] - group.getScrollX(), groupAt[1] - group.getScrollY());
                        if (lost) beyond.add(child);
                    }
                }
                if (lost) continue;
                for (int k = depth; k < b.path.length; k++) {
                    View v = b.path[k];
                    holds |= v instanceof ViewGroup && !(v instanceof Box);
                    if (holds) held.add(v);
                    else blurring.add(v);
                    if (v == b.view) break;
                    keeps &= v instanceof Box && v.getBackground() == null;
                    if (v instanceof Box && ((Box) v).drawsInPieces()) times = Math.min(times * Box.PIECES, 1024);
                }
            }
            drawn += times;
            walks = (int) Math.min(walks + (long) b.walks * times, WALKS_FLAT);
            int adds = (int) Math.min((long) b.visits * times, WALKS_FLAT);
            all = Math.min(all + adds, WALKS_FLAT);
            if (holds) inHeld = Math.min(inHeld + adds, WALKS_FLAT);
            int covers = keeps ? b.covers(at[0], at[1], view.getWidth(), view.getHeight()) : 0;
            if (covers > 0 && covers >= most) {
                most = covers;
                kept = b;
            }
        }
        flat = walks > WALKS_MAX + WALKS_EACH * drawn;
        if (flat) {
            walks = WALKS_FLAT;
            visits = Math.min(1 + (kept == null ? 0 : kept.visits) + inHeld, WALKS_FLAT);
            // Counted all the same: a video or a ripple in one has it drawn from its node ({@link #drawContent}).
            if (visits >= VISITS_MAX) {
                blurring.addAll(held);
                held.clear();
            }
        } else {
            visits = all;
            blurring.clear();
            held.clear();
            kept = null;
        }
        flattening = flat || !beyond.isEmpty();
    }

    /**
     * Finds the backdrops this one's recording from `path[from]` on draws ({@link #behind}). Those attached after it
     * (rows a list made since, under its bar), which the window's pre-draw would reach after it, are recorded now:
     * {@link #bound} counts what their nodes visit in this frame. Every backdrop looks at all others in every frame,
     * so it goes on from what it found of the one before: the next is mostly in the same group, or the same child.
     */
    private void findBehind(int from) {
        behind.clear();
        boolean outermost = turn < 0;
        if (outermost) turn = attached.indexOf(this);
        long frame = view.getDrawingTime();
        View[] path = this.path;
        View last = null;
        boolean before = false;
        try {
            for (int i = 0, depth = 0, size = attached.size(); i < size; i++) {
                Backdrop b = attached.get(i);
                if (b == this || b.window != window) continue;
                View[] other = b.path;
                if (other == null) other = b.path = path(b.view);
                int shared = Math.min(path.length, other.length);
                if (depth == 0 || depth > shared || path[depth - 1] != other[depth - 1]) depth = 0;
                while (depth < shared && path[depth] == other[depth]) depth++;
                if (depth == path.length || depth <= from) continue;
                // One it is in has its path end in this one's.
                if (depth < other.length) {
                    View child = other[depth];
                    if (child != last) {
                        last = child;
                        ViewGroup group = (ViewGroup) path[depth - 1];
                        int index = group.indexOfChild(child);
                        before = index >= 0 && index < group.indexOfChild(path[depth])
                                && child.getVisibility() == View.VISIBLE && !onlyBlurs(child);
                    }
                    if (!before) continue;
                }
                if (i > turn && b.early != frame) {
                    b.record();
                    b.early = frame;
                }
                if (behind.size() == parts.length) parts = java.util.Arrays.copyOf(parts, parts.length * 2 + 8);
                parts[behind.size()] = depth;
                behind.add(b);
            }
        } finally {
            if (outermost) turn = -1;
        }
    }

    /** Whether so many backdrops may draw one another that their visits are counted ({@link #WALKS_FREE}). */
    private static boolean counts() {
        int size = attached.size();
        if (size > WALKS_FREE) return true;
        if (size <= WALKS_FREE_IN_PIECES) return false;
        if (Box.piecesStale) {
            Box.piecesStale = false;
            inPieces = false;
            for (int i = 0; i < size && !inPieces; i++) {
                for (android.view.ViewParent p = attached.get(i).view.getParent(); p != null && !inPieces; p = p.getParent()) {
                    inPieces = p instanceof Box && ((Box) p).clip && ((Box) p).decor.clipsCustom();
                }
            }
        }
        return inPieces;
    }

    /** How many pixels of a box in the window this one covered when it was recorded. */
    private int covers(int x, int y, int w, int h) {
        int across = Math.min(x + w, recordedAt[0] + recordedAt[2]) - Math.max(x, recordedAt[0]);
        int down = Math.min(y + h, recordedAt[1] + recordedAt[3]) - Math.max(y, recordedAt[1]);
        return across > 0 && down > 0 ? across * down : 0;
    }

    /** Whether {@code v} moves what is in it, but does not scale or turn it. */
    private static boolean onlyMoves(View v) {
        return movesOnly(Skew.matrix(v)) && !(v instanceof Box && ((Box) v).scalesChildren());
    }

    /**
     * Whether {@code v} may draw anything where the view is, its parent's content being at {@code x}, {@code y} in the
     * window and nothing around it doing more than move it.
     */
    private boolean shows(View v, int x, int y) {
        if (!onlyMoves(v) || v.getElevation() != 0) return true;
        x += v.getLeft() + Math.round(v.getTranslationX());
        y += v.getTop() + Math.round(v.getTranslationY());
        if (near(v, x, y, 0)) return true;
        if (Box.drawsInside(v)) return false;
        if (v.getClass() != Box.class) return true;
        Box box = (Box) v;
        if (!box.drawsOnlyViews() || near(v, x, y, box.decor.reach())) return true;
        if (box.contained()) return false;
        for (int i = 0; i < box.getChildCount(); i++) {
            View child = box.getChildAt(i);
            if (child.getVisibility() == View.VISIBLE && shows(child, x, y)) return true;
        }
        return false;
    }

    /** Whether {@code v}, at {@code x}, {@code y} in the window, comes within {@code pad} px of the view. */
    private boolean near(View v, int x, int y, int pad) {
        pad += 2; // Moves land on fractions of a pixel.
        return x - pad < at[0] + view.getWidth() && x + v.getWidth() + pad > at[0]
                && y - pad < at[1] + view.getHeight() && y + v.getHeight() + pad > at[1];
    }

    /** How many views are behind, in the blur's reach or not: those the node would refer to. */
    private static int viewsBehind(java.util.List<View> chain, int from) {
        int views = 0;
        for (int depth = from; depth + 1 < chain.size(); depth++) {
            ViewGroup group = (ViewGroup) chain.get(depth);
            for (int i = 0; i < group.getChildCount(); i++) {
                View child = group.getChildAt(i);
                if (child == chain.get(depth + 1)) break;
                if (child.getVisibility() == View.VISIBLE && !onlyBlurs(child)) views += views(child);
            }
        }
        return views;
    }

    private static int views(View v) {
        int views = 1;
        if (v instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) v;
            for (int i = 0; i < group.getChildCount(); i++) {
                View child = group.getChildAt(i);
                if (child.getVisibility() == View.VISIBLE) views += views(child);
            }
        }
        return views;
    }

    // --- Pictures kept of what a backdrop draws ------------------------------------------
    //
    // While a page scrolls under a blur the backdrop records on every frame, though what is behind it only moves: the
    // cards of a list were drawn anew each time, their text shaped and their paths built, 1–3 ms of the UI thread a
    // frame. So a box of the size of a card is drawn into a picture of its own once, and that picture into each
    // recording, until anything in the box changes. A box's invalidations reach the box around it, as those that make
    // a backdrop record again do ({@link #changed}), which forgets the picture ({@link Box#onDescendantInvalidated}).

    /** Tag of a child of a box: its picture ({@link Kept}). */
    private static final int R_PICTURE = 0x7f0e7f05;
    /** Tag of a child of a box: its picture without the blur of the backdrops in it ({@link Plain}). */
    private static final int R_PLAIN = 0x7f0e7f06;
    /** Whether any view may have one: until then {@link #forget}, which runs for every change, looks for none. */
    private static boolean plains;
    /** Counts the recordings, of every backdrop: the last one that left a box out ({@link Box#outOfReach}). */
    private static int recordings;
    /** The views that have a picture. */
    private static final java.util.Set<View> KEPT = java.util.Collections.newSetFromMap(new java.util.WeakHashMap<>());
    /** A box is being drawn into the picture kept of it: those in it are drawn as they are. */
    private static boolean keeping;

    /** A box as it draws, from {@code pad} px left of it and above it. */
    private static final class Kept {
        final android.graphics.Picture picture = new android.graphics.Picture();
        int pad;
    }

    /** Whether a box is drawn from a picture ({@link #drawKept}): one holding views, no larger than half the screen. */
    private static boolean keeps(Box box) {
        if (box.getChildCount() == 0 || !box.contained()) return false;
        android.util.DisplayMetrics screen = box.getResources().getDisplayMetrics();
        return (long) box.getWidth() * box.getHeight() * 2 <= (long) screen.widthPixels * screen.heightPixels
                && Skew.matrix(box).isIdentity();
    }

    /**
     * Draws {@code child} of {@code parent} into a backdrop's picture from the picture kept of it, taken first if there
     * is none, or not at all where the backdrop does not reach it. False: not such a child, nothing was drawn.
     */
    static boolean drawKept(Canvas canvas, Box parent, View child) {
        if (!(child instanceof Box) || canvas.isHardwareAccelerated() || keeping) return false;
        Box box = (Box) child;
        if (box.outOfReach == recordings) return true;
        // What a flat one draws of a glass view ({@link #leftOut}) is not for the others.
        if (flattening || !keeps(box)) return false;
        int pad = box.decor.reach();
        int left = child.getLeft() - pad, top = child.getTop() - pad;
        if (canvas.quickReject(left, top, child.getRight() + pad, child.getBottom() + pad)) return true;
        Object tag = child.getTag(R_PICTURE);
        Kept kept = tag instanceof Kept ? (Kept) tag : null;
        if (kept == null || kept.pad != pad) {
            kept = new Kept();
            kept.pad = pad;
            parent.keepsPictures = true;
            // Its drawing may invalidate it (a fade's next frame): it is then not kept.
            child.setTag(R_PICTURE, kept);
            keeping = true;
            try {
                Canvas own = kept.picture.beginRecording(child.getWidth() + 2 * pad, child.getHeight() + 2 * pad);
                own.translate(-left, -top);
                parent.drawChildAnew(own, child);
            } finally {
                keeping = false;
                kept.picture.endRecording();
            }
            if (child.getTag(R_PICTURE) != null) KEPT.add(child);
        }
        int save = canvas.save();
        canvas.translate(left, top);
        canvas.drawPicture(kept.picture);
        canvas.restoreToCount(save);
        return true;
    }

    /** What a box draws at its origin, without its opacity and transform, from {@code bounds} of it on. */
    private static final class Plain {
        final android.graphics.Picture picture = new android.graphics.Picture();
        final android.graphics.Rect bounds = new android.graphics.Rect();
    }

    /**
     * Draws {@code v} at the origin of {@code canvas}, without the blur of the backdrops in it, from a picture kept
     * until anything in it changes, which every {@link #flat} backdrop over it draws. False: it has none.
     */
    private static boolean drawPlain(Canvas canvas, View v) {
        if (!(v instanceof Box) || !(v.getParent() instanceof Box)) return false;
        Object tag = v.getTag(R_PLAIN);
        Plain plain = tag instanceof Plain ? (Plain) tag : null;
        if (plain == null) {
            Box box = (Box) v;
            android.util.DisplayMetrics screen = box.getResources().getDisplayMetrics();
            plain = new Plain();
            if (!box.drawsOnlyViews() || needsNode(box, true) || !reach(box, 0, 0, plain.bounds)) return false;
            if ((long) plain.bounds.width() * plain.bounds.height() * 2 > (long) screen.widthPixels * screen.heightPixels) {
                return false;
            }
            ((Box) box.getParent()).keepsPictures = true;
            // Its drawing may invalidate it (a fade's next frame): it is then not kept.
            box.setTag(R_PLAIN, plain);
            plains = true;
            keeping = true;
            try {
                Canvas own = plain.picture.beginRecording(plain.bounds.width(), plain.bounds.height());
                own.translate(-plain.bounds.left, -plain.bounds.top);
                box.draw(own);
            } finally {
                keeping = false;
                plain.picture.endRecording();
            }
            if (box.getTag(R_PLAIN) != null) KEPT.add(box);
        }
        int save = canvas.save();
        canvas.translate(plain.bounds.left, plain.bounds.top);
        canvas.drawPicture(plain.picture);
        canvas.restoreToCount(save);
        return true;
    }

    /**
     * Adds to {@code bounds} what {@code v}, at {@code x}, {@code y} in it, and the views in it draw over. False:
     * one of them is scaled or turned.
     */
    private static boolean reach(View v, int x, int y, android.graphics.Rect bounds) {
        // Glyphs may reach past the lines of a text.
        int pad = v instanceof Box ? ((Box) v).decor.reach() : Box.drawsInside(v) ? 0 : v.getHeight();
        bounds.union(x - pad, y - pad, x + v.getWidth() + pad, y + v.getHeight() + pad);
        if (!(v instanceof Box) || Box.drawsInside(v)) return true;
        Box box = (Box) v;
        for (int i = 0; i < box.getChildCount(); i++) {
            View child = box.getChildAt(i);
            if (child.getVisibility() == View.VISIBLE && !(onlyMoves(child)
                    && reach(child, x + child.getLeft() + Math.round(child.getTranslationX()),
                            y + child.getTop() + Math.round(child.getTranslationY()), bounds))) {
                return false;
            }
        }
        return true;
    }

    /** Something in {@code child} changed, or it left its box: its pictures go. */
    static void forget(View child) {
        if (child.getTag(R_PICTURE) == null && (!plains || child.getTag(R_PLAIN) == null)) return;
        child.setTag(R_PICTURE, null);
        child.setTag(R_PLAIN, null);
        KEPT.remove(child);
    }

    /** Whether any view has a picture, which a change in it has to reach. */
    static boolean keepsAny() {
        return !KEPT.isEmpty();
    }

    /** Lets go of every picture, and of the bitmaps they draw ({@link Caches}). */
    static void clearCaches() {
        for (View v : KEPT) {
            v.setTag(R_PICTURE, null);
            v.setTag(R_PLAIN, null);
        }
        KEPT.clear();
    }

    /**
     * Draws what is behind the view into `canvas` (`sw` by `sh`), the window
     * moved so the view's place is at the origin. `capture`, when non-null,
     * samples the WebViews it draws (a render node's recording only).
     */
    private void record(Canvas canvas, java.util.List<View> chain, int from, int sw, int sh, int w, int h,
            Backdrop capture) {
        canvas.scale((float) sw / w, (float) sh / h);
        canvas.translate(rootAt[0] - at[0], rootAt[1] - at[1]);
        recording = true;
        try {
            drawUnder(canvas, chain.get(0));
            behind(canvas, chain, 0, capture, from);
        } finally {
            recording = false;
        }
    }

    /**
     * Draws {@link #under} into `canvas` from the top-left of `root`, the
     * view's window. Into a picture even when the backdrop is recorded into
     * the node: the node would otherwise refer to render nodes of another
     * window, which that window's renderer and this one's would both prepare
     * on every frame. A WebView, a video or a filter under the dialog is left
     * out of its blur, as a picture leaves them out.
     */
    private void drawUnder(Canvas canvas, View root) {
        if (under.isEmpty()) return;
        View[] views = under.toArray(new View[0]);
        if (!canvas.isHardwareAccelerated()) {
            Pictures.drawViews(canvas, root, views);
            return;
        }
        android.graphics.Picture picture = new android.graphics.Picture();
        Pictures.drawViews(picture.beginRecording(root.getWidth(), root.getHeight()), root, views);
        picture.endRecording();
        canvas.drawPicture(picture);
    }

    /**
     * Whether {@link #behind} would draw, from `chain[from]` on, something a
     * picture cannot hold ({@link #softwareCannotDraw}): the backdrop is then
     * recorded into the node directly.
     */
    private boolean needsRenderNodes(java.util.List<View> chain, int from) {
        boolean placed = true;
        for (View v : chain) placed &= placesAsLaidOut(v);
        for (int depth = from; depth + 1 < chain.size(); depth++) {
            ViewGroup group = (ViewGroup) chain.get(depth);
            View next = chain.get(depth + 1);
            group.getLocationInWindow(groupAt);
            int x = groupAt[0] - rootAt[0] - group.getScrollX(), y = groupAt[1] - rootAt[1] - group.getScrollY();
            for (int i = 0; i < group.getChildCount(); i++) {
                View child = group.getChildAt(i);
                if (child == next) break;
                if (child.getVisibility() != View.VISIBLE || onlyBlurs(child)) continue;
                if (softwareCannotDraw(child, x + child.getLeft(), y + child.getTop(), placed)) return true;
            }
        }
        return false;
    }

    private final int[] groupAt = new int[2];

    /** Whether what is in {@code v} shows where it is laid out: no transform, skew or shared element's scale moves it. */
    private static boolean placesAsLaidOut(View v) {
        return Skew.matrix(v).isIdentity() && !(v instanceof Box && ((Box) v).scalesChildren());
    }

    /**
     * Whether drawing `v` in software (into a picture) would leave out what it
     * shows: a WebView or a video (drawn by the RenderThread or a surface), and
     * over this one's recorded area, a render effect or a layer of its own
     * (filters, blend modes, transitions), the blur of another backdrop, or a
     * press ripple animating there ({@link Ripple}). A filtered view elsewhere
     * on the screen (a blurred picture in a card the blur is not over) is
     * drawn into the picture without its effect, where the picture's bounds
     * cut it out: it would otherwise keep every backdrop drawn after it in
     * recording into the node, its whole backdrop again on every frame. Nor
     * does it look into a box out of reach that the picture leaves out
     * ({@link #drawKept}): of a list's rows, those under the blur are few.
     * {@code v} is at {@code x}, {@code y} in the root, when {@code placed}:
     * everything around it shows where it is laid out ({@link #placesAsLaidOut}).
     */
    private boolean softwareCannotDraw(View v, int x, int y, boolean placed) {
        if (placed && v instanceof Box) {
            Box box = (Box) v;
            int pad = box.decor.reach();
            if (!recorded.intersects(x - pad, y - pad, x + v.getWidth() + pad, y + v.getHeight() + pad) && keeps(box)) {
                box.outOfReach = recordings;
                return false;
            }
        }
        if (v instanceof WebBox || v instanceof VideoBox || v instanceof android.view.TextureView
                || v instanceof android.view.SurfaceView) {
            return true;
        }
        if (Effects.layered(v) && overlapsRecorded(v)) return true;
        if (v != view && Decor.under(v) instanceof Decor && Decor.of(v).backdrop != null
                && (whole ? overlapsView(v, 0) : overlapsRecorded(v))) {
            return true;
        }
        // A picture leaves out ripples (`Ripple.draw`): one animating here must show in the blur.
        if (Ripple.animatingIn(v) && overlapsRecorded(v)) return true;
        // It leaves out the overscroll stretch too, a property of the scroller's render node.
        if (v instanceof ScrollBox && ((ScrollBox) v).stretching() && overlapsRecorded(v)) return true;
        if (v instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) v;
            placed = placed && placesAsLaidOut(v);
            for (int i = 0; i < group.getChildCount(); i++) {
                View child = group.getChildAt(i);
                if (child.getVisibility() == View.VISIBLE && softwareCannotDraw(child, x + child.getLeft() - group.getScrollX(),
                        y + child.getTop() - group.getScrollY(), placed)) {
                    return true;
                }
            }
        }
        return false;
    }

    private final android.graphics.Rect nestedRect = new android.graphics.Rect();

    /** Whether all of the view is looked at, on screen or not, for a recording that moves with the {@link #carrier}. */
    private boolean whole;

    /** Whether {@code v}, on screen or not, comes within {@code pad} px of the view. */
    private boolean overlapsView(View v, int pad) {
        for (View p = v; p != window && p.getParent() instanceof View; p = (View) p.getParent()) {
            if (!onlyMoves(p)) return true;
        }
        v.getLocationInWindow(groupAt);
        return near(v, groupAt[0], groupAt[1], pad);
    }

    /** Whether `v` shows on screen where this backdrop records. */
    private boolean overlapsRecorded(View v) {
        if (whole) return overlapsView(v, (int) Math.ceil(blurPx) + 1);
        return v.getGlobalVisibleRect(nestedRect) && android.graphics.Rect.intersects(nestedRect, recorded);
    }

    /** A WebView's functor must draw once, at its own size, before a filtered layer samples it. */
    private void sampleWebViews(View source) {
        if (source.getVisibility() != View.VISIBLE) return;
        if (source instanceof WebBox) {
            WebBox web = (WebBox) source;
            if (!sampledWebViews.contains(web)) {
                sampledWebViews.add(web);
                if (!webViews.contains(web)) web.retainCaptureLayer();
            }
            web.placeCaptureLayer();
        } else if (source instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) source;
            for (int i = 0; i < group.getChildCount(); i++) sampleWebViews(group.getChildAt(i));
        }
    }

    /**
     * Something moved as the window draws, after the pre-draw: a scroll view's content, which an animated scroll may
     * take several windows at once, or the heroes of a flight that starts. The layers of the web views sampled
     * ({@link WebLayer}) follow in the same frame.
     */
    static void moved() {
        for (int i = 0; i < attached.size(); i++) {
            java.util.ArrayList<WebBox> sampled = attached.get(i).webViews;
            // By index: every step of a scroll comes here.
            for (int j = 0; j < sampled.size(); j++) sampled.get(j).placeCaptureLayer();
        }
    }

    private void releaseWebViews() {
        for (WebBox web : webViews) web.releaseCaptureLayer();
        webViews.clear();
    }

    /** Draws what `chain[depth]` (a group, in its own space) shows behind `chain[depth + 1]`. */
    static void behind(Canvas canvas, java.util.List<View> chain, int depth) {
        behind(canvas, chain, depth, null, 0);
    }

    /**
     * As {@link #behind(Canvas, java.util.List, int)}, drawing nothing of the
     * groups above `chain[from]`: only their offsets and transforms, down to it.
     */
    private static void behind(Canvas canvas, java.util.List<View> chain, int depth, Backdrop capture, int from) {
        ViewGroup group = (ViewGroup) chain.get(depth);
        View next = chain.get(depth + 1);
        android.graphics.drawable.Drawable background = Decor.under(group);
        if (background != null && depth >= from) {
            // A group drawn first in this frame sizes its background only when it draws
            // (`View.drawBackground`), after this pre-draw: until then it painted nothing here.
            android.graphics.Rect bounds = background.getBounds();
            if (bounds.left != 0 || bounds.top != 0 || bounds.width() != group.getWidth()
                    || bounds.height() != group.getHeight()) {
                background.setBounds(0, 0, group.getWidth(), group.getHeight());
            }
            if (flattening && capture != null && capture.flat && (kept == null || kept.view != group)) {
                unblurred = group;
            }
            background.draw(canvas);
            unblurred = null;
        }
        for (int i = 0; i < group.getChildCount(); i++) {
            View child = group.getChildAt(i);
            if (child != next && (depth < from || child.getVisibility() != View.VISIBLE)) continue;
            if (flattening && capture != null && child != next && beyond.contains(child)) continue;
            if (recording && !canvas.isHardwareAccelerated() && child instanceof Box
                    && ((Box) child).outOfReach == recordings) {
                continue;
            }
            int save = canvas.save();
            canvas.translate(child.getLeft() - group.getScrollX(), child.getTop() - group.getScrollY());
            android.graphics.Matrix matrix = Skew.matrix(child);
            if (!matrix.isIdentity()) canvas.concat(matrix);
            if (child.getAlpha() < 1) canvas.saveLayerAlpha(null, Math.round(child.getAlpha() * 255));
            if (child == next) {
                if (depth + 2 < chain.size()) behind(canvas, chain, depth + 1, capture, from);
                canvas.restoreToCount(save);
                return;
            }
            if (onlyBlurs(child)) {
                canvas.restoreToCount(save);
                continue;
            }
            if (capture != null) capture.sampleWebViews(child);
            if (flattening) {
                drawContent(canvas, child);
            } else {
                // `View.draw` leaves out the child's render node and with it its outline clip (`Decor.drawClipped`).
                Decor.drawnWithoutNode = child;
                try {
                    child.draw(canvas);
                } finally {
                    Decor.drawnWithoutNode = null;
                }
            }
            canvas.restoreToCount(save);
        }
    }

    /**
     * While {@link #flattening}: draws `v` at the origin of `canvas` into a backdrop, with its display list but not
     * its render node, and without the blurs in {@link #blurring}.
     */
    private static void drawContent(Canvas canvas, View v) {
        if (blurring.contains(v) && (kept == null || kept.view != v)) {
            if ((kept == null || !java.util.Arrays.asList(kept.path).contains(v)) && drawPlain(canvas, v)) return;
            // Only a box draws its children itself ({@link #drawWithoutNode}), and a background the platform
            // draws has a render node, which the view on screen draws too. A filter in it is lost rather than all
            // the blurs that node brings.
            if ((v instanceof ViewGroup && !(v instanceof Box) || v.getBackground() != null) && !needsNode(v, false)) {
                drawPicture(canvas, v);
                return;
            }
            if (v.getBackground() == null) unblurred = v;
        }
        View around = Decor.drawnWithoutNode;
        Decor.drawnWithoutNode = v;
        try {
            v.draw(canvas);
        } finally {
            Decor.drawnWithoutNode = around;
            unblurred = null;
        }
    }

    /**
     * Whether a picture of `v` would leave out a WebView, a video, a stretch or, with `filters`, a filter or a blur
     * that stays ({@link #held}) in it, or stop what moves there.
     */
    private static boolean needsNode(View v, boolean filters) {
        if (v instanceof WebBox || v instanceof VideoBox || v instanceof android.view.TextureView
                || v instanceof android.view.SurfaceView || v instanceof ScrollBox && ((ScrollBox) v).stretching() || Ripple.animatingIn(v)
                || v instanceof ImageBox && ((ImageBox) v).playsAnimation()) {
            return true;
        }
        if (!(v instanceof ViewGroup)) return false;
        ViewGroup group = (ViewGroup) v;
        for (int i = 0; i < group.getChildCount(); i++) {
            View child = group.getChildAt(i);
            if (child.getVisibility() == View.VISIBLE && (filters && (Effects.layered(child) || held.contains(child))
                    || needsNode(child, filters))) {
                return true;
            }
        }
        return false;
    }

    /** Draws what shows of `v` on `canvas` through a picture, which refers to none of its render nodes. */
    private static void drawPicture(Canvas canvas, View v) {
        android.graphics.Rect clip = new android.graphics.Rect();
        if (!canvas.getClipBounds(clip)) return;
        android.graphics.Picture picture = new android.graphics.Picture();
        Canvas own = picture.beginRecording(clip.width(), clip.height());
        own.translate(-clip.left, -clip.top);
        v.draw(own);
        picture.endRecording();
        int save = canvas.save();
        canvas.translate(clip.left, clip.top);
        canvas.drawPicture(picture);
        canvas.restoreToCount(save);
    }

    /**
     * Draws `child` of `parent`, itself drawn without its render node ({@link #drawContent}), without the
     * child's too when that would bring blurs a {@link #flat} backdrop leaves out ({@link #blurring}): as
     * the node places it, but without a filter of its own. False: it does not, nothing was drawn.
     */
    static boolean drawWithoutNode(Canvas canvas, ViewGroup parent, View child) {
        if (Decor.drawnWithoutNode != parent || !canvas.isHardwareAccelerated() || !blurring.contains(child)) return false;
        int save = canvas.save();
        canvas.translate(child.getLeft(), child.getTop());
        android.graphics.Matrix matrix = Skew.matrix(child);
        if (!matrix.isIdentity()) canvas.concat(matrix);
        if (parent.getClipChildren()) canvas.clipRect(0, 0, child.getWidth(), child.getHeight());
        if (child.getClipBounds() != null) canvas.clipRect(child.getClipBounds());
        if (child.getAlpha() < 1) canvas.saveLayerAlpha(null, Math.round(child.getAlpha() * 255));
        drawContent(canvas, child);
        canvas.restoreToCount(save);
        return true;
    }

    /**
     * The deepest group of `chain` whose background hides everything drawn
     * before it where the view is, or 0: its background is opaque over its
     * whole box, the view's box lies inside it, no group from the root
     * down to it is translucent, and nothing on the chain scales or turns.
     * The backdrop starts there. A screen pushed
     * over another hides the one under it, which each backdrop on it would
     * otherwise record and the RenderThread walk again, on every frame the
     * covered screen is shown (the gallery's Styles over its index: five
     * layers of a progressive blur, 676 covered views, 112–146 ms of a Pixel
     * 10 Pro's RenderThread a frame in `prepareTree`).
     */
    private int coveredFrom(java.util.List<View> chain) {
        int last = chain.size() - 1;
        // The node holds the window's pixels in the box at the view's place, unturned and unscaled
        // (`onPreDraw`); only when nothing on the chain scales or turns is that box the view's own.
        for (View v : chain) {
            if (!movesOnly(Skew.matrix(v))) return 0;
        }
        android.graphics.RectF box = new android.graphics.RectF(0, 0, view.getWidth(), view.getHeight());
        int covered = 0;
        // The view's box in each group's space, from its parent up.
        for (int k = last - 1; k >= 1; k--) {
            View child = chain.get(k + 1);
            ViewGroup group = (ViewGroup) chain.get(k);
            box.offset(child.getLeft() - group.getScrollX() + child.getTranslationX(),
                    child.getTop() - group.getScrollY() + child.getTranslationY());
            if (box.left >= 0 && box.top >= 0 && box.right <= group.getWidth() && box.bottom <= group.getHeight()
                    && opaque(group)) {
                covered = k;
                break;
            }
        }
        // A translucent group shows what is behind it through its background.
        for (int k = 0; k <= covered; k++) {
            if (chain.get(k).getAlpha() < 1) return 0;
        }
        return covered;
    }

    /** Whether `matrix` only moves (a translation, or nothing). */
    private static boolean movesOnly(android.graphics.Matrix matrix) {
        if (matrix.isIdentity()) return true;
        float[] m = new float[9];
        matrix.getValues(m);
        return m[android.graphics.Matrix.MSCALE_X] == 1 && m[android.graphics.Matrix.MSCALE_Y] == 1
                && m[android.graphics.Matrix.MSKEW_X] == 0 && m[android.graphics.Matrix.MSKEW_Y] == 0
                && m[android.graphics.Matrix.MPERSP_0] == 0 && m[android.graphics.Matrix.MPERSP_1] == 0
                && m[android.graphics.Matrix.MPERSP_2] == 1;
    }

    /** Whether `view`'s background paints every pixel of its box opaquely (and nothing clips it). */
    private static boolean opaque(View view) {
        android.graphics.drawable.Drawable background = Decor.under(view);
        if (background instanceof android.graphics.drawable.ColorDrawable) {
            return android.graphics.Color.alpha(((android.graphics.drawable.ColorDrawable) background).getColor()) == 255
                    && background.getColorFilter() == null;
        }
        if (background instanceof Decor && view instanceof Box) {
            Decor decor = (Decor) background;
            return Decor.Color.alpha(decor.fill) == 255 && !decor.rounded() && decor.masks.length == 0
                    && decor.clipPath == null;
        }
        return false;
    }

    /**
     * Whether `view` draws nothing but its own blurred backdrop (a layer of a
     * progressive blur). A backdrop behind it leaves it out: its backdrop node
     * holds everything behind it again, siblings like it included, so layers
     * stacked this way each drew the window again for every layer under them
     * (five layers of a progressive blur: 31 times, 37 ms of a Pixel 10 Pro's
     * RenderThread a frame in `prepareTree`). Later layers then blur what is
     * behind the stack rather than the blur of the layers under them, which
     * looks the same.
     */
    private static boolean onlyBlurs(View view) {
        if (view.getClass() != Box.class || !(Decor.under(view) instanceof Decor)) return false;
        Box box = (Box) view;
        return box.decor.onlyBackdrop() && box.getChildCount() == 0
                && !box.hasShader() && view.getForeground() == null;
    }

    /** While {@link #flattening}: whether {@code box} is being drawn without its node, a blur in it. */
    static boolean drawsFlat(Box box) {
        return Decor.drawnWithoutNode == box && blurring.contains(box);
    }

    /** While {@link #flattening}: whether its view is being drawn into another backdrop without this blur. */
    boolean leftOut(Canvas canvas) {
        return unblurred == view || !canvas.isHardwareAccelerated();
    }

    /** Whether it changes colors, beside blurring them. */
    boolean colors() {
        return matrix != null;
    }

    /** Draws the blurred backdrop (the caller clips to the view's shape). */
    void draw(Canvas canvas) {
        if (canvas.isHardwareAccelerated() && node.hasDisplayList()) canvas.drawRenderNode(node);
    }
}
