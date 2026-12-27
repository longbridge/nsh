//! The keyboard focus on the links in a text ([`TextLink::focus_stop`]):
//! Tab stops at them after their text, in text order, and Return and Space
//! press the one with the focus ([`crate::input`]).
//!
//! A link has no view. Its text view is the first responder for it and
//! knows which link that is ([`NshView::focused_link`]), so each window
//! keeps its own. Most texts are only a layer in their parent's
//! ([`NshView::is_leaf_layer`]), which AppKit's key view loop does not have
//! and which cannot be a first responder: one with such links becomes a
//! view as Tab comes to it ([`settle`]), not before, so that a page full of
//! links costs nothing until then and never all of them at once.

use std::rc::Rc;

use block2::StackBlock;
use nsh_core::{
    CornerRadii, EventKind, EventMask, EventPayload, NodeId, Points, TextLink,
    tailwind::state::FOCUSED,
};
use objc2::rc::Retained;
use objc2_app_kit::{NSAppearanceCustomization, NSColor, NSView, NSWindow};
use objc2_core_foundation::{CFRetained, CGFloat};
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_quartz_core::CAShapeLayer;

use crate::{
    surface::Surface,
    view::{NshView, ViewState},
};

/// What Tab stops at in a view of ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The view itself.
    View,
    /// A link of its text.
    Link(NodeId),
}

/// Whether the keyboard reaches `view`'s text, as
/// [`crate::input::is_key_stop`] has it for a view.
fn reachable(view: &NshView) -> bool {
    !view.state().props().accessibility.state.disabled
        && view.can_target()
        && !view.ns().isHiddenOrHasHiddenAncestor()
        && view.seen_by_keys()
}

/// Whether Tab stops at `link` of the text in `state`, some of whose
/// characters show then: `numberOfLines` can cut it away, and a text that
/// comes in word by word hides those to come.
fn is_stop(state: &ViewState, link: &TextLink) -> bool {
    link.focus_stop && !crate::text::drawn_boxes(state, link.start, link.end).is_empty()
}

/// The links of `view`'s text Tab stops at now, in text order, one inside
/// another after the one around it.
fn links(view: &NshView) -> Vec<TextLink> {
    let mut links: Vec<TextLink> = {
        let Some(state) = view.try_state() else {
            return Vec::new();
        };
        let Some(drawn) = state.text.as_ref() else {
            return Vec::new();
        };
        let all = drawn.text.links.iter();
        all.filter(|link| is_stop(&state, link)).copied().collect()
    };
    if links.is_empty() || !reachable(view) {
        return Vec::new();
    }
    links.sort_by_key(|link| (link.start, std::cmp::Reverse(link.end)));
    links
}

/// The stops of Tab in `view`, in order: itself, if it is one, then the
/// links of its text.
fn stops(view: &NshView) -> Vec<Stop> {
    let own = crate::input::is_key_stop(view).then_some(Stop::View);
    let links = links(view).into_iter().map(|link| Stop::Link(link.node));
    own.into_iter().chain(links).collect()
}

/// What Tab stops at first as it comes to `view` (Shift+Tab, `backward`:
/// from behind it).
pub(crate) fn reached(view: &NshView, backward: bool) -> Option<Stop> {
    let stops = stops(view);
    if backward {
        stops.last()
    } else {
        stops.first()
    }
    .copied()
}

/// The stop of `view` that has the focus, if the view does.
pub(crate) fn focused_stop(view: &NshView) -> Stop {
    view.focused_link().map_or(Stop::View, Stop::Link)
}

/// The stop of `view` next to the one in it with the focus.
pub(crate) fn beside(view: &NshView, backward: bool) -> Option<Stop> {
    let stops = stops(view);
    let at = stops.iter().position(|stop| *stop == focused_stop(view))?;
    let next = if backward { at.checked_sub(1)? } else { at + 1 };
    stops.get(next).copied()
}

/// The stop of `view`, which has the focus, that Tab comes to again after
/// all of its window found no other.
pub(crate) fn around(view: &NshView, backward: bool) -> Option<Stop> {
    reached(view, backward).filter(|stop| *stop != focused_stop(view))
}

