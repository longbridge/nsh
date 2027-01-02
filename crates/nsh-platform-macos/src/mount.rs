//! Applies mount items to the views, in order. Each kind of content has
//! its module ([`crate::text`], [`crate::image`], [`crate::scroll`],
//! [`crate::text_input`], [`crate::navigation`], ...); this file only
//! keeps the view table and the tree.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use nsh_core::{
    Command, EventKind, EventPayload, LayoutAnimation, MountItem, NodeId, ROOT_ID, ViewKind,
    canvas::Damage, overlay::room,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    sight::Sights,
    surface::Surface,
    view::{Directions, Moved, NshView},
};

/// The views of a surface.
pub(crate) struct Mounter {
    /// Every live view by node id (the root included).
    pub(crate) views: FxHashMap<NodeId, NshView>,
    /// The root view.
    pub(crate) root: NshView,
    /// The overlays shown in panels the batch being applied may change
    /// ([`changed_panels`]).
    changed_panels: Option<Vec<NodeId>>,
    /// Animates the frame changes, insertions and removals of the rest of
    /// the batch.
    pub(crate) layout_animation: Option<LayoutAnimation>,
    /// How the content of a view follows its next frame
    /// (`MountItem::FrameContent`): the view, the mode and the size its
    /// children are laid out at.
    frame_content: Option<(
        NodeId,
        nsh_core::SharedResize,
        nsh_core::Size<nsh_core::Points>,
    )>,
    /// The moves views go on with (`MountItem::FrameFrom`), until their next
    /// frames.
    carried: nsh_core::transition::CarriedFrames,
    /// The surface lays out right to left.
    pub(crate) rtl: bool,
    /// Views whose drawing changed while they could not be seen
    /// ([`Mounter::draw_when_shown`]).
    stale: RefCell<Vec<NshView>>,
    /// During a window's live resize, the views out of sight whose frames
    /// wait to be placed ([`Mounter::place_shown`]).
    unplaced: RefCell<Vec<NshView>>,
    /// Whether the window is in a live resize.
    live_resize: bool,
    /// The ancestors [`Mounter::revisit`] resolved (kept for the
    /// allocations; cleared on each pass).
    sights: RefCell<Sights<NodeId>>,
    /// The same over the frames waiting to be placed
    /// ([`Mounter::place_shown`]).
    planned_sights: RefCell<Sights<NodeId>>,
    /// The views the batch being applied deletes
    /// ([`Mounter::begin_batch`]).
    deleting: FxHashSet<NodeId>,
    /// The views the batch being applied removed and has not put back: one
    /// JS still refers to is deleted later.
    removed: FxHashSet<NodeId>,
    /// A batch is being applied: [`Mounter::draw_when_shown`] keeps its
    /// views in `drawn` for [`Mounter::end_batch`].
    batching: Cell<bool>,
    /// The views whose drawing the batch changed, with what changed: once
    /// it is applied they are drawn if they show, with one [`Sights`] pass
    /// for all of them ([`Mounter::draw_shown`]).
    drawn: RefCell<Vec<(NshView, Damage)>>,
    /// Views the batches deleted, out of their window and the table, whose
    /// release waits for the frames after the batch ([`release_later`]).
    released: Rc<Released>,
    /// The pictures of the batch's texts the engine thread painted
    /// ([`crate::text::prerender_into`]), until their items are applied.
    pub(crate) rasters: crate::text::Rasters,
    /// The inputs whose value from JS this batch dropped as stale: a
    /// selection JS set with it in the batch is stale too (its offsets are
    /// for the text JS had, not for what the user typed since).
    stale_values: Vec<NodeId>,
    /// Scroll views whose children or sticky list changed in this batch and
    /// need [`crate::scroll::front_sticky`] once the batch is applied.
    dirty_sticky: FxHashSet<NodeId>,
    /// Whether this batch mutated tree structure, geometry, scrolling, text, or
    /// selectability in a way that could affect an active area selection.
    selection_dirty: Cell<bool>,
    /// The views that lost the keyboard focus as this batch took them out
    /// of their window, the node that had it (the view's own, or a link's of
    /// its text), and whether the batch put them in a parent again
    /// ([`Mounter::report_moved_blurs`]).
    unfocused: RefCell<Vec<(NshView, NodeId, bool)>>,
}

/// Whether `a` and `b` are identical in every field except `transform` and
/// `opacity`, and carry no transitions, keyframe animations, or backface
/// hiding. Exhaustive destructuring guarantees any future `ViewStyle` field
/// cannot silently bypass the full path.
fn transform_or_opacity_only(a: &nsh_core::ViewStyle, b: &nsh_core::ViewStyle) -> bool {
    let nsh_core::ViewStyle {
        background_color,
        border_radius,
        corner_radius,
        continuous_corners,
        borders,
        opacity: _,
        overflow_hidden,
        overflow_visible,
        transform: _,
        tint_color,
        accent_color,
        elevation,
        transform_origin,
        object_position,
        backface_hidden,
        effects,
        blend_mode,
        backdrop_material,
        glass_effect,
        glass_tint_color,
        glass_interactive,
        macos_backdrop,
        windows_backdrop,
        outline,
        hidden,
        cursor,
        transition,
        animation,
        shows_label,
        label_arrow_only,
    } = a;
    transition.is_none()
        && b.transition.is_none()
        && animation.is_none()
        && b.animation.is_none()
        && !*backface_hidden
        && !b.backface_hidden
        && *background_color == b.background_color
        && *border_radius == b.border_radius
        && *corner_radius == b.corner_radius
        && *continuous_corners == b.continuous_corners
        && *borders == b.borders
        && *overflow_hidden == b.overflow_hidden
        && *overflow_visible == b.overflow_visible
        && *tint_color == b.tint_color
        && *accent_color == b.accent_color
        && *elevation == b.elevation
        && *transform_origin == b.transform_origin
        && *object_position == b.object_position
        && *effects == b.effects
        && *blend_mode == b.blend_mode
        && *backdrop_material == b.backdrop_material
        && *glass_effect == b.glass_effect
        && *glass_tint_color == b.glass_tint_color
        && *glass_interactive == b.glass_interactive
        && *macos_backdrop == b.macos_backdrop
        && *windows_backdrop == b.windows_backdrop
        && *outline == b.outline
        && *hidden == b.hidden
        && *cursor == b.cursor
        && *shows_label == b.shows_label
        && *label_arrow_only == b.label_arrow_only
}

/// Whether `a` and `b` are identical in every field except `background_color`,
/// with no transitions or keyframe animations.
fn background_color_only(a: &nsh_core::ViewStyle, b: &nsh_core::ViewStyle) -> bool {
    let nsh_core::ViewStyle {
        background_color: _,
        border_radius,
        corner_radius,
        continuous_corners,
        borders,
        opacity,
        overflow_hidden,
        overflow_visible,
        transform,
        tint_color,
        accent_color,
        elevation,
        transform_origin,
        object_position,
        backface_hidden,
        effects,
        blend_mode,
        backdrop_material,
        glass_effect,
        glass_tint_color,
        glass_interactive,
        macos_backdrop,
        windows_backdrop,
        outline,
        hidden,
        cursor,
        transition,
        animation,
        shows_label,
        label_arrow_only,
    } = a;
    transition.is_none()
        && b.transition.is_none()
        && animation.is_none()
        && b.animation.is_none()
        && *border_radius == b.border_radius
        && *corner_radius == b.corner_radius
        && *continuous_corners == b.continuous_corners
        && *borders == b.borders
        && *opacity == b.opacity
        && *overflow_hidden == b.overflow_hidden
        && *overflow_visible == b.overflow_visible
        && *transform == b.transform
        && *tint_color == b.tint_color
        && *accent_color == b.accent_color
        && *elevation == b.elevation
        && *transform_origin == b.transform_origin
        && *object_position == b.object_position
        && *backface_hidden == b.backface_hidden
        && *effects == b.effects
        && *blend_mode == b.blend_mode
        && *backdrop_material == b.backdrop_material
        && *glass_effect == b.glass_effect
        && *glass_tint_color == b.glass_tint_color
        && *glass_interactive == b.glass_interactive
        && *macos_backdrop == b.macos_backdrop
        && *windows_backdrop == b.windows_backdrop
        && *outline == b.outline
        && *hidden == b.hidden
        && *cursor == b.cursor
        && *shows_label == b.shows_label
        && *label_arrow_only == b.label_arrow_only
}

