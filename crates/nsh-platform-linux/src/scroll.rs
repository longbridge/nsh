//! Scroll views: the GTK side of [`nsh_core::scroll`], which holds
//! their offsets, wheel / touchpad / touch / keyboard scrolling with
//! momentum, snapping, zooming, the core's scroll requests and scroll
//! events.
//!
//! [`NshView`]'s `size_allocate` places the children by the offset and,
//! in a zoomable view, scales them by the zoom. Every change of the offset
//! or zoom reaches [`Host::moved`], which re-places the children, pins the
//! sticky cells and feeds the native scroll value in the same frame.
//! Reports are coalesced to one per frame by the view's frame callback on
//! its surface ([`Surface::add_frame_callback`]), which also runs glides,
//! animated scrolls, the indicator's fade and the refresh spinner, stops
//! when none of them is left, and tells when the motion next ends
//! ([`shared::deadline`]), so a scroll ends and reports it on time while
//! the window draws no frames.
//!
//! Here are what GTK does: drawing the indicator and the refresh spinner,
//! the sticky cells' widgets, the keys the window gets, and finding the
//! scroll view a key or a focused widget moves. Mirrored (right to left)
//! horizontal lists keep their offsets left to right: `size_allocate`
//! places each child at the mirror image of its frame.

use std::{iter::successors, rc::Rc};

use gtk4::{self as gtk, gdk, glib, graphene, gsk, prelude::*};
use nsh_core::{
    Bounds, Command, EventKind, EventPayload, NodeId, Point, Points, ScrollBehavior, Size,
    StickyCell, ViewKind,
    geometry::{Percentage, Radians, point},
    input::scroll_target,
    scroll::{
        self as shared, EdgeFade, INDICATOR_THICK, KeyMove, MovedBars, ScrollHost, ScrollState,
        wheel_glide::Notches,
    },
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    surface::{Next, Surface},
    view::{NshView, ViewState},
};

/// A scroll view and its surface, as [`nsh_core::scroll`] drives them.
struct Host<'a> {
    surface: &'a Rc<Surface>,
    view: &'a NshView,
}

impl<'a> Host<'a> {
    fn new(surface: &'a Rc<Surface>, view: &'a NshView) -> Self {
        Self { surface, view }
    }
}

impl ScrollHost for Host<'_> {
    fn scroll<R>(&self, f: impl FnOnce(&ScrollState, Size<Points>) -> R) -> Option<R> {
        let state = self.view.state();
        let size = state.frame.size;
        state.scroll.as_ref().map(|s| f(s, size))
    }

    fn scroll_mut<R>(&self, f: impl FnOnce(&mut ScrollState, Size<Points>) -> R) -> Option<R> {
        let mut state = self.view.state_mut();
        let size = state.frame.size;
        state.scroll.as_mut().map(|s| f(s, size))
    }

    fn now(&self) -> f64 {
        glib::monotonic_time() as f64 / 1000.0
    }

    fn listens(&self, kind: EventKind) -> bool {
        self.view.state().events.contains(kind)
    }

    fn event(&self, kind: EventKind, payload: EventPayload) {
        self.surface.event(self.view.id(), kind, payload);
    }

    fn report(&self, offset: Point<Points>, applied: u32) {
        let id = self.view.id();
        self.surface.control(|c| c.scroll(id, offset, applied));
    }

    fn report_zoom(&self, scale: f32) {
        let id = self.view.id();
        self.surface.control(|c| c.zoom(id, scale));
    }

    fn key_scrolled(&self, key_move: KeyMove) {
        let id = self.view.id();
        self.surface.control(|c| c.key_scrolled(id, key_move));
    }

    fn moved(&self, offset: Point<Points>) {
        self.view.invalidate_culled();
        self.view.queue_allocate();
        self.view.queue_draw();
        pin_sticky(self.surface, self.view);
        pin_descendant_bars(self.surface, self.view);
        let scrolled =
            self.surface
                .anim
                .borrow_mut()
                .scrolled(self.view.id(), offset.x.0, offset.y.0);
        if scrolled && self.surface.mounter.try_borrow().is_ok() {
            // While a batch is applied the surface writes animations after it.
            self.surface.write_animations();
        }
    }

    fn pulled(&self, distance: Points) {
        let pulled = self
            .surface
            .anim
            .borrow_mut()
            .pulled(self.view.id(), distance);
        if pulled && self.surface.mounter.try_borrow().is_ok() {
            self.surface.write_animations();
        }
    }

    fn relayout(&self) {
        self.view.invalidate_culled();
        self.view.queue_allocate();
        self.view.queue_draw();
        pin_sticky(self.surface, self.view);
        pin_descendant_bars(self.surface, self.view);
    }

    fn redraw(&self) {
        self.view.queue_draw();
    }

    fn attached(&self) -> bool {
        // Unmapped, nothing shows its moves: each is reported at once
        // rather than with a frame.
        self.view.is_mapped()
    }

    fn start_ticking(&self) {
        // Weak: a deleted view's callback does not keep it.
        let view = self.view.downgrade();
        self.surface.add_frame_callback(move |surface, now| {
            let Some(view) = view.upgrade() else {
                return Next::Done;
            };
            let host = Host::new(surface, &view);
            // The frame clock's time, in ms as `Host::now`'s.
            let now = now * 1000.0;
            if !shared::frame(&host, now) {
                return Next::Done;
            }
            // Only the indicator's fade or the spinner left: they only draw.
            shared::deadline(&host, now).map_or(Next::Frame, |ms| Next::At(ms / 1000.0))
        });
    }

    fn wake_after(&self, ms: u64) -> bool {
        let weak = Rc::downgrade(self.surface);
        let view = self.view.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || {
            if let (Some(surface), Some(view)) = (weak.upgrade(), view.upgrade()) {
                shared::hold_ended(&Host::new(&surface, &view));
            }
        });
        true
    }

    fn settled(&self) {
        let id = self.view.id();
        if self.surface.anim.borrow_mut().scroll_ended(id) {
            self.surface.ensure_ticking();
        }
    }

    fn dark(&self) -> bool {
        crate::window::view_dark(self.surface, self.view)
    }
}

/// The window whose root view is `root` shows in another color scheme: the
/// indicators shown in it take it now, as they do when they show.
pub(crate) fn scheme_changed(surface: &Surface, root: &NshView) {
    let dark = crate::window::view_dark(surface, root);
    let mut stack: Vec<gtk::Widget> = vec![root.clone().upcast()];
    while let Some(widget) = stack.pop() {
        if let Some(view) = widget.downcast_ref::<NshView>() {
            let shown = {
                let mut state = view.state_mut();
                match state.scroll.as_mut() {
                    Some(s) if s.indicator && s.live.alpha > 0.0 && s.live.dark != dark => {
                        s.live.dark = dark;
                        true
                    }
                    _ => false,
                }
            };
            if shown {
                view.queue_draw();
            }
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            stack.push(c);
        }
    }
}

/// Whether `view` is a scroll view the user can scroll by `(dx, dy)`
/// ([`ScrollState::can_scroll`]). Input uses it to pick which of nested
/// scroll views a wheel moves.
pub(crate) fn can_scroll(view: &NshView, dx: f32, dy: f32) -> bool {
    let state = view.state();
    state
        .scroll
        .as_ref()
        .is_some_and(|s| s.can_scroll(state.frame.size, point(Points(dx), Points(dy))))
}

// Sticky cells.

/// Calls `f` with the view of node `id` in `view` (a child, or for a list
/// in the scroll view's viewport, the list's).
fn with_cell(surface: &Surface, view: &NshView, id: nsh_core::NodeId, f: impl FnOnce(&NshView)) {
    if let Ok(mounter) = surface.mounter.try_borrow() {
        if let Some(cell) = mounter.views.get(&id) {
            f(cell);
        }
        return;
    }
    // While a batch is applied: look among the children, then deeper (the
    // cells of a list in the scroll view's viewport are in the list).
    let mut views = view.child_views();
    if let Some(cell) = views.iter().find(|c| c.id() == id) {
        f(cell);
        return;
    }
    while let Some(v) = views.pop() {
        if v.id() == id {
            f(&v);
            return;
        }
        views.extend(v.child_views());
    }
}

/// Translates the sticky cells to the offset, a built-in bar to the edge of
/// what is in sight.
fn pin_sticky(surface: &Surface, view: &NshView) {
    if !has_sticky(view) {
        return;
    }
    let shift = bar_shift(&view.state(), |_| view.resting_visible_bounds());
    pin_cells(surface, view, shift.map(|(shift, _)| shift));
}

/// [`pin_sticky`] with the built-in bar `bar_shift` from its edge, or as far
/// as it is.
fn pin_cells(surface: &Surface, view: &NshView, bar_shift: Option<Point<Points>>) {
    if let Some(shift) = bar_shift
        && let Some(s) = view.state_mut().scroll.as_mut()
    {
        s.bar_shift = shift;
    }
    let state = view.state();
    let Some(s) = &state.scroll else { return };
    if s.sticky.is_empty() {
        return;
    }
    let bar_shift = s.bar_shift;
    // An animated offset is the graph's (pinned again with its frames,
    // `pin_animated_sticky`, when it is being written).
    let anim = surface.anim.try_borrow().ok();
    let value = |n| anim.as_ref().map_or(0.0, |a| a.value(n));
    let origin = s.origin();
    for c in &s.sticky {
        let extra = c.offset.map_or(0.0, value);
        let mut shift = c.shift(origin, s.horizontal, Points(extra));
        if c.pinned {
            shift.x += bar_shift.x;
            shift.y += bar_shift.y;
        }
        let shift = (shift.x.0, shift.y.0);
        with_cell(surface, view, c.cell, |cell| {
            let mut cs = cell.state_mut();
            if cs.shift != shift {
                cs.shift = shift;
                drop(cs);
                cell.moved();
            }
        });
    }
}

/// Nested built-in bars follow a parent that scrolled: only branches holding
/// a scroll view (`scroll_count`) are walked.
fn pin_descendant_bars(surface: &Surface, view: &NshView) {
    if view.scroll_count() <= u32::from(view.state().scroll.is_some()) {
        return;
    }
    visit_nested_scrolls(view, &mut |child| {
        pin_sticky(surface, child);
    });
}