/// Whether Tab stops at `stop` of `view`: it can have the focus.
pub(crate) fn takes(view: &NshView, stop: Stop) -> bool {
    let Stop::Link(node) = stop else {
        return crate::input::is_key_stop(view);
    };
    let there = view.try_state().is_some_and(|state| {
        let links = state.text.iter().flat_map(|drawn| drawn.text.links.iter());
        links
            .filter(|link| link.node == node)
            .any(|link| is_stop(&state, link))
    });
    there && reachable(view)
}

/// What the link of `view` that has the focus listens to.
pub(crate) fn focused_events(view: &NshView) -> Option<EventMask> {
    let focused = view.focused_link()?;
    let state = view.try_state()?;
    let links = &state.text.as_ref()?.text.links;
    links
        .iter()
        .find(|link| link.node == focused)
        .map(|link| link.events)
}

/// As Tab comes to `view` from `from`: makes views of the leaves of `view`
/// with links to stop at. Whether it made any: AppKit's key view loop has
/// them once it is made again.
///
/// Also among the leaves of the views around `view`, up to one that `from`
/// is in too, where it was done before: a table's row can have leaves beside
/// its views ([`NshView::mixed_children`]). With no `from`, where Tab
/// starts, of all the views around it. Only where the focus can go (`within`)
/// and where Tab stops then: each view made here has the loop read again.
pub(crate) fn settle(
    surface: &Surface,
    view: &NSView,
    from: Option<&NSView>,
    within: impl Fn(&NSView) -> bool,
) -> bool {
    // A batch being applied puts the leaves in their places itself.
    if surface.mounter.try_borrow().is_err() {
        return false;
    }
    let mut made = false;
    let mut at = Some(Retained::from(view));
    while let Some(host) = at.filter(|host| from.is_none_or(|from| !from.isDescendantOf(host))) {
        // A leaf is in no hidden view, though its parent can be (a screen
        // under another).
        if let Some(leaves) = NshView::from_ns(&host).filter(NshView::has_leaves)
            && within(&host)
            && !host.isHiddenOrHasHiddenAncestor()
        {
            made |= settle_leaves(&leaves);
        }
        at = crate::view::superview(&host);
    }
    made
}

/// [`settle`] among the leaves of `host`. Of a box (a row, a table's cell) it
/// makes a view of the box alone: Tab comes to it next, and then to its own
/// leaves. A list of rows, all of which become views with the first, has the
/// text of one row made and not of all.
fn settle_leaves(host: &NshView) -> bool {
    let mut made = false;
    for leaf in host.leaf_children() {
        // Its sibling leaves can have become views with one before.
        if leaf.is_leaf_layer() && has_links(&leaf) {
            crate::surface::quiet(|| leaf.materialize_cell());
            made = true;
        }
    }
    made
}

/// Whether Tab stops at a link of `leaf`, or of a leaf in its box.
fn has_links(leaf: &NshView) -> bool {
    if leaf.has_leaves() {
        leaf.leaf_children().iter().any(has_links)
    } else {
        !links(leaf).is_empty()
    }
}

/// Moves the keyboard focus of `window` to `stop` of `view`; whether it did.
pub(crate) fn move_to(window: &NSWindow, view: &NSView, stop: Stop) -> bool {
    let text = NshView::from_ns(view);
    let Some(text) = text.filter(|text| stop != Stop::View || text.focused_link().is_some()) else {
        return crate::popup::make_first_responder(window, Some(view));
    };
    let link = match stop {
        Stop::View => None,
        Stop::Link(link) => Some(link),
    };
    if !crate::input::has_key_focus(&text) {
        // First: it takes the focus for a link alone, and says for which as
        // it becomes the first responder.
        text.focus_link(link);
        let taken = crate::popup::make_first_responder(window, Some(view));
        if !taken {
            text.focus_link(None);
        }
        return taken;
    }
    // Within the text AppKit's first responder stays as it is.
    let Some(surface) = text.surface() else {
        return false;
    };
    report(&surface, &text, focused_stop(&text), false);
    text.focus_link(link);
    focused(&surface, &text, stop);
    crate::access::text_spans::focus_moved(&text);
    true
}