/// Items known never to change tree structure, layout geometry, scroll
/// offsets, visibility, transforms, text content, or `selectable_view`.
/// Everything else — including any future `MountItem` variant — marks the
/// active area selection dirty so cached hit-test geometry cannot go stale.
fn item_keeps_selection_geometry(item: &MountItem) -> bool {
    matches!(
        item,
        MountItem::TrackStates { .. }
            | MountItem::ProjectStates { .. }
            | MountItem::Directions(_)
            | MountItem::Events { .. }
            | MountItem::Image { .. }
            | MountItem::Refreshing { .. }
            | MountItem::Canvas { .. }
            | MountItem::Shader { .. }
            | MountItem::GpuView { .. }
            | MountItem::ShaderTransition { .. }
            | MountItem::NavShader { .. }
            | MountItem::ShaderInput { .. }
            | MountItem::Appearance { .. }
            | MountItem::Keymap(_)
            | MountItem::AccessibilityLabel { .. }
            | MountItem::LayoutAnimation(_)
            | MountItem::Animation(_)
            | MountItem::AnimationBindings { .. }
            | MountItem::Gestures { .. }
            | MountItem::InputValue { .. }
            | MountItem::ComponentPropSlots { .. }
            | MountItem::ComponentProps { .. }
            | MountItem::ViewStyle { .. }
            | MountItem::ViewProps { .. }
    )
}

/// The overlays shown in panels ([`crate::popup`]) that `items` may change,
/// asked while the views are still where they were. The core marks a backdrop
/// reader in one ([`MountItem::ShaderInput`]) for what changed in the window
/// below or in another panel too, which is no part of its backdrop. `None`:
/// any may have changed, or nothing asks.
fn changed_panels(views: &FxHashMap<NodeId, NshView>, items: &[MountItem]) -> Option<Vec<NodeId>> {
    use MountItem as M;
    if !crate::popup::any_open() || !items.iter().any(|i| matches!(i, M::ShaderInput { .. })) {
        return None;
    }
    let mut changed = Vec::new();
    // A view not made yet shows once inserted, which tells of its parent.
    let mut tell = |id: &NodeId| {
        if let Some(overlay) = views.get(id).and_then(crate::popup::overlay_of)
            && !changed.contains(&overlay)
        {
            changed.push(overlay);
        }
    };
    for item in items {
        match item {
            // They change no pixels.
            M::ShaderInput { .. }
            | M::Events { .. }
            | M::Gestures { .. }
            | M::Keymap(_)
            | M::AccessibilityLabel { .. }
            | M::LayoutAnimation(_)
            | M::Animation(_)
            | M::ComponentPropSlots { .. }
            | M::Directions(_)
            | M::InputContent { .. } => {}
            // A view that moves leaves where it was with no `Remove`.
            M::Insert { parent, child, .. } => {
                tell(parent);
                tell(child);
            }
            M::ProjectStates { id, .. }
            | M::ScrollConfig { id, .. }
            | M::ScrollBy { id, .. }
            | M::StickyCells { id, .. }
            | M::ScrollBehavior { id, .. }
            | M::Refreshing { id, .. }
            | M::AnimationBindings { id, .. } => tell(id),
            _ => tell(&item.view()?),
        }
    }
    Some(changed)
}

/// Whether applying `item` itself tells [`crate::sight`] what it moves, shows
/// or uncovers, so a batch of such items alone needs no pass over the views
/// put off ([`Surface::revisit_after_batch`]). An item not listed counts as a
/// move whatever it did: a view left out here would stay blank.
fn item_tells_sight(item: &MountItem) -> bool {
    matches!(
        item,
        // Placing a view tells its moves (`NshView::place`), and so does an
        // offset that changes (`crate::scroll::apply_offset`).
        MountItem::Frame { .. }
            | MountItem::ScrollContent { .. }
            | MountItem::ScrollBy { .. }
            // The mounter tells for these.
            | MountItem::Insert { .. }
            | MountItem::Delete { .. }
            | MountItem::ViewStyle { .. }
            // What leaves shows nothing by it.
            | MountItem::Remove { .. }
            // Read only for frames that wait, which each batch looks at.
            | MountItem::Overflow { .. }
            // The rest is not about where views are.
            | MountItem::Create { .. }
            | MountItem::FrameFrom { .. }
            | MountItem::FrameContent { .. }
            | MountItem::LayoutAnimation(_)
            | MountItem::Text { .. }
            | MountItem::Canvas { .. }
            | MountItem::Image { .. }
            | MountItem::Shader { .. }
            | MountItem::ShaderInput { .. }
            | MountItem::GpuView { .. }
            | MountItem::InputValue { .. }
            | MountItem::InputContent { .. }
            | MountItem::ViewProps { .. }
            | MountItem::Events { .. }
            | MountItem::TrackStates { .. }
            | MountItem::Gestures { .. }
            | MountItem::Directions(_)
            | MountItem::AccessibilityLabel { .. }
    )
}

/// The deleted views waiting to be freed, and what is left of those that were.
#[derive(Default)]
struct Released {
    views: RefCell<Vec<NshView>>,
    /// Those of them something else still held when their turn came, for the
    /// most part their parent, deleted too: they go after all of `views`,
    /// parents first, whatever order the core deleted them in.
    held: RefCell<Vec<NshView>>,
    /// Texts to use again for new nodes ([`NshView::recycle`]).
    spare: RefCell<Vec<NshView>>,
}

impl Released {
    /// How many views wait to be freed.
    fn waiting(&self) -> usize {
        self.views.borrow().len() + self.held.borrow().len()
    }
}

/// The most texts kept to use again: a dense page's, about 1 KB each.
const SPARE_TEXTS: usize = 1024;

/// The time a frame spends releasing deleted views ([`release_later`]),
/// more only once it falls behind ([`Pace`]).
const RELEASE_TIME: std::time::Duration = std::time::Duration::from_millis(1);

/// How often to look whether freeing at [`RELEASE_TIME`] a frame gets ahead
/// of what is deleted, and once it does not, the time whose deletions may
/// wait, in seconds.
const RELEASE_WITHIN: f64 = 4.0;

/// The most of the waiting views a display frame frees because it is
/// behind, however late it comes: about what [`RELEASE_TIME`] frees anyway
/// while less than a few large pages wait. A frame of the deadline timer has
/// no such limit even if the window shows: one said to show may get no
/// display frames at all.
const BEHIND_DRAWN: f64 = 1.0 / 60.0;

/// Whether the views waiting to be freed get fewer.
struct Pace {
    /// When that was last looked at, and how many waited: `None` the first
    /// time, when batches may just have deleted them.
    looked: f64,
    waited: Option<usize>,
    /// They did not. Stays so until none wait.
    behind: bool,
}

impl Pace {
    fn new(now: f64) -> Self {
        Self {
            looked: now,
            waited: None,
            behind: false,
        }
    }

    /// How many of the `waiting` views a frame at `now` frees whatever time
    /// that takes, `last` seconds after the frame before it: none while they
    /// get fewer, so a page however large is freed at [`RELEASE_TIME`] a
    /// frame. Once behind, the share of them that `last` is of
    /// [`RELEASE_WITHIN`]: what waits then stays at about what is deleted in
    /// that time, however rarely frames come and however long freeing one
    /// view takes. `drawn`: a display frame ([`BEHIND_DRAWN`]).
    fn owed(&mut self, waiting: usize, now: f64, last: f64, drawn: bool) -> usize {
        if !self.behind && now - self.looked >= RELEASE_WITHIN {
            self.behind = self.waited.is_some_and(|before| waiting >= before);
            self.waited = Some(waiting);
            self.looked = now;
        }
        if !self.behind {
            return 0;
        }
        let most = if drawn { BEHIND_DRAWN } else { 1.0 };
        (waiting as f64 * (last / RELEASE_WITHIN).clamp(0.0, most)).ceil() as usize
    }
}

/// The batch moves `view`: bars of scroll views in it are placed again once
/// it is applied ([`crate::scroll::pin_moved_bars`]).
fn bars_moved(surface: &Surface, view: &NshView) {
    if view.scroll_count() > 0 {
        surface.moved_bars.borrow_mut().moved(view.id());
    }
}

impl Mounter {
    pub(crate) fn new(root: NshView) -> Self {
        let mut views = FxHashMap::default();
        views.insert(ROOT_ID, root.clone());
        Mounter {
            changed_panels: None,
            views,
            root,
            layout_animation: None,
            frame_content: None,
            carried: Default::default(),
            rtl: false,
            stale: RefCell::default(),
            unplaced: RefCell::default(),
            live_resize: false,
            sights: RefCell::default(),
            planned_sights: RefCell::default(),
            deleting: FxHashSet::default(),
            removed: FxHashSet::default(),
            batching: Cell::new(false),
            drawn: RefCell::default(),
            released: Rc::default(),
            rasters: crate::text::Rasters::default(),
            stale_values: Vec::new(),
            dirty_sticky: FxHashSet::default(),
            selection_dirty: Cell::new(false),
            unfocused: RefCell::default(),
        }
    }

    /// Removes every view but the root.
    pub(crate) fn clear(&mut self) {
        for child in self.root.child_views() {
            child.unparent();
        }
        let root = self.root.clone();
        for (_, view) in self.views.drain() {
            if view != root && view.has_parent() {
                view.unparent();
            }
        }
        crate::links::host();
        self.views.insert(ROOT_ID, root);
        self.layout_animation = None;
        self.frame_content = None;
        self.carried.clear();
        self.stale.borrow_mut().clear();
        self.dirty_sticky.clear();
    }