fn visit_nested_scrolls(view: &NshView, f: &mut impl FnMut(&NshView)) {
    let mut child = view.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        let Ok(view) = widget.downcast::<NshView>() else {
            continue;
        };
        let nested = view.scroll_count();
        if nested == 0 {
            continue;
        }
        let itself = u32::from(view.state().scroll.is_some());
        if itself != 0 {
            f(&view);
        }
        if nested > itself {
            visit_nested_scrolls(&view, f);
        }
    }
}

/// How far the built-in bar of the scroll view with `state` goes from its edge
/// to stay on the part of the view that will be in sight
/// ([`StickyCell::pinned`]), and how far it is, or `None` without such a bar.
/// `sight` tells that part of the view, given its size.
#[inline]
fn bar_shift(
    state: &ViewState,
    sight: impl FnOnce(Size<Points>) -> Bounds<Points>,
) -> Option<(Point<Points>, Point<Points>)> {
    let s = state.scroll.as_ref()?;
    if !s.sticky.iter().any(|c| c.pinned) {
        return None;
    }
    let (size, horizontal, placed) = (state.resting_frame().size, s.horizontal, s.bar_shift);
    // Out of sight along the scroll view, it is where it will come into sight:
    // moves along it leave the bar alone ([`crate::mount::Mounter`]).
    let mut sight = sight(size);
    if horizontal {
        (sight.origin.x, sight.size.width) = (Points(0.0), size.width);
    } else {
        (sight.origin.y, sight.size.height) = (Points(0.0), size.height);
    }
    let shift = shared::visible_bar_shift(size, sight, horizontal);
    Some((shift, placed))
}

/// Finds bars that are off, many at a time: the rows of a list share the views
/// around them, whose clips are put together once.
struct BarsInSight<'a> {
    views: &'a FxHashMap<NodeId, NshView>,
    /// The views around the bar looked at last, the root first, each with the
    /// part of its plane that will be in sight: left, top, right, bottom.
    /// `None` under a rotation or the like, where only the whole way up counts.
    around: Vec<(NodeId, &'a NshView, Sight)>,
}

type Sight = Option<[f32; 4]>;

impl<'a> BarsInSight<'a> {
    fn new(views: &'a FxHashMap<NodeId, NshView>) -> Self {
        Self {
            views,
            around: Vec::with_capacity(8),
        }
    }

    /// How far the bar of `view` goes from its edge, if it is not there.
    fn off(&mut self, view: &NshView) -> Option<Point<Points>> {
        let state = view.state();
        let sight = self.sight(view, &state);
        bar_off(view, &state, sight)
    }

    /// What the views around `view` leave in sight, in its coordinates.
    fn sight(&mut self, view: &NshView, state: &ViewState) -> Sight {
        let Some(parent) = view.parent_id() else {
            return Some([f32::MIN, f32::MIN, f32::MAX, f32::MAX]);
        };
        let (parent, sight) = self.inside(parent)?;
        seen_through(sight?, state, &parent.state())
    }

    /// View `id` and the part of its plane in sight. `None` for one gone from
    /// the tree and still shown on its way out: it is not in `views`.
    fn inside(&mut self, id: NodeId) -> Option<(&'a NshView, Sight)> {
        if let Some(at) = self.around.iter().rposition(|(v, ..)| *v == id) {
            self.around.truncate(at + 1);
            let (_, view, sight) = self.around[at];
            return Some((view, sight));
        }
        let view = self.views.get(&id)?;
        let state = view.state();
        let sight = self.sight(view, &state).map(|s| clipped(s, &state));
        self.around.push((id, view, sight));
        Some((view, sight))
    }

    /// Gives `place` the bars that are off when `moved` are the rows of one
    /// list, each a scroll view or around a single one, as most often. `None`
    /// when they are anything else, maybe after some.
    ///
    /// What a row leaves in sight is not kept in `around`: written there one
    /// edge at a time and read back at once, it made the CPU wait longer than
    /// all the rest takes.
    fn off_in_rows(
        &mut self,
        moved: &[NodeId],
        place: impl Fn(&NshView, Point<Points>),
    ) -> Option<()> {
        let views = self.views;
        let list_id = views.get(moved.first()?)?.parent_id()?;
        let (list, in_list) = self.inside(list_id)?;
        let list = list.state();
        for &id in moved {
            let row = views.get(&id)?;
            if row.parent_id() != Some(list_id) {
                return None;
            }
            let scroll_id = row.sole_scroll()?;
            let state = row.state();
            let sight = in_list.and_then(|s| seen_through(s, &state, &list));
            let (scroll, shift) = if scroll_id == id {
                (row, bar_off(row, &state, sight))
            } else {
                let scroll = views.get(&scroll_id)?;
                let shift = if scroll.parent_id() == Some(id) {
                    let inner = scroll.state();
                    let sight = sight.map(|s| clipped(s, &state));
                    let sight = sight.and_then(|s| seen_through(s, &inner, &state));
                    bar_off(scroll, &inner, sight)
                } else {
                    self.off(scroll)
                };
                (scroll, shift)
            };
            drop(state);
            if let Some(shift) = shift {
                place(scroll, shift);
            }
        }
        Some(())
    }
}

/// `sight`, a part of `parent`'s plane, in the coordinates of the view in it
/// with `state`. `None` under a rotation or the like.
#[inline(always)]
fn seen_through(sight: [f32; 4], state: &ViewState, parent: &ViewState) -> Sight {
    let [left, top, right, bottom] = sight;
    if let Some((x, y)) = state.plain_place_in(parent, true) {
        return Some([left - x, top - y, right - x, bottom - y]);
    }
    let ([x, y], [sx, sy]) = state.resting_scale_in(parent)?;
    if sx <= 0.0 || sy <= 0.0 {
        return None;
    }
    Some([
        (left - x) / sx,
        (top - y) / sy,
        (right - x) / sx,
        (bottom - y) / sy,
    ])
}

/// What of `sight` the view with `state` leaves to the views in it.
#[inline(always)]
fn clipped(sight: [f32; 4], state: &ViewState) -> [f32; 4] {
    if !state.clips_at(true) {
        return sight;
    }
    let [left, top, right, bottom] = sight;
    let size = state.size_at(true);
    [
        left.max(0.0),
        top.max(0.0),
        right.min(size.width.0),
        bottom.min(size.height.0),
    ]
}

/// How far the bar of `view`, with `state` and `sight` left of it by the views
/// around it, goes from its edge, if it is not there.
#[inline(always)]
fn bar_off(view: &NshView, state: &ViewState, sight: Sight) -> Option<Point<Points>> {
    let (shift, placed) = bar_shift(state, |size| {
        let Some([left, top, right, bottom]) = sight else {
            return view.resting_visible_bounds();
        };
        let (left, top) = (left.max(0.0), top.max(0.0));
        let width = (right.min(size.width.0) - left).max(0.0);
        let height = (bottom.min(size.height.0) - top).max(0.0);
        Bounds::new(
            point(Points(left), Points(top)),
            Size::new(Points(width), Points(height)),
        )
    })?;
    let far = |a: Points, b: Points| (a.0 - b.0).abs() > 0.01;
    (far(shift.x, placed.x) || far(shift.y, placed.y)).then_some(shift)
}

/// The batch moved views that hold scroll views ([`MovedBars`]): the bars
/// under them go to the edge of what is in sight of their views now.
pub(crate) fn pin_moved_bars(surface: &Surface) {
    let moved = surface.moved_bars.borrow_mut().take();
    pin_bars_under(surface, &moved);
    surface.moved_bars.borrow_mut().placed(moved);
}

/// A bound value moves a view around a scroll view: the bars are placed once
/// it has stopped, not in each frame.
pub(crate) fn settle_bars(surface: &Rc<Surface>) {
    if surface.moved_bars.borrow_mut().starts_waiting() {
        wait_for_bars(surface);
    }
}

fn wait_for_bars(surface: &Rc<Surface>) {
    let weak = Rc::downgrade(surface);
    let after = std::time::Duration::from_millis(MovedBars::SETTLE_MS);
    glib::timeout_add_local_once(after, move || {
        let Some(surface) = weak.upgrade() else {
            return;
        };
        let still = surface.moved_bars.borrow_mut().settled();
        surface.bars_round.set(surface.bars_round.get() + 1);
        pin_bars_under(&surface, &still);
        settle_bars(&surface);
    });
}

/// Pins the bars that are off in the scroll views at and under `moved`.
fn pin_bars_under(surface: &Surface, moved: &[NodeId]) {
    if moved.is_empty() {
        return;
    }
    let Ok(mounter) = surface.mounter.try_borrow() else {
        return;
    };
    let views = &mounter.views;
    let mut sight = BarsInSight::new(views);
    // At once: where a bar is says nothing about what is in sight.
    let place = |view: &NshView, shift| pin_cells(surface, view, Some(shift));
    let view = |id: &NodeId| views.get(id);
    let bars = surface.moved_bars.borrow();
    // Fewer bars than rows: most rows hold a scroll view without one.
    let mut few = bars.few(moved.len() / 4);
    if few.is_none() {
        if sight.off_in_rows(moved, place).is_some() {
            return;
        }
        few = bars.few(moved.len());
    }
    let mut look = |view: &NshView| {
        if let Some(shift) = sight.off(view) {
            place(view, shift);
        }
    };
    if let Some(bars) = few {
        bars.iter().filter_map(view).for_each(look);
        return;
    }
    let mut around: Vec<&NshView> = moved.iter().filter_map(view).collect();
    MovedBars::outermost(moved, &mut around, |v| v.id(), |v| view(&v.parent_id()?));
    for around in around {
        if let Some(only) = around.sole_scroll().and_then(|id| view(&id)) {
            look(only);
            continue;
        }
        if around.state().scroll.is_some() {
            look(around);
        }
        visit_nested_scrolls(around, &mut look);
    }
}

/// Pins again the sticky cells of the scroll views whose cells stick an
/// animated value further in, after the graph's values were written.
pub(crate) fn pin_animated_sticky(surface: &Surface) {
    let views: Vec<u32> = surface.anim.borrow().sticky_views().to_vec();
    for id in views {
        let view = surface
            .mounter
            .try_borrow()
            .ok()
            .and_then(|m| m.views.get(&id).cloned());
        if let Some(view) = view {
            pin_sticky(surface, &view);
        }
    }
}

/// Whether scroll view `view` currently has any sticky cells.
pub(crate) fn has_sticky(view: &NshView) -> bool {
    view.state()
        .scroll
        .as_ref()
        .is_some_and(|s| !s.sticky.is_empty())
}

