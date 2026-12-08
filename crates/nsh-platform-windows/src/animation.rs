//! The native animation graph on the main thread ([`Animator`]): the frame ticker
//! ticks it, drags and scroll offsets update it, and bound properties are
//! written into the views' [`crate::view::ViewState::anim`].

use std::ops::{Deref, DerefMut};

use nsh_core::{Points, animation::Animator, geometry::Point};

use crate::mount::Mounter;

/// The surface's [`Animator`], writing into this backend's views.
#[derive(Default)]
pub(crate) struct UiAnimation(Animator);

impl Deref for UiAnimation {
    type Target = Animator;

    fn deref(&self) -> &Animator {
        &self.0
    }
}

impl DerefMut for UiAnimation {
    fn deref_mut(&mut self) -> &mut Animator {
        &mut self.0
    }
}

impl UiAnimation {
    /// A scroll view moved: feeds its scroll value.
    pub(crate) fn scrolled(&mut self, id: u32, x: f32, y: f32) -> bool {
        self.0.scrolled(id, Point::new(Points(x), Points(y)))
    }

    /// Scroll view `id` came to rest: true if a snapping value settles.
    pub(crate) fn scroll_ended(&mut self, id: u32) -> bool {
        self.0.scroll_ended(id)
    }

    /// The drag moved by `(tx, ty)` points since it began.
    pub(crate) fn pan_moved(&mut self, id: u32, tx: f32, ty: f32) {
        self.0.pan_moved(id, Point::new(Points(tx), Points(ty)));
    }

    /// Hands `set` the bound native component props that moved, for the
    /// views `has` says hold a made component (the others get theirs once
    /// they do).
    pub(crate) fn write_components(
        &mut self,
        has: impl Fn(u32) -> bool,
        mut set: impl FnMut(u32, &str, nsh_core::animation::AnimatedPropValue),
    ) {
        self.0.write_components(
            |id| has(id).then_some(id),
            |id, name, value| set(id, name, value),
        );
    }

    /// Writes every bound property's current value into its view.
    pub(crate) fn write(&mut self, mounter: &Mounter) {
        enum AnimChange {
            None,
            PureTranslation,
            Moved,
            Changed,
        }

        self.0.write(
            |id| mounter.views.get(id),
            |view, values, canvas| {
                let view = &view;
                let change = {
                    let mut s = view.state_mut();
                    let transform_changed = s.anim.transform != values.transform;
                    let other_changed = s.anim.opacity != values.opacity
                        || s.anim.background != values.background
                        || s.anim.border_color != values.border_color
                        || s.anim.color != values.color;
                    let old_pure = !other_changed
                        && transform_changed
                        && s.transform().is_none_or(|m| m.is_pure_translation());
                    s.anim = values;
                    if !transform_changed && !other_changed {
                        AnimChange::None
                    } else if other_changed {
                        AnimChange::Changed
                    } else if old_pure && s.transform().is_none_or(|m| m.is_pure_translation()) {
                        AnimChange::PureTranslation
                    } else {
                        AnimChange::Moved
                    }
                };
                let any_changed = match change {
                    AnimChange::PureTranslation => {
                        view.set_anim_translating(2);
                        view.moved_translation_only();
                        true
                    }
                    AnimChange::Moved => {
                        view.set_anim_translating(0);
                        if view.has_motion_cache() {
                            crate::render::drop_view_motion_cache(view);
                        }
                        view.moved();
                        true
                    }
                    AnimChange::Changed => {
                        view.set_anim_translating(0);
                        if view.has_motion_cache() {
                            crate::render::drop_view_motion_cache(view);
                        }
                        view.changed();
                        true
                    }
                    AnimChange::None => {
                        let rem = view.anim_translating();
                        if rem > 0 {
                            let next = rem - 1;
                            view.set_anim_translating(next);
                            if next == 0 && view.has_motion_cache() {
                                crate::render::drop_view_motion_cache(view);
                            }
                        }
                        false
                    }
                };
                if any_changed {
                    crate::text_input::animated(view);
                }
                // Only the area the changed slots paint is drawn again.
                match crate::canvas::set_args(view, canvas) {
                    nsh_core::canvas::Damage::Rect(rect) => view.changed_rect(rect),
                    nsh_core::canvas::Damage::All => view.changed(),
                    nsh_core::canvas::Damage::None => {}
                }
                if !canvas.is_empty() {
                    crate::shader::set_args(view, canvas);
                }
            },
        );
    }
}