    /// `view`'s drawing changed in `damage` (on every frame of an animation
    /// of a canvas's values): that is drawn again now if it can be seen,
    /// else the whole view when it shows ([`Mounter::revisit`]). Lists keep
    /// rows out of sight, and a pulse on each of them would otherwise
    /// redraw them all on every frame.
    pub(crate) fn draw_when_shown(&self, view: &NshView, damage: Damage) {
        // Already waiting: it was out of sight, and anything that could
        // show it since (`crate::sight::moved`) has the frame revisit it. Charts
        // below the fold get new values on every frame of their appear.
        // No picture waits for it: one kept would hold its whole atlas
        // until the view shows, if ever. But the batch that changes a text
        // may bring it in sight, as a table does with a row it uses again:
        // its picture waits until the batch is applied.
        if view.is_stale() {
            if self.batching.get()
                && crate::text::has_raster(view)
                && let Ok(mut drawn) = self.drawn.try_borrow_mut()
            {
                drawn.push((view.clone(), Damage::All));
            } else {
                crate::text::drop_raster(view);
            }
            return;
        }
        // A batch's texts change by the hundred (a table's quotes): each
        // asking on its own would resolve its ancestors again, once per
        // text. They are decided together once the batch is applied, when
        // its frames are too.
        if self.batching.get()
            && let Ok(mut drawn) = self.drawn.try_borrow_mut()
        {
            drawn.push((view.clone(), damage));
            return;
        }
        let shown = view.shown();
        self.draw_or_wait(view, damage, shown);
    }

    /// Draws `view`'s `damage` now if it is `shown`, else when it shows.
    fn draw_or_wait(&self, view: &NshView, damage: Damage, shown: bool) {
        if shown {
            match damage {
                Damage::Rect(r) => view.redraw_rect(r),
                _ => view.redraw(),
            }
            // A picture the redraw did not show (a part redrawn in Core
            // Animation's backing store, no content layer yet) is of no use
            // to a later one: only a text's first drawing may show it.
            crate::text::drop_raster(view);
        } else {
            // Drawn when it shows, if ever: no pending raster waits for it,
            // and a stale text drops its old picture so an unscaled
            // `kCAGravityBottomLeft` bitmap cannot protrude past a resized box.
            crate::text::drop_raster(view);
            view.drop_stale_content();
            if view.set_stale(true) {
                self.stale.borrow_mut().push(view.clone());
            }
        }
    }

    /// Draws the views the batch changed ([`Mounter::draw_when_shown`])
    /// that can be seen, resolving each ancestor once for all of them;
    /// the others wait until they show.
    fn draw_shown(&self) {
        let drawn = std::mem::take(&mut *self.drawn.borrow_mut());
        if drawn.is_empty() {
            return;
        }
        let decided: Vec<(NshView, Damage, bool)> = match self.sights.try_borrow_mut() {
            Ok(mut sights) => {
                // Nothing moves while it decides (drawing comes after).
                sights.clear();
                let tree = MounterViews::new(&self.views);
                let decided = drawn
                    .into_iter()
                    .filter(|(view, _)| self.alive(view))
                    .map(|(view, damage)| {
                        let id = view.id();
                        let shown = sights.shows(&tree, &id);
                        (view, damage, shown)
                    })
                    .collect();
                sights.clear();
                decided
            }
            Err(_) => drawn
                .into_iter()
                .filter(|(view, _)| self.alive(view))
                .map(|(view, damage)| {
                    let shown = view.shown();
                    (view, damage, shown)
                })
                .collect(),
        };
        let mut back = Vec::new();
        for (view, damage, shown) in decided {
            // Put off by an earlier batch, or an earlier change of this one.
            if view.is_stale() {
                if shown {
                    back.push(view);
                } else {
                    crate::text::drop_raster(&view);
                }
                continue;
            }
            self.draw_or_wait(&view, damage, shown);
        }
        if back.is_empty() {
            return;
        }
        // Without the stale list there is no telling them from those a pass
        // is still to draw: they wait for it, without their pictures.
        let Ok(mut stale) = self.stale.try_borrow_mut() else {
            back.iter().for_each(crate::text::drop_raster);
            return;
        };
        // Once each, whatever changed it.
        back.retain(|view| view.set_stale(false));
        stale.retain(NshView::is_stale);
        drop(stale);
        self.draw_back(&back);
    }

    /// Draws `views`, no longer stale, now that they show.
    fn draw_back(&self, views: &[NshView]) {
        crate::text::paint_shown(views, |view| view.used_again(&self.views));
        for view in views {
            view.redraw();
            // A picture taken while drawing was deferred lacks this content.
            crate::shader::ui_changed(view);
            crate::shader::shown(view);
            crate::gpu_view::shown(view);
            crate::transition::shown(view);
        }
    }

    /// Takes views the surface put off while a batch held the mounter
    /// ([`crate::surface::Surface::draw_when_shown`]); whether it could.
    pub(crate) fn adopt_stale(&self, views: &mut Vec<NshView>) -> bool {
        let Ok(mut stale) = self.stale.try_borrow_mut() else {
            return false;
        };
        stale.append(views);
        true
    }

    /// Draws the views [`Mounter::draw_when_shown`] put off that can be
    /// seen now (after scrolls, batches and frames). Views out of the tree
    /// wait (their content is drawn once they show); deleted ones are
    /// dropped. Whether the pass ran (it does not while one runs).
    ///
    /// The views it keeps share their ancestors: each ancestor's visible
    /// part is resolved once per pass ([`Sights`]), which keeps a pass
    /// over the hundreds of out-of-sight views of a long page cheap.
    pub(crate) fn revisit(&self) -> bool {
        let Ok(mut stale) = self.stale.try_borrow_mut() else {
            return false;
        };
        if stale.is_empty() {
            return true;
        }
        let Ok(mut sights) = self.sights.try_borrow_mut() else {
            return false;
        };
        // Nothing moves while the pass decides (drawing comes after), so
        // what it resolves stays true until it ends.
        sights.clear();
        let tree = MounterViews::new(&self.views);
        let mut shown: Vec<NshView> = stale
            .extract_if(.., |v| {
                let id = v.id();
                self.views.get(&id) != Some(v) || sights.shows(&tree, &id)
            })
            .collect();
        sights.clear();
        drop(sights);
        drop(stale);
        // One drawn since it was put off, or here twice (`adopt_stale`),
        // has nothing left to draw.
        shown.retain(|view| view.set_stale(false) && self.alive(view));
        self.draw_back(&shown);
        true
    }

    /// The window's live resize starts or ends. Its end places every view
    /// still waiting, so nothing outside a drag sees a frame not applied.
    pub(crate) fn set_live_resize(&mut self, on: bool) {
        self.live_resize = on;
        if !on {
            for view in std::mem::take(self.unplaced.get_mut()) {
                view.set_unplaced(false);
                if self.alive(&view) {
                    view.moved();
                }
            }
        }
    }

    /// Places the views whose frames waited and that can be seen now, where
    /// they are or where they go: left where it is, a view whose new frame is
    /// out of sight would stay on screen over what took its place. Seen
    /// counts what overflows a view, which moves with it: a label on a
    /// zero-width anchor shows though the anchor has no area. A window's
    /// live resize changes the frame of every view of a long page on every
    /// size, and moving a view costs the main thread and Core Animation's
    /// commit whether it shows or not.
    pub(crate) fn place_shown(&self) {
        let Ok(mut unplaced) = self.unplaced.try_borrow_mut() else {
            return;
        };
        if unplaced.is_empty() {
            return;
        }
        let Ok(mut sights) = self.sights.try_borrow_mut() else {
            return;
        };
        let Ok(mut planned) = self.planned_sights.try_borrow_mut() else {
            return;
        };
        sights.clear();
        planned.clear();
        let tree = MounterViews::new(&self.views);
        let planned_tree = MounterPlanned(MounterViews::new(&self.views));
        let shown: Vec<NshView> = unplaced
            .extract_if(.., |v| {
                let id = v.id();
                self.views.get(&id) != Some(v)
                    || planned.tree_shows(&planned_tree, &id)
                    || sights.tree_shows(&tree, &id)
            })
            .collect();
        sights.clear();
        planned.clear();
        drop(sights);
        drop(planned);
        drop(unplaced);
        for view in shown {
            view.set_unplaced(false);
            if self.alive(&view) {
                view.moved();
            }
        }
    }

    /// Whether frames wait to be placed ([`Mounter::place_shown`]).
    pub(crate) fn has_unplaced(&self) -> bool {
        self.unplaced.try_borrow().is_ok_and(|u| !u.is_empty())
    }