/// `stop` of `view` took (`on`) or lost the keyboard focus.
fn report(surface: &Surface, view: &NshView, stop: Stop, on: bool) {
    let node = match stop {
        Stop::View => {
            crate::input::set_state(surface, view, FOCUSED, on);
            view.id()
        }
        // No view holds the states of a link: it is focused or it is not.
        Stop::Link(link) => {
            surface.control(|c| c.set_states(link, if on { FOCUSED } else { 0 }));
            link
        }
    };
    let kind = if on {
        EventKind::Focus
    } else {
        EventKind::Blur
    };
    surface.event(node, kind, EventPayload::None);
}

/// `stop` of `view` took the keyboard focus, for a link or from one: it
/// scrolls into view, as a view that takes it does.
pub(crate) fn focused(surface: &Rc<Surface>, view: &NshView, stop: Stop) {
    report(surface, view, stop, true);
    if crate::view::pressing(surface.mtm) || crate::input::focusing_in_place() {
        return;
    }
    if stop == Stop::View {
        crate::scroll::reveal(surface, view);
    } else if let Some(ring) = ring(view) {
        let around = crate::decor::inset(CGPath::bounding_box(Some(&ring)), -RING / 2.0);
        crate::scroll::reveal_rect(surface, view, around);
    }
}

/// `link` of `view` lost the keyboard focus.
pub(crate) fn blurred(surface: &Surface, view: &NshView, link: NodeId) {
    report(surface, view, Stop::Link(link), false);
}

/// How wide the ring around a link with the focus is, about AppKit's own.
const RING: CGFloat = 3.0;

/// The middle line (`view`'s coordinates) of the ring around its link with
/// the keyboard focus: around the link's characters on each line, as one
/// shape where two lines' meet. It stays in a text that clips, which would
/// cut it.
fn ring(view: &NshView) -> Option<CFRetained<CGPath>> {
    let (focused, state) = view.focused_link().zip(view.try_state())?;
    let links = &state.text.as_ref()?.text.links;
    let link = links.iter().find(|link| link.node == focused)?;
    let path = CGMutablePath::new();
    for characters in crate::text::drawn_boxes(&state, link.start, link.end) {
        let mut outer = crate::decor::inset(characters, -RING);
        if state.clips() {
            let Some(shown) = crate::native::intersect(outer, view.ns().bounds()) else {
                continue;
            };
            outer = shown;
        }
        let middle = crate::decor::inset(outer, RING / 2.0);
        let radius = RING
            .min(middle.size.width / 2.0)
            .min(middle.size.height / 2.0);
        let corners = CornerRadii::all(Points(radius as f32));
        crate::decor::add_rounded(&path, middle, corners, false);
    }
    CGPath::new_copy_by_normalizing(Some(&path), false)
}

/// Draws the ring around the link of `view` that has the keyboard focus, or
/// takes it away with the focus. The app has no view there to give a look of
/// its own, and `focus:` on a link's text can go unseen. A layer of the
/// text's own: it scrolls, moves and fades with it.
pub(crate) fn sync_ring(view: &NshView) {
    let path = ring(view);
    let Some(state) = view.try_state() else {
        return;
    };
    let Some(drawn) = state.text.as_ref() else {
        return;
    };
    let mut ring = drawn.link_ring.borrow_mut();
    if path.is_none() && ring.is_none() {
        return;
    }
    crate::surface::quiet(|| {
        let Some((path, host)) = path.zip(view.with_body(NSView::layer)) else {
            if let Some(ring) = ring.take() {
                ring.removeFromSuperlayer();
            }
            return;
        };
        let ring = ring.get_or_insert_with(|| {
            let ring = CAShapeLayer::new();
            ring.setZPosition(crate::visual::OUTLINE_Z);
            ring.setFillColor(None);
            ring.setLineWidth(RING);
            host.addSublayer(&ring);
            ring
        });
        ring.setPath(Some(&path));
        // Dynamic: it resolves in the current drawing appearance.
        let color = StackBlock::new(|| {
            ring.setStrokeColor(Some(&NSColor::keyboardFocusIndicatorColor().CGColor()));
        });
        view.ns()
            .effectiveAppearance()
            .performAsCurrentDrawingAppearance(&color);
    });
}