/// Keeps the sticky cells last among `view`'s children, so they draw (and
/// take pointers) above the other cells.
pub(crate) fn front_sticky(view: &NshView) {
    let cells = {
        let state = view.state();
        let Some(s) = &state.scroll else { return };
        if s.sticky.is_empty() {
            return;
        }
        let sticky_set = (s.sticky.len() > 8).then(|| {
            s.sticky
                .iter()
                .map(|c| c.cell)
                .collect::<FxHashSet<NodeId>>()
        });
        let is_sticky = |w: &gtk::Widget| {
            w.downcast_ref::<NshView>().is_some_and(|v| {
                let id = v.id();
                match &sticky_set {
                    Some(set) => set.contains(&id),
                    None => s.sticky.iter().any(|c| c.cell == id),
                }
            })
        };
        // Reorder only when a non-sticky child follows a sticky cell.
        let mut cells = Vec::new();
        let mut needs_reorder = false;
        let mut child = view.first_child();
        while let Some(w) = child {
            child = w.next_sibling();
            if is_sticky(&w) {
                cells.push(w);
            } else if !cells.is_empty() {
                needs_reorder = true;
            }
        }
        if !needs_reorder {
            return;
        }
        cells
    };
    for cell in cells {
        cell.insert_before(view, None::<&gtk::Widget>);
    }
}

// Mount items.

/// `ScrollConfig`.
pub(crate) fn config(
    surface: &Rc<Surface>,
    view: &NshView,
    horizontal: bool,
    indicator: bool,
    replaced: bool,
    mirrored: bool,
) {
    shared::config(
        &Host::new(surface, view),
        horizontal,
        indicator,
        replaced,
        mirrored,
    );
}

/// `ScrollContent`.
pub(crate) fn content(surface: &Rc<Surface>, view: &NshView, size: Size<Points>) {
    shared::content(&Host::new(surface, view), size);
}

/// The scroll view's frame changed size (nothing for other views).
pub(crate) fn resized(surface: &Rc<Surface>, view: &NshView) {
    shared::resized(&Host::new(surface, view));
}

/// `ScrollBy`.
pub(crate) fn scroll_by(surface: &Rc<Surface>, view: &NshView, dx: f32, dy: f32) {
    shared::scroll_by(&Host::new(surface, view), point(Points(dx), Points(dy)));
}

/// `StickyCells`. Returns whether `view` now has any sticky cells (caller
/// defers [`front_sticky`] to the end of the batch).
pub(crate) fn sticky(surface: &Rc<Surface>, view: &NshView, cells: Vec<StickyCell>) -> bool {
    {
        // The batch's end places a bar: what is around it may move yet.
        let mut bars = surface.moved_bars.borrow_mut();
        bars.cells(view.id(), &cells);
        if cells.iter().any(|c| c.pinned) {
            bars.moved(view.id());
            // Without a bar before, none was kept.
            surface.bars_round.set(surface.bars_round.get() + 1);
        }
    }
    let has_sticky = !cells.is_empty();
    let old = {
        let mut state = view.state_mut();
        let Some(s) = state.scroll.as_mut() else {
            return false;
        };
        std::mem::replace(&mut s.sticky, cells)
    };
    // Cells no longer sticky go back to their frames.
    for c in old {
        let still = view
            .state()
            .scroll
            .as_ref()
            .is_some_and(|s| s.sticky.iter().any(|n| n.cell == c.cell));
        if !still {
            with_cell(surface, view, c.cell, |cell| {
                cell.state_mut().shift = (0.0, 0.0);
                cell.moved();
            });
        }
    }
    pin_cells(surface, view, None);
    has_sticky
}

/// `ScrollBehavior`.
pub(crate) fn behavior(surface: &Rc<Surface>, view: &NshView, behavior: &ScrollBehavior) {
    let fade = view.state().scroll.as_ref().map(|s| s.behavior.fading_edge);
    shared::behavior(&Host::new(surface, view), behavior);
    // The fade is drawn from the behavior alone: the shared logic has
    // nothing to move or lay out for it, so it is redrawn here.
    if fade.is_some_and(|f| f != behavior.fading_edge) {
        view.queue_draw();
    }
}

/// `Refreshing`.
pub(crate) fn refreshing(surface: &Rc<Surface>, view: &NshView, refreshing: bool) {
    shared::refreshing(&Host::new(surface, view), refreshing);
}

/// `scrollTo`, `scrollToEnd` and `zoomTo`.
pub(crate) fn command(surface: &Rc<Surface>, view: &NshView, command: &Command) {
    shared::command(&Host::new(surface, view), command);
}

// Input.

/// Whether a pinch over `view` zooms it: a scroll view the app lets zoom.
pub(crate) fn pinches(view: &NshView) -> bool {
    view.state()
        .scroll
        .as_ref()
        .is_some_and(|s| s.zooms() && s.behavior.pinch)
}

/// A pinch (two fingers, a touchpad's or Ctrl + wheel's) over `view`
/// ([`pinches`]) began: what moves stops.
pub(crate) fn pinch_begin(surface: &Rc<Surface>, view: &NshView) {
    shared::pinch_begin(&Host::new(surface, view));
}

/// The pinch is at `scale` times the zoom it began at, around `(x, y)`
/// (`view`'s coordinates); past the limits it rubber-bands.
pub(crate) fn pinch(surface: &Rc<Surface>, view: &NshView, scale: f32, x: f32, y: f32) {
    shared::pinch(
        &Host::new(surface, view),
        scale,
        point(Points(x), Points(y)),
    );
}

/// The pinch around `(x, y)` ended: past the limits it springs back.
pub(crate) fn pinch_end(surface: &Rc<Surface>, view: &NshView, x: f32, y: f32) {
    shared::pinch_end(&Host::new(surface, view), point(Points(x), Points(y)));
}

/// The scroll view left the tree: cancels an active drag, thumb, wheel or
/// pinch without firing release actions, clamping rubber-banded zoom and
/// offset back to rest limits.
pub(crate) fn cancel_input(surface: &Rc<Surface>, view: &NshView) {
    shared::cancel_input(&Host::new(surface, view));
}

/// A touchscreen drag on `view` began (the mouse never drags content).
pub(crate) fn drag_begin(surface: &Rc<Surface>, view: &NshView) {
    shared::drag_begin(&Host::new(surface, view));
}

/// The drag moved by `(dx, dy)` points since it began.
pub(crate) fn drag_move(surface: &Rc<Surface>, view: &NshView, dx: f32, dy: f32) {
    shared::drag_to(&Host::new(surface, view), point(Points(dx), Points(dy)));
}

/// The drag ended at velocity `(vx, vy)` points per second.
pub(crate) fn drag_end(surface: &Rc<Surface>, view: &NshView, vx: f32, vy: f32) {
    shared::drag_end(&Host::new(surface, view), vx, vy);
}

/// Whether a mouse press at `(x, y)` (view coordinates) grabs `view`'s
/// indicator, faded out or not: on the desktop it is a scroll bar.
pub(crate) fn grabs_thumb(view: &NshView, x: f32, y: f32) -> bool {
    let state = view.state();
    state.scroll.as_ref().is_some_and(|s| {
        s.grabs_thumb_within(
            state.frame.size,
            view.visible_bounds(),
            point(Points(x), Points(y)),
        )
    })
}

/// Reveal the indicator when the pointer reaches its draggable thumb.
/// Moving over content must not restart the indicator's fade timer.
pub(crate) fn hovered(surface: &Rc<Surface>, view: &NshView, x: f32, y: f32) {
    if !grabs_thumb(view, x, y) {
        return;
    }
    shared::hovered(&Host::new(surface, view));
}

/// The mouse grabbed `view`'s indicator ([`grabs_thumb`]).
pub(crate) fn thumb_begin(surface: &Rc<Surface>, view: &NshView) {
    shared::thumb_begin(&Host::new(surface, view));
}

/// The grabbed indicator was dragged by `(dx, dy)` points since it was
/// grabbed.
pub(crate) fn thumb_move(surface: &Rc<Surface>, view: &NshView, dx: f32, dy: f32) {
    shared::thumb_move(&Host::new(surface, view), point(Points(dx), Points(dy)));
}

/// The grabbed indicator was let go.
pub(crate) fn thumb_end(surface: &Rc<Surface>, view: &NshView) {
    shared::thumb_end(&Host::new(surface, view));
}

/// Gradient stops of an edge fade: `(opacity, position)` pairs ([`fade_stops`]).
pub(crate) type FadeStops = [(f32, f32); 4];

/// A content fade: whether it runs horizontally, its length and its stops.
pub(crate) type ContentFade = (bool, f32, FadeStops);

/// The `(opacity, position)` stops of the mask that fades a scroll view's
/// content at the ends of its axis (`fadingEdgeLength`), as it is
/// scrolled now, with the axis (`true` along x) and the viewport's length
/// along it: positions run over the viewport from the view's own edges
/// (not the content inset). A mirrored view's offset counts from the right:
/// what lies past its left edge is the content past its far end. `None` when
/// neither end fades, so nothing is pushed.
pub(crate) fn content_fade(state: &ViewState) -> Option<ContentFade> {
    let s = state.scroll.as_ref()?;
    let fade = s.behavior.fading_edge;
    if fade.is_none() {
        return None;
    }
    let size = state.frame.size;
    let max = s.max(size);
    let (viewport, max, offset) = if s.horizontal {
        let offset = if s.mirrored { max.x - s.x } else { s.x };
        (size.width, max.x, offset)
    } else {
        (size.height, max.y, s.y)
    };
    let (start, end) = shared::fading_edges(fade, viewport, viewport + max, offset);
    Some((
        s.horizontal,
        viewport.0,
        fade_stops(start, end, viewport.0)?,
    ))
}

/// The mask's `(opacity, position)` stops over a viewport `viewport` long:
/// the edge's opacity at each end, full opacity `length` points in. `None`
/// when neither end shows a fade.
pub(crate) fn fade_stops(start: EdgeFade, end: EdgeFade, viewport: f32) -> Option<FadeStops> {
    if !(start.is_visible() || end.is_visible()) || viewport <= 0.0 {
        return None;
    }
    // Each length is at most half the viewport, so the stops stay in order.
    let at = |length: Points| (length.0 / viewport).clamp(0.0, 0.5);
    Some([
        (start.edge_opacity(), 0.0),
        (1.0, at(start.length)),
        (1.0, 1.0 - at(end.length)),
        (end.edge_opacity(), 1.0),
    ])
}

