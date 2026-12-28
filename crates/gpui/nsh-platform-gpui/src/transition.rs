//! Animated changes of views: `LayoutAnimation` (frames, insertions,
//! removals), style `transition`s and keyframe `animation`s (`spin`,
//! `ping`, `pulse`, `bounce`), run on the frame clock. How they animate
//! is [`nsh_core::transition`]'s; this module decides which views
//! animate and runs their frames.
//!
//! A view that animates gets a [`Live`] in [`ViewState::live`] and a frame
//! client ([`Surface::on_frame`]) that runs until nothing is left to
//! animate, and tells when its next transition ends ([`Live::deadline`]),
//! which the surface keeps while no frames are drawn; other views carry
//! nothing and cost nothing.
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

use std::{cell::RefCell, rc::Rc};

pub(crate) use nsh_core::transition::Live;
use nsh_core::{
    AttributedText, Bounds, LayoutAnimation, Points, SharedResize, Size, ViewKind, ViewStyle,
    transition::{self, CarriedFrame, Extra},
};

use crate::{
    geom::Mat4,
    surface::{Next, Surface},
    view::{NshView, WeakView},
};

/// `m` followed by `extra` (in the view's local space: like `m`'s own
/// entries, it applies to points before them).
pub(crate) fn apply_extra(extra: Extra, mut m: Mat4, height: f32) -> Mat4 {
    if extra.shift_y.0 != 0.0 {
        m = m.translate(0.0, extra.shift_y.0 * height);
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

/// Runs `f` on the view's [`Live`] (made if needed) and makes sure it
/// ticks while something animates.
fn animate(surface: &Rc<Surface>, view: &NshView, f: impl FnOnce(&mut Live)) {
    let mut s = view.state_mut();
    let live = s.live.get_or_insert_with(Box::default);
    f(live);
    if live.ticking() {
        // The tick drops it once idle.
    } else if live.idle() {
        s.live = None;
    } else {
        live.set_ticking(true);
        drop(s);
        let view = view.clone();
        surface.on_frame(move |surface, now| tick(surface, &view, now * 1000.0));
    }
}

/// `view` was inserted into its parent.
pub(crate) fn inserted(surface: &Rc<Surface>, view: &NshView, animation: Option<&LayoutAnimation>) {
    if view.state().live.is_some() {
        // Ticks stop while a view is out of the tree; going on resumes them.
        animate(surface, view, |_| {});
    }
    if view.state().live.as_ref().is_some_and(|l| l.dying()) {
        // Back (or moved) before its removal finished animating (which
        // also makes it take the pointer again).
        animate(surface, view, Live::revive);
        view.moved();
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
    if delete.is_none() && !(surface.removals.any() && surface.removals.running()) {
        return false;
    }
    if view.parent_view().is_none() {
        return false;
    }
    if dying(view) {
        // Deleted while its removal animates, by the same batch or a later
        // one, which configures no animation: the removal runs to its end.
        return true;
    }
    let Some(t) = delete else {
        return false;
    };
    if reduce_motion(surface) || navigated(view) {
        return false;
    }
    animate(surface, view, |live| live.disappear(t));
    surface.removals.started(view);
    true
}

/// `view` is deleted and does not animate out: its animations end with it.
/// A keyframe `animation` repeats for good, and its frame callback would
/// keep the deleted view and the display frames going.
pub(crate) fn deleted(view: &NshView) {
    view.state_mut().live = None;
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

/// Properties GPUI currently animates per frame. Foreground `filter: blur()`
/// is excluded so GPUI neither leaves baked `<Image>` filters behind nor runs
/// invisible per-frame filter ticks on non-image views.
const SUPPORTED_PROPS: nsh_core::TransitionProps =
    nsh_core::TransitionProps(nsh_core::TransitionProps::ALL & !nsh_core::TransitionProps::FILTER);

/// `view`'s style changed from `old` (the new one is in its state).
pub(crate) fn style_changed(surface: &Rc<Surface>, view: &NshView, old: &ViewStyle) {
    let reduce = reduce_motion(surface);
    let restyle =
        transition::restyle_supported(old, &mut view.state_mut().style, reduce, SUPPORTED_PROPS);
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
    let recolor = transition::recolor(old, text, &view.state().style, reduce_motion(surface));
    if recolor.starts() {
        animate(surface, view, |live| live.recolor(recolor));
    } else if let Some(live) = view.state_mut().live.as_deref_mut() {
        live.recolor(recolor);
    }
}

/// Whether deleted `view` goes on showing in a view around it that animates
/// out, and leaves with it. A modal or a header item shows elsewhere; one
/// whose own removal animates ends by itself ([`removing`]).
pub(crate) fn leaves_with_ancestor(surface: &Surface, view: &NshView) -> bool {
    surface.removals.any()
        && !dying(view)
        && !matches!(view.kind(), ViewKind::Modal | ViewKind::HeaderItem)
        && surface.removals.running()
        && ancestor_dying(view)
}

/// Whether `view`'s own removal animates.
fn dying(view: &NshView) -> bool {
    view.state().live.as_ref().is_some_and(|l| l.dying())
}

/// The views whose removal animates, so that a deletion looks at the views
/// around it only while there is one. Whether one still animates is read from
/// the view: ended, put back or deleted, it no longer counts.
#[derive(Default)]
pub(crate) struct Removals(RefCell<Vec<WeakView>>);

impl Removals {
    fn started(&self, view: &NshView) {
        let mut views = self.0.borrow_mut();
        if views.len() == views.capacity() {
            views.retain(Self::animates);
            // As much room as what stays takes, so that the next look at all
            // of them is as many removals away.
            let kept = views.len();
            views.reserve(kept + 1);
        }
        views.push(view.downgrade());
    }

    /// Whether the removal of a view may animate: what [`Self::running`]
    /// costs is spent only then.
    #[inline]
    pub(crate) fn any(&self) -> bool {
        !self.0.borrow().is_empty()
    }

    /// Whether the removal of a view animates.
    pub(crate) fn running(&self) -> bool {
        let mut views = self.0.borrow_mut();
        while let Some(last) = views.last() {
            if Self::animates(last) {
                return true;
            }
            views.pop();
        }
        false
    }

    fn animates(weak: &WeakView) -> bool {
        weak.upgrade().is_some_and(|v| dying(&v))
    }
}

/// True if an ancestor of `view` is animating out (and takes `view` with
/// it).
fn ancestor_dying(view: &NshView) -> bool {
    let mut parent = view.parent_view();
    while let Some(p) = parent {
        if p.state().live.as_ref().is_some_and(|l| l.dying()) {
            return true;
        }
        parent = p.parent_view();
    }
    false
}

/// One frame of `view`'s animations at `now` (ms): what it has left, its
/// next end in seconds ([`Live::deadline`]); done once nothing is left to
/// animate (the frame client is dropped).
fn tick(surface: &Rc<Surface>, view: &NshView, now: f64) -> Next {
    if !view.attached() {
        // Out of the tree: a deleted subtree stops for good (dropping the
        // client releases it); a view only moved out resumes when it is
        // inserted again. Views of a subtree being built (registered, with
        // a parent, not attached yet) go on.
        let id = view.id();
        let registered = surface
            .mounter
            .try_borrow()
            .ok()
            .is_none_or(|m| m.views.get(id).as_ref() == Some(view));
        if !registered || view.parent_view().is_none() {
            let dying = view.state_mut().live.as_deref_mut().is_some_and(|live| {
                live.set_ticking(false);
                live.dying()
            });
            if !registered && dying {
                // Nothing steps its removal any more: it must not be there
                // should the view it is in come back.
                view.unparent();
            }
            return Next::Done;
        }
    }
    // A view deleted inside a deleted subtree leaves with its ancestor
    // instead of fading on its own (deletions arrive in any order, so this
    // is decided once the batch is applied).
    let starting_out = view.state().live.as_ref().is_some_and(|l| l.leaving());
    let inherited = starting_out && ancestor_dying(view);

    let (step, deadline) = {
        let mut s = view.state_mut();
        let s = &mut *s;
        let Some(mut live) = s.live.take() else {
            return Next::Done;
        };
        if inherited {
            live.leave_with_ancestor();
        }
        // Finishing clears `ticking`: returning done drops the frame
        // client.
        let step = live.step(now, &mut s.frame, &mut s.style);
        let deadline = live.deadline(now);
        if !live.idle() {
            s.live = Some(live);
        }
        (step, deadline)
    };

    if step.removed {
        // Taken out as an immediate removal would be (the mounter is
        // borrowed only while a batch is applied, which never ticks).
        match surface.mounter.try_borrow() {
            Ok(mounter) => mounter.detach(surface, view),
            Err(_) => view.unparent(),
        }
        return Next::Done;
    }
    view.moved();
    match deadline {
        _ if step.finished => Next::Done,
        Some(ms) => Next::At(ms / 1000.0),
        // Only what loops forever is left (a spinning keyframe).
        None => Next::Frame,
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        MountItem, NodeId,
        geometry::{Percentage, deg},
    };

    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn extra_applies_before_the_style_transform() {
        let mut extra = Extra::NONE;
        extra.scale = 2.0;
        extra.shift_y = Percentage(-0.25);
        // A style translate by (10, 0): the extra's scale and shift apply
        // to points first, then the translation.
        let m = apply_extra(extra, Mat4::new().translate(10.0, 0.0), 100.0);
        let (x, y) = m.map(1.0, 0.0).unwrap();
        assert!(close(x, 12.0) && close(y, -25.0), "{x} {y}");
        let mut spin = Extra::NONE;
        spin.rotate = deg(90.0);
        let (x, y) = apply_extra(spin, Mat4::new(), 10.0).map(1.0, 0.0).unwrap();
        assert!(close(x, 0.0) && close(y, 1.0), "{x} {y}");
        assert_eq!(apply_extra(Extra::NONE, Mat4::new(), 10.0), Mat4::new());
    }
    fn surface() -> Rc<Surface> {
        Surface::new(nsh_engine::Environment::default())
    }

    fn batch(surface: &Rc<Surface>, items: &[MountItem]) {
        let mut mounter = surface.mounter.borrow_mut();
        for item in items {
            mounter.apply(surface, item);
        }
        mounter.end_batch(surface);
    }

    fn step(surface: &Rc<Surface>, view: &NshView, now: f64) {
        let _ = tick(surface, view, now);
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
                    frame: crate::geom::rect(0.0, 0.0, 20.0, 20.0),
                },
            ]);
        }
        batch(surface, &items);
        [10, 11, 12].map(|id| surface.view(id).expect("the view"))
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
            assert!(!surface.removals.running(), "{order:?}");
        }
    }

    /// Motion reduced meanwhile does not cut the removal short; a view put
    /// back before it ends is deleted at once.
    #[test]
    fn a_late_deletion_follows_what_became_of_the_removal() {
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
    }

    /// A deleted card fades in a panel that leaves at once: it is not there
    /// when the panel comes back.
    #[test]
    fn a_dying_view_does_not_come_back_with_the_view_around_it() {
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
    }
}
