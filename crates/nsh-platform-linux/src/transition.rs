//! Animated changes of views: `LayoutAnimation` (frames, insertions,
//! removals), style `transition`s and keyframe `animation`s (`spin`,
//! `ping`, `pulse`, `bounce`), run on the frame clock. How they animate
//! is [`nsh_core::transition`]'s; this module decides which views
//! animate and runs their frames.
//!
//! A view that animates gets a [`Live`] in [`ViewState::live`] and a frame
//! callback on its surface ([`Surface::add_frame_callback`]) that runs
//! until nothing is left to animate, and tells when what animates next
//! ends ([`Live::deadline`]), so a view animating out is removed on time
//! while the window draws no frames; other views carry nothing and cost
//! nothing.
//!
//! Frames and styles are animated by writing the in-between values into
//! the view's state (`frame`, `style`) on every tick while [`Live`] keeps
//! the targets: everything that draws reads the current value without
//! knowing about transitions, and a change that arrives mid-animation
//! (the mounter replaces the state with the new target and hands the
//! replaced value over as `old`) starts from where the view is, as
//! UIKit's `beginFromCurrentState`. Native animation values
//! ([`ViewState::anim`]) still override the style.
//!
//! Appearing / disappearing views and keyframes do not touch the style:
//! they multiply the opacity ([`Live::opacity`]) and add a transform after
//! the style's ([`Live::extra`], [`apply_extra`]), which [`ViewState`]
//! applies.
//!
//! [`ViewState`]: crate::view::ViewState
//! [`ViewState::live`]: crate::view::ViewState::live
//! [`ViewState::anim`]: crate::view::ViewState::anim

use std::{
    cell::{Cell, RefCell},
    ops::ControlFlow,
    rc::Rc,
};

use gtk4::{graphene, gsk, prelude::*};
pub(crate) use nsh_core::transition::Live;
use nsh_core::{
    AttributedText, Bounds, LayoutAnimation, Points, SharedResize, Size, ViewKind, ViewStyle,
    transition::{self, CarriedFrame, Extra},
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    surface::{Next, Surface},
    view::{NshView, ViewState},
};

/// `m` followed by `extra` (in the view's local space).
pub(crate) fn apply_extra(extra: Extra, mut m: gsk::Transform, height: f32) -> gsk::Transform {
    if extra.shift_y.0 != 0.0 {
        m = m.translate(&graphene::Point::new(0.0, extra.shift_y.0 * height));
    }
    if extra.rotate.0 != 0.0 {
        m = m.rotate(extra.rotate.to_degrees());
    }
    if extra.scale != 1.0 {
        m = m.scale(extra.scale, extra.scale);
    }
    m
}

fn reduce_motion(surface: &Surface) -> bool {
    surface.environment.get().reduce_motion
}

/// Views whose frames, appearing and disappearing belong to navigation
/// (stacks, screens, modals, header items) or that are not drawn in their
/// parent.
fn navigated(view: &NshView) -> bool {
    matches!(
        view.kind(),
        ViewKind::Stack
            | ViewKind::Screen
            | ViewKind::Modal
            | ViewKind::HeaderItem
            | ViewKind::InputAccessory
    ) || view
        .parent_view()
        .is_some_and(|p| p.kind() == ViewKind::Stack)
}

/// The view a frame callback steps.
enum Stepped {
    /// Its removal animates, and it may be all that holds the view.
    Leaving(NshView),
    /// A deleted view's callback does not keep it.
    Shown(gtk4::glib::WeakRef<NshView>),
}

/// Runs `f` on the view's [`Live`] (made if needed) and makes sure it
/// ticks while something animates. Whether that took a new frame callback:
/// one keeps the view while its removal animates.
fn animate(surface: &Rc<Surface>, view: &NshView, f: impl FnOnce(&mut Live)) -> bool {
    let leaving = {
        let mut s = view.state_mut();
        let live = s.live.get_or_insert_with(Box::default);
        f(live);
        if live.ticking() {
            // The tick drops it once idle.
            return false;
        }
        if live.idle() {
            s.live = None;
            return false;
        }
        live.set_ticking(true);
        live.dying()
    };
    let mut stepped = if leaving {
        Stepped::Leaving(view.clone())
    } else {
        Stepped::Shown(view.downgrade())
    };
    surface.add_frame_callback(move |surface, now| {
        let upgraded;
        let view = match &stepped {
            Stepped::Leaving(view) => view,
            Stepped::Shown(view) => match view.upgrade() {
                Some(view) => {
                    upgraded = view;
                    &upgraded
                }
                None => return Next::Done,
            },
        };
        let (next, landed) = tick(surface, view, now * 1000.0, surface.display_frame());
        if landed {
            // An image decoded for a frame on the way to its
            // target checks the size it settled at, once.
            crate::image::resized(surface, view);
        }
        // Back in the tree, or leaving with a view around it: what is left
        // may repeat for good.
        if let Stepped::Leaving(view) = &stepped
            && !matches!(next, Next::Done)
            && !dying(view)
        {
            stepped = Stepped::Shown(view.downgrade());
        }
        next
    });
    true
}

/// `view` is back (or moved) before its removal finished animating.
///
/// Out of line, as [`moving_meanwhile`]: most insertions run neither.
#[inline(never)]
fn back(surface: &Rc<Surface>, view: &NshView) {
    let animated_out = dying(view);
    view.set_can_target(true);
    animate(surface, view, Live::revive);
    if animated_out {
        surface.removals.take_out_later(surface.removals.stop(view));
    }
    view.moved();
}

/// `view` was inserted into its parent.
pub(crate) fn inserted(surface: &Rc<Surface>, view: &NshView, animation: Option<&LayoutAnimation>) {
    if view.state().live.as_ref().is_some_and(|l| l.dying()) {
        back(surface, view);
    }
    let Some(t) = animation.and_then(|a| a.create) else {
        return;
    };
    // Views moved to another place were laid out before; new ones were not.
    if view.state().frame != Bounds::default() || reduce_motion(surface) || navigated(view) {
        return;
    }
    animate(surface, view, |live| live.appear(t));
    view.moved();
}

/// `view` is removed from its parent or deleted: true if it animates out
/// (and detaches itself when done), false to detach it now.
///
/// Removed views are animated, as UIKit's backend does: a view leaving the
/// tree is removed in the commit that configured the animation, while its
/// deletion follows whenever JS releases it.
pub(crate) fn removing(
    surface: &Rc<Surface>,
    view: &NshView,
    animation: Option<&LayoutAnimation>,
) -> bool {
    let delete = animation.and_then(|a| a.delete);
    if delete.is_none() && !surface.removals.any() {
        return false;
    }
    if dying(view) && view.parent().is_some() {
        // Deleted while its removal animates, by the same batch or a later
        // one, which configures no animation: the removal runs to its end.
        return true;
    }
    let Some(t) = delete else {
        return false;
    };
    if view.parent().is_none() || reduce_motion(surface) || navigated(view) {
        return false;
    }
    view.set_can_target(false);
    let kept = animate(surface, view, |live| live.disappear(t));
    surface.removals.started(view, kept);
    true
}

/// `view` is deleted and does not animate out: its animations end with it.
/// A keyframe `animation` repeats for good, and its frame callback would
/// keep the display frames going for the deleted view.
pub(crate) fn deleted(surface: &Rc<Surface>, view: &NshView) {
    // Read first: a change would have a popup that measured it look again.
    if view.state().live.is_none() {
        return;
    }
    let Some(live) = view.state_mut().live.take() else {
        return;
    };
    if live.dying() && live.ticking() {
        surface.removals.take_out_later(surface.removals.stop(view));
    }
}

/// The frame a running layout animation of `view` is heading to, if any.
pub(crate) fn frame_target(view: &NshView) -> Option<Bounds<Points>> {
    view.state().live.as_ref()?.frame_target()
}

/// `view`'s frame changed from `old` (the new one is in its state).
pub(crate) fn frame_changed(
    surface: &Rc<Surface>,
    view: &NshView,
    old: Bounds<Points>,
    animation: Option<&LayoutAnimation>,
) {
    // A view's first frame (from the zero rect) does not animate.
    let update = animation
        .and_then(|a| a.update)
        .filter(|_| old != Bounds::default() && !reduce_motion(surface) && !navigated(view));
    let Some(t) = update else {
        // The new frame applies at once, stopping a running animation.
        if let Some(live) = view.state_mut().live.as_deref_mut() {
            live.stop_frame();
        }
        return;
    };
    // The old frame shows until the first tick.
    let to = std::mem::replace(&mut view.state_mut().frame, old);
    animate(surface, view, |live| live.move_frame(old, to, t));
}