    /// Whether a pass would find something to do, asked of every view put
    /// off whatever told [`crate::sight`]: tests check with it that a pass
    /// left out was not needed.
    #[cfg(test)]
    pub(crate) fn misses_a_pass(&self) -> bool {
        let tree = MounterViews::new(&self.views);
        let mut sights = Sights::default();
        self.stale.borrow().iter().any(|v| {
            let id = v.id();
            self.views.get(&id) != Some(v) || sights.shows(&tree, &id)
        })
    }

    /// Whether `view` is still mounted (not deleted).
    fn alive(&self, view: &NshView) -> bool {
        self.views.get(&view.state().id) == Some(view)
    }

    /// Whether the batch being applied removed or deleted `view` or a view
    /// around it, though its removal may still animate.
    fn taken_out(&self, view: &NshView) -> bool {
        let mut at = Some(view.clone());
        while let Some(view) = at {
            let id = view.id();
            if self.deleting.contains(&id) || self.removed.contains(&id) {
                return true;
            }
            at = view.parent_view();
        }
        false
    }

    /// Whether `view` is here to stay: what the app took out may show on as
    /// its removal animates, and what is in a modal as that one closes.
    pub(crate) fn has(&self, view: &NshView) -> bool {
        let mut at = Some(view.clone());
        while let Some(view) = at {
            if !self.alive(&view) || view.state().modal_exiting {
                return false;
            }
            at = view.parent_view();
        }
        !crate::transition::animating_out(view)
    }

    /// A batch is about to be applied: notes what it deletes, so a
    /// subtree leaves its window with its root alone.
    pub(crate) fn begin_batch(&mut self, items: &[MountItem]) {
        self.batching.set(true);
        crate::view::next_batch();
        self.changed_panels = changed_panels(&self.views, items);
        crate::view::begin_bare_leaves();
        self.selection_dirty.set(
            items
                .iter()
                .any(|item| !item_keeps_selection_geometry(item)),
        );
        // The cells of the batch (#2066): their role comes after their
        // `Insert`, as the mount is bottom-up.
        crate::view::CELL_IDS.with_borrow_mut(|ids| {
            ids.clear();
            for item in items {
                if let MountItem::ViewProps { id, props } = item {
                    if props.accessibility.role == nsh_core::AccessibilityRole::Cell {
                        ids.insert(*id);
                    } else {
                        ids.remove(id);
                    }
                }
            }
        });
        let mut translucent = rustc_hash::FxHashSet::default();
        crate::view::VIEW_IDS.with_borrow_mut(|ids| {
            ids.clear();
            let mut texts = rustc_hash::FxHashSet::default();
            for item in items {
                if let MountItem::ViewStyle { id, style } = item
                    && style.opacity < 1.0
                    && !self.views.contains_key(id)
                {
                    translucent.insert(*id);
                }
                let (id, view) = match item {
                    MountItem::Create {
                        id,
                        kind: ViewKind::Text,
                    } => {
                        texts.insert(*id);
                        continue;
                    }
                    MountItem::ViewStyle { id, style } => (
                        id,
                        if texts.contains(id) {
                            !crate::decor::bare_style(style)
                        } else {
                            !crate::decor::boxable_style(style)
                        },
                    ),
                    MountItem::Events { id, events } => (
                        id,
                        if texts.contains(id) {
                            !crate::view::leaf_events(*events)
                        } else {
                            *events != Default::default()
                        },
                    ),
                    MountItem::TrackStates { id, states } => (id, *states != 0),
                    MountItem::Shader { id, layer } => (id, layer.is_some()),
                    MountItem::GpuView { id, source } => (id, source.is_some()),
                    MountItem::ViewProps { id, props } => (id, {
                        if props.accessibility.role == nsh_core::AccessibilityRole::Cell {
                            let mut props = (**props).clone();
                            props.accessibility = Default::default();
                            props.test_id = None;
                            props.selection_margins = Default::default();
                            props != Default::default()
                        } else if props.selection_margins != Default::default() {
                            let mut props = (**props).clone();
                            props.selection_margins = Default::default();
                            props != Default::default()
                        } else {
                            **props != Default::default()
                        }
                    }),
                    _ => continue,
                };
                if view {
                    ids.insert(*id);
                }
            }
        });
        crate::view::TRANSLUCENT_IDS.set(translucent);
        self.deleting.clear();
        self.deleting
            .extend(items.iter().filter_map(|item| match item {
                MountItem::Delete { id } => Some(*id),
                _ => None,
            }));
    }

    /// Shows the texts `rasters` painted again out of sparse atlases
    /// ([`crate::text::Rasters::take_moved`]) in their views, which let go
    /// of the old atlases.
    pub(crate) fn show_moved(&self, mut rasters: crate::text::Rasters) {
        for (id, moved, from) in rasters.take_moved() {
            if let Some(view) = self.get(id) {
                view.show_moved(moved, from);
            }
        }
    }

    /// The focused views the batch moved, taken out of their window and put
    /// back in one, hear their blur. The core blurs a view left out of any
    /// window itself (one still in it only as its removal animates too), and
    /// a deleted one hears none.
    fn report_moved_blurs(&self, surface: &Surface) {
        let moved: Vec<(NshView, NodeId)> = self
            .unfocused
            .borrow_mut()
            .extract_if(.., |(view, _, moved)| {
                *moved && view.key_window().is_some() && !crate::transition::animating_out(view)
            })
            .map(|(view, node, _)| (view, node))
            .collect();
        for (_, node) in moved.iter().filter(|(view, _)| self.alive(view)) {
            surface.event(*node, EventKind::Blur, EventPayload::None);
        }
    }

    /// The batch is applied.
    pub(crate) fn end_batch(&mut self, surface: &Rc<Surface>) {
        self.batching.set(false);
        crate::transition::end_batch(surface, |p| self.views.get(&p.id()) == Some(p));
        self.report_moved_blurs(surface);
        self.unfocused.get_mut().clear();
        crate::view::CELL_IDS.with_borrow_mut(|ids| ids.clear());
        crate::view::VIEW_IDS.with_borrow_mut(|ids| ids.clear());
        crate::view::TRANSLUCENT_IDS.take();
        if !self.dirty_sticky.is_empty() {
            for id in self.dirty_sticky.drain() {
                if let Some(view) = self.views.get(&id) {
                    crate::scroll::front_sticky(view);
                }
            }
        }
        // Texts the batch left alone, painted again out of sparse atlases;
        // the pictures of items it did not apply (their views gone) go.
        let mut rasters = std::mem::take(&mut self.rasters);
        let painting = rasters.painting();
        self.show_moved(rasters);
        self.draw_shown();
        crate::view::dress_shown_leaves();
        // The engine thread may still paint the pictures just shown: they
        // are done before anything below, or Core Animation's commit, reads
        // them. A text it could not paint draws here.
        for id in painting
            .map(crate::text::Painting::wait)
            .unwrap_or_default()
        {
            if let Some(view) = self.get(id) {
                self.draw_when_shown(view, Damage::All);
            }
        }
        crate::view::compact_gone_leaves();
        self.layout_animation = None;
        self.frame_content = None;
        self.carried.clear();
        self.stale_values.clear();
        crate::navigation::end_batch(surface);
        crate::input::release_hidden_focus(surface);
        crate::links::host();
        crate::system::end_batch(surface);
        crate::input::content_moved(surface, None);
        // The views the batch took out live on, until `release_later` frees
        // them or JS lets go of them: a selection in one ends here, or it
        // could still be copied.
        if self.selection_dirty.replace(false) {
            let gone = |view: &NshView| self.taken_out(view);
            crate::text::end_batch(surface, gone);
            crate::selectable_view::end_batch(surface, gone);
        }
        if !self.removed.is_empty() {
            crate::system::end_removed(surface, |id| {
                self.views.get(&id).is_some_and(|v| self.taken_out(v))
            });
        }
        self.deleting.clear();
        self.removed.clear();
        release_later(surface, &self.released);
    }

    /// Runs `f`, a scroll item's work, with the view table lent to
    /// `surface` ([`Surface::lent_views`]): moving an offset pins the scroll
    /// view's sticky cells, looked up by node id, and the mounter is
    /// borrowed while it applies the batch. (The cells of a list in the
    /// viewport are deeper than the scroll view's children.)
    fn lend_views(&mut self, surface: &Surface, f: impl FnOnce()) {
        let views = std::mem::take(&mut self.views);
        let lent = surface.lent_views.replace(Some(views));
        debug_assert!(lent.is_none(), "views lent twice");
        f();
        self.views = surface
            .lent_views
            .take()
            .expect("the views lent to the surface");
    }

    /// How many deleted views wait to be freed.
    #[cfg(test)]
    pub(crate) fn waiting_to_be_freed(&self) -> usize {
        self.released.waiting()
    }

    fn get(&self, id: NodeId) -> Option<&NshView> {
        let view = self.views.get(&id);
        if view.is_none() {
            log::debug!("mount: no view {id}");
        }
        view
    }

