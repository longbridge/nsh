//! Animated changes of views: `LayoutAnimation` (frames, insertions,
//! removals), style `transition`s and keyframe `animation`s (`spin`,
//! `ping`, `pulse`, `bounce`), run on the display link. How they animate
//! is [`nsh_core::transition`]'s; this module decides which views
//! animate and runs their frames.
//!
//! A view that animates gets a [`Live`] in [`ViewState::live`] and a frame
//! callback ([`Surface::add_frame_callback`]) that runs until nothing is
//! left to animate; other views carry nothing and cost nothing.
//!
//! Frames and styles are animated by writing the in-between values into
//! the view's state (`frame`, `style`) on every frame while [`Live`] keeps
//! the targets: everything that places and decorates the view reads the
//! current value without knowing about transitions, and a change that
//! arrives mid-animation (the mounter replaces the state with the new
//! target and hands the replaced value over as `old`) starts from where
//! the view is, as UIKit's `beginFromCurrentState`. Native animation
//! values ([`ViewState::anim`]) still override the style.
//!
//! Appearing / disappearing views and keyframes do not touch the style:
//! they multiply the opacity ([`Live::opacity`]) and add a transform before
//! the style's ([`Live::extra`], [`apply_extra`]), which [`ViewState`]
//! applies. A view animating out cannot be targeted ([`Live::dying`]).
//!
//! [`ViewState`]: crate::view::ViewState
//! [`ViewState::live`]: crate::view::ViewState::live
//! [`ViewState::anim`]: crate::view::ViewState::anim

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(crate) use nsh_core::transition::Live;
use nsh_core::{
    AttributedText, Bounds, LayoutAnimation, Matrix, Points, SharedResize, Size, TransformKind,
    ViewKind, ViewStyle,
    canvas::Damage,
    transition::{self, CarriedFrame, Extra},
};
use rustc_hash::FxHashMap;

use crate::{
    surface::{Next, Surface},
    view::NshView,
};