/// `view` goes on with the move `carried` of the view whose place it takes at
/// `start` (`MountItem::FrameFrom`), which its frame already shows.
pub(crate) fn resume_frame(
    surface: &Rc<Surface>,
    view: &NshView,
    carried: CarriedFrame,
    start: Bounds<Points>,
) {
    if !reduce_motion(surface) && !navigated(view) {
        animate(surface, view, |live| live.resume_frame(carried, start));
    }
}

/// The frame move [`frame_changed`] just started is a shared element's
/// (`MountItem::FrameContent`): while it runs, the view's children are
/// clipped to its moving frame (`ViewState::clips`), and with
/// [`SharedResize::Scale`] drawn scaled to it
/// ([`Live::content_scale`]). Nothing when the frame did not animate.
pub(crate) fn follow_content(view: &NshView, resize: SharedResize, size: Size<Points>) {
    if let Some(live) = view.state_mut().live.as_deref_mut() {
        live.follow_content(resize, size);
    }
    view.changed();
}

/// `view`'s style changed from `old` (the new one is in its state), and it
/// draws over the same area if `inside` ([`NshView::restyles_inside`]).
pub(crate) fn style_changed(surface: &Rc<Surface>, view: &NshView, old: &ViewStyle, inside: bool) {
    let reduce = reduce_motion(surface);
    let restyle = {
        let mut state = if inside {
            view.state_mut_inside()
        } else {
            view.state_mut()
        };
        transition::restyle(old, &mut state.style, reduce)
    };
    let Some(restyle) = restyle else {
        if view.state().live.is_some()
            && let Some(live) = view.state_mut().live.as_deref_mut()
        {
            live.stop_style();
        }
        return;
    };
    animate(surface, view, |live| live.restyle(restyle));
}

/// `view`'s text changed from `old` (the new one is in its state): its
/// color transitions as its style's `transition` says, drawn over the new
/// runs ([`Live::text_color`]) rather than typeset on every frame.
pub(crate) fn text_changed(
    surface: &Rc<Surface>,
    view: &NshView,
    old: &AttributedText,
    text: &AttributedText,
) {
    let recolor = transition::recolor(old, text, &view.state().style, reduce_motion(surface));
    if recolor.starts() {
        animate(surface, view, |live| live.recolor(recolor));
    } else if let Some(live) = view.state_mut().live.as_deref_mut() {
        live.recolor(recolor);
    }
}

/// Whether `view` animates out after its removal, or an ancestor does and
/// takes it along.
pub(crate) fn animating_out(view: &NshView) -> bool {
    dying(view) || ancestor_dying(view)
}

/// Whether deleted `view` stays in the tree until an animation ends: that of
/// its own removal, or of a view around it, which it leaves with. A modal or
/// a header item shows elsewhere.
///
/// `mounted`: whether the app still has a view. The one `view` is in may be
/// put back, without `view` ([`Removals::left`]).
pub(crate) fn leaves_later(
    surface: &Surface,
    view: &NshView,
    mounted: impl Fn(&NshView) -> bool,
) -> bool {
    if !surface.removals.any() {
        return false;
    }
    if dying(view) {
        return view.parent_view().is_some();
    }
    if matches!(view.kind(), ViewKind::Modal | ViewKind::HeaderItem) {
        return false;
    }
    let Some(root) = surface.removals.around(view) else {
        return false;
    };
    if view.parent_view().is_some_and(|p| mounted(&p)) {
        surface.removals.leave(&root, view);
    }
    true
}

/// Whether `view`'s own removal animates.
fn dying(view: &NshView) -> bool {
    animates_out(&view.state())
}

/// [`dying`], of the view with `state`.
#[inline]
fn animates_out(state: &ViewState) -> bool {
    (state.live.as_ref()).is_some_and(|l| l.dying() && l.ticking())
}

/// The removals that animate, and what is in the tree only until one ends.
#[derive(Default)]
pub(crate) struct Removals {
    /// How many views' removals animate, and one more while a batch has
    /// [`Self::gone`].
    running: Cell<usize>,
    /// Of those views, the ones that something else animated already: that
    /// frame callback does not keep its view.
    held: RefCell<FxHashSet<NshView>>,
    /// What the app took out of a view that animates out, or deleted in it,
    /// and that still shows there, by that view ([`key`]). The app may put
    /// the view back, or one around it: these are not in it then.
    ///
    /// With them, a number that each has in [`ViewState::leaves_with`]. A view
    /// with another one there counts no more: the app put it in the tree
    /// again.
    ///
    /// [`ViewState::leaves_with`]: crate::view::ViewState::leaves_with
    left: RefCell<Left>,
    /// The last of these numbers.
    last: Cell<u32>,
    /// Of these, the ones the batch being applied brings back or moves with
    /// the view around them. They are taken out at its end: the batch often
    /// puts them back too. Each has [`GONE`].
    gone: RefCell<Vec<NshView>>,
    /// Whether [`Self::running`] counts [`Self::gone`].
    batch: Cell<bool>,
    /// The number of a view that does not animate out, nor does one around it:
    /// what is deleted in it need not look further up. The views around it
    /// have it too, or one of those above. It is another one, with [`CLEAR`],
    /// as soon as that may have changed for any of them.
    clear: Cell<u32>,
    /// [`MOVES`] when that was last looked at.
    moves: Cell<u32>,
    /// How many views were looked at for one that animates out.
    #[cfg(test)]
    pub(crate) looked: Cell<usize>,
}

/// [`Removals::left`]. The one used last is not in the map: most views leave
/// with the same one as the view before.
#[derive(Default)]
struct Left {
    last: Option<(usize, (u32, Vec<NshView>))>,
    others: FxHashMap<usize, (u32, Vec<NshView>)>,
}

impl Left {
    fn is_empty(&self) -> bool {
        self.last.is_none() && self.others.is_empty()
    }

    fn number(&self, key: usize) -> Option<u32> {
        match &self.last {
            Some((k, (number, _))) if *k == key => Some(*number),
            _ => self.others.get(&key).map(|(number, _)| *number),
        }
    }

    #[inline]
    fn remove(&mut self, key: usize) -> Option<(u32, Vec<NshView>)> {
        if self.last.as_ref().is_some_and(|(k, _)| *k == key) {
            return self.last.take().map(|(_, list)| list);
        }
        if self.others.is_empty() {
            return None;
        }
        self.others.remove(&key)
    }

    #[inline]
    fn list(&mut self, key: usize, number: impl FnOnce() -> u32) -> &mut (u32, Vec<NshView>) {
        if self.last.as_ref().is_none_or(|(k, _)| *k != key) {
            self.switch(key, number);
        }
        &mut self.last.as_mut().expect("just set").1
    }

    #[inline(never)]
    fn switch(&mut self, key: usize, number: impl FnOnce() -> u32) {
        let list = self.others.remove(&key);
        let list = list.unwrap_or_else(|| (number(), Vec::new()));
        if let Some((k, list)) = self.last.replace((key, list)) {
            self.others.insert(k, list);
        }
    }
}

/// The number of the views in [`Removals::gone`].
const GONE: u32 = 1;

thread_local! {
    /// How many views that have a number went to another parent, by a batch
    /// or by navigation, which moves views between batches. A view does not
    /// know its surface, so it is one count for all.
    static MOVES: Cell<u32> = const { Cell::new(0) };
}

/// A view that has a number is in another parent now ([`Removals::clear`]).
#[inline(never)]
pub(crate) fn moved_elsewhere() {
    MOVES.set(MOVES.get().wrapping_add(1));
}

/// In each number of [`Removals::clear`], and in no other.
const CLEAR: u32 = 1 << 31;

impl Removals {
    /// Whether the removal of a view animates.
    #[inline]
    pub(crate) fn any(&self) -> bool {
        self.running.get() != 0
    }

    /// The surface's views and frame callbacks are gone.
    pub(crate) fn clear(&self) {
        self.running.set(0);
        self.held.take();
        self.left.take();
        self.gone.take();
        self.batch.set(false);
    }