    pub(crate) fn apply(&mut self, surface: &Rc<Surface>, item: &MountItem) {
        // A plain view is made with no backing layer (#2066). Items that
        // write only to its view, its state, its frame or its leaves' box
        // can come before it has one; any other item about it gets it its
        // layer first. Items about no view only reach views that already
        // have their layer, or write state that `ensure_backed` reads.
        if !matches!(
            item,
            MountItem::Create { .. }
                | MountItem::Insert { .. }
                | MountItem::Remove { .. }
                | MountItem::Delete { .. }
                | MountItem::Frame { .. }
                | MountItem::ViewStyle { .. }
                | MountItem::Text { .. }
                | MountItem::Events { .. }
                | MountItem::TrackStates { .. }
                | MountItem::ViewProps { .. }
                | MountItem::AccessibilityLabel { .. }
                | MountItem::Overflow { .. }
        ) && let Some(view) = item.view().and_then(|id| self.views.get(&id))
        {
            view.ensure_backed();
        }
        if !item_tells_sight(item) {
            crate::sight::moved();
        }
        match item {
            MountItem::Create { id, kind } => {
                let spare = (*kind == ViewKind::Text)
                    .then(|| self.released.spare.borrow_mut().pop())
                    .flatten();
                let view = match spare {
                    Some(view) => view.reused(*id),
                    None => NshView::mounted(surface.mtm, *id, *kind),
                };
                // `insert_view` sets autoresizing mask translation right
                // before attaching a view to an `NSView` hierarchy. Setting it
                // here eagerly allocates AppKit's ~448-byte `_NSViewLayoutAux`
                // on every leaf `View` and `Text` even though leaves live only
                // as `CALayer` sublayers and never enter an `NSView` tree.
                crate::access::created();
                match kind {
                    ViewKind::Input => crate::text_input::create(surface, &view),
                    ViewKind::Canvas => crate::canvas::create(&view),
                    ViewKind::Image => crate::image::create(&view),
                    ViewKind::WebView | ViewKind::Video | ViewKind::Native => {
                        crate::native::create(surface, &view)
                    }
                    _ => {}
                }
                self.views.insert(*id, view);
            }
            MountItem::TrackStates { id, states } => {
                if let Some(view) = self.get(*id) {
                    crate::input::track_states(surface, view, *states);
                }
            }
            MountItem::Insert {
                parent,
                child,
                before,
            } => {
                let parent_id = *parent;
                if !self.removed.is_empty() {
                    self.removed.remove(child);
                }
                let (Some(parent), Some(child)) = (self.get(parent_id), self.get(*child)) else {
                    return;
                };
                for (view, _, moved) in self.unfocused.borrow_mut().iter_mut() {
                    *moved |= view.is_within(child.ns());
                }
                match child.kind() {
                    ViewKind::Modal => return crate::navigation::present(surface, child),
                    ViewKind::HeaderItem => {
                        crate::transition::moving(surface, child, Some(parent));
                        return crate::navigation::header_item(surface, parent, child);
                    }
                    ViewKind::InputAccessory => {
                        return crate::text_input::accessory(surface, parent, child);
                    }
                    _ => {}
                }
                let before = before
                    .and_then(|b| self.views.get(&b))
                    .filter(|b| b.parent_view().as_ref() == Some(parent));
                crate::transition::moving(surface, child, Some(parent));
                // A move within the parent keeps the focus it holds.
                if child.parent_view().as_ref() == Some(parent)
                    && child.restack_focused(parent, before)
                {
                    return;
                }
                if child.has_parent() && !child.detach_for_same_window_insert(parent) {
                    // It leaves the window, if for a moment, and the focus
                    // does not go with it.
                    if let Some((view, node)) = crate::input::end_focus(surface, child) {
                        self.unfocused.borrow_mut().push((view, node, true));
                    }
                    child.unparent();
                }
                child.insert_before(parent, before);
                if child.state().input_count != 0 {
                    surface.recall_inputs();
                }
                // Placed where it was in its last parent, it did not move
                // for `place`.
                if child.has_waiting() {
                    crate::sight::moved();
                }
                crate::links::host();
                bars_moved(surface, child);
                crate::transition::inserted(surface, child, self.layout_animation.as_ref());
                if parent.kind() == ViewKind::Stack {
                    crate::navigation::stack_changed(surface, parent, Some(child));
                }
                let mark_sticky =
                    parent.kind() == ViewKind::Scroll && crate::scroll::has_sticky(parent);
                if mark_sticky {
                    self.dirty_sticky.insert(parent_id);
                }
            }
            MountItem::Remove { id } => {
                self.removed.insert(*id);
                if let Some(view) = self.get(*id) {
                    if let Some((focused, node)) = crate::input::removed(surface, view) {
                        self.unfocused.borrow_mut().push((focused, node, false));
                    }
                    // A removal animation detaches the view when it ends.
                    let animates = self.layout_animation.is_some() || surface.removals.any();
                    if !(animates
                        && crate::transition::removing(
                            surface,
                            view,
                            self.layout_animation.as_ref(),
                        ))
                    {
                        if animates {
                            crate::transition::moving(surface, view, None);
                        }
                        self.detach(surface, view);
                    }
                }
            }
            MountItem::Delete { id } => {
                crate::file_drop::deleted(surface, *id);
                crate::input::deleted(surface, *id);
                if let Some(view) = self.views.remove(id) {
                    // First: what follows changes its state, which a popup
                    // that measured it would look at again.
                    let measured = view.measured().is_kept() && view.measured().clear();
                    // The next pass lets go of it.
                    if view.has_waiting() {
                        crate::sight::moved();
                    }
                    if view.kind() == ViewKind::Scroll {
                        surface.moved_bars.borrow_mut().deleted(*id);
                    }
                    crate::access::deleted(&view);
                    crate::text_input::deleted(&view);
                    crate::native::deleted(surface, &view);
                    crate::shader::deleted(surface, &view);
                    crate::gpu_view::deleted(surface, &view);
                    crate::scroll::deleted(&view);
                    crate::image::deleted(&view);
                    // A view whose parent the batch deletes too stays in it:
                    // the subtree leaves the window with its root, in one
                    // `removeFromSuperview`, not one per view while still
                    // in the window. A modal or a header item is shown
                    // elsewhere and its detach takes it down. One in a view
                    // that animates out stays in it too, whatever the batch
                    // deletes with it.
                    let elsewhere = matches!(view.kind(), ViewKind::Modal | ViewKind::HeaderItem);
                    let with_parent = !elsewhere
                        && (view.parent_id()).is_some_and(|id| self.deleting.contains(&id));
                    // A parent that stays, or animates out, is measured
                    // again without it.
                    if measured
                        && !with_parent
                        && let Some(parent) = view.parent_view()
                    {
                        room::children_changed(parent);
                    }
                    let inside = with_parent || {
                        let parent = (!elsewhere).then(|| view.parent_view()).flatten();
                        crate::transition::leaves_with_ancestor(surface, &view, parent, |p| {
                            self.views.get(&p.id()) == Some(p)
                        })
                    };
                    // Inside, it leaves with its root.
                    if !inside && let Some((focused, node)) = crate::input::removed(surface, &view)
                    {
                        self.unfocused.borrow_mut().push((focused, node, false));
                    }
                    if inside {
                        crate::transition::deleted_inside(&view);
                    } else if !crate::transition::removing(
                        surface,
                        &view,
                        self.layout_animation.as_ref(),
                    ) {
                        // No removal animation, which detaches the view
                        // when it ends.
                        crate::transition::deleted(surface, &view);
                        self.detach(surface, &view);
                    }
                    // After the detach: a dialog closing through its shader
                    // has read it. Navigation lets go of it too, as the
                    // release below assumes.
                    crate::navigation::deleted(surface, &view, inside);
                    // Out of its window and of every table: what is left is
                    // freeing it, which waits ([`release_later`]).
                    self.released.views.borrow_mut().push(view);
                }
            }
            MountItem::FrameContent { id, resize, size } => {
                self.frame_content = Some((*id, *resize, *size));
            }
            MountItem::FrameFrom { id, from, by } => {
                if let Some(view) = self.views.get(from) {
                    let s = view.state();
                    self.carried.carry(*id, *by, s.frame, s.live.as_deref());
                }
            }
            MountItem::Frame { id, frame } => {
                // What `FrameContent` said holds for this frame alone.
                let content = self
                    .frame_content
                    .take_if(|(v, ..)| v == id)
                    .map(|(_, resize, size)| (resize, size));
                let carried = self.carried.take(*id);
                let Some(view) = self.get(*id) else { return };
                // The root and a window's root fill their window: the
                // platform reports their size (`set_root_size`), and the
                // core's frame for them is never theirs to take (it is
                // the one of a dialog over the main window until the
                // window's size comes).
                if *id == ROOT_ID || crate::window::is_window(surface, *id) {
                    return;
                }
                let mut frame = *frame;
                if view.kind() == ViewKind::Modal {
                    // Where a modal sits is the platform's (it covers the
                    // window): the core only sizes it.
                    let old = view.state().frame;
                    (frame.origin.x.0, frame.origin.y.0) = (old.origin.x.0, old.origin.y.0);
                }
                let start = frame;
                if let Some(carried) = &carried {
                    frame = carried.shown(start);
                }
                let frame = &frame;
                // Compared with where a running layout animation is headed,
                // not with the in-between frame it shows: a frame set back
                // to the shown one must still stop the animation.
                let target = crate::transition::frame_target(view);
                if carried.is_none() && target.unwrap_or(view.state().frame) == *frame {
                    // It goes on with the move it took over, its content
                    // following as the batch says.
                    if let Some((resize, size)) = content {
                        crate::transition::follow_content(view, resize, size);
                    }
                    return;
                }
                let old = std::mem::replace(&mut view.state_mut().frame, *frame);
                if old.origin != frame.origin {
                    view.note_moved();
                }
                if view.scroll_count() > 0
                    && (carried.is_some() || view.state().moves_bars(target.unwrap_or(old), *frame))
                {
                    bars_moved(surface, view);
                }
                // Plain views go through `place_shown`, which needs no
                // answer from anything they contain. Not a view never
                // placed: left at its parent's origin, what it holds would
                // show over the view there (a virtual list's new cell over
                // its first row) until the resize ends.
                if self.live_resize
                    && view.placed_once()
                    && self.layout_animation.is_none()
                    && matches!(view.kind(), ViewKind::View | ViewKind::Text)
                    && view.state().live.is_none()
                {
                    if view.set_unplaced(true) {
                        self.unplaced.borrow_mut().push(view.clone());
                    }
                    crate::sight::moved();
                } else {
                    let changed = if old.size == frame.size {
                        Moved::Origin
                    } else {
                        Moved::Any
                    };
                    view.moved_among(&self.views, changed);
                }
                crate::transition::frame_changed(
                    surface,
                    view,
                    old,
                    self.layout_animation.as_ref(),
                    content,
                );
                if let Some(carried) = carried {
                    crate::transition::resume_frame(surface, view, carried, start);
                }
                // A scroll area's bar reads its position against the
                // viewport.
                if old.size != frame.size {
                    crate::access::scroll_bar::moved(view);
                    crate::scroll::resized(surface, view, old.size);
                }
                match view.kind() {
                    ViewKind::Stack => crate::navigation::stack_resized(surface, view),
                    ViewKind::Canvas => {
                        if old.size != frame.size && crate::canvas::has_drawing(view) {
                            self.draw_when_shown(view, Damage::All);
                        }
                    }
                    _ => {
                        crate::shader::resized(surface, view);
                        crate::gpu_view::resized(surface, view);
                    }
                }
            }
            MountItem::ViewStyle { id, style } => {
                let Some(view) = self.get(*id) else { return };
                if view.scroll_count() > 0 && view.state().rests_elsewhere(style) {
                    bars_moved(surface, view);
                }
                let next =
                    (**style != *crate::view::ViewState::default_style()).then(|| style.clone());
                let (old, has_live, has_natives) = {
                    let mut s = view.state_mut();
                    let old = std::mem::replace(&mut s.style, next);
                    (old, s.live.is_some(), !s.natives().is_empty())
                };
                let old = old
                    .as_deref()
                    .unwrap_or(crate::view::ViewState::default_style());
                // Fast path: transform / opacity only on a view with no active
                // transitions or keyframe animations (e.g. animated cards).
                if !has_live && transform_or_opacity_only(old, style) {
                    if old.transform != style.transform && crate::text::has_selection(surface) {
                        self.selection_dirty.set(true);
                    }
                    view.apply_transform_opacity();
                    return;
                }
                // Fast path: solid background color update on an already-boxed
                // plain leaf layer (e.g. ticking grid cells).
                if !has_live
                    && !has_natives
                    && background_color_only(old, style)
                    && view.apply_leaf_bg()
                {
                    return;
                }
                // A decoration a box cannot draw (a border, a shadow,
                // effects) needs its layer.
                if !crate::decor::boxable(&view.state()) {
                    view.ensure_backed();
                }
                // Whether it clipped what waits in it: one that stops shows
                // what lay outside it.
                let clipped = view
                    .has_waiting()
                    .then(|| old.overflow_hidden || view.has_glass_content());
                if old.hidden != style.hidden {
                    self.selection_dirty.set(true);
                    // The focus inside goes to the root, as when a batch
                    // hides it otherwise, not to AppKit's next key view.
                    if style.hidden {
                        crate::navigation::drop_focus(surface, view.ns());
                    }
                    view.sync_hidden();
                }
                if old.transform != style.transform && crate::text::has_selection(surface) {
                    self.selection_dirty.set(true);
                }
                crate::input::style_changed(surface, view, old);
                crate::transition::style_changed(surface, view, old);
                view.moved();
                crate::decor::style_changed(view, old);
                // `backgroundClip: "text"` paints in the text's own picture.
                // A view that starts or stops clipping cuts or shows what
                // its text's shadow reaches past it.
                let redraws = view.state().text.as_ref().is_some_and(|t| {
                    text_background_changed(old, style)
                        || (old.overflow_hidden != style.overflow_hidden && t.text.shadow.is_some())
                });
                if redraws {
                    self.draw_when_shown(view, Damage::All);
                }
                // A leaf that gets a decoration becomes a view (#2066).
                view.settle_leaf();
                if clipped
                    .is_some_and(|was| was != (style.overflow_hidden || view.has_glass_content()))
                {
                    crate::sight::moved();
                }
                crate::access::style_changed(view, old);
                if old.background_color != style.background_color {
                    crate::native::style_changed(surface, view);
                }
            }
            MountItem::Text {
                id,
                text,
                layout,
                content,
            } => {
                let raster = self.rasters.take(*id, text, layout);
                if let Some(view) = self.get(*id) {
                    let old = {
                        let s = view.state();
                        let needs_transition = s.live.is_some()
                            || s.style.as_deref().is_some_and(|st| st.transition.is_some());
                        needs_transition
                            .then(|| s.text.as_ref().map(|t| t.text.clone()))
                            .flatten()
                    };
                    let damage = crate::text::damage(view, text, layout, *content);
                    // A text that draws the same keeps its picture.
                    let raster = raster.filter(|_| damage != Damage::None);
                    crate::text::set(surface, view, text, layout, *content, raster);
                    if let Some(old) = old {
                        crate::transition::text_changed(surface, view, &old, text);
                    }
                    if damage != Damage::None {
                        self.draw_when_shown(view, damage);
                    }
                    // Put off, its new shadow may reach into sight.
                    if text.shadow.is_some() && view.is_stale() && view.shown() {
                        crate::sight::moved();
                    }
                    crate::access::text_changed(view);
                }
            }
            MountItem::Events { id, events } => {
                if let Some(view) = self.get(*id) {
                    let was = view.state().events.contains(nsh_core::EventKind::TextInput);
                    view.state_mut().events = *events;
                    view.settle_leaf();
                    crate::file_drop::events_changed(surface, view);
                    crate::input::events_changed(surface, view);
                    crate::access::events_changed(view);
                    if was != events.contains(nsh_core::EventKind::TextInput) {
                        crate::text_input::custom_events_changed(surface, view);
                    }
                }
            }
            MountItem::Image {
                id,
                source,
                resize_mode,
                options,
            } => {
                if let Some(view) = self.get(*id) {
                    crate::image::set(surface, view, source.as_ref(), *resize_mode, options);
                }
            }
            MountItem::ScrollConfig {
                id,
                horizontal,
                scrollbar_visible,
                replaced,
                mirrored,
                ..
            } => {
                if let Some(view) = self.get(*id) {
                    crate::scroll::config(
                        surface,
                        view,
                        *horizontal,
                        *scrollbar_visible,
                        *replaced,
                        *mirrored,
                    );
                }
            }
            MountItem::ScrollContent { id, size } => {
                if let Some(view) = self.get(*id) {
                    crate::scroll::content(surface, view, *size);
                }
            }
            MountItem::ScrollBy { id, dx, dy } => {
                if let Some(view) = self.get(*id).cloned() {
                    self.lend_views(surface, || {
                        crate::scroll::scroll_by(surface, &view, dx.0, dy.0);
                    });
                }
            }
            MountItem::LayoutDirection { rtl } => self.rtl = *rtl,
            MountItem::Overflow { id, extent } => {
                if let Some(view) = self.get(*id) {
                    view.state_mut().overflow = extent.map(Box::new);
                }
            }
            MountItem::Appearance { appearance } => {
                crate::system::set_appearance(surface, *appearance);
            }
            MountItem::Keymap(keymap) => crate::keymap::set(surface, keymap.clone()),
            MountItem::AccessibilityLabel { id, label } => {
                if let Some(view) = self.get(*id) {
                    crate::access::label(view, label);
                }
            }
            MountItem::StickyCells { id, cells } => {
                if let Some(view) = self.get(*id).cloned() {
                    let mut has_sticky = false;
                    self.lend_views(surface, || {
                        has_sticky = crate::scroll::sticky(surface, &view, cells);
                    });
                    if has_sticky {
                        self.dirty_sticky.insert(*id);
                    }
                }
            }
            MountItem::ScrollBehavior { id, behavior } => {
                if let Some(view) = self.get(*id).cloned() {
                    self.lend_views(surface, || {
                        crate::scroll::behavior(surface, &view, behavior);
                    });
                    // Its content insets are part of how far it scrolls.
                    crate::access::scroll_bar::moved(&view);
                }
            }
            MountItem::Refreshing { id, refreshing } => {
                if let Some(view) = self.get(*id).cloned() {
                    self.lend_views(surface, || {
                        crate::scroll::refreshing(surface, &view, *refreshing);
                    });
                }
            }
            MountItem::Canvas { id, drawing } => {
                if let Some(view) = self.get(*id) {
                    crate::canvas::set(surface, view, drawing.clone());
                    self.draw_when_shown(view, Damage::All);
                }
            }
            MountItem::ShaderTransition {
                id,
                duration,
                reverse,
            } => {
                if let Some(view) = self.get(*id) {
                    crate::shader::start_transition(surface, view, *duration, *reverse);
                }
            }
            MountItem::ShaderInput { id } => {
                if let Some(view) = self.get(*id) {
                    crate::shader::input_changed(surface, view, self.changed_panels.as_deref());
                }
            }
            MountItem::NavShader { id, shader } => {
                if let Some(view) = self.get(*id) {
                    crate::navigation::set_shader(surface, view, shader.clone());
                }
            }
            MountItem::GpuView { id, source } => {
                if let Some(view) = self.get(*id) {
                    if source.is_some() && view.is_leaf_layer() {
                        view.materialize_cell();
                    }
                    crate::gpu_view::set(surface, view, source.clone());
                }
            }
            MountItem::Shader { id, layer } => {
                if let Some(view) = self.get(*id) {
                    if layer.is_some() && view.is_leaf_layer() {
                        view.materialize_cell();
                    }
                    crate::shader::set(surface, view, layer.clone());
                }
            }
            MountItem::Gestures { id, values } => {
                if let Some(view) = self.get(*id) {
                    crate::input::gestures(surface, view, *values);
                }
            }
            MountItem::Directions(directions) => {
                for &(id, rtl, from_left) in directions {
                    if let Some(view) = self.get(id) {
                        view.state_mut().directions = Directions::new(rtl, from_left);
                    }
                }
            }
            MountItem::ViewProps { id, props } => {
                let Some(view) = self.get(*id) else { return };
                let next =
                    (**props != *crate::view::ViewState::default_props()).then(|| props.clone());
                let old = std::mem::replace(&mut view.state_mut().props, next);
                let old = old
                    .as_deref()
                    .unwrap_or(crate::view::ViewState::default_props());
                if old.selectable_view != props.selectable_view
                    || old.selection_document != props.selection_document
                    || old.selection_margins != props.selection_margins
                {
                    self.selection_dirty.set(true);
                }
                view.settle_leaf();
                crate::input::props_changed(surface, view, old);
                crate::access::props_changed(view);
            }
            MountItem::LayoutAnimation(a) => self.layout_animation = Some(*a),
            MountItem::Input { id, config } => {
                if let Some(view) = self.get(*id) {
                    crate::text_input::config(surface, view, config);
                }
            }
            MountItem::InputValue { id, text, count } => {
                let stale = self
                    .get(*id)
                    .is_some_and(|view| crate::text_input::value(view, text, *count));
                if stale {
                    self.stale_values.push(*id);
                }
            }
            MountItem::InputContent { id, content } => {
                if let Some(view) = self.get(*id) {
                    crate::text_input::content(view, *content);
                }
            }
            MountItem::ScreenConfig { id, config } => {
                if let Some(view) = self.get(*id) {
                    crate::navigation::screen_config(surface, view, config);
                }
            }
            MountItem::ModalConfig { id, config } => {
                if let Some(view) = self.get(*id) {
                    crate::navigation::modal_config(surface, view, config);
                }
            }
            MountItem::NativeProps { id, props } => {
                if let Some(view) = self.get(*id) {
                    crate::native::props(surface, view, props);
                }
            }
            MountItem::Component { id, name } => {
                if let Some(view) = self.get(*id) {
                    crate::native::component(surface, view, name);
                }
            }
            MountItem::ComponentProps { id, props } => {
                if let Some(view) = self.get(*id)
                    && !crate::gpu_view::props(surface, view, props)
                {
                    crate::native::component_props(surface, view, props);
                }
            }
            MountItem::Command { id, command } => {
                // Before the focus it may give one of them again.
                self.report_moved_blurs(surface);
                self.command(surface, *id, command);
            }
            // The animator's (`Surface::apply`).
            MountItem::Animation(_)
            | MountItem::AnimationBindings { .. }
            | MountItem::ComponentPropSlots { .. }
            | MountItem::TreeOrder(_)
            | MountItem::ProjectStates { .. } => {}
        }
    }