/// Whether `child` of scroll view `state` is chrome over its viewport, not
/// content: the built-in scroll bar the core places last in the view,
/// which it pins to the viewport on both axes (the only cells pinned so).
/// The fade leaves it alone, as it does the indicator.
pub(crate) fn pinned_to_viewport(state: &ViewState, child: NodeId) -> bool {
    state
        .scroll
        .as_ref()
        .is_some_and(|s| s.sticky.iter().any(|c| c.pinned && c.cell == child))
}

/// Masks what follows with `fade` ([`content_fade`]) over a view `size`
/// large, until the matching pop.
pub(crate) fn push_fade(
    snapshot: &gtk::Snapshot,
    (horizontal, length, stops): ContentFade,
    size: (f32, f32),
) {
    let end = if horizontal {
        graphene::Point::new(length, 0.0)
    } else {
        graphene::Point::new(0.0, length)
    };
    let stops =
        stops.map(|(opacity, at)| gsk::ColorStop::new(at, gdk::RGBA::new(0.0, 0.0, 0.0, opacity)));
    snapshot.push_mask(gsk::MaskMode::Alpha);
    snapshot.append_linear_gradient(
        &graphene::Rect::new(0.0, 0.0, size.0, size.1),
        &graphene::Point::new(0.0, 0.0),
        &end,
        &stops,
    );
    snapshot.pop();
}

/// Draws a scroll view's indicator, over its content (inside its clip),
/// and the refresh spinner. The indicator runs along what the views
/// around `view` leave in sight of it ([`NshView::visible_bounds`]).
pub(crate) fn draw_indicator(snapshot: &gtk::Snapshot, view: &NshView, state: &ViewState) {
    let Some(s) = &state.scroll else { return };
    let size = state.frame.size;
    if let Some((center, progress)) =
        s.spinner(size.width, state.events.contains(EventKind::Refresh))
    {
        draw_spinner(
            snapshot,
            center.x.0,
            center.y.0,
            progress,
            s.spinner_opacity(),
            s.live.spin,
            s.live.dark,
        );
    }
    if !s.indicator || s.live.alpha <= 0.0 {
        return;
    }
    let Some((thumb, _)) = s.thumb_within(size, view.visible_bounds()) else {
        return;
    };
    let rect = graphene::Rect::new(
        thumb.origin.x.0,
        thumb.origin.y.0,
        thumb.size.width.0,
        thumb.size.height.0,
    );
    let color = if s.live.dark {
        gdk::RGBA::new(1.0, 1.0, 1.0, 0.55 * s.live.alpha)
    } else {
        gdk::RGBA::new(0.0, 0.0, 0.0, 0.45 * s.live.alpha)
    };
    snapshot.push_rounded_clip(&crate::view::rounded(rect, [INDICATOR_THICK.0 / 2.0; 4]));
    snapshot.append_color(&color, &rect);
    snapshot.pop();
}

/// The activity spinner's spokes ([`shared::spokes`]) at `(cx, cy)`.
fn draw_spinner(
    snapshot: &gtk::Snapshot,
    cx: f32,
    cy: f32,
    progress: Percentage,
    opacity: f32,
    spin: Radians,
    dark: bool,
) {
    let base = if dark { 1.0 } else { 0.25 };
    for (angle, fade) in shared::spokes(progress, spin) {
        snapshot.save();
        snapshot.translate(&graphene::Point::new(cx, cy));
        snapshot.rotate(angle.0.to_degrees());
        let rect = graphene::Rect::new(-1.25, -10.0, 2.5, 5.5);
        snapshot.push_rounded_clip(&crate::view::rounded(rect, [1.25; 4]));
        snapshot.append_color(&gdk::RGBA::new(base, base, base, fade * opacity), &rect);
        snapshot.pop();
        snapshot.restore();
    }
}

/// A wheel or touchpad scroll gesture over `view` began.
pub(crate) fn wheel_begin(surface: &Rc<Surface>, view: &NshView) {
    shared::wheel_begin(&Host::new(surface, view));
}

/// Fingers came to rest on the touchpad: a glide of `view` stops where it
/// is. Whether it glided.
pub(crate) fn catch(surface: &Rc<Surface>, view: &NshView) -> bool {
    shared::catch(&Host::new(surface, view))
}

/// A wheel or touchpad scroll by `(dx, dy)` points (positive: content
/// moves up / left, as GTK reports wheel deltas). Without [`wheel_begin`]
/// it is a mouse wheel, which settles when idle.
pub(crate) fn wheel(surface: &Rc<Surface>, view: &NshView, dx: f32, dy: f32) {
    shared::wheel(&Host::new(surface, view), point(Points(dx), Points(dy)));
}

/// A mouse wheel's notch of `(dx, dy)` points (`notches` of them, or a part
/// of one), `line` points a line along each axis: in the view's own lines
/// (`wheelLineHeight`), gliding on a `smoothWheel` or `wheelMomentum` view
/// or on discrete whole-notch steps unless the system reduces motion (while
/// fractional high-resolution deltas stay direct).
/// `None` once it glides, else the notch for the platform's own wheel to
/// take.
pub(crate) fn wheel_notch(
    surface: &Rc<Surface>,
    view: &NshView,
    dx: f32,
    dy: f32,
    line: Point<Points>,
    notches: Notches,
) -> Option<(f32, f32)> {
    let host = Host::new(surface, view);
    let d = shared::wheel_line(&host, point(Points(dx), Points(dy)), line);
    let discrete = (line.x.0 > 0.0 && dx.abs() >= line.x.0 * 0.999)
        || (line.y.0 > 0.0 && dy.abs() >= line.y.0 * 0.999);
    let can_glide = host
        .scroll(|s, _| !s.zooms() && !s.behavior.snaps() && !s.behavior.paging)
        .unwrap_or(false);
    if !surface.environment.get().reduce_motion
        && (shared::smooth_wheel(&host) || (discrete && can_glide))
    {
        shared::wheel_smooth(&host, d, notches);
        return None;
    }
    Some((d.x.0, d.y.0))
}

/// The touchpad gesture ended with velocity `(vx, vy)` points per second
/// (0 for wheels without momentum).
pub(crate) fn wheel_end(surface: &Rc<Surface>, view: &NshView, vx: f32, vy: f32) {
    shared::wheel_end(&Host::new(surface, view), vx, vy);
}

// The keyboard.

/// What a key scrolls: whether along the horizontal axis, and how.
fn key_move(key: gdk::Key, modifiers: gdk::ModifierType) -> Option<(bool, KeyMove)> {
    use gdk::Key;
    use nsh_core::scroll::KEY_LINE;
    // Ctrl / Alt / Super combinations are shortcuts (Alt+Left goes back).
    let shortcuts = gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SUPER_MASK;
    if modifiers.intersects(shortcuts) {
        return None;
    }
    let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
    Some(match key {
        Key::Up | Key::KP_Up => (false, KeyMove::Points(-KEY_LINE)),
        Key::Down | Key::KP_Down => (false, KeyMove::Points(KEY_LINE)),
        Key::Left | Key::KP_Left => (true, KeyMove::Points(-KEY_LINE)),
        Key::Right | Key::KP_Right => (true, KeyMove::Points(KEY_LINE)),
        Key::Page_Up | Key::KP_Page_Up => (false, KeyMove::Pages(-1.0)),
        Key::Page_Down | Key::KP_Page_Down => (false, KeyMove::Pages(1.0)),
        Key::space | Key::KP_Space if shift => (false, KeyMove::Pages(-1.0)),
        Key::space | Key::KP_Space => (false, KeyMove::Pages(1.0)),
        Key::Home | Key::KP_Home => (false, KeyMove::Start),
        Key::End | Key::KP_End => (false, KeyMove::End),
        _ => return None,
    })
}

/// Lets the keyboard scroll the surface's scroll views: arrows by a line,
/// Page Up / Page Down and Space / Shift+Space by a page, Home / End to
/// the edges. The keys go to the window (they reach it when nothing
/// focused took them) and move the innermost scroll view around the
/// focused widget, or else under the pointer, that can move that way.
/// A widget that gets the focus (Tab, a click, `focus()`) is scrolled
/// into view.
pub(crate) fn install_keyboard(surface: &Rc<Surface>) {
    let weak = Rc::downgrade(surface);
    let installed = std::cell::RefCell::new(glib::WeakRef::<gtk::Window>::new());
    surface.root.connect_realize(move |root| {
        let Some(window) = root.root().and_downcast::<gtk::Window>() else {
            return;
        };
        if installed.borrow().upgrade().as_ref() == Some(&window) {
            return;
        }
        installed.borrow().set(Some(&window));
        if let Some(surface) = weak.upgrade() {
            watch_keys(&surface, &window, root);
        }
    });
}