    /// `kept`: whether its frame callback keeps `view` until it ends.
    fn started(&self, view: &NshView, kept: bool) {
        self.running.set(self.running.get() + 1);
        self.look_again();
        if !kept {
            self.held.borrow_mut().insert(view.clone());
        }
    }

    /// A view may be in one that animates out from now on.
    fn look_again(&self) {
        self.clear.set(self.clear.get().wrapping_add(1) | CLEAR);
    }

    /// `view` is about to go elsewhere, with what is in it.
    fn look_again_in(&self, view: &NshView) {
        let number = view.state().leaves_with.get();
        if number == self.clear.get() {
            self.look_again();
        }
    }

    /// The app has `view` where it is, or takes it out.
    fn stays(&self, view: &NshView) {
        let number = &view.state().leaves_with;
        if leaves(number.get()) {
            // What is in it may be clear: it has no number to tell so.
            self.look_again();
            number.set(0);
        }
    }

    /// [`dying_ancestor`], which it remembers when there is none.
    #[inline]
    fn around(&self, view: &NshView) -> Option<NshView> {
        let found = self.look_up(view);
        #[cfg(test)]
        assert!(
            found == walked_to_dying(view),
            "it remembers what is no more"
        );
        found
    }

    /// [`Self::around`] of a view in one with another number.
    #[inline(never)]
    fn look_up(&self, view: &NshView) -> Option<NshView> {
        if self.moves.replace(MOVES.get()) != MOVES.get() {
            self.look_again();
        }
        let clear = self.clear.get();
        let found = view.find_around(|s| {
            let number = s.leaves_with.get();
            if number == clear {
                return ControlFlow::Break(false);
            }
            #[cfg(test)]
            self.looked.set(self.looked.get() + 1);
            if animates_out(s) {
                return ControlFlow::Break(true);
            }
            if !leaves(number) {
                s.leaves_with.set(clear);
            }
            ControlFlow::Continue(())
        });
        if found.is_some() {
            // Those on the way are not clear.
            view.find_around(|s| {
                if s.leaves_with.get() == clear {
                    s.leaves_with.set(0);
                }
                if animates_out(s) {
                    ControlFlow::Break(true)
                } else {
                    ControlFlow::Continue(())
                }
            });
        }
        found
    }

    /// `view` stays in `root`, which animates out, until that ends.
    fn leave(&self, root: &NshView, view: &NshView) {
        let mut left = self.left.borrow_mut();
        let (number, views) = left.list(key(root), || {
            let number = (self.last.get() + 1) & !CLEAR;
            self.last.set(number.max(GONE + 1));
            self.last.get()
        });
        view.state().leaves_with.set(*number);
        views.push(view.clone());
    }

    /// The removal of `view` animates no more: what stayed in it.
    fn stop(&self, view: &NshView) -> Vec<NshView> {
        self.running.set(self.running.get().saturating_sub(1));
        if !self.held.borrow().is_empty() {
            self.held.borrow_mut().remove(view);
        }
        let Some((number, mut views)) = self.left.borrow_mut().remove(key(view)) else {
            return Vec::new();
        };
        views.retain(|v| v.state().leaves_with.get() == number);
        views
    }

    /// `view` leaves with `root` instead of by its own animation, and so does
    /// what stayed in it.
    fn hand_over(&self, view: &NshView, root: &NshView) {
        for inner in self.stop(view) {
            self.leave(root, &inner);
        }
        self.leave(root, view);
    }

    /// `views` are taken out at the end of the batch.
    fn take_out_later(&self, mut views: Vec<NshView>) {
        if views.is_empty() {
            return;
        }
        for view in &views {
            view.state().leaves_with.set(GONE);
        }
        self.gone.borrow_mut().append(&mut views);
        if !self.batch.replace(true) {
            self.running.set(self.running.get() + 1);
        }
    }
}

/// Whether a view with `number` is, or was, to leave with another.
fn leaves(number: u32) -> bool {
    number != 0 && number & CLEAR == 0
}

/// What tells `view` from the others while it lives.
fn key(view: &NshView) -> usize {
    view.as_ptr() as usize
}

/// The removal of `view` ended: what the app took out of it since goes too,
/// as the app may still have it.
fn ended(surface: &Rc<Surface>, view: &NshView) {
    let views = surface.removals.stop(view);
    if !views.is_empty() {
        take_out(surface, views, |view| {
            // Borrowed only while a batch is applied, which never ticks.
            (surface.mounter.try_borrow()).map_or(true, |m| m.views.get(&view.id()) == Some(view))
        });
    }
}

/// `view` is about to go into `parent`, or out of the tree at once. Out of a
/// view that animates out, it goes without what stayed in it there.
#[inline]
pub(crate) fn moving(surface: &Surface, view: &NshView, parent: Option<&NshView>) {
    if surface.removals.any() {
        moving_meanwhile(&surface.removals, view, parent);
    }
}

/// `view` is put again in the view it is in.
#[inline]
pub(crate) fn staying(surface: &Surface, view: &NshView) {
    if surface.removals.any() {
        surface.removals.stays(view);
    }
}

/// [`moving`] while a removal animates. Most views are in none that does.
#[inline(never)]
fn moving_meanwhile(removals: &Removals, view: &NshView, parent: Option<&NshView>) {
    if view.state().leaves_with.get() != 0 {
        if parent.is_some() {
            removals.look_again_in(view);
        }
        removals.stays(view);
    }
    if removals.left.borrow().is_empty() || parent.is_some_and(|p| view.is_in(p)) {
        return;
    }
    if let Some(root) = removals.around(view) {
        move_out(removals, view, parent, root);
    }
}

/// `view` moves out of `root`, which animates out, unless `parent` is in it.
#[inline(never)]
fn move_out(removals: &Removals, view: &NshView, parent: Option<&NshView>, root: NshView) {
    // Every view it moves out of: one that began to animate in this batch may
    // still be in another that does.
    let mut numbers = Vec::new();
    let mut next = Some(root);
    while let Some(root) = next.filter(|root| !parent.is_some_and(|p| within(p, root))) {
        numbers.extend(removals.left.borrow().number(key(&root)));
        next = dying_ancestor(&root);
    }
    if !numbers.is_empty() {
        let mut gone = Vec::new();
        leaving_with(&numbers, view, &mut gone);
        removals.take_out_later(gone);
    }
}

/// Adds to `views` those in `view` that have one of `numbers`. It looks at
/// what is in `view`, not at all that leaves: many views may move one after
/// another.
fn leaving_with(numbers: &[u32], view: &NshView, views: &mut Vec<NshView>) {
    for child in view.child_views() {
        if numbers.contains(&child.state().leaves_with.get()) {
            views.push(child.clone());
        }
        leaving_with(numbers, &child, views);
    }
}

/// The batch is applied: what is not in the views it brought back or moved
/// is taken out of them. `mounted`: whether the app still has a view.
#[inline]
pub(crate) fn end_batch(surface: &Rc<Surface>, mounted: impl Fn(&NshView) -> bool) {
    if surface.removals.batch.replace(false) {
        let removals = &surface.removals;
        removals
            .running
            .set(removals.running.get().saturating_sub(1));
        let mut views = removals.gone.take();
        views.retain(|v| v.state().leaves_with.get() == GONE);
        take_out(surface, views, mounted);
    }
}

/// Takes `views` out of the views they stayed in. Those in a view the app
/// deleted too go with that one.
fn take_out(surface: &Rc<Surface>, views: Vec<NshView>, mounted: impl Fn(&NshView) -> bool) {
    // What is in them may be clear: they have no number left to tell so.
    surface.removals.look_again();
    for view in views {
        view.state().leaves_with.set(0);
        if view.parent_view().is_some_and(|p| mounted(&p)) {
            crate::mount::detach(surface, &view);
        }
    }
}

/// Whether a view around `view` animates out: it leaves with that one then.
#[inline(never)]
fn leaves_with_outer(surface: &Surface, view: &NshView) -> bool {
    let Some(outer) = dying_ancestor(view) else {
        return false;
    };
    surface.removals.hand_over(view, &outer);
    true
}

/// Whether `view` is `outer` or in it.
fn within(view: &NshView, outer: &NshView) -> bool {
    let mut next = Some(view.clone());
    while let Some(v) = next {
        if v == *outer {
            return true;
        }
        next = v.parent_view();
    }
    false
}