    /// Takes `view` out of its parent (a modal is dismissed).
    pub(crate) fn detach(&self, surface: &Rc<Surface>, view: &NshView) {
        detach(surface, view);
    }

    fn command(&mut self, surface: &Rc<Surface>, id: NodeId, command: &Command) {
        let view = self.views.get(&id);
        if matches!(
            command,
            Command::Focus | Command::FocusInPlace | Command::Blur
        ) {
            crate::native::end_waiting_focus(surface, id, view, command);
        }
        match command {
            // An input edits; a web view hands the keyboard to its page; a
            // pressable takes the keyboard focus as Tab gives it.
            Command::Focus => match view {
                Some(view) if view.kind() == ViewKind::Input => crate::text_input::focus(view),
                Some(view) if view.kind() == ViewKind::WebView => {
                    crate::native::command(surface, view, command);
                }
                Some(view) if id != ROOT_ID => crate::input::focus_control(surface, view),
                _ => {}
            },
            Command::FocusInPlace => match view {
                Some(view) if view.kind() == ViewKind::Input => {
                    crate::input::in_place(|| crate::text_input::focus(view));
                }
                Some(view) if view.kind() == ViewKind::WebView => {
                    crate::native::command(surface, view, command);
                }
                Some(view) if id != ROOT_ID => crate::input::focus_control_in_place(surface, view),
                _ => {}
            },
            // A view that is not an input lets go of its own focus only: an
            // input editing elsewhere (a dialog's field that just took the
            // focus) keeps it. The root (`dismiss_keyboard`) ends any
            // editing.
            Command::Blur => match view {
                Some(view) if view.kind() == ViewKind::Input => crate::text_input::blur(view),
                Some(view) if id != ROOT_ID => crate::input::blur_control(surface, view),
                _ if id == ROOT_ID => crate::text_input::blur_all(surface),
                _ => {}
            },
            Command::SetSelection { start, end } => {
                if let Some(view) = view
                    && !self.stale_values.contains(&id)
                {
                    crate::text_input::set_selection(view, *start, *end);
                }
            }
            Command::SetSelectionAt(at) => {
                if let Some(view) = view {
                    crate::text_input::set_selection_at(view, *at);
                }
            }
            Command::InsertText(text) => {
                if let Some(view) = view {
                    crate::text_input::insert_text(view, text);
                }
            }
            Command::CommitComposition => {
                if let Some(view) = view {
                    crate::text_input::commit_composition(view);
                }
            }
            Command::ScrollTo { y, animated, .. }
                if view.is_some_and(|v| v.kind() == ViewKind::Input) =>
            {
                crate::text_input::scroll_to(view.expect("an input"), *y, *animated);
            }
            Command::ScrollTo { .. }
            | Command::ScrollToEnd { .. }
            | Command::ScrollToIndex { .. }
            | Command::ZoomTo { .. } => {
                if let Some(view) = view.cloned() {
                    self.lend_views(surface, || {
                        crate::scroll::command(surface, &view, command);
                    });
                }
            }
            // Here, with the view at hand: `Surface::view` would borrow the
            // mounter again while a batch is applied.
            Command::AccessibilityFocus => {
                if let Some(view) = view {
                    crate::access::focus(view);
                }
            }
            Command::OpenEditMenu { bounds, actions } => {
                if let Some(view) = view.filter(|v| v.kind() == ViewKind::Input) {
                    crate::edit_menu::open(surface, view, *bounds, actions);
                }
            }
            Command::CloseEditMenu => crate::edit_menu::close(surface),
            Command::ImageInfo { .. } => crate::image::command(surface, id, command),
            // A window of the app's own (`Window.open`) shows dialog root
            // `id`.
            Command::Desktop(desktop) if id != ROOT_ID => {
                crate::window::command(surface, id, view, desktop);
            }
            Command::SetJsResponder { .. } | Command::ClearJsResponder => {
                crate::input::command(surface, view, command);
            }
            Command::ClearSelection => {
                if let Some(view) = view {
                    surface.selection.area.clear_in(surface, view);
                }
            }
            Command::SelectAll => {
                if let Some(view) = view {
                    surface.selection.area.select_in(surface, view);
                }
            }
            Command::Reload
            | Command::GoBack
            | Command::GoForward
            | Command::StopLoading
            | Command::InjectJavaScript(_)
            | Command::PostMessage(_)
            | Command::SendInput(_)
            | Command::Load(_)
            | Command::WebViewRequest(_)
            | Command::Evaluate { .. }
            | Command::CancelEvaluate { .. }
            | Command::Seek(_)
            | Command::Native { .. } => {
                if let Some(view) = view {
                    crate::native::command(surface, view, command);
                }
            }
            other => crate::system::command(surface, id, other),
        }
    }
}