/// Lets the keyboard scroll the scroll views under `root` in `window`
/// (the main one, or one of the app's own with its own root view).
pub(crate) fn watch_keys(surface: &Rc<Surface>, window: &gtk::Window, root: &NshView) {
    let keys = gtk::EventControllerKey::new();
    let pressed = Rc::downgrade(surface);
    let on = root.downgrade();
    keys.connect_key_pressed(
        move |_, key, _, modifiers| match (pressed.upgrade(), on.upgrade()) {
            (Some(surface), Some(root)) if key_pressed(&surface, &root, key, modifiers) => {
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        },
    );
    window.add_controller(keys);
    let weak = Rc::downgrade(surface);
    let on = root.downgrade();
    window.connect_focus_widget_notify(move |window| {
        if let (Some(surface), Some(root), Some(focus)) =
            (weak.upgrade(), on.upgrade(), GtkWindowExt::focus(window))
            && !IN_PLACE.get()
        {
            reveal(&surface, &root, &focus);
        }
    });
}

thread_local! {
    /// A focus moving without scrolling its widget into view ([`in_place`]).
    static IN_PLACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `focus`, which moves the focus, leaving the scroll views where they
/// are (`Command::FocusInPlace`, the pointer's focus: the view is where the
/// pointer is). The window tells its new focus widget while `focus` runs.
pub(crate) fn in_place(focus: impl FnOnce()) {
    let before = IN_PLACE.replace(true);
    focus();
    IN_PLACE.set(before);
}

/// Scrolls the scroll views around the newly focused `focus` (animated)
/// so that the view hosting it shows, as iOS and Android do for the
/// focused field.
fn reveal(surface: &Rc<Surface>, root: &NshView, focus: &gtk::Widget) {
    let root = root.upcast_ref::<gtk::Widget>();
    if focus == root || !focus.is_ancestor(root) {
        return;
    }
    let Some(target) = nearest_view(focus) else {
        return;
    };
    reveal_in(surface, &target, |view| target.bounds_in(view));
}

/// Scrolls the scroll views around `target` (animated) so that `rect`, in
/// the coordinates of `area`, shows: the caret of a selection a key extends.
pub(crate) fn reveal_rect(
    surface: &Rc<Surface>,
    target: &NshView,
    area: &NshView,
    rect: &graphene::Rect,
) {
    reveal_in(surface, target, |view| {
        Some(area.compute_transform(view)?.transform_bounds(rect))
    });
}

/// Scrolls the scroll views around `target` so that what `bounds` places in
/// each (in its coordinates) shows.
fn reveal_in(
    surface: &Rc<Surface>,
    target: &NshView,
    bounds: impl Fn(&NshView) -> Option<graphene::Rect>,
) {
    // How far the content of the scroll views inside has yet to go, which
    // bounds measured now do not show.
    let (mut moved_x, mut moved_y) = (0.0, 0.0);
    let mut current = target.parent_view();
    while let Some(view) = current {
        current = view.parent_view();
        if view.kind() != ViewKind::Scroll || !view.is_mapped() {
            continue;
        }
        let Some(bounds) = bounds(&view) else {
            continue;
        };
        let Some(horizontal) = view.state().scroll.as_ref().map(|s| s.horizontal) else {
            continue;
        };
        let (start, len) = if horizontal {
            (bounds.x() - moved_x, bounds.width())
        } else {
            (bounds.y() - moved_y, bounds.height())
        };
        let moved = shared::reveal(&Host::new(surface, &view), Points(start), Points(len)).0;
        if horizontal {
            moved_x += moved;
        } else {
            moved_y += moved;
        }
    }
}

/// A key reached the window: whether it scrolled a view.
pub(crate) fn key_pressed(
    surface: &Rc<Surface>,
    root: &NshView,
    key: gdk::Key,
    modifiers: gdk::ModifierType,
) -> bool {
    let Some((horizontal, m)) = key_move(key, modifiers) else {
        return false;
    };
    if !root.is_mapped() {
        return false;
    }
    let focus = root.root().and_then(|r| r.focus());
    // Fields (and hosted widgets that scroll themselves) keep their keys,
    // also those they do not use: Down in a one-line field is no scroll.
    if focus
        .as_ref()
        .is_some_and(|f| f.is::<gtk::Text>() || f.is::<gtk::TextView>() || native_owner(f))
    {
        return false;
    }
    let sign = m.sign();
    let (dx, dy) = if horizontal { (sign, 0.0) } else { (0.0, sign) };
    let from_focus = focus
        .filter(|f| f.is_ancestor(root) || f == root.upcast_ref::<gtk::Widget>())
        .and_then(|f| nearest_view(&f));
    let target = from_focus
        .and_then(|v| key_scroll_view(&v, dx, dy))
        .or_else(|| {
            // Under a test, the agent's pointer, not the user's.
            let at = if surface.testing() {
                crate::input::last_pointer(surface)
            } else {
                pointer(root)
            };
            let (x, y) =
                at.unwrap_or_else(|| (root.width() as f32 / 2.0, root.height() as f32 / 2.0));
            let widget = root.pick(x as f64, y as f64, gtk::PickFlags::DEFAULT)?;
            key_scroll_view(&nearest_view(&widget)?, dx, dy)
        });
    let Some(view) = target else {
        return false;
    };
    shared::desktop_key_scroll(&Host::new(surface, &view), m, horizontal);
    true
}

/// Whether `widget` belongs to a hosted widget (a web view, a video's
/// controls), which handles the keyboard itself.
fn native_owner(widget: &gtk::Widget) -> bool {
    !widget.is::<NshView>() && widget.ancestor(NshView::static_type()).is_some()
}

/// `widget` if it is a view, or the view it is hosted in.
fn nearest_view(widget: &gtk::Widget) -> Option<NshView> {
    widget
        .downcast_ref::<NshView>()
        .cloned()
        .or_else(|| widget.ancestor(NshView::static_type()).and_downcast())
}

/// The scroll view a key moving by `(dx, dy)` moves, from `view` outwards:
/// the one a wheel there would ([`scroll_target`]).
fn key_scroll_view(view: &NshView, dx: f32, dy: f32) -> Option<NshView> {
    // Zoomed content scrolls along both axes.
    let axis = |s: &ScrollState| {
        if s.zooms() { dx != 0.0 } else { s.horizontal }
    };
    scroll_target(
        successors(Some(view.clone()), NshView::parent_view).collect(),
        Points(dx),
        Points(dy),
        |v| v.state().scroll.as_deref().map(axis),
        |v| v.kind() == ViewKind::Scroll && can_scroll(v, dx, dy),
    )
}

/// The pointer in `root`'s coordinates, if it is over its window.
fn pointer(root: &NshView) -> Option<(f32, f32)> {
    let native = root.native()?;
    let pointer = root.display().default_seat()?.pointer()?;
    let (x, y, _) = native.surface()?.device_position(&pointer)?;
    let (tx, ty) = native.surface_transform();
    let p = native.compute_point(
        root,
        &graphene::Point::new((x - tx) as f32, (y - ty) as f32),
    )?;
    let inside =
        p.x() >= 0.0 && p.y() >= 0.0 && p.x() < root.width() as f32 && p.y() < root.height() as f32;
    inside.then(|| (p.x(), p.y()))
}

#[cfg(test)]
mod tests {
    use nsh_core::scroll::KEY_LINE;

    use super::*;

    #[test]
    fn fade_stops_run_from_each_edge_opacity_to_full_over_its_length() {
        let edge = |length: f32, strength: f32| EdgeFade {
            length: Points(length),
            strength,
        };
        assert_eq!(fade_stops(edge(0.0, 0.0), edge(0.0, 0.0), 100.0), None);
        // Grown in at the start only: the end stays opaque.
        assert_eq!(
            fade_stops(edge(20.0, 0.5), edge(10.0, 0.0), 100.0),
            Some([(0.5, 0.0), (1.0, 0.2), (1.0, 0.9), (1.0, 1.0)])
        );
        assert_eq!(
            fade_stops(edge(20.0, 1.0), edge(10.0, 1.0), 100.0),
            Some([(0.0, 0.0), (1.0, 0.2), (1.0, 0.9), (0.0, 1.0)])
        );
        assert_eq!(fade_stops(edge(20.0, 1.0), edge(0.0, 0.0), 0.0), None);
    }

    #[test]
    fn the_content_fade_follows_the_offset_and_leaves_the_pinned_bar_out() {
        crate::gtk_test::run(|| {
            let view = NshView::new(2, ViewKind::Scroll);
            {
                let mut state = view.state_mut();
                state.frame = crate::gtk_test::frame(0.0, 0.0, 200.0, 100.0);
                let s = state.scroll.as_mut().unwrap();
                s.content = nsh_core::geometry::size(Points(200.0), Points(300.0));
            }
            assert_eq!(content_fade(&view.state()), None, "no fade set");
            view.state_mut()
                .scroll
                .as_mut()
                .unwrap()
                .behavior
                .fading_edge = nsh_core::FadingEdge::both(Points(20.0));
            // At the top: only the bottom fades, over the view's height.
            assert_eq!(
                content_fade(&view.state()),
                Some((
                    false,
                    100.0,
                    [(1.0, 0.0), (1.0, 0.2), (1.0, 0.8), (0.0, 1.0)]
                ))
            );
            // Half the length down: the top fade is half grown in.
            view.state_mut().scroll.as_mut().unwrap().y = Points(10.0);
            assert_eq!(content_fade(&view.state()).unwrap().2[0], (0.5, 0.0));

            let mut bar = StickyCell::default();
            bar.cell = 6;
            bar.pinned = true;
            view.state_mut().scroll.as_mut().unwrap().sticky = vec![sticky_cell(4, 0.0, 50.0), bar];
            assert!(
                !pinned_to_viewport(&view.state(), 4),
                "a sticky header is content"
            );
            assert!(pinned_to_viewport(&view.state(), 6), "the built-in bar");
        });
    }

    #[test]
    fn a_right_to_left_list_fades_the_side_its_content_goes_on() {
        crate::gtk_test::run(|| {
            let view = NshView::new(2, ViewKind::Scroll);
            let opacities = |x: f32| {
                let mut state = view.state_mut();
                state.frame = crate::gtk_test::frame(0.0, 0.0, 100.0, 40.0);
                let s = state.scroll.as_mut().unwrap();
                s.content = nsh_core::geometry::size(Points(300.0), Points(40.0));
                s.horizontal = true;
                s.mirrored = true;
                s.x = Points(x);
                s.behavior.fading_edge = nsh_core::FadingEdge {
                    start: Points(20.0),
                    end: Points(40.0),
                };
                drop(state);
                let [left, a, b, right] = content_fade(&view.state()).unwrap().2;
                assert_eq!(
                    (a.1, b.1),
                    (0.2, 0.6),
                    "`start` is the left, `end` the right"
                );
                (left.0, right.0)
            };
            // It starts at its right: more of it lies to the left only.
            assert_eq!(opacities(0.0), (0.0, 1.0));
            assert_eq!(opacities(100.0), (0.0, 0.0));
            assert_eq!(opacities(190.0), (0.5, 0.0), "near its left end");
            assert_eq!(opacities(200.0), (1.0, 0.0));
        });
    }

    #[test]
    fn keypad_space_scrolls_like_space() {
        use gdk::{Key, ModifierType as M};
        for modifiers in [M::empty(), M::SHIFT_MASK, M::CONTROL_MASK] {
            assert_eq!(
                key_move(Key::KP_Space, modifiers),
                key_move(Key::space, modifiers)
            );
        }
    }

    #[test]
    fn scroll_keys() {
        use gdk::{Key, ModifierType as M};
        assert_eq!(
            key_move(Key::Down, M::empty()),
            Some((false, KeyMove::Points(KEY_LINE)))
        );
        assert_eq!(
            key_move(Key::Left, M::empty()),
            Some((true, KeyMove::Points(-KEY_LINE)))
        );
        assert_eq!(
            key_move(Key::space, M::SHIFT_MASK),
            Some((false, KeyMove::Pages(-1.0)))
        );
        assert_eq!(key_move(Key::End, M::empty()), Some((false, KeyMove::End)));
        assert_eq!(key_move(Key::Left, M::ALT_MASK), None);
        assert_eq!(key_move(Key::a, M::empty()), None);
    }

    /// A scroll view (node 2) and one in it (node 4), 300 points wide, each
    /// of the height and with content of the size in `views`.
    fn nested(surface: &Rc<Surface>, views: [(f32, (f32, f32)); 2]) -> (NshView, NshView) {
        use nsh_core::{MountItem, ROOT_ID, geometry::size};

        use crate::gtk_test::{apply, frame, view};

        for ((id, parent), (height, content)) in [(2, ROOT_ID), (4, 2)].into_iter().zip(views) {
            apply(
                surface,
                &[
                    MountItem::Create {
                        id,
                        kind: ViewKind::Scroll,
                    },
                    MountItem::Insert {
                        parent,
                        child: id,
                        before: None,
                    },
                    MountItem::Frame {
                        id,
                        frame: frame(0.0, 0.0, 300.0, height),
                    },
                    MountItem::ScrollContent {
                        id,
                        size: size(Points(content.0), Points(content.1)),
                    },
                ],
            );
        }
        (view(surface, 2), view(surface, 4))
    }

    /// `Command::FocusInPlace` on a field leaves the scroll view around it
    /// where it is, as on any other view (#9749); `focus()` brings the field
    /// clear of the viewport's edge.
    #[test]
    fn a_focus_in_place_on_a_field_scrolls_nothing() {
        use nsh_core::{Command, InputConfig, MountItem, ROOT_ID, geometry::size};

        use crate::gtk_test::{apply, frame, run, show, surface, view, wait_until};

        run(|| {
            for multiline in [false, true] {
                let surface = surface();
                let mut items = Vec::new();
                for (id, parent, kind, at) in [
                    (2, ROOT_ID, ViewKind::Scroll, frame(0.0, 0.0, 200.0, 200.0)),
                    // Wholly in view, 8 points above the bottom edge.
                    (3, 2, ViewKind::Input, frame(0.0, 152.0, 160.0, 40.0)),
                ] {
                    items.extend([
                        MountItem::Create { id, kind },
                        MountItem::Insert {
                            parent,
                            child: id,
                            before: None,
                        },
                        MountItem::Frame { id, frame: at },
                    ]);
                }
                items.extend([
                    MountItem::ScrollContent {
                        id: 2,
                        size: size(Points(200.0), Points(900.0)),
                    },
                    MountItem::Input {
                        id: 3,
                        config: Box::new(InputConfig {
                            multiline,
                            ..Default::default()
                        }),
                    },
                ]);
                apply(&surface, &items);
                let window = show(&surface);
                let (page, field) = (view(&surface, 2), view(&surface, 3));
                assert!(wait_until(|| field.is_mapped()));
                let editing =
                    || GtkWindowExt::focus(&window).is_some_and(|focus| focus.is_ancestor(&field));
                let offset = || page.state().scroll.as_ref().unwrap().y;
                let send = |command| apply(&surface, &[MountItem::Command { id: 3, command }]);

                send(Command::FocusInPlace);
                assert!(wait_until(editing), "multiline={multiline}");
                let start = std::time::Instant::now();
                // Longer than the scroll into view takes.
                wait_until(|| start.elapsed().as_millis() > 600);
                assert_eq!(offset(), Points(0.0), "multiline={multiline}");

                send(Command::Blur);
                assert!(wait_until(|| !editing()), "multiline={multiline}");
                send(Command::Focus);
                let scrolled = wait_until(|| offset() == Points(8.0));
                assert!(scrolled, "multiline={multiline}: at {:?}", offset());
                window.destroy();
            }
        });
    }

    /// A list jumped to a row with an `autoFocus` field reveals it from the
    /// batch's frames, not GTK's place from before the jump (#9882).
    #[test]
    fn an_auto_focus_field_reveals_from_the_batchs_frames() {
        use nsh_core::{Command, InputConfig, MountItem, ROOT_ID, geometry::size};

        use crate::gtk_test::{apply, frame, run, show, surface, view, wait_until};

        run(|| {
            let surface = surface();
            let batch = |items: &[MountItem]| {
                apply(&surface, items);
                surface.mounter.borrow_mut().end_batch(&surface);
            };
            batch(&[
                MountItem::Create {
                    id: 2,
                    kind: ViewKind::Scroll,
                },
                MountItem::Insert {
                    parent: ROOT_ID,
                    child: 2,
                    before: None,
                },
                MountItem::Frame {
                    id: 2,
                    frame: frame(0.0, 0.0, 200.0, 200.0),
                },
                MountItem::ScrollContent {
                    id: 2,
                    size: size(Points(200.0), Points(2000.0)),
                },
                MountItem::Command {
                    id: 2,
                    command: Command::ScrollTo {
                        x: Points(0.0),
                        y: Points(300.0),
                        animated: false,
                    },
                },
            ]);
            let window = show(&surface);
            let page = view(&surface, 2);
            let offset = || page.state().scroll.as_ref().unwrap().y;
            assert!(wait_until(|| offset() == Points(300.0)));

            // The jump settles, then the row the list renders there arrives
            // with an `autoFocus` field. GTK has not placed that row yet.
            batch(&[MountItem::Command {
                id: 2,
                command: Command::ScrollTo {
                    x: Points(0.0),
                    y: Points(500.0),
                    animated: false,
                },
            }]);
            assert!(wait_until(|| offset() == Points(500.0)));
            batch(&[
                MountItem::Create {
                    id: 3,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: 2,
                    child: 3,
                    before: None,
                },
                MountItem::Frame {
                    id: 3,
                    frame: frame(0.0, 600.0, 200.0, 40.0),
                },
                MountItem::Create {
                    id: 4,
                    kind: ViewKind::Input,
                },
                MountItem::Insert {
                    parent: 3,
                    child: 4,
                    before: None,
                },
                MountItem::Frame {
                    id: 4,
                    frame: frame(0.0, 0.0, 200.0, 40.0),
                },
                MountItem::Input {
                    id: 4,
                    config: Box::new(InputConfig {
                        auto_focus: true,
                        ..Default::default()
                    }),
                },
            ]);
            let field = view(&surface, 4);
            let field_frame = || field.bounds_in(&page).map(|r| (r.y(), r.height()));
            assert!(wait_until(|| field.is_mapped()));
            let frame = field_frame().expect("the field's frame");
            assert!(
                frame.0 > 0.0 && frame.0 + frame.1 <= 200.0,
                "the field is in view: {frame:?}"
            );
            let start = std::time::Instant::now();
            // Longer than the scroll into view takes.
            wait_until(|| start.elapsed().as_millis() > 600);
            assert_eq!(offset(), Points(500.0));
            window.destroy();
        });
    }

    #[test]
    fn vertical_keys_leave_a_row_to_its_page() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let views = [(400.0, (300.0, 1000.0)), (100.0, (1000.0, 100.0))];
            let (page, row) = nested(&surface, views);
            row.state_mut().scroll.as_mut().unwrap().horizontal = true;
            assert_eq!(key_scroll_view(&row, 0.0, 1.0), Some(page.clone()));
            // Not when the page is at its end either.
            page.state_mut().scroll.as_mut().unwrap().y = Points(600.0);
            assert_eq!(key_scroll_view(&row, 0.0, 1.0), None);
            assert_eq!(key_scroll_view(&row, 1.0, 0.0), Some(row));
        });
    }

    #[test]
    fn horizontal_keys_move_a_zoomed_photo_in_a_pager_at_its_end() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let (pager, photo) = nested(&surface, [(400.0, (300.0, 400.0)); 2]);
            pager.state_mut().scroll.as_mut().unwrap().horizontal = true;
            {
                let state = &mut *photo.state_mut();
                let s = state.scroll.as_mut().unwrap();
                s.behavior.max_zoom = 3.0;
                s.zoom = 3.0;
            }
            assert_eq!(key_scroll_view(&photo, 1.0, 0.0), Some(photo.clone()));
            assert_eq!(key_scroll_view(&photo, 0.0, 1.0), Some(photo.clone()));
            // At its right edge there is nothing left for Right to move.
            photo.state_mut().scroll.as_mut().unwrap().x = Points(600.0);
            assert_eq!(key_scroll_view(&photo, 1.0, 0.0), None);
        });
    }

    #[test]
    fn discrete_wheel_notches_glide_by_default_while_hi_res_fractions_stay_direct() {
        use nsh_core::{MountItem, ROOT_ID, geometry::size};

        use crate::gtk_test::{apply, frame, run, surface, view};

        run(|| {
            let surface = surface();
            apply(
                &surface,
                &[
                    MountItem::Create {
                        id: 2,
                        kind: ViewKind::Scroll,
                    },
                    MountItem::Insert {
                        parent: ROOT_ID,
                        child: 2,
                        before: None,
                    },
                    MountItem::Frame {
                        id: 2,
                        frame: frame(0.0, 0.0, 300.0, 400.0),
                    },
                    MountItem::ScrollContent {
                        id: 2,
                        size: size(Points(300.0), Points(2000.0)),
                    },
                ],
            );
            let scroll = view(&surface, 2);
            let line = point(Points(40.0), Points(50.0));

            // Whole discrete notch glides by default when reduce_motion is off.
            assert_eq!(
                wheel_notch(&surface, &scroll, 0.0, 50.0, line, Notches::new(1.0, 0.0)),
                None
            );

            // Fractional hi-res wheel step (1/8 notch) stays direct unless smoothWheel is set.
            assert_eq!(
                wheel_notch(&surface, &scroll, 0.0, 6.25, line, Notches::new(0.125, 0.0)),
                Some((0.0, 6.25))
            );

            // Explicit smoothWheel glides fractional steps too.
            let smooth = ScrollBehavior {
                smooth_wheel: true,
                ..Default::default()
            };
            behavior(&surface, &scroll, &smooth);
            assert_eq!(
                wheel_notch(&surface, &scroll, 0.0, 6.25, line, Notches::new(0.125, 0.0)),
                None
            );

            // Paging disables smooth gliding so notches snap directly.
            let paging = ScrollBehavior {
                paging: true,
                ..Default::default()
            };
            behavior(&surface, &scroll, &paging);
            assert_eq!(
                wheel_notch(&surface, &scroll, 0.0, 50.0, line, Notches::new(1.0, 0.0)),
                Some((0.0, 50.0))
            );

            // reduce_motion disables gliding on discrete notches too.
            behavior(&surface, &scroll, &ScrollBehavior::default());
            let mut env = surface.environment.get();
            env.reduce_motion = true;
            surface.environment.set(env);
            assert_eq!(
                wheel_notch(&surface, &scroll, 0.0, 50.0, line, Notches::new(1.0, 0.0)),
                Some((0.0, 50.0))
            );
        });
    }

    fn sticky_cell(cell: nsh_core::NodeId, start: f32, end: f32) -> StickyCell {
        let mut s = StickyCell::default();
        s.cell = cell;
        s.start = Points(start);
        s.end = Points(end);
        s
    }

    #[test]
    fn sticky_cells_stay_on_top_after_batch_inserts() {
        use nsh_core::{MountItem, NodeId, ROOT_ID};

        use crate::gtk_test::{run, surface, view};

        run(|| {
            let surface = surface();
            let apply_batch = |items: &[MountItem]| {
                let mut mounter = surface.mounter.borrow_mut();
                for item in items {
                    mounter.apply(&surface, item);
                }
                mounter.end_batch(&surface);
            };
            let child_ids = |scroll: &NshView| -> Vec<NodeId> {
                let mut ids = Vec::new();
                let mut cur = scroll.first_child();
                while let Some(w) = cur {
                    if let Some(v) = w.downcast_ref::<NshView>() {
                        ids.push(v.id());
                    }
                    cur = w.next_sibling();
                }
                ids
            };

            // Mount scroll view 2 with sticky header 10, normal row 11, and built-in bar 12.
            apply_batch(&[
                MountItem::Create {
                    id: 2,
                    kind: ViewKind::Scroll,
                },
                MountItem::Insert {
                    parent: ROOT_ID,
                    child: 2,
                    before: None,
                },
                MountItem::Create {
                    id: 10,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: 2,
                    child: 10,
                    before: None,
                },
                MountItem::Create {
                    id: 11,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: 2,
                    child: 11,
                    before: None,
                },
                MountItem::Create {
                    id: 12,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: 2,
                    child: 12,
                    before: None,
                },
                MountItem::StickyCells {
                    id: 2,
                    cells: vec![sticky_cell(10, 0.0, 200.0), sticky_cell(12, 0.0, 1000.0)],
                },
            ]);
            let scroll = view(&surface, 2);
            assert_eq!(child_ids(&scroll), vec![11, 10, 12]);

            // Insert new rows before the bar and at the end in one batch: sticky cells stay on
            // top in their relative order, with the bar last.
            apply_batch(&[
                MountItem::Create {
                    id: 13,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: 2,
                    child: 13,
                    before: Some(12),
                },
                MountItem::Create {
                    id: 14,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: 2,
                    child: 14,
                    before: None,
                },
                MountItem::Create {
                    id: 15,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: 2,
                    child: 15,
                    before: None,
                },
            ]);
            assert_eq!(child_ids(&scroll), vec![11, 13, 14, 15, 10, 12]);

            // Clearing StickyCells leaves future inserts in normal order.
            apply_batch(&[
                MountItem::StickyCells {
                    id: 2,
                    cells: Vec::new(),
                },
                MountItem::Create {
                    id: 16,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: 2,
                    child: 16,
                    before: None,
                },
            ]);
            assert_eq!(child_ids(&scroll), vec![11, 13, 14, 15, 10, 12, 16]);
        });
    }

    #[test]
    #[ignore = "benchmark: sticky scroll batch inserts"]
    fn bench_sticky_insert_batch() {
        use std::time::Instant;

        use nsh_core::{MountItem, NodeId, ROOT_ID};

        use crate::gtk_test::{run, surface, view};

        let ran = run(|| {
            let apply_batch = |surface: &Rc<Surface>, items: &[MountItem]| {
                let mut mounter = surface.mounter.borrow_mut();
                for item in items {
                    mounter.apply(surface, item);
                }
                mounter.end_batch(surface);
            };
            let run_case = |rows: usize, stickies: usize, append_rows: usize, warm: bool| {
                let surface = surface();
                let mut init = vec![
                    MountItem::Create {
                        id: 2,
                        kind: ViewKind::Scroll,
                    },
                    MountItem::Insert {
                        parent: ROOT_ID,
                        child: 2,
                        before: None,
                    },
                ];
                let mut cells = Vec::with_capacity(stickies);
                for s in 0..stickies {
                    let id = 10 + s as NodeId;
                    init.push(MountItem::Create {
                        id,
                        kind: ViewKind::View,
                    });
                    init.push(MountItem::Insert {
                        parent: 2,
                        child: id,
                        before: None,
                    });
                    cells.push(sticky_cell(id, (s * 200) as f32, ((s + 1) * 200) as f32));
                }
                init.push(MountItem::StickyCells { id: 2, cells });
                apply_batch(&surface, &init);

                let base = 10 + stickies as NodeId;
                let mut batch = Vec::with_capacity(rows * 2);
                for i in 0..rows {
                    let id = base + i as NodeId;
                    batch.push(MountItem::Create {
                        id,
                        kind: ViewKind::View,
                    });
                    batch.push(MountItem::Insert {
                        parent: 2,
                        child: id,
                        before: None,
                    });
                }
                // Cold: no spare widgets, as when a batch comes before the
                // main thread was idle. Warm: the spares made while idle.
                if warm {
                    crate::view::fill_spares();
                } else {
                    crate::view::drop_spares();
                }
                let t0 = Instant::now();
                apply_batch(&surface, &batch);
                let mount_ms = t0.elapsed().as_secs_f64() * 1000.0;

                let scroll = view(&surface, 2);
                let mut last = scroll.last_child();
                for expected in (10..10 + stickies as NodeId).rev() {
                    let got = last
                        .as_ref()
                        .and_then(|w| w.downcast_ref::<NshView>())
                        .map(NshView::id);
                    assert_eq!(got, Some(expected));
                    last = last.and_then(|w| w.prev_sibling());
                }

                let mut append = Vec::with_capacity(append_rows * 2);
                let append_base = base + rows as NodeId;
                for i in 0..append_rows {
                    let id = append_base + i as NodeId;
                    append.push(MountItem::Create {
                        id,
                        kind: ViewKind::View,
                    });
                    append.push(MountItem::Insert {
                        parent: 2,
                        child: id,
                        before: None,
                    });
                }
                if !warm {
                    crate::view::drop_spares();
                }
                let t1 = Instant::now();
                apply_batch(&surface, &append);
                let append_ms = t1.elapsed().as_secs_f64() * 1000.0;
                (mount_ms, append_ms)
            };

            // Warm up GTK types once.
            let _ = run_case(20, 4, 10, false);
            for warm in [false, true] {
                for (rows, stickies, append_rows) in [(1_000, 20, 200), (2_000, 20, 200)] {
                    let (mount_ms, append_ms) = run_case(rows, stickies, append_rows, warm);
                    let spares = if warm { "warm" } else { "cold" };
                    println!(
                        "linux_gtk rows={rows} sticky={stickies} spares={spares} mount_ms={mount_ms:.3} append_{append_rows}_ms={append_ms:.3}"
                    );
                }
            }
        });
        assert!(
            ran.is_some(),
            "GTK display required (run under xvfb-run -a)"
        );
    }

    /// A bar goes to the edge of what will be in sight of its scroll view: a
    /// page on its way in does not leave it where the page was then, and a
    /// view around it that only moves takes it along.
    #[test]
    fn a_built_in_bar_goes_where_its_view_comes_to_rest() {
        use nsh_core::{
            MountItem, ROOT_ID, StickyCell, Transform, TransformKind, Transition, TransitionProps,
            ViewStyle,
        };

        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let batch = |items: &[MountItem]| {
                for item in items {
                    surface.mounter.borrow_mut().apply(&surface, item);
                }
                surface.mounter.borrow_mut().end_batch(&surface);
                pin_moved_bars(&surface);
            };
            let mount = |id, kind, parent| {
                [
                    MountItem::Create { id, kind },
                    MountItem::Insert {
                        parent,
                        child: id,
                        before: None,
                    },
                ]
            };
            let frame = |id, x: f32, height: f32| MountItem::Frame {
                id,
                frame: nsh_core::geometry::bounds(
                    nsh_core::geometry::point(Points(x), Points(0.0)),
                    nsh_core::geometry::size(Points(390.0), Points(height)),
                ),
            };
            let at = |x: f32, duration: f32| {
                let mut transform = Transform::IDENTITY;
                let _ = transform.push(TransformKind::TranslateX, x);
                let mut moving = Transition::default();
                moving.properties = TransitionProps(TransitionProps::TRANSFORM);
                moving.duration = duration;
                MountItem::ViewStyle {
                    id: 4,
                    style: Box::new(ViewStyle {
                        transform,
                        transition: Some(moving),
                        ..ViewStyle::default()
                    }),
                }
            };
            // Page 4 in view 2, which clips it.
            let mut items = Vec::new();
            items.extend(mount(2, ViewKind::View, ROOT_ID));
            items.extend(mount(4, ViewKind::View, 2));
            items.push(MountItem::ViewStyle {
                id: 2,
                style: Box::new(ViewStyle {
                    overflow_hidden: true,
                    ..ViewStyle::default()
                }),
            });
            items.extend([frame(2, 0.0, 300.0), frame(4, 0.0, 300.0), at(272.0, 0.0)]);
            batch(&items);
            // It slides in, and mounts its list 6 with the bar 10 meanwhile.
            batch(&[at(0.0, 200.0)]);
            let mut bar = StickyCell::default();
            bar.cell = 10;
            bar.pinned = true;
            let mut items = Vec::new();
            items.extend(mount(6, ViewKind::Scroll, 4));
            items.extend(mount(8, ViewKind::View, 6));
            items.extend(mount(10, ViewKind::View, 6));
            items.extend([
                frame(6, 0.0, 300.0),
                frame(8, 0.0, 1000.0),
                frame(10, 0.0, 300.0),
                MountItem::StickyCells {
                    id: 6,
                    cells: vec![bar],
                },
            ]);
            batch(&items);
            let shift = || crate::gtk_test::view(&surface, 10).state().shift;
            assert_eq!(shift(), (0.0, 0.0), "placed on the way");
            batch(&[at(0.0, 0.0)]);
            assert_eq!(shift(), (0.0, 0.0));
            // The page moves, no size changing.
            batch(&[frame(4, 200.0, 300.0)]);
            assert_eq!(shift(), (-200.0, 0.0), "moved by its frame");
            batch(&[frame(4, 0.0, 300.0)]);
            assert_eq!(shift(), (0.0, 0.0), "moved back");
            // At rest a transform counts.
            batch(&[at(100.0, 0.0)]);
            assert_eq!(shift(), (-100.0, 0.0), "moved by its transform");
            batch(&[at(0.0, 0.0)]);
            // A way out that is taken back before a frame showed any of it.
            batch(&[at(200.0, 200.0)]);
            assert_eq!(shift(), (-200.0, 0.0), "where it is going");
            batch(&[at(0.0, 200.0)]);
            assert_eq!(shift(), (0.0, 0.0), "taken back");
            // The view that clips it gets narrower.
            batch(&[MountItem::Frame {
                id: 2,
                frame: nsh_core::geometry::bounds(
                    nsh_core::geometry::point(Points(0.0), Points(0.0)),
                    nsh_core::geometry::size(Points(300.0), Points(300.0)),
                ),
            }]);
            assert_eq!(shift(), (-90.0, 0.0), "clipped more");
            // Scaled, the shared way up finds what the whole way up does.
            let mut transform = Transform::IDENTITY;
            for (kind, value) in [
                (TransformKind::TranslateX, 120.0),
                (TransformKind::Scale, 1.5),
                (TransformKind::TranslateXFraction, 0.1),
                (TransformKind::ScaleX, 0.9),
            ] {
                let _ = transform.push(kind, value);
            }
            batch(&[MountItem::ViewStyle {
                id: 4,
                style: Box::new(ViewStyle {
                    transform,
                    ..ViewStyle::default()
                }),
            }]);
            let list = crate::gtk_test::view(&surface, 6);
            assert!(
                BarsInSight::new(&surface.mounter.borrow().views)
                    .sight(&list, &list.state())
                    .is_some()
            );
            let sight = list.resting_visible_bounds();
            let edge = (sight.origin.x + sight.size.width).0 - 390.0;
            assert!((-389.0..-91.0).contains(&edge), "{edge}");
            assert!((shift().0 - edge).abs() < 0.01, "{} {edge}", shift().0);
            // Out of sight below, an upright bar is where it comes into sight.
            let list_at = |y: f32| MountItem::Frame {
                id: 6,
                frame: crate::gtk_test::frame(0.0, y, 390.0, 300.0),
            };
            batch(&[at(0.0, 0.0), list_at(400.0)]);
            assert_eq!(shift(), (-90.0, 0.0), "below");
            batch(&[list_at(100.0)]);
            assert_eq!(shift(), (-90.0, 0.0), "in sight");
            // The bar of a horizontal list follows a move down.
            batch(&[MountItem::ScrollConfig {
                id: 6,
                horizontal: true,
                scrollbar_visible: true,
                replaced: false,
                scroll_value: None,
                pull_value: None,
                keyboard_dismiss: nsh_core::KeyboardDismissMode::default(),
                mirrored: false,
            }]);
            assert_eq!(shift(), (0.0, -100.0), "along the bottom");
            batch(&[list_at(50.0)]);
            assert_eq!(shift(), (0.0, -50.0), "moved up");
        });
    }

    /// The rows of a list that move together, each holding one scroll view:
    /// their bars go where the whole way up from each says.
    #[test]
    fn bars_of_rows_moved_together_go_to_the_edge_in_sight() {
        use nsh_core::{MountItem, ROOT_ID, StickyCell, Transform, TransformKind, ViewStyle};

        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let batch = |items: Vec<MountItem>| {
                for item in &items {
                    surface.mounter.borrow_mut().apply(&surface, item);
                }
                surface.mounter.borrow_mut().end_batch(&surface);
                pin_moved_bars(&surface);
            };
            let view = |id| crate::gtk_test::view(&surface, id);
            let frame = |id, x, y, w, h| MountItem::Frame {
                id,
                frame: crate::gtk_test::frame(x, y, w, h),
            };
            let config = |id, horizontal| MountItem::ScrollConfig {
                id,
                horizontal,
                scrollbar_visible: true,
                replaced: false,
                scroll_value: None,
                pull_value: None,
                keyboard_dismiss: nsh_core::KeyboardDismissMode::default(),
                mirrored: false,
            };
            let style = |id, clips, scale: f32| {
                let mut transform = Transform::IDENTITY;
                let _ = transform.push(TransformKind::Scale, scale);
                MountItem::ViewStyle {
                    id,
                    style: Box::new(ViewStyle {
                        overflow_hidden: clips,
                        transform,
                        ..ViewStyle::default()
                    }),
                }
            };
            // List 2 clips at 390 x 100. Row 10 n holds scroll view 10 n + 1,
            // with one more view between in row 20, and bar 10 n + 2.
            let rows: [NodeId; 4] = [10, 20, 30, 40];
            let mut items = Vec::new();
            let mount = |items: &mut Vec<MountItem>, id, kind, parent| {
                items.push(MountItem::Create { id, kind });
                items.push(MountItem::Insert {
                    parent,
                    child: id,
                    before: None,
                });
            };
            mount(&mut items, 2, ViewKind::View, ROOT_ID);
            items.push(frame(2, 0.0, 0.0, 390.0, 100.0));
            items.push(style(2, true, 1.0));
            for row in rows {
                mount(&mut items, row, ViewKind::View, 2);
                items.push(frame(row, 0.0, 0.0, 390.0, 40.0));
                let inside = if row == 20 { row + 3 } else { row };
                if inside != row {
                    mount(&mut items, inside, ViewKind::View, row);
                    items.push(frame(inside, 5.0, 5.0, 390.0, 40.0));
                }
                mount(&mut items, row + 1, ViewKind::Scroll, inside);
                items.push(frame(row + 1, 0.0, 0.0, 390.0, 40.0));
                mount(&mut items, row + 2, ViewKind::View, row + 1);
                items.push(frame(row + 2, 0.0, 0.0, 390.0, 40.0));
                let mut bar = StickyCell::default();
                (bar.cell, bar.pinned) = (row + 2, true);
                items.push(MountItem::StickyCells {
                    id: row + 1,
                    cells: vec![bar],
                });
                items.push(config(row + 1, row != 40));
            }
            batch(items);
            let check = |what: &str| {
                rows.map(|row| {
                    let scroll = view(row + 1);
                    let size = scroll.state().frame.size;
                    let across = scroll.state().scroll.as_ref().unwrap().horizontal;
                    let mut sight = scroll.resting_visible_bounds();
                    if across {
                        (sight.origin.x, sight.size.width) = (Points(0.0), size.width);
                    } else {
                        (sight.origin.y, sight.size.height) = (Points(0.0), size.height);
                    }
                    let want = shared::visible_bar_shift(size, sight, across);
                    let at = view(row + 2).state().shift;
                    assert!(
                        (at.0 - want.x.0).abs() <= 0.01 && (at.1 - want.y.0).abs() <= 0.01,
                        "{what}: row {row} at {at:?}, not {want:?}"
                    );
                    at
                })
            };
            let moved = |x: f32, y: f32| {
                let row = |(i, row)| frame(row, x, y + 30.0 * i as f32, 390.0, 40.0);
                (0..).zip(rows).map(row).collect::<Vec<_>>()
            };
            let by_rows = |moved: &[NodeId]| {
                let mounter = surface.mounter.borrow();
                BarsInSight::new(&mounter.views)
                    .off_in_rows(moved, |_, _| {})
                    .is_some()
            };
            assert!(by_rows(&rows) && by_rows(&[11]), "rows of one list");
            assert!(!by_rows(&[10, 23]) && !by_rows(&[2]), "not such rows");
            batch(moved(0.0, 0.0));
            assert_eq!(check("down")[2], (0.0, 0.0));
            batch(moved(0.0, 8.0));
            assert_eq!(
                check("cut at the bottom").map(|at| at.1),
                [0.0, 0.0, -8.0, 0.0]
            );
            batch(moved(50.0, 0.0));
            assert_eq!(check("to the right")[3], (-50.0, 0.0));
            batch(rows.map(|row| style(row, false, 2.0)).to_vec());
            check("scaled");
            batch(moved(20.0, 20.0));
            check("scaled and moved");
            // Not rows of one list any more: the list moves with them.
            let mut items = moved(10.0, 25.0);
            items.push(frame(2, 0.0, 0.0, 300.0, 90.0));
            batch(items);
            check("with the list");
            // Two of them alone, one of them twice.
            batch(vec![
                frame(10, 0.0, 70.0, 390.0, 40.0),
                frame(20, 0.0, 60.0, 390.0, 40.0),
                frame(10, 0.0, 65.0, 390.0, 40.0),
            ]);
            check("two of them");
            // Row 10 clips and moves its scroll view, which moves alone.
            batch(vec![
                style(10, true, 1.0),
                frame(11, 30.0, 10.0, 390.0, 40.0),
            ]);
            check("in a row that clips");
            // The list itself moves: all under it are looked for.
            batch(vec![frame(2, 10.0, 5.0, 350.0, 80.0)]);
            check("the list alone");
            // Turned, where only the whole way up counts.
            let mut transform = Transform::IDENTITY;
            let _ = transform.push(TransformKind::Rotate, 90.0);
            let turned = ViewStyle {
                overflow_hidden: true,
                transform,
                ..ViewStyle::default()
            };
            let mut items = moved(0.0, 3.0);
            items.insert(
                0,
                MountItem::ViewStyle {
                    id: 2,
                    style: Box::new(turned),
                },
            );
            batch(items);
            check("turned");
            batch(moved(4.0, 1.0));
            check("moved while turned");
            // A move that rounding alone would call one leaves the bar alone.
            let shift = || view(11).state().scroll.as_ref().unwrap().bar_shift;
            view(11).state_mut().scroll.as_mut().unwrap().bar_shift.y.0 += 0.005;
            let nudged = shift();
            pin_bars_under(&surface, &[10]);
            assert_eq!(shift(), nudged);
        });
    }
}
