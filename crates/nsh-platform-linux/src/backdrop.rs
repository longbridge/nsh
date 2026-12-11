//! `mixBlendMode` and `backdropFilter`: what lies behind a view.
//!
//! A widget's snapshot holds only what it draws itself, so a view that
//! blends with or filters what is behind it draws that picture first: its
//! window's views drawn anew up to it ([`crate::shader`]'s tracing, the
//! one `sample_backdrop` uses, with the view and what is above it left
//! out), as a render node in the root view's coordinates. The node is kept
//! per view ([`READERS`]) and dropped when something that draws behind it
//! changes ([`changed`], called where `sample_backdrop` readers are marked
//! and when a scroll view moves its content): a view that only moves or
//! animates itself keeps it and places it again with its new transform.
//!
//! - `backdropFilter` draws the picture inside the view's rounded box under
//!   its background, through the filters (GSK's blur, color matrices).
//! - `mixBlendMode` makes the view's whole drawing the top of a GSK blend
//!   node whose bottom is the picture over the view's box and its filters'
//!   overflow. `plus-darker` and `plus-lighter` have no GSK blend mode and
//!   draw normally.
//!
//! Inside such a picture another reader draws without its effect (pictures
//! are not nested). The picture is drawn without culling, so a reader over
//! a long scrolling list draws all of its rows again on each scrolled
//! frame; video and web views behind a reader show the frame they had when
//! the picture was drawn. The picture redraws what is behind the view where it
//! blends: with a translucent window behind, that area's alpha counts twice.

use std::cell::RefCell;

use gtk4::{self as gtk, glib, graphene, gsk, prelude::*};
use nsh_core::{BlendMode, Filter};

use crate::view::{NshView, ViewState};

thread_local! {
    /// Views that read what is behind them, with the picture of it in the
    /// root view's coordinates once drawn.
    static READERS: RefCell<Vec<(glib::WeakRef<NshView>, Option<gsk::RenderNode>)>> =
        RefCell::default();
}

/// GSK's blend mode for a CSS one; none for `normal` and the two modes GSK
/// does not have.
fn gsk_mode(mode: BlendMode) -> Option<gsk::BlendMode> {
    Some(match mode {
        BlendMode::Normal | BlendMode::PlusDarker | BlendMode::PlusLighter => return None,
        BlendMode::Multiply => gsk::BlendMode::Multiply,
        BlendMode::Screen => gsk::BlendMode::Screen,
        BlendMode::Overlay => gsk::BlendMode::Overlay,
        BlendMode::Darken => gsk::BlendMode::Darken,
        BlendMode::Lighten => gsk::BlendMode::Lighten,
        BlendMode::ColorDodge => gsk::BlendMode::ColorDodge,
        BlendMode::ColorBurn => gsk::BlendMode::ColorBurn,
        BlendMode::HardLight => gsk::BlendMode::HardLight,
        BlendMode::SoftLight => gsk::BlendMode::SoftLight,
        BlendMode::Difference => gsk::BlendMode::Difference,
        BlendMode::Exclusion => gsk::BlendMode::Exclusion,
        BlendMode::Hue => gsk::BlendMode::Hue,
        BlendMode::Saturation => gsk::BlendMode::Saturation,
        BlendMode::Color => gsk::BlendMode::Color,
        BlendMode::Luminosity => gsk::BlendMode::Luminosity,
    })
}

fn backdrop_filters(state: &ViewState) -> &[Filter] {
    state
        .style
        .effects
        .as_deref()
        .map_or(&[][..], |e| &e.backdrop_filters[..])
}

/// How far the view's own filters spread its drawing past its box.
fn filter_overflow(state: &ViewState) -> f32 {
    let Some(effects) = state.style.effects.as_deref() else {
        return 0.0;
    };
    effects
        .filters
        .iter()
        .map(|f| match *f {
            Filter::Blur(r) => 3.0 * r.0.max(0.0),
            Filter::DropShadow {
                offset_x,
                offset_y,
                blur,
                ..
            } => offset_x.0.abs().max(offset_y.0.abs()) + 3.0 * blur.0.max(0.0),
            _ => 0.0,
        })
        .sum()
}