/// Visibility tree keyed by [`NodeId`] over [`Mounter::views`] so passes over
/// deferred views resolve ancestors in Rust without retaining views or loading
/// weak Objective-C references.
struct MounterViews<'a> {
    views: &'a FxHashMap<NodeId, NshView>,
    /// Whether any overlay is in a panel of its own, asked once: none opens
    /// or closes while a pass decides.
    popups: bool,
}

impl<'a> MounterViews<'a> {
    fn new(views: &'a FxHashMap<NodeId, NshView>) -> Self {
        Self {
            views,
            popups: crate::popup::any_open(),
        }
    }
}

impl crate::sight::Tree for MounterViews<'_> {
    type Node = NodeId;

    fn key(&self, node: &NodeId) -> usize {
        *node as usize
    }

    fn parent(&self, node: &NodeId) -> Option<NodeId> {
        let view = self.views.get(node)?;
        // An overlay in a panel of its own is the top of what shows there.
        if self.popups && crate::popup::adopted(view) {
            return None;
        }
        let parent = view.parent_id()?;
        self.views.contains_key(&parent).then_some(parent)
    }

    fn hidden(&self, node: &NodeId) -> bool {
        self.views.get(node).is_none_or(NshView::sight_hidden)
    }

    fn top_shown(&self, node: &NodeId) -> bool {
        self.views.get(node).is_some_and(NshView::top_shown)
    }

    fn frame(&self, node: &NodeId) -> crate::sight::Span {
        self.views
            .get(node)
            .map_or((0.0, 0.0, 0.0, 0.0), NshView::sight_frame)
    }

    fn transform(&self, node: &NodeId) -> Option<nsh_core::Matrix> {
        self.views.get(node)?.state().transform()
    }

    fn content(&self, node: &NodeId) -> ((f32, f32), f32, bool) {
        self.views
            .get(node)
            .map_or(((0.0, 0.0), 1.0, false), NshView::sight_content)
    }

    fn overflow(&self, node: &NodeId) -> Option<crate::sight::Span> {
        self.views.get(node)?.sight_overflow()
    }

    fn drawn(&self, node: &NodeId) -> Option<crate::sight::Span> {
        self.views.get(node)?.sight_drawn()
    }
}