/// `E · m`: `extra` (scale, then rotation, then the shift), then `m` (row
/// vectors, in the view's local space about its transform origin).
pub(crate) fn apply_extra(extra: Extra, m: Matrix, height: f32) -> Matrix {
    let mut e = Matrix::IDENTITY;
    if extra.scale != 1.0 {
        e = e.mul(&Matrix::of(TransformKind::Scale, extra.scale as f64));
    }
    if extra.rotate.0 != 0.0 {
        e = e.mul(&Matrix::of(
            TransformKind::Rotate,
            extra.rotate.to_degrees() as f64,
        ));
    }
    if extra.shift_y.0 != 0.0 {
        let dy = (extra.shift_y.0 * height) as f64;
        e = e.mul(&Matrix::of(TransformKind::TranslateY, dy));
    }
    e.mul(&m)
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

/// Runs `f` on the view's [`Live`] (made if needed) and makes sure a frame
/// callback runs while something animates.
fn animate(surface: &Rc<Surface>, view: &NshView, f: impl FnOnce(&mut Live)) {
    let start = {
        let mut s = view.state_mut();
        let live = s.live.get_or_insert_with(Box::default);
        f(live);
        if live.ticking() {
            // The callback drops it once idle.
            false
        } else if live.idle() {
            s.live = None;
            false
        } else {
            live.set_ticking(true);
            true
        }
    };
    if start {
        let view = view.clone();
        // Whether only keyframes repeating forever are left, which have no
        // deadline: the agent of `nsh test` does not wait for them, or no
        // step would end.
        let mut looping = false;
        // Whether any tick of this run changed hit-test geometry (frame,
        // transform or clip-path), so settling schedules one coalesced repick.
        let mut geometry_moved = false;
        surface.add_frame_callback(move |surface, now| {
            // It moves, fades and resizes what the view holds, nothing else.
            if view.state().input_count == 0 {
                surface.leaves_inputs();
            }
            let next = tick(surface, &view, now * 1000.0, &mut geometry_moved);
            if matches!(next, Next::Frame) != looping {
                looping = !looping;
                surface.cosmetic_frame(looping);
            }
            // A keyframe animation alone on the view may need fewer frames.
            if !matches!(next, Next::Done)
                && let Some(hz) = view.state().live.as_ref().and_then(|l| l.frame_rate())
            {
                surface.cap_frame(hz);
            }
            next
        });
    }
}

/// `view` is back (or moved) before its removal finished animating.
///
/// Out of line, as [`moving_meanwhile`]: most insertions run neither.
#[inline(never)]
fn back(surface: &Rc<Surface>, view: &NshView) {
    let animated_out = dying(view);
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
    if dying(view) && view.has_parent() {
        // Deleted while its removal animates, by the same batch or a later
        // one, which configures no animation: the removal runs to its end.
        return true;
    }
    let Some(t) = delete else {
        return false;
    };
    if !view.has_parent() || reduce_motion(surface) || navigated(view) {
        return false;
    }
    animate(surface, view, |live| live.disappear(t));
    surface.removals.started();
    true
}

/// Whether `view`'s own removal animates.
fn dying(view: &NshView) -> bool {
    (view.state().live.as_ref()).is_some_and(|l| l.dying() && l.ticking())
}

/// Whether `view` is in the tree only as its removal, or that of a view
/// around it, animates.
pub(crate) fn animating_out(view: &NshView) -> bool {
    dying(view) || ancestor_dying(view)
}

/// `view` is deleted and does not animate out: its animations end with it.
/// A keyframe `animation` repeats for good, and its frame callback would
/// keep the deleted view and the display frames going.
pub(crate) fn deleted(surface: &Rc<Surface>, view: &NshView) {
    let Some(live) = view.state_mut().live.take() else {
        return;
    };
    if live.dying() && live.ticking() {
        surface.removals.take_out_later(surface.removals.stop(view));
    }
}

/// `view` is deleted with a view around it, and leaves with that one: its
/// animations end with it, but for its own removal's, or it would show whole
/// again.
pub(crate) fn deleted_inside(view: &NshView) {
    let mut s = view.state_mut();
    if !s.live.as_ref().is_some_and(|l| l.dying()) {
        s.live = None;
    }
}

/// The frame a running layout animation of `view` is heading to, if any.
pub(crate) fn frame_target(view: &NshView) -> Option<Bounds<Points>> {
    view.state().live.as_ref()?.frame_target()
}

/// `view`'s frame changed from `old` (the new one is in its state).
///
/// `content`: a shared element's move (`MountItem::FrameContent`), whose
/// children are clipped to its moving frame, or scaled to it, while it
/// animates ([`Live::follow_content`]): [`crate::view::ViewState::clips`]
/// says so, and [`NshView::moved`] scales its container's sublayers.
pub(crate) fn frame_changed(
    surface: &Rc<Surface>,
    view: &NshView,
    old: Bounds<Points>,
    animation: Option<&LayoutAnimation>,
    content: Option<(SharedResize, Size<Points>)>,
) {
    // A view's first frame (from the zero rect) does not animate.
    let update = animation
        .and_then(|a| a.update)
        .filter(|_| old != Bounds::default() && !reduce_motion(surface) && !navigated(view));
    let Some(t) = update else {
        // The new frame applies at once, stopping a running animation.
        let followed = view.state_mut().live.as_deref_mut().is_some_and(|live| {
            let followed = live.clips_content();
            live.stop_frame();
            followed
        });
        // Its children show as its style says again.
        if followed {
            view.moved();
            uncovered(view);
        }
        return;
    };
    // The old frame shows until the first frame of the animation.
    let to = std::mem::replace(&mut view.state_mut().frame, old);
    animate(surface, view, |live| {
        live.move_frame(old, to, t);
        if let Some((resize, size)) = content {
            live.follow_content(resize, size);
        }
    });
    view.moved();
}

/// `view` clipped its children to its moving frame ([`frame_changed`]) and may
/// have let go of them, which shows what lay outside the frame: of a text
/// drawn meanwhile, what its shadow reaches past it.
fn uncovered(view: &NshView) {
    if view.has_waiting() {
        crate::sight::moved();
    }
    let recut = {
        let state = view.state();
        let shadowed = |t: &crate::text::DrawnText| t.text.shadow.is_some();
        state.text.as_deref().is_some_and(shadowed) && !state.clips()
    };
    // One out of sight draws once it shows.
    if recut && !view.is_stale() {
        view.redraw();
    }
}

/// `view` goes on with a move it took over ([`resume_frame`]), a shared
/// element's: its children follow the frame as [`frame_changed`] says.
/// Nothing when its frame does not animate.
pub(crate) fn follow_content(view: &NshView, resize: SharedResize, size: Size<Points>) {
    if let Some(live) = view.state_mut().live.as_deref_mut() {
        live.follow_content(resize, size);
    }
    view.moved();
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

/// Properties macOS currently animates per frame. Foreground `filter: blur()`
/// is excluded here: `<Image>` bakes filters into decoded pixels in
/// `decor::style_changed` right after this call (deferring it would leave the
/// image stuck on old baked pixels), and non-`Image` views do not render
/// foreground blur on macOS yet (avoiding invisible display-link ticks).
const SUPPORTED_PROPS: nsh_core::TransitionProps =
    nsh_core::TransitionProps(nsh_core::TransitionProps::ALL & !nsh_core::TransitionProps::FILTER);

/// `view`'s style changed from `old` (the new one is in its state).
pub(crate) fn style_changed(surface: &Rc<Surface>, view: &NshView, old: &ViewStyle) {
    let reduce = reduce_motion(surface);
    // The old values show until the first frame of a transition.
    let restyle = {
        let mut s = view.state_mut();
        if s.style.is_none() && old.animation.is_none() {
            None
        } else {
            let was_none = s.style.is_none();
            let restyle =
                transition::restyle_supported(old, s.style_box_mut(), reduce, SUPPORTED_PROPS);
            if was_none && s.style.as_deref() == Some(crate::view::ViewState::default_style()) {
                s.style = None;
            }
            restyle
        }
    };
    let Some(restyle) = restyle else {
        if let Some(live) = view.state_mut().live.as_deref_mut() {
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
    let recolor = transition::recolor(old, text, view.state().style(), reduce_motion(surface));
    if recolor.starts() {
        animate(surface, view, |live| live.recolor(recolor));
    } else if let Some(live) = view.state_mut().live.as_deref_mut() {
        live.recolor(recolor);
    }
}

/// Whether deleted `view` goes on showing in a view around it that animates
/// out, and leaves with it. A modal or a header item shows elsewhere; one
/// whose own removal animates ends by itself ([`removing`]).
///
/// `parent`: the view it is in. `mounted`: whether the app still has a view.
/// The one `view` is in may be put back, without `view` ([`Removals::left`]).
pub(crate) fn leaves_with_ancestor(
    surface: &Surface,
    view: &NshView,
    parent: Option<NshView>,
    mounted: impl Fn(&NshView) -> bool,
) -> bool {
    if !surface.removals.any()
        || dying(view)
        || matches!(view.kind(), ViewKind::Modal | ViewKind::HeaderItem)
    {
        return false;
    }
    let Some(parent) = parent else {
        return false;
    };
    let Some(root) = surface.removals.around_in(parent) else {
        return false;
    };
    if view.parent_view().is_some_and(|p| mounted(&p)) {
        surface.removals.leave(&root, view);
    }
    true
}

/// The removals that animate, and what is in the tree only until one ends.
#[derive(Default)]
pub(crate) struct Removals {
    /// How many views' removals animate, and one more while a batch has
    /// [`Self::gone`]. The frame callback of each holds its view until it
    /// ends.
    running: Cell<usize>,
    /// What the app took out of a view that animates out, or deleted in it,
    /// and that still shows there, by that view ([`key`]). The app may put
    /// the view back, or one around it: these are not in it then.
    ///
    /// With them, a number that each has in [`ViewState::leaves_with`]. A view
    /// with another one there counts no more: the app put it in the tree
    /// again.
    ///
    /// [`ViewState::leaves_with`]: crate::view::ViewState::leaves_with
    left: RefCell<FxHashMap<usize, (u32, Vec<NshView>)>>,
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
        self.left.take();
        self.gone.take();
        self.batch.set(false);
    }

    fn started(&self) {
        self.running.set(self.running.get() + 1);
        self.look_again();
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
        self.around_in(view.parent_view()?)
    }

    /// [`Self::around`] of a view in `parent`.
    #[inline]
    fn around_in(&self, parent: NshView) -> Option<NshView> {
        #[cfg(test)]
        let nearest = if dying(&parent) {
            Some(parent.clone())
        } else {
            dying_ancestor(&parent)
        };
        if self.moves.replace(MOVES.get()) != MOVES.get() {
            self.look_again();
        }
        let found = if parent.state().leaves_with.get() == self.clear.get() {
            None
        } else {
            self.look_up(parent)
        };
        #[cfg(test)]
        assert!(found == nearest, "it remembers what is no more");
        found
    }

    /// `view`, or the nearest around it, whose removal animates. Those on the
    /// way get the clear number as it goes: mostly there is none.
    #[inline(never)]
    fn look_up(&self, view: NshView) -> Option<NshView> {
        let clear = self.clear.get();
        let mut marked = false;
        let mut next = Some(view.clone());
        while let Some(v) = next {
            #[cfg(test)]
            self.looked.set(self.looked.get() + 1);
            let number = v.state().leaves_with.get();
            if number == clear {
                return None;
            }
            if dying(&v) {
                if marked {
                    self.not_clear(view, &v);
                }
                return Some(v);
            }
            if !leaves(number) {
                v.state().leaves_with.set(clear);
                marked = true;
            }
            next = v.parent_view();
        }
        None
    }

    /// From `view` up to `root`, which animates out, none is clear after all.
    fn not_clear(&self, view: NshView, root: &NshView) {
        let clear = self.clear.get();
        let mut next = Some(view);
        while let Some(v) = next.filter(|v| v != root) {
            let number = &v.state().leaves_with;
            if number.get() == clear {
                number.set(0);
            }
            next = v.parent_view();
        }
    }

    /// `view` stays in `root`, which animates out, until that ends.
    fn leave(&self, root: &NshView, view: &NshView) {
        let mut left = self.left.borrow_mut();
        let (number, views) = left.entry(key(root)).or_insert_with(|| {
            let number = (self.last.get() + 1) & !CLEAR;
            self.last.set(number.max(GONE + 1));
            (self.last.get(), Vec::new())
        });
        view.state().leaves_with.set(*number);
        views.push(view.clone());
    }

    /// The removal of `view` animates no more: what stayed in it.
    fn stop(&self, view: &NshView) -> Vec<NshView> {
        self.running.set(self.running.get().saturating_sub(1));
        let mut left = self.left.borrow_mut();
        if left.is_empty() {
            return Vec::new();
        }
        let Some((number, mut views)) = left.remove(&key(view)) else {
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
    std::ptr::from_ref(view.ns()) as usize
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

/// [`moving`] while a removal animates. Most views are in none that does.
#[inline(never)]
fn moving_meanwhile(removals: &Removals, view: &NshView, parent: Option<&NshView>) {
    if view.state().leaves_with.get() != 0 {
        if parent.is_some() && parent != view.parent_view().as_ref() {
            removals.look_again_in(view);
        }
        removals.stays(view);
    }
    if removals.left.borrow().is_empty()
        || parent.is_some_and(|p| view.parent_view().as_ref() == Some(p))
    {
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
        if let Some((number, _)) = removals.left.borrow().get(&key(&root)) {
            numbers.push(*number);
        }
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
    let mut parent = view.parent_view();
    while let Some(p) = parent {
        if dying(&p) {
            return Some(p);
        }
        parent = p.parent_view();
    }
    None
}

/// One frame (`now` in ms, a display frame's or a deadline's) of
/// `view`'s animations: what it has left, its next end in seconds.
fn tick(surface: &Rc<Surface>, view: &NshView, now: f64, geometry_moved: &mut bool) -> Next {
    // A view deleted inside a deleted subtree leaves with its ancestor
    // instead of fading on its own (deletions arrive in any order, so this
    // is decided once the batch is applied).
    let starting_out = view.state().live.as_ref().is_some_and(|l| l.leaving());
    let inherited = starting_out && leaves_with_outer(surface, view);

    let (step, deadline, repick, followed) = {
        let mut s = view.state_mut();
        let s = &mut *s;
        if s.live.is_none() {
            return Next::Done;
        }
        let old_frame = s.frame;
        let old_transform = s.transform();
        let old_clip = s.style().clip_path().cloned();
        let Some(mut live) = s.live.take() else {
            return Next::Done;
        };
        let had_frame = live.frame_target().is_some();
        let followed = live.clips_content();
        if inherited {
            live.leave_with_ancestor();
        }
        let was_none = s.style.is_none();
        let style = s.style.get_or_insert_with(Box::default);
        let step = if surface.display_frame() {
            live.step_frame(now, &mut s.frame, style)
        } else {
            live.step(now, &mut s.frame, style)
        };
        if was_none && !step.restyled {
            s.style = None;
        }
        let frame_settled = had_frame && live.frame_target().is_none();
        let deadline = live.deadline(now);
        if !live.idle() {
            s.live = Some(live);
        }
        if s.frame != old_frame
            || s.transform() != old_transform
            || s.style().clip_path() != old_clip.as_ref()
        {
            *geometry_moved = true;
        }
        let repick = (step.finished || frame_settled) && *geometry_moved;
        if repick {
            *geometry_moved = false;
        }
        (step, deadline, repick, followed)
    };

    if step.removed {
        ended(surface, view);
        view.unparent();
        return Next::Done;
    }
    view.moved();
    if followed {
        uncovered(view);
    }
    if step.resized {
        crate::shader::resized(surface, view);
    }
    if step.restyled {
        // Text and canvas drawings may use the style (tint).
        view.redraw();
    }
    if repick {
        // Re-evaluate hover and cursor once animated geometry lands, so views
        // that slid under (or out from under) a stationary pointer update
        // without mid-animation hit testing.
        crate::input::content_moved(surface, None);
    }
    // Endless keyframes are cosmetic drawing work. While the view cannot
    // be seen, park the run without touching its wall-clock start: logical
    // time continues, no display frame is demanded, and `shown` wakes it at
    // the true phase when the view is visible again.
    if deadline.is_none() && !step.finished && !step.removed && !view.shown() {
        let Ok(mounter) = surface.mounter.try_borrow() else {
            return Next::Frame;
        };
        if mounter.views.get(&view.id()) == Some(view) {
            if let Some(live) = view.state_mut().live.as_deref_mut() {
                live.set_ticking(false);
            }
            mounter.draw_when_shown(view, Damage::All);
        } else {
            // A deleted view leaves the mounter before its removal
            // animation starts. Once only endless keyframes are left, they
            // must not keep it (or display frames) alive.
            view.state_mut().live = None;
        }
        return Next::Done;
    }
    match deadline {
        _ if step.finished => Next::Done,
        Some(ms) => Next::At(ms / 1000.0),
        None => Next::Frame,
    }
}

/// `view` can be seen again after its endless keyframes were parked while
/// hidden: step once at the true wall-clock time, paint that phase at once,
/// and reattach the frame callback.
pub(crate) fn shown(view: &NshView) {
    let parked = view
        .state()
        .live
        .as_ref()
        .is_some_and(|live| !live.ticking() && !live.idle());
    if !parked {
        return;
    }
    let Some(surface) = view.surface() else {
        return;
    };
    let now = surface.now() * 1000.0;
    let (step, followed) = {
        let mut state = view.state_mut();
        let state = &mut *state;
        let Some(mut live) = state.live.take() else {
            return;
        };
        let followed = live.clips_content();
        let was_none = state.style.is_none();
        let style = state.style.get_or_insert_with(Box::default);
        let step = live.step(now, &mut state.frame, style);
        if was_none && !step.restyled {
            state.style = None;
        }
        if !live.idle() {
            state.live = Some(live);
        }
        (step, followed)
    };
    if step.removed {
        view.unparent();
        return;
    }
    view.moved();
    if followed {
        uncovered(view);
    }
    if step.resized {
        crate::shader::resized(&surface, view);
    }
    if step.restyled {
        view.redraw();
    }
    if !step.finished {
        animate(&surface, view, |_| {});
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::{Style, StyleValue};

    use super::*;

    fn styled(pairs: &[(&str, StyleValue<'_>)]) -> Box<ViewStyle> {
        let mut s = Style::default();
        for &(k, v) in pairs {
            s.set(k, v).unwrap();
        }
        Box::new(s.view)
    }

    #[test]
    fn macos_skips_filter_transition_and_preserves_declared_policy_through_final_frame() {
        let old = styled(&[
            ("opacity", StyleValue::Number(0.2)),
            ("filter", StyleValue::Str("blur(18px)")),
            ("transitionProperty", StyleValue::Str("filter")),
            ("transitionDuration", StyleValue::Number(200.0)),
        ]);
        let mut new = styled(&[
            ("opacity", StyleValue::Number(0.2)),
            ("filter", StyleValue::Str("none")),
            ("transitionProperty", StyleValue::Str("filter")),
            ("transitionDuration", StyleValue::Number(200.0)),
        ]);
        let saved = new.transition;

        assert!(transition::restyle_supported(&old, &mut new, false, SUPPORTED_PROPS).is_none());
        assert!(new.effects.is_none());
        assert_eq!(new.transition, saved);

        // Sibling properties (e.g. opacity) still animate while filter applies
        // immediately, and the final frame keeps the declared transition props.
        let mut both_new = styled(&[
            ("opacity", StyleValue::Number(1.0)),
            ("filter", StyleValue::Str("none")),
            ("transitionProperty", StyleValue::Str("opacity, filter")),
            ("transitionDuration", StyleValue::Number(200.0)),
        ]);
        let both_saved = both_new.transition;
        let restyle = transition::restyle_supported(&old, &mut both_new, false, SUPPORTED_PROPS)
            .expect("opacity transition should start");
        assert_eq!(both_new.opacity, 0.2);
        assert!(both_new.effects.is_none());
        assert_eq!(both_new.transition, both_saved);

        let mut live = Live::default();
        live.restyle(restyle);
        let mut frame = Bounds::default();
        let _ = live.step(0.0, &mut frame, &mut both_new);
        let step = live.step(1000.0, &mut frame, &mut both_new);
        assert!(step.finished);
        assert_eq!(both_new.opacity, 1.0);
        assert!(both_new.effects.is_none());
        assert_eq!(both_new.transition, both_saved);
    }
}