/// The picture of what is behind `view`, in its root view's coordinates,
/// with the transform from there to the view. None inside another picture
/// or for a root view (nothing of its window is behind it).
fn behind(view: &NshView) -> Option<(gsk::RenderNode, graphene::Matrix)> {
    if crate::shader::tracing() {
        return None;
    }
    let mut root = view.clone();
    while let Some(parent) = root.parent_view() {
        root = parent;
    }
    if root == *view {
        return None;
    }
    let matrix = root.compute_transform(view)?;
    let cached = READERS.with(|r| {
        let mut r = r.borrow_mut();
        r.retain(|(w, _)| w.upgrade().is_some());
        match r.iter().find(|(w, _)| w.upgrade().as_ref() == Some(view)) {
            Some((_, node)) => node.clone(),
            None => {
                r.push((view.downgrade(), None));
                None
            }
        }
    });
    let node = match cached {
        Some(node) => node,
        None => {
            let node = crate::shader::draw_behind(view, &root)?;
            READERS.with(|r| {
                if let Some(entry) = r
                    .borrow_mut()
                    .iter_mut()
                    .find(|(w, _)| w.upgrade().as_ref() == Some(view))
                {
                    entry.1 = Some(node.clone());
                }
            });
            node
        }
    };
    Some((node, matrix))
}

/// Appends `node` (in the root's coordinates) placed by `matrix`.
fn append(snapshot: &gtk::Snapshot, node: &gsk::RenderNode, matrix: &graphene::Matrix) {
    snapshot.save();
    crate::view::apply_transform(snapshot, matrix);
    snapshot.append_node(node);
    snapshot.restore();
}

/// Starts `mixBlendMode`: the picture of what is behind the view is the
/// bottom, what the view draws until [`end_blend`] the top. Returns
/// whether it started.
pub(crate) fn begin_blend(snapshot: &gtk::Snapshot, view: &NshView, state: &ViewState) -> bool {
    let Some(mode) = gsk_mode(state.style.blend_mode) else {
        return false;
    };
    let Some((node, matrix)) = behind(view) else {
        return false;
    };
    let pad = filter_overflow(state);
    snapshot.push_blend(mode);
    snapshot.push_clip(&graphene::Rect::new(
        -pad,
        -pad,
        state.frame.size.width.0 + 2.0 * pad,
        state.frame.size.height.0 + 2.0 * pad,
    ));
    append(snapshot, &node, &matrix);
    snapshot.pop();
    snapshot.pop();
    true
}

/// Ends what [`begin_blend`] started.
pub(crate) fn end_blend(snapshot: &gtk::Snapshot) {
    snapshot.pop();
}

/// Draws `backdropFilter`: the picture of what is behind the view, through
/// its filters, inside its rounded box.
/// `extra` is the view's own transform the snapshot is already under: the
/// picture stays where it is behind the view.
pub(crate) fn draw_filtered(
    snapshot: &gtk::Snapshot,
    view: &NshView,
    state: &ViewState,
    extra: Option<&gsk::Transform>,
) {
    let filters = backdrop_filters(state);
    if filters.is_empty() {
        return;
    }
    let Some((node, matrix)) = behind(view) else {
        return;
    };
    // The blur reads past the box's edges, so its edges keep what is next
    // to them rather than fading.
    let pad: f32 = filters
        .iter()
        .map(|f| match *f {
            Filter::Blur(r) => 3.0 * r.0.max(0.0),
            _ => 0.0,
        })
        .sum();
    crate::decor::push_clip(snapshot, state);
    let pops = crate::decor::push_filter_list(snapshot, filters);
    snapshot.push_clip(&graphene::Rect::new(
        -pad,
        -pad,
        state.frame.size.width.0 + 2.0 * pad,
        state.frame.size.height.0 + 2.0 * pad,
    ));
    snapshot.save();
    if let Some(inverse) = extra.and_then(|t| t.clone().invert().ok()) {
        snapshot.transform(Some(&inverse));
    }
    append(snapshot, &node, &matrix);
    snapshot.restore();
    snapshot.pop();
    for _ in 0..pops {
        snapshot.pop();
    }
    snapshot.pop();
}

/// Something `changed` draws changed: the readers it draws behind drop
/// their picture and draw again.
pub(crate) fn changed(changed: &gtk::Widget) {
    if crate::shader::tracing() {
        return;
    }
    let stale: Vec<NshView> = READERS.with(|r| {
        let mut r = r.borrow_mut();
        r.retain(|(w, _)| w.upgrade().is_some());
        r.iter_mut()
            .filter(|(_, node)| node.is_some())
            .filter_map(|(w, node)| {
                let view = w.upgrade()?;
                crate::shader::is_behind(changed, view.upcast_ref()).then(|| {
                    *node = None;
                    view
                })
            })
            .collect()
    });
    for view in stale {
        view.queue_draw();
    }
}