/// [`MounterViews`] with planned frames (placed or waiting to be placed) for
/// [`Mounter::place_shown`].
struct MounterPlanned<'a>(MounterViews<'a>);

impl crate::sight::Tree for MounterPlanned<'_> {
    type Node = NodeId;

    fn key(&self, node: &NodeId) -> usize {
        *node as usize
    }

    fn parent(&self, node: &NodeId) -> Option<NodeId> {
        self.0.parent(node)
    }

    fn hidden(&self, node: &NodeId) -> bool {
        self.0.hidden(node)
    }

    fn top_shown(&self, node: &NodeId) -> bool {
        self.0.top_shown(node)
    }

    fn frame(&self, node: &NodeId) -> crate::sight::Span {
        self.0
            .views
            .get(node)
            .map_or((0.0, 0.0, 0.0, 0.0), NshView::planned_span)
    }

    fn transform(&self, node: &NodeId) -> Option<nsh_core::Matrix> {
        self.0.transform(node)
    }

    fn content(&self, node: &NodeId) -> ((f32, f32), f32, bool) {
        self.0.content(node)
    }

    fn overflow(&self, node: &NodeId) -> Option<crate::sight::Span> {
        self.0.overflow(node)
    }

    fn drawn(&self, node: &NodeId) -> Option<crate::sight::Span> {
        self.0.drawn(node)
    }
}

/// Frees the views the batch deleted over the frames after it,
/// [`RELEASE_TIME`] a frame. A page replaced by another deletes thousands
/// of views: they left their window with their subtree's root in one
/// `removeFromSuperview`, but freeing each (its layer tree, its state, the
/// subviews it holds) cost milliseconds more in the frame that shows the
/// new page. Nothing reads them any longer: they are out of the view table
/// and their window, and every module let go of them in
/// [`MountItem::Delete`].
///
/// An app can delete views faster than that: a window that does not show
/// gets a frame about every 54 ms, rarer still once the system slows the
/// app down (App Nap), and batches do not wait for the freeing. Left to pile
/// up, AppKit takes longer to make and to free each, until no frame comes at
/// all (#8563). So once what waits does not get fewer, a frame frees what is
/// [owed](Pace::owed) as well.
fn release_later(surface: &Rc<Surface>, released: &Rc<Released>) {
    // None deleted, or already waiting for a frame callback.
    if released.views.borrow().is_empty() || Rc::strong_count(released) > 1 {
        return;
    }
    let released = released.clone();
    let after = surface.now();
    let (mut last, mut pace) = (after, Pace::new(after));
    surface.add_release_callback(move |surface, now| {
        // Not in the frame that applied the batch.
        if now <= after {
            return crate::surface::Next::At(after + 0.004);
        }
        let drawn = surface.display_frame();
        let mut owed = pace.owed(released.waiting(), now, now - last, drawn);
        last = now;
        let start = std::time::Instant::now();
        loop {
            // Never borrowed while a view is freed: freeing may run code
            // that deletes views.
            let view = released.views.borrow_mut().pop();
            let view = match view {
                Some(view) if !view.sole_owner() => {
                    released.held.borrow_mut().push(view);
                    continue;
                }
                Some(view) => view,
                None => {
                    let held = released.held.borrow_mut().pop();
                    let Some(view) = held else {
                        return crate::surface::Next::Done;
                    };
                    view
                }
            };
            let mut spare = released.spare.take();
            view.recycle(&mut spare, SPARE_TEXTS);
            released.spare.replace(spare);
            owed = owed.saturating_sub(1);
            if owed == 0 && start.elapsed() >= RELEASE_TIME {
                return crate::surface::Next::At(now + 0.004);
            }
        }
    });
}

/// Whether what `backgroundClip: "text"` paints inside a text changed.
fn text_background_changed(old: &nsh_core::ViewStyle, new: &nsh_core::ViewStyle) -> bool {
    fn clipped(s: &nsh_core::ViewStyle) -> Option<(nsh_core::Color, &[nsh_core::Gradient])> {
        let e = s.effects.as_deref().filter(|e| e.background_clip_text)?;
        Some((s.background_color, &e.background_images[..]))
    }
    clipped(old) != clipped(new)
}

/// [`Mounter::detach`].
pub(crate) fn detach(surface: &Rc<Surface>, view: &NshView) {
    match view.kind() {
        ViewKind::Modal => return crate::navigation::dismiss(surface, view),
        ViewKind::HeaderItem => return crate::navigation::header_item_removed(surface, view),
        _ => {}
    }
    let parent = view.parent_view();
    if view.has_parent() {
        view.unparent();
        crate::links::host();
    }
    if let Some(parent) = parent
        && parent.kind() == ViewKind::Stack
    {
        crate::navigation::stack_changed(surface, &parent, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_gets_freed_is_never_behind() {
        // Six pages replaced at once, freed at 1 ms a hidden frame.
        let mut pace = Pace::new(0.0);
        for frame in 1..=180 {
            let waiting = 18_000 - 100 * (frame - 1);
            let now = frame as f64 * 0.054;
            assert_eq!(pace.owed(waiting, now, 0.054, false), 0);
        }
    }

    #[test]
    fn a_frame_frees_its_share_of_a_backlog_that_does_not_shrink() {
        let mut pace = Pace::new(0.0);
        assert_eq!(pace.owed(1_000, 4.0, 0.4, false), 0);
        // Not fewer 4 s later: 0.4 s of 4 s, all of them after 4 s or more.
        assert_eq!(pace.owed(1_000, 8.0, 0.4, false), 100);
        assert_eq!(pace.owed(900, 8.4, 0.4, false), 90);
        assert_eq!(pace.owed(1_000, 23.4, 15.0, false), 1_000);
        // A display frame that comes late still frees little.
        assert_eq!(pace.owed(6_000, 38.4, 15.0, true), 100);
        // A timestamp before the last frame's.
        assert_eq!(pace.owed(1_000, 38.3, -0.1, false), 0);
    }
}