/// True if an ancestor of `view` is animating out (and takes `view` with
/// it).
fn ancestor_dying(view: &NshView) -> bool {
    dying_ancestor(view).is_some()
}

/// The nearest view around `view` whose removal animates.
fn dying_ancestor(view: &NshView) -> Option<NshView> {
    let found = view.find_around(|s| {
        if animates_out(s) {
            ControlFlow::Break(true)
        } else {
            ControlFlow::Continue(())
        }
    });
    #[cfg(test)]
    assert!(found == walked_to_dying(view), "the way up is another");
    found
}

/// What [`dying_ancestor`] must find, each step with a reference of its own:
/// what the look-ups are compared with takes no part of their way.
#[cfg(test)]
fn walked_to_dying(view: &NshView) -> Option<NshView> {
    let mut parent = view.parent_view();
    while let Some(p) = parent {
        if dying(&p) {
            return Some(p);
        }
        parent = p.parent_view();
    }
    None
}

/// One frame (`now` in ms, the frame clock's) of `view`'s animations: what
/// it has left, its next end in seconds, and whether a layout animation of
/// its frame landed on this frame. `drawn`: the frame clock's frame
/// ([`Live::step_frame`]); a deadline's keeps the real time.
fn tick(surface: &Rc<Surface>, view: &NshView, now: f64, drawn: bool) -> (Next, bool) {
    // A view deleted inside a deleted subtree leaves with its ancestor
    // instead of fading on its own (deletions arrive in any order, so this
    // is decided once the batch is applied).
    let starting_out = view.state().live.as_ref().is_some_and(|l| l.leaving());
    let inherited = starting_out && leaves_with_outer(surface, view);
    let was_draw_extra = view.uses_draw_extra();

    let (step, deadline, frame_moved, style_placed, old_extra, new_extra, landed) = {
        let mut guard = view.state_mut();
        let s = &mut *guard;
        let Some(mut live) = s.live.take() else {
            return (Next::Done, false);
        };
        let old_frame = s.frame;
        let moving = live.frame_target().is_some();
        let old_extra = live.extra();
        let old_transform = s.style.transform;
        let old_origin = s.style.transform_origin;
        if inherited {
            live.leave_with_ancestor();
            if live.idle() && old_extra.is_none() {
                drop(guard);
                view.changed();
                return (Next::Done, false);
            }
        }
        // Finishing clears `ticking`: returning `Done` removes the
        // callback.
        let step = if drawn {
            live.step_frame(now, &mut s.frame, &mut s.style)
        } else {
            live.step(now, &mut s.frame, &mut s.style)
        };
        let landed = moving && live.frame_target().is_none();
        let deadline = live.deadline(now);
        let new_extra = live.extra();
        if !live.idle() {
            s.live = Some(live);
        }
        let frame_moved = s.frame != old_frame;
        let style_placed =
            s.style.transform != old_transform || s.style.transform_origin != old_origin;
        (
            step,
            deadline,
            frame_moved,
            style_placed,
            old_extra,
            new_extra,
            landed,
        )
    };

    if step.removed {
        ended(surface, view);
        // A removed view may be inserted again later.
        view.set_can_target(true);
        let measured = view.is_measured();
        if let Some(parent) = view.parent() {
            view.unparent();
            parent.queue_allocate();
            parent.queue_draw();
        }
        if measured {
            // It and the views in it may wait for the next popup, which would
            // keep them alive: this frame changed it.
            crate::popup::settle();
        }
        return (Next::Done, false);
    }
    let is_draw_extra = view.uses_draw_extra();
    if was_draw_extra != is_draw_extra {
        view.sync_overflow();
    }
    if step.resized {
        view.queue_allocate();
        crate::shader::resized(view);
    }
    // Only request a parent layout pass (`moved`) when the frame or the
    // allocation-time transform changed. Pure opacity/color ticks and
    // draw-time keyframe transforms (`uses_draw_extra`) only redraw `view`.
    let old_alloc_extra = if was_draw_extra { None } else { old_extra };
    let new_alloc_extra = if is_draw_extra { None } else { new_extra };
    if frame_moved || style_placed || old_alloc_extra != new_alloc_extra {
        view.moved();
    } else {
        view.changed();
    }
    let next = match deadline {
        _ if step.finished => Next::Done,
        Some(ms) => Next::At(ms / 1000.0),
        // Only keyframes repeating forever: they only draw.
        None => Next::Frame,
    };
    (next, landed)
}

