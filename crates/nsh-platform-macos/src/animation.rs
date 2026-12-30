//! The native animation graph on the main thread ([`Animator`]): the display link
//! ticks it, drags and scroll offsets update it, and bound properties are
//! written into the views' [`crate::view::ViewState::anim`].

use std::ops::{Deref, DerefMut};

use nsh_core::{
    Points,
    animation::{AnimValues, Animator},
    canvas::Damage,
    geometry::Point,
    scroll::MovedBars,
};

use crate::{mount::Mounter, view::Moved};

/// The surface's [`Animator`], writing into this backend's views.
#[derive(Default)]
pub(crate) struct UiAnimation {
    animator: Animator,
    /// True after a running driver changed any view's transform (`Update::Move`),
    /// so `Surface::write_animations` schedules one coalesced hover/cursor repick
    /// once a driver finishes.
    moved: bool,
}

impl Deref for UiAnimation {
    type Target = Animator;

    fn deref(&self) -> &Animator {
        &self.animator
    }
}

impl DerefMut for UiAnimation {
    fn deref_mut(&mut self) -> &mut Animator {
        &mut self.animator
    }
}

impl UiAnimation {
    /// A scroll view moved: feeds its scroll value.
    pub(crate) fn scrolled(&mut self, id: u32, x: f32, y: f32) -> bool {
        self.animator.scrolled(id, Point::new(Points(x), Points(y)))
    }

    /// Scroll view `id` came to rest: true if a snapping value settles.
    pub(crate) fn scroll_ended(&mut self, id: u32) -> bool {
        self.animator.scroll_ended(id)
    }

    /// The drag moved by `(tx, ty)` points since it began.
    pub(crate) fn pan_moved(&mut self, id: u32, tx: f32, ty: f32) {
        self.animator
            .pan_moved(id, Point::new(Points(tx), Points(ty)));
    }

    /// Hands `set` the bound native component props that moved, for the
    /// views `has` says hold a made component (the others get theirs once
    /// they do).
    pub(crate) fn write_components(
        &mut self,
        has: impl Fn(u32) -> bool,
        mut set: impl FnMut(u32, &str, nsh_core::animation::AnimatedPropValue),
    ) {
        self.animator.write_components(
            |id| has(id).then_some(id),
            |id, name, value| set(id, name, value),
        );
    }

    /// Consumes whether any running driver moved a view's transform since the
    /// last settled repick.
    pub(crate) fn take_moved(&mut self) -> bool {
        std::mem::replace(&mut self.moved, false)
    }

    /// Writes every dirty bound property's current value into its view;
    /// `bars` gets the views it moves that hold scroll views.
    /// Whether one of the views that changed is an input or holds one, whose
    /// pad may have to follow (`crate::text_input::sync`).
    pub(crate) fn write(&mut self, mounter: &Mounter, bars: &mut MovedBars) -> bool {
        let mut any_moved = false;
        let mut over_inputs = false;
        self.animator.write_dirty(
            |id| mounter.views.get(&id),
            |view, values, canvas| {
                let update = {
                    let mut s = view.state_mut();
                    let update = Update::between(s.anim(), &values);
                    s.set_anim(values);
                    over_inputs |= update != Update::None && s.input_count != 0;
                    update
                };
                match update {
                    Update::None => {}
                    Update::Move { redraw, .. } | Update::Restyle { redraw } => {
                        if let Update::Move { recolor, .. } = update {
                            any_moved = true;
                            let changed = if recolor {
                                Moved::Any
                            } else {
                                Moved::Transform
                            };
                            view.moved_among(&mounter.views, changed);
                            if view.scroll_count() > 0 {
                                bars.bound_moved(view.id());
                            }
                        } else {
                            view.restyle();
                        }
                        // A leaf's box draws no animated color (#2066).
                        view.settle_leaf();
                        if redraw {
                            view.redraw();
                        }
                        crate::text_input::animated(view);
                    }
                }
                if !canvas.is_empty() {
                    crate::shader::set_args(view, canvas);
                    let damage = crate::canvas::set_args(view, canvas);
                    // A panned canvas's layer moves with the pan, before
                    // any of it is drawn again.
                    view.shift_canvas();
                    if damage != Damage::None {
                        mounter.draw_when_shown(view, damage);
                    }
                }
            },
        );
        if any_moved && (self.animator.animating() || !self.animator.finished.is_empty()) {
            self.moved = true;
        }
        over_inputs
    }
}

/// What a view does with new animated values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Update {
    /// They did not change.
    None,
    /// The transform changed: the view is placed again (with its opacity),
    /// and decorated again if a color of its box changed too (`recolor`).
    Move { redraw: bool, recolor: bool },
    /// Opacity, background or border changed: its layers take them.
    Restyle { redraw: bool },
}

impl Update {
    /// Only the text color reaches what a view draws (`redraw`). A fade or
    /// a background tween must not draw a canvas or text again each frame:
    /// a canvas painted that often moves onto Core Animation's drawing
    /// threads (`canvas.rs`), which holds tens of megabytes of graphics
    /// memory for the process.
    fn between(old: &AnimValues, new: &AnimValues) -> Update {
        let redraw = old.color != new.color;
        if old.transform != new.transform {
            let recolor = old.background != new.background || old.border_color != new.border_color;
            Update::Move { redraw, recolor }
        } else if old != new {
            Update::Restyle { redraw }
        } else {
            Update::None
        }
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::Color;

    use super::*;

    /// `AnimValues` is non-exhaustive: built from the default here.
    fn values(f: impl FnOnce(&mut AnimValues)) -> AnimValues {
        let mut v = AnimValues::default();
        f(&mut v);
        v
    }

    #[test]
    fn a_fade_restyles_without_drawing_again() {
        let old = AnimValues::default();
        let faded = values(|v| v.opacity = Some(0.6));
        assert_eq!(
            Update::between(&old, &faded),
            Update::Restyle { redraw: false }
        );
        let tinted = values(|v| {
            v.opacity = Some(0.6);
            v.background = Some(Color(0xff0000ff));
            v.border_color = Some(Color(0x00ff00ff));
        });
        assert_eq!(
            Update::between(&faded, &tinted),
            Update::Restyle { redraw: false }
        );
        assert_eq!(Update::between(&tinted, &tinted), Update::None);
    }

    #[test]
    fn a_text_color_draws_again() {
        let old = AnimValues::default();
        let recolored = values(|v| v.color = Some(Color(0x336699ff)));
        assert_eq!(
            Update::between(&old, &recolored),
            Update::Restyle { redraw: true }
        );
        let moved = values(|v| {
            v.color = Some(Color(0x336699ff));
            v.transform[0] = Some(4.0);
        });
        assert_eq!(
            Update::between(&recolored, &moved),
            Update::Move {
                redraw: false,
                recolor: false
            }
        );
        let both = values(|v| {
            v.color = Some(Color(0x000000ff));
            v.transform[0] = Some(4.0);
        });
        assert_eq!(
            Update::between(&recolored, &both),
            Update::Move {
                redraw: true,
                recolor: false
            }
        );
        let filled = values(|v| {
            v.background = Some(Color(0x000000ff));
            v.transform[0] = Some(4.0);
        });
        assert_eq!(
            Update::between(&old, &filled),
            Update::Move {
                redraw: false,
                recolor: true
            }
        );
    }
}