#[cfg(test)]
pub(crate) fn step_for_test(surface: &Rc<Surface>, view: &NshView, now: f64) -> bool {
    tick(surface, view, now, false).1
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        MountItem, NodeId,
        geometry::{bounds, point, size},
    };

    use super::*;
    use crate::gtk_test::{apply, surface, view};

    /// Applies a batch: its layout animation is over with it.
    fn batch(surface: &Rc<Surface>, items: &[MountItem]) {
        apply(surface, items);
        surface.mounter.borrow_mut().end_batch(surface);
    }

    fn step(surface: &Rc<Surface>, view: &NshView, now: f64) {
        step_for_test(surface, view, now);
    }

    /// A panel (10) with a card (11) holding a dot (12), under the root.
    fn panel_to_remove(surface: &Rc<Surface>) -> [NshView; 3] {
        let mut items = Vec::new();
        for (id, parent) in [(10, nsh_core::ROOT_ID), (11, 10), (12, 11)] {
            items.extend([
                MountItem::Create {
                    id,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent,
                    child: id,
                    before: None,
                },
                MountItem::Frame {
                    id,
                    frame: bounds(
                        point(Points(0.0), Points(0.0)),
                        size(Points(20.0), Points(20.0)),
                    ),
                },
            ]);
        }
        batch(surface, &items);
        [10, 11, 12].map(|id| view(surface, id))
    }

    fn fade_out(surface: &Rc<Surface>, id: NodeId) {
        let delete = Some(nsh_core::LayoutTransition::new(
            nsh_core::LayoutCurve::Linear,
            100.0,
        ));
        let fade = LayoutAnimation {
            delete,
            ..Default::default()
        };
        batch(
            surface,
            &[MountItem::LayoutAnimation(fade), MountItem::Remove { id }],
        );
    }

    fn delete(surface: &Rc<Surface>, ids: &[NodeId]) {
        let items: Vec<_> = ids.iter().map(|&id| MountItem::Delete { id }).collect();
        batch(surface, &items);
    }

    fn opacity(view: &NshView) -> f32 {
        view.state().live.as_ref().map_or(1.0, |l| l.opacity())
    }

    fn has_parent(view: &NshView) -> bool {
        view.parent_view().is_some()
    }

    /// JS lets go of a removed subtree when it is collected, in a batch after
    /// the one that configured the removal's animation: what is in the subtree
    /// stays in it until the animation ends, in whatever order the views are
    /// deleted, and then goes with it.
    #[test]
    fn a_subtree_deleted_while_its_removal_animates_fades_to_the_end() {
        crate::gtk_test::run(|| {
            let orders: [&[&[NodeId]]; 5] = [
                &[&[10, 11, 12]],
                &[&[12, 11, 10]],
                &[&[11, 10, 12]],
                &[&[10], &[11], &[12]],
                &[&[12], &[11], &[10]],
            ];
            for order in orders {
                let surface = surface();
                let [panel, card, dot] = panel_to_remove(&surface);
                fade_out(&surface, 10);
                step(&surface, &panel, 0.0);
                step(&surface, &panel, 40.0);
                let faded = opacity(&panel);
                assert!(faded > 0.3 && faded < 1.0, "{order:?}: {faded}");
                for ids in order {
                    delete(&surface, ids);
                    assert!(has_parent(&panel), "{order:?}: the panel left early");
                    assert!(has_parent(&card), "{order:?}: the card left the panel");
                    assert!(has_parent(&dot), "{order:?}: the dot left the card");
                    assert_eq!(opacity(&panel), faded, "{order:?}");
                }
                step(&surface, &panel, 80.0);
                assert!(opacity(&panel) < faded, "{order:?}: the fade stopped");
                step(&surface, &panel, 200.0);
                assert!(!has_parent(&panel), "{order:?}: the panel never left");
                assert!(!surface.removals.any(), "{order:?}");
            }
        });
    }

    /// Motion reduced meanwhile does not cut the removal short; a view put
    /// back before it ends is deleted at once.
    #[test]
    fn a_late_deletion_follows_what_became_of_the_removal() {
        crate::gtk_test::run(|| {
            let surface = surface();
            let [panel, ..] = panel_to_remove(&surface);
            fade_out(&surface, 10);
            step(&surface, &panel, 0.0);
            let mut reduced = surface.environment.get();
            reduced.reduce_motion = true;
            surface.environment.set(reduced);
            delete(&surface, &[10, 11, 12]);
            assert!(has_parent(&panel));
            step(&surface, &panel, 200.0);
            assert!(!has_parent(&panel));

            let surface = self::surface();
            let [panel, ..] = panel_to_remove(&surface);
            fade_out(&surface, 10);
            step(&surface, &panel, 0.0);
            batch(
                &surface,
                &[MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: 10,
                    before: None,
                }],
            );
            delete(&surface, &[10, 11, 12]);
            assert!(!has_parent(&panel));
        });
    }

    /// A deleted card fades in a panel that leaves at once: it is not there
    /// when the panel comes back.
    #[test]
    fn a_dying_view_does_not_come_back_with_the_view_around_it() {
        crate::gtk_test::run(|| {
            let surface = surface();
            let [panel, card, _] = panel_to_remove(&surface);
            fade_out(&surface, 11);
            step(&surface, &card, 0.0);
            delete(&surface, &[11, 12]);
            assert!(has_parent(&card));
            batch(&surface, &[MountItem::Remove { id: 10 }]);
            assert!(!has_parent(&panel));
            step(&surface, &card, 50.0);
            step(&surface, &card, 200.0);
            batch(
                &surface,
                &[MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: 10,
                    before: None,
                }],
            );
            assert!(has_parent(&panel));
            assert!(!has_parent(&card));
        });
    }

    /// What is deleted in a view that animates out is not in it when the app
    /// puts that view back: after the animation, halfway, when both were
    /// animating out, and when the same batch deleted it.
    #[test]
    fn a_view_put_back_does_not_show_what_was_deleted_in_it() {
        crate::gtk_test::run(|| {
            for (both, same_batch, halfway) in [
                (true, false, false),
                (true, false, true),
                (true, true, false),
                (true, true, true),
                (false, false, false),
                (false, false, true),
            ] {
                let case = format!("both {both}, same batch {same_batch}, halfway {halfway}");
                let surface = self::surface();
                #[allow(unused_variables)]
                let [panel, card, dot] = panel_to_remove(&surface);
                let mut items = vec![MountItem::LayoutAnimation(LayoutAnimation {
                    delete: Some(nsh_core::LayoutTransition::new(
                        nsh_core::LayoutCurve::Linear,
                        100.0,
                    )),
                    ..Default::default()
                })];
                if both {
                    items.push(MountItem::Remove { id: 11 });
                }
                items.push(MountItem::Remove { id: 10 });
                if same_batch {
                    items.extend([11, 12].map(|id| MountItem::Delete { id }));
                }
                batch(&surface, &items);
                for view in [&panel, &card, &dot] {
                    step(&surface, view, 0.0);
                }
                if !same_batch {
                    batch(&surface, &[11, 12].map(|id| MountItem::Delete { id }));
                    assert!(has_parent(&card), "{case}: the card left early");
                }
                if !halfway {
                    for view in [&panel, &card, &dot] {
                        step(&surface, view, 200.0);
                    }
                    assert!(!has_parent(&panel), "{case}");
                }
                batch(
                    &surface,
                    &[MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 10,
                        before: None,
                    }],
                );
                assert!(has_parent(&panel), "{case}");
                assert!(!has_parent(&card), "{case}: the deleted card is back");
            }
        });
    }

    /// So is a view the app took out with the one around it and still has:
    /// it is in there again only once the app puts it back, and then stays.
    #[test]
    fn a_view_taken_out_with_the_one_around_it_comes_back_by_itself() {
        crate::gtk_test::run(|| {
            let insert = |parent, child| MountItem::Insert {
                parent,
                child,
                before: None,
            };
            for back_first in [false, true] {
                let surface = self::surface();
                let [panel, card, _] = panel_to_remove(&surface);
                let fade = LayoutAnimation {
                    delete: Some(nsh_core::LayoutTransition::new(
                        nsh_core::LayoutCurve::Linear,
                        100.0,
                    )),
                    ..Default::default()
                };
                let removes = [11, 10].map(|id| MountItem::Remove { id });
                batch(
                    &surface,
                    &[&[MountItem::LayoutAnimation(fade)][..], &removes].concat(),
                );
                for view in [&panel, &card] {
                    step(&surface, view, 0.0);
                }
                if back_first {
                    batch(&surface, &[insert(10, 11)]);
                    batch(&surface, &[insert(nsh_core::ROOT_ID, 10)]);
                } else {
                    batch(&surface, &[insert(nsh_core::ROOT_ID, 10)]);
                    assert!(!has_parent(&card), "the card is back");
                    batch(&surface, &[insert(10, 11)]);
                }
                for view in [&panel, &card] {
                    step(&surface, view, 200.0);
                }
                assert!(
                    has_parent(&panel) && has_parent(&card),
                    "back first: {back_first}"
                );
            }
        });
    }

    /// A view taken out of one that animates out, put back, and taken out of
    /// another that does, goes with the other, not when the first ends.
    #[test]
    fn a_view_taken_out_twice_goes_with_the_second() {
        crate::gtk_test::run(|| {
            let surface = self::surface();
            let [panel, card, _] = panel_to_remove(&surface);
            let insert = |parent, child| MountItem::Insert {
                parent,
                child,
                before: None,
            };
            let create = vec![
                MountItem::Create {
                    id: 20,
                    kind: ViewKind::View,
                },
                insert(nsh_core::ROOT_ID, 20),
            ];
            let fade = |ids: Vec<NodeId>, ms| {
                let delete = Some(nsh_core::LayoutTransition::new(
                    nsh_core::LayoutCurve::Linear,
                    ms,
                ));
                let fade = LayoutAnimation {
                    delete,
                    ..Default::default()
                };
                let removes = ids.into_iter().map(|id| MountItem::Remove { id });
                [MountItem::LayoutAnimation(fade)]
                    .into_iter()
                    .chain(removes)
                    .collect::<Vec<_>>()
            };
            batch(&surface, &create);
            let other = surface.mounter.borrow().views[&20].clone();
            batch(&surface, &fade(vec![11, 10], 100.0));
            step(&surface, &card, 0.0);
            step(&surface, &panel, 0.0);
            batch(&surface, &[insert(20, 11)]);
            batch(&surface, &fade(vec![11, 20], 1000.0));
            for view in [&panel, &card, &other] {
                step(&surface, view, 10.0);
            }
            assert!(has_parent(&panel) && has_parent(&card));
            for view in [&panel, &card, &other] {
                step(&surface, view, 200.0);
            }
            assert!(!has_parent(&panel));
            assert!(has_parent(&card), "it went with the first");
            batch(&surface, &[insert(nsh_core::ROOT_ID, 20)]);
            assert!(!has_parent(&card), "it stayed in the second");
        });
    }

    /// So it is when the view between the two moves out of the one that
    /// animates, and nothing is remembered once the outer view is deleted.
    #[test]
    fn what_was_deleted_in_a_view_does_not_move_on_with_it() {
        crate::gtk_test::run(|| {
            let surface = self::surface();
            #[allow(unused_variables)]
            let [panel, card, dot] = panel_to_remove(&surface);
            batch(
                &surface,
                &[
                    MountItem::LayoutAnimation(LayoutAnimation {
                        delete: Some(nsh_core::LayoutTransition::new(
                            nsh_core::LayoutCurve::Linear,
                            100.0,
                        )),
                        ..Default::default()
                    }),
                    MountItem::Remove { id: 10 },
                ],
            );
            for view in [&panel, &card, &dot] {
                step(&surface, view, 0.0);
            }
            batch(&surface, &[MountItem::Delete { id: 12 }]);
            assert!(has_parent(&dot));
            batch(
                &surface,
                &[
                    MountItem::Remove { id: 11 },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 11,
                        before: None,
                    },
                ],
            );
            assert!(has_parent(&card) && !has_parent(&dot));

            let surface = self::surface();
            #[allow(unused_variables)]
            let [panel, card, dot] = panel_to_remove(&surface);
            batch(
                &surface,
                &[
                    MountItem::LayoutAnimation(LayoutAnimation {
                        delete: Some(nsh_core::LayoutTransition::new(
                            nsh_core::LayoutCurve::Linear,
                            100.0,
                        )),
                        ..Default::default()
                    }),
                    MountItem::Remove { id: 10 },
                ],
            );
            for view in [&panel, &card, &dot] {
                step(&surface, view, 0.0);
            }
            batch(&surface, &[MountItem::Delete { id: 12 }]);
            batch(&surface, &[11, 10].map(|id| MountItem::Delete { id }));
            assert!(has_parent(&card) && has_parent(&dot) && has_parent(&panel));
        });
    }

    /// Nor when the batch that moves the view starts the animation of that
    /// view, or of the one around it, which has not run a frame yet.
    #[test]
    fn what_was_deleted_in_a_view_does_not_move_on_as_it_is_removed_again() {
        crate::gtk_test::run(|| {
            for removed in [11, 12] {
                let surface = self::surface();
                let [panel, _, dot] = panel_to_remove(&surface);
                let insert = |parent, child| MountItem::Insert {
                    parent,
                    child,
                    before: None,
                };
                let fade = || {
                    let delete = Some(nsh_core::LayoutTransition::new(
                        nsh_core::LayoutCurve::Linear,
                        100.0,
                    ));
                    MountItem::LayoutAnimation(LayoutAnimation {
                        delete,
                        ..Default::default()
                    })
                };
                batch(
                    &surface,
                    &[
                        MountItem::Create {
                            id: 13,
                            kind: ViewKind::View,
                        },
                        insert(12, 13),
                    ],
                );
                let speck = surface.mounter.borrow().views[&13].clone();
                batch(&surface, &[fade(), MountItem::Remove { id: 10 }]);
                step(&surface, &panel, 0.0);
                batch(&surface, &[MountItem::Delete { id: 13 }]);
                assert!(has_parent(&speck));
                batch(
                    &surface,
                    &[
                        fade(),
                        MountItem::Remove { id: removed },
                        insert(nsh_core::ROOT_ID, 12),
                    ],
                );
                assert!(has_parent(&dot) && !has_parent(&speck), "{removed}");
            }
        });
    }

    /// Nor does what is deleted in a view that is out of the tree already, and
    /// back in it by the end of the batch.
    #[test]
    fn what_is_deleted_in_a_view_being_moved_does_not_stay_in_it() {
        crate::gtk_test::run(|| {
            let surface = self::surface();
            let [panel, card, dot] = panel_to_remove(&surface);
            let delete = Some(nsh_core::LayoutTransition::new(
                nsh_core::LayoutCurve::Linear,
                100.0,
            ));
            let fade = LayoutAnimation {
                delete,
                ..Default::default()
            };
            batch(
                &surface,
                &[
                    MountItem::LayoutAnimation(fade),
                    MountItem::Remove { id: 10 },
                ],
            );
            step(&surface, &panel, 0.0);
            batch(
                &surface,
                &[
                    MountItem::Remove { id: 11 },
                    MountItem::Delete { id: 12 },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 11,
                        before: None,
                    },
                ],
            );
            assert!(has_parent(&card) && !has_parent(&dot));
        });
    }

    /// While a view animates out, one deleted elsewhere is not looked up
    /// through every view around it: its siblings, and what is in them, share
    /// what the first found.
    #[test]
    fn deletions_elsewhere_do_not_each_look_up_the_tree() {
        crate::gtk_test::run(|| {
            const ROWS: NodeId = 200;
            const DEPTH: NodeId = 30;
            for order in ["cells first", "rows first", "put again"] {
                let surface = self::surface();
                let [panel, ..] = panel_to_remove(&surface);
                let put = |id, parent| {
                    let create = MountItem::Create {
                        id,
                        kind: ViewKind::View,
                    };
                    let insert = MountItem::Insert {
                        parent,
                        child: id,
                        before: None,
                    };
                    [create, insert]
                };
                let list = 100 + DEPTH - 1;
                let mut items: Vec<_> = put(100, nsh_core::ROOT_ID).into();
                items.extend((101..=list).flat_map(|id| put(id, id - 1)));
                for row in 0..ROWS {
                    items.extend(put(1000 + row, list));
                    items.extend(put(2000 + row, 1000 + row));
                }
                batch(&surface, &items);
                fade_out(&surface, 10);
                let before = surface.removals.looked.get();
                // New rows come in between, as when a list is replaced, or the rows
                // are put again where they are, as when it is sorted.
                let items = (0..ROWS).flat_map(|row| {
                    let [row, cell] = [1000 + row, 2000 + row];
                    let delete = |id| MountItem::Delete { id };
                    if order == "put again" {
                        let [_, insert] = put(row, list);
                        return vec![delete(cell), insert];
                    }
                    let [create, insert] = put(row + 2000, list);
                    let mut ids = [cell, row];
                    if order == "rows first" {
                        ids.reverse();
                    }
                    let [first, second] = ids.map(delete);
                    vec![create, insert, first, second]
                });
                batch(&surface, &items.collect::<Vec<_>>());
                let looked = surface.removals.looked.get() - before;
                assert!(
                    looked > 0 && looked <= (2 * ROWS + DEPTH + 2) as usize,
                    "{order}: {looked}"
                );
                assert!(has_parent(&panel));
            }
        });
    }

    /// The same with a batch for each: only the first looks up to the top.
    #[test]
    fn deletions_elsewhere_in_batches_of_their_own_do_not_look_up_the_tree() {
        crate::gtk_test::run(|| {
            const ROWS: NodeId = 50;
            const DEPTH: NodeId = 30;
            let surface = self::surface();
            let [panel, ..] = panel_to_remove(&surface);
            let put = |id, parent| {
                let create = MountItem::Create {
                    id,
                    kind: ViewKind::View,
                };
                let insert = MountItem::Insert {
                    parent,
                    child: id,
                    before: None,
                };
                [create, insert]
            };
            let list = 100 + DEPTH - 1;
            let mut items: Vec<_> = put(100, nsh_core::ROOT_ID).into();
            items.extend((101..=list).flat_map(|id| put(id, id - 1)));
            items.extend((0..ROWS).flat_map(|row| put(1000 + row, list)));
            batch(&surface, &items);
            fade_out(&surface, 10);
            let before = surface.removals.looked.get();
            for row in 0..ROWS {
                batch(&surface, &[MountItem::Delete { id: 1000 + row }]);
            }
            let looked = surface.removals.looked.get() - before;
            assert!(
                looked > 0 && looked <= (ROWS + DEPTH + 2) as usize,
                "{looked}"
            );
            assert!(has_parent(&panel));
        });
    }

    /// The card and the panel around it animate out, and the card is taken out
    /// at the end of the batch that puts the panel back. What was found clear
    /// in it then is not once the card is in another view that animates out.
    #[test]
    fn what_is_in_a_view_taken_out_is_looked_up_again() {
        crate::gtk_test::run(|| {
            let surface = self::surface();
            let [panel, card, _] = panel_to_remove(&surface);
            let insert = |parent, child| MountItem::Insert {
                parent,
                child,
                before: None,
            };
            let items = [(20, nsh_core::ROOT_ID), (13, 12), (14, 12)].map(|(id, parent)| {
                let create = MountItem::Create {
                    id,
                    kind: ViewKind::View,
                };
                [create, insert(parent, id)]
            });
            batch(&surface, &items.concat());
            let last = view(&surface, 14);
            fade_out(&surface, 20);
            let fade = LayoutAnimation {
                delete: Some(nsh_core::LayoutTransition::new(
                    nsh_core::LayoutCurve::Linear,
                    100.0,
                )),
                ..Default::default()
            };
            batch(
                &surface,
                &[
                    MountItem::LayoutAnimation(fade),
                    MountItem::Remove { id: 11 },
                    MountItem::Remove { id: 10 },
                ],
            );
            // The card is handed to the panel, which it leaves with from now on.
            for view in [&card, &panel] {
                step(&surface, view, 0.0);
            }
            assert!(has_parent(&card));
            batch(
                &surface,
                &[insert(nsh_core::ROOT_ID, 10), MountItem::Delete { id: 13 }],
            );
            assert!(!has_parent(&card));
            batch(&surface, &[insert(20, 11), MountItem::Delete { id: 14 }]);
            assert!(has_parent(&last));
        });
    }

    /// Two views that animate out side by side each keep what was deleted in
    /// them, in whatever turn and over several batches.
    #[test]
    fn views_that_animate_out_side_by_side_keep_their_own() {
        crate::gtk_test::run(|| {
            let surface = self::surface();
            let put = |id, parent| {
                let create = MountItem::Create {
                    id,
                    kind: ViewKind::View,
                };
                let insert = MountItem::Insert {
                    parent,
                    child: id,
                    before: None,
                };
                [create, insert]
            };
            // Panels 10 and 20, each with a card holding four dots.
            let mut items = Vec::new();
            for panel in [10, 20] {
                items.extend(put(panel, nsh_core::ROOT_ID));
                items.extend(put(panel + 1, panel));
                for dot in 2..6 {
                    items.extend(put(panel + dot, panel + 1));
                }
            }
            batch(&surface, &items);
            let dots = [10, 20].map(|panel| [2, 3, 4, 5].map(|dot| view(&surface, panel + dot)));
            let other = view(&surface, 20);
            fade_out(&surface, 10);
            fade_out(&surface, 20);
            delete(&surface, &[12, 22, 13, 23]);
            delete(&surface, &[14]);
            delete(&surface, &[24, 25, 15]);
            assert!(dots.iter().flatten().all(has_parent));
            // The first is put back: what was deleted in it goes, and no other.
            let [_, insert] = put(10, nsh_core::ROOT_ID);
            batch(&surface, &[insert]);
            assert!(!dots[0].iter().any(has_parent));
            assert!(dots[1].iter().all(has_parent));
            for now in [0.0, 200.0] {
                step(&surface, &other, now);
            }
            assert!(!has_parent(&other) && !dots[1].iter().any(has_parent));
            assert!(surface.removals.left.borrow().is_empty() && !surface.removals.any());
        });
    }

    /// Nothing of a removal that ended is left for a view made later, which may
    /// have its id and its place in memory.
    #[test]
    fn a_removal_leaves_nothing_to_a_view_made_after_it() {
        crate::gtk_test::run(|| {
            let surface = self::surface();
            for round in 0..20 {
                let [panel, card, dot] = panel_to_remove(&surface);
                fade_out(&surface, 10);
                if round % 2 == 0 {
                    delete(&surface, &[12]);
                }
                // Put back, only what was deleted in this one is not in it.
                let back = MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: 10,
                    before: None,
                };
                batch(&surface, &[back]);
                assert_eq!(has_parent(&dot), round % 2 != 0, "{round}");
                fade_out(&surface, 10);
                delete(&surface, &[10, 11]);
                if round % 2 != 0 {
                    delete(&surface, &[12]);
                }
                assert!(has_parent(&card), "{round}");
                for now in [0.0, 200.0] {
                    step(&surface, &panel, now);
                }
                assert!(!has_parent(&panel), "{round}");
                assert!(surface.removals.left.borrow().is_empty(), "{round}");
            }
        });
    }

    /// The view that was deleted from last may be in one that animates out when
    /// the next is deleted from it: it moved, also to another tree, as that of
    /// another window is, or a removal began.
    #[test]
    fn the_view_deleted_from_last_is_looked_at_again() {
        crate::gtk_test::run(|| {
            for case in 0..4 {
                let surface = self::surface();
                panel_to_remove(&surface);
                let put = |id, parent| {
                    let create = MountItem::Create {
                        id,
                        kind: ViewKind::View,
                    };
                    let insert = MountItem::Insert {
                        parent,
                        child: id,
                        before: None,
                    };
                    [create, insert]
                };
                // The root of 20 is another one in the last case.
                let mut items = vec![MountItem::Create {
                    id: 30,
                    kind: ViewKind::View,
                }];
                let outer = if case == 3 { 30 } else { nsh_core::ROOT_ID };
                for (id, parent) in [(20, outer), (21, 11), (22, 11), (23, 11)] {
                    items.extend(put(id, parent));
                }
                batch(&surface, &items);
                fade_out(&surface, 20);
                let speck = view(&surface, 23);
                let mut items = vec![MountItem::Delete { id: 21 }, MountItem::Delete { id: 22 }];
                if case < 2 {
                    let delete = Some(nsh_core::LayoutTransition::new(
                        nsh_core::LayoutCurve::Linear,
                        100.0,
                    ));
                    items.push(MountItem::LayoutAnimation(LayoutAnimation {
                        delete,
                        ..Default::default()
                    }));
                    items.push(MountItem::Remove { id: 11 - case });
                } else {
                    items.push(MountItem::Insert {
                        parent: 20,
                        child: 11,
                        before: None,
                    });
                }
                items.push(MountItem::Delete { id: 23 });
                batch(&surface, &items);
                assert!(has_parent(&speck), "{case}");
            }
        });
    }

    /// A view removed with the one around it leaves with that one from its first
    /// frame on: nothing of its own removal shows in it, then or once both are
    /// back, and an animation it had goes on.
    #[test]
    fn a_view_that_leaves_with_another_is_whole_from_the_first_frame() {
        crate::gtk_test::run(|| {
            use nsh_core::{LayoutCurve, LayoutProperty, LayoutTransition};
            for (property, own) in [
                (LayoutProperty::Opacity, false),
                (LayoutProperty::Scale, false),
                (LayoutProperty::Opacity, true),
                (LayoutProperty::Scale, true),
            ] {
                let surface = self::surface();
                let [panel, card, _] = panel_to_remove(&surface);
                let end = bounds(
                    point(Points(40.0), Points(0.0)),
                    size(Points(20.0), Points(20.0)),
                );
                if own {
                    let slide = LayoutAnimation {
                        update: Some(LayoutTransition::new(LayoutCurve::Linear, 1000.0)),
                        ..Default::default()
                    };
                    let frame = MountItem::Frame { id: 11, frame: end };
                    batch(&surface, &[MountItem::LayoutAnimation(slide), frame]);
                    step(&surface, &card, 0.0);
                    step(&surface, &card, 50.0);
                    assert!(card.state().live.is_some());
                }
                let mut delete = LayoutTransition::new(LayoutCurve::Linear, 1000.0);
                delete.property = property;
                let leave = LayoutAnimation {
                    delete: Some(delete),
                    ..Default::default()
                };
                batch(
                    &surface,
                    &[
                        MountItem::LayoutAnimation(leave),
                        MountItem::Remove { id: 11 },
                        MountItem::Remove { id: 10 },
                    ],
                );
                let whole = |when: &str| {
                    let s = card.state();
                    let extra = s.live.as_ref().and_then(|l| l.extra());
                    assert!(extra.is_none(), "{property:?} {own} {when}: {extra:?}");
                    drop(s);
                    assert!(
                        !dying(&card) && opacity(&card) == 1.0,
                        "{property:?} {own} {when}"
                    );
                };
                for now in [100.0, 150.0, 400.0] {
                    step(&surface, &card, now);
                    step(&surface, &panel, now);
                    whole("leaving");
                    assert_eq!(card.state().live.is_some(), own, "{property:?}");
                }
                let back =
                    [(11, 10), (10, nsh_core::ROOT_ID)].map(|(child, parent)| MountItem::Insert {
                        parent,
                        child,
                        before: None,
                    });
                batch(&surface, &back);
                whole("back");
                step(&surface, &card, 2000.0);
                whole("after its own");
                assert!(card.state().live.is_none() && has_parent(&card));
                if own {
                    assert_eq!(card.state().frame, end);
                }
            }
        });
    }

    /// What was found to be in no view that animates out may be in one later
    /// in the same batch: it is looked up again.
    #[test]
    fn a_view_found_clear_is_looked_up_again_once_it_may_not_be() {
        crate::gtk_test::run(|| {
            // The card begins to animate out, the panel around it does, or the card
            // is put in another that does.
            for case in 0..3 {
                let surface = self::surface();
                panel_to_remove(&surface);
                let put = |id, parent| {
                    let create = MountItem::Create {
                        id,
                        kind: ViewKind::View,
                    };
                    let insert = MountItem::Insert {
                        parent,
                        child: id,
                        before: None,
                    };
                    [create, insert]
                };
                let mut items = Vec::new();
                for (id, parent) in [(20, nsh_core::ROOT_ID), (21, 11), (22, 12)] {
                    items.extend(put(id, parent));
                }
                batch(&surface, &items);
                fade_out(&surface, 20);
                let speck = view(&surface, 22);
                // Both are around what is deleted last.
                let mut items = vec![MountItem::Delete { id: 21 }];
                if case == 2 {
                    items.push(MountItem::Insert {
                        parent: 20,
                        child: 11,
                        before: None,
                    });
                } else {
                    let delete = Some(nsh_core::LayoutTransition::new(
                        nsh_core::LayoutCurve::Linear,
                        100.0,
                    ));
                    items.push(MountItem::LayoutAnimation(LayoutAnimation {
                        delete,
                        ..Default::default()
                    }));
                    items.push(MountItem::Remove { id: 11 - case });
                }
                items.push(MountItem::Delete { id: 22 });
                batch(&surface, &items);
                assert!(has_parent(&speck), "{case}");
            }
        });
    }

    /// A deleted view may be carried out of the one it leaves with before that
    /// one ends: it goes then all the same, whatever is deleted in it
    /// meanwhile.
    #[test]
    fn a_deleted_view_carried_out_of_the_one_it_leaves_with_still_goes() {
        crate::gtk_test::run(|| {
            let surface = self::surface();
            let [panel, card, dot] = panel_to_remove(&surface);
            let create = MountItem::Create {
                id: 13,
                kind: ViewKind::View,
            };
            let insert = |parent, child| MountItem::Insert {
                parent,
                child,
                before: None,
            };
            let fade = || {
                let delete = Some(nsh_core::LayoutTransition::new(
                    nsh_core::LayoutCurve::Linear,
                    100.0,
                ));
                MountItem::LayoutAnimation(LayoutAnimation {
                    delete,
                    ..Default::default()
                })
            };
            let remove = |id| MountItem::Remove { id };
            batch(&surface, &[create, insert(12, 13)]);
            batch(&surface, &[fade(), remove(11), remove(10)]);
            step(&surface, &card, 0.0);
            step(&surface, &panel, 0.0);
            // The panel is back without the card, and goes again.
            batch(
                &surface,
                &[
                    insert(nsh_core::ROOT_ID, 10),
                    fade(),
                    remove(10),
                    MountItem::Delete { id: 12 },
                ],
            );
            assert!(!has_parent(&card));
            batch(&surface, &[MountItem::Delete { id: 13 }]);
            for now in [10.0, 500.0] {
                step(&surface, &panel, now);
                step(&surface, &dot, now);
            }
            assert!(!has_parent(&panel));
            batch(&surface, &[insert(nsh_core::ROOT_ID, 11)]);
            assert!(has_parent(&card) && !has_parent(&dot));
        });
    }

    /// What is in a view that is taken out, and then put in one that animates
    /// out, is in that one: before it was found to be in none.
    #[test]
    fn a_view_taken_out_and_put_in_a_fading_one_takes_what_is_in_it() {
        crate::gtk_test::run(|| {
            let surface = self::surface();
            let [panel, _, dot] = panel_to_remove(&surface);
            let insert = |parent, child| MountItem::Insert {
                parent,
                child,
                before: None,
            };
            let put = |id, parent| {
                let create = MountItem::Create {
                    id,
                    kind: ViewKind::View,
                };
                [create, insert(parent, id)]
            };
            let places = [(20, nsh_core::ROOT_ID), (13, 12), (14, 13), (15, 13)];
            let items = places.map(|(id, parent)| put(id, parent));
            batch(&surface, &items.concat());
            let last = view(&surface, 15);
            let delete = Some(nsh_core::LayoutTransition::new(
                nsh_core::LayoutCurve::Linear,
                100.0,
            ));
            let fade = LayoutAnimation {
                delete,
                ..Default::default()
            };
            // The dot leaves with the panel.
            batch(
                &surface,
                &[
                    MountItem::LayoutAnimation(fade),
                    MountItem::Remove { id: 12 },
                    MountItem::Remove { id: 10 },
                    MountItem::Remove { id: 20 },
                ],
            );
            for view in [&dot, &panel] {
                step(&surface, view, 0.0);
            }
            batch(
                &surface,
                &[
                    // The card moves out without the dot, still in it until the end.
                    insert(nsh_core::ROOT_ID, 11),
                    MountItem::Delete { id: 14 },
                    MountItem::Remove { id: 12 },
                    insert(20, 12),
                    MountItem::Delete { id: 15 },
                ],
            );
            assert!(has_parent(&dot) && has_parent(&last));
        });
    }

    /// So is what is in one that goes there between two batches, as when a
    /// navigation shows it elsewhere.
    #[test]
    fn a_view_put_in_a_fading_one_between_batches_takes_what_is_in_it() {
        crate::gtk_test::run(|| {
            let surface = self::surface();
            let [_, card, _] = panel_to_remove(&surface);
            let insert = |parent, child| MountItem::Insert {
                parent,
                child,
                before: None,
            };
            let items = [(20, nsh_core::ROOT_ID), (13, 12), (14, 12)].map(|(id, parent)| {
                let create = MountItem::Create {
                    id,
                    kind: ViewKind::View,
                };
                [create, insert(parent, id)]
            });
            batch(&surface, &items.concat());
            let [other, last] = [20, 14].map(|id| view(&surface, id));
            fade_out(&surface, 20);
            batch(&surface, &[MountItem::Delete { id: 13 }]);
            card.unparent();
            card.insert_before(&other, None::<&NshView>);
            batch(&surface, &[MountItem::Delete { id: 14 }]);
            assert!(has_parent(&last));
        });
    }

    /// What leaves with a card goes with the panel that the card is handed to:
    /// it is not in the card when the app puts that back, halfway, after the
    /// end, or without the panel.
    #[test]
    fn what_leaves_with_a_view_is_handed_over_with_it() {
        crate::gtk_test::run(|| {
            for back in ["halfway", "after the end", "elsewhere"] {
                let surface = self::surface();
                let [panel, card, dot] = panel_to_remove(&surface);
                let insert = |parent, child| MountItem::Insert {
                    parent,
                    child,
                    before: None,
                };
                let fade = LayoutAnimation {
                    delete: Some(nsh_core::LayoutTransition::new(
                        nsh_core::LayoutCurve::Linear,
                        100.0,
                    )),
                    ..Default::default()
                };
                batch(
                    &surface,
                    &[
                        MountItem::LayoutAnimation(fade),
                        MountItem::Remove { id: 11 },
                        MountItem::Remove { id: 10 },
                        MountItem::Delete { id: 12 },
                    ],
                );
                for view in [&card, &panel] {
                    step(&surface, view, 0.0);
                }
                assert!(has_parent(&dot), "{back}: the dot left early");
                if back == "after the end" {
                    for view in [&card, &panel] {
                        step(&surface, view, 200.0);
                    }
                    assert!(!has_parent(&panel));
                }
                let items = if back == "elsewhere" {
                    vec![insert(nsh_core::ROOT_ID, 11)]
                } else {
                    vec![insert(nsh_core::ROOT_ID, 10), insert(10, 11)]
                };
                batch(&surface, &items);
                assert!(
                    has_parent(&card) && !has_parent(&dot),
                    "{back}: the dot is back"
                );
            }
        });
    }

    /// A header item taken out and put back by one batch is there still, though
    /// the panel its screen is in animates out.
    #[test]
    fn a_header_item_put_back_in_a_fading_view_stays() {
        crate::gtk_test::run(|| {
            let surface = self::surface();
            panel_to_remove(&surface);
            let insert = |parent, child| MountItem::Insert {
                parent,
                child,
                before: None,
            };
            let kinds = [(13, 11, ViewKind::Screen), (14, 13, ViewKind::HeaderItem)];
            let items = kinds
                .map(|(id, parent, kind)| [MountItem::Create { id, kind }, insert(parent, id)]);
            batch(&surface, &items.concat());
            let item = view(&surface, 14);
            fade_out(&surface, 10);
            batch(&surface, &[MountItem::Remove { id: 14 }, insert(13, 14)]);
            assert!(has_parent(&item));
        });
    }
}
