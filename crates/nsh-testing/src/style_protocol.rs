use nsh_dev::protocol::{ViewBoxShadow, ViewStyle};

pub(crate) fn snapshot(source: crate::screen::ViewStyle) -> ViewStyle {
    let mut style = ViewStyle::default();
    style.background_color = source.background_color;
    style.opacity = source.opacity;
    style.effective_opacity = source.effective_opacity;
    style.corner_radii = source.corner_radii.map(|radius| radius.0);
    style.border_widths = source.border_widths.map(|width| width.0);
    style.border_colors = source.border_colors;
    if let Some(transition) = source.transition {
        style.transition_duration = Some(clean_zero(transition.duration));
        style.transition_delay = Some(clean_zero(transition.delay));
        style.transition_timing_function = Some(format_transition_timing_function(transition));
        style.transition_property = Some(format_transition_property(transition.properties));
    }
    style
}

pub(crate) fn view_style(
    (source, shadows): (crate::screen::ViewStyle, &[nsh_core::BoxShadow]),
) -> ViewStyle {
    let mut style = snapshot(source);
    style.box_shadow = shadows
        .iter()
        .map(|shadow| {
            let mut layer = ViewBoxShadow::default();
            layer.x = shadow.offset_x.0;
            layer.y = shadow.offset_y.0;
            layer.blur = shadow.blur.0;
            layer.spread = shadow.spread.0;
            layer.color = shadow.color.0;
            layer.inset = shadow.inset;
            layer
        })
        .collect();
    style
}

fn clean_zero(value: f32) -> f32 {
    if value == 0.0 { 0.0 } else { value }
}

fn format_transition_timing_function(transition: nsh_core::Transition) -> String {
    if let Some(spring) = transition.spring {
        format!(
            "spring({}, {}, {})",
            clean_zero(spring.stiffness),
            clean_zero(spring.damping),
            clean_zero(spring.mass),
        )
    } else {
        let [x1, y1, x2, y2] = transition.easing.map(clean_zero);
        format!("cubic-bezier({x1}, {y1}, {x2}, {y2})")
    }
}

fn format_transition_property(props: nsh_core::TransitionProps) -> String {
    use nsh_core::TransitionProps;
    if props.0 == 0 {
        return String::from("none");
    }
    if props.0 == TransitionProps::ALL {
        return String::from("all");
    }
    let mut parts = Vec::new();
    for (bit, name) in [
        (TransitionProps::COLORS, "colors"),
        (TransitionProps::OPACITY, "opacity"),
        (TransitionProps::TRANSFORM, "transform"),
        (TransitionProps::SHADOW, "shadow"),
        (TransitionProps::SHAPE, "shape"),
        (TransitionProps::CLIP_PATH, "clip-path"),
        (TransitionProps::MASK, "mask-image"),
        (TransitionProps::FILTER, "filter"),
    ] {
        if props.has(bit) {
            parts.push(name);
        }
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use nsh_core::{Points, Transition, TransitionProps, element::Spring};

    use super::*;

    fn empty_screen_style(transition: Option<Transition>) -> crate::screen::ViewStyle {
        crate::screen::ViewStyle {
            background_color: None,
            opacity: 1.0,
            effective_opacity: 1.0,
            corner_radii: [Points::ZERO; 4],
            border_widths: [Points::ZERO; 4],
            border_colors: [0; 4],
            transition,
        }
    }

    #[test]
    fn omits_transition_fields_when_unset() {
        let wire = snapshot(empty_screen_style(None));
        assert_eq!(wire.transition_duration, None);
        assert_eq!(wire.transition_delay, None);
        assert_eq!(wire.transition_timing_function, None);
        assert_eq!(wire.transition_property, None);
    }

    #[test]
    fn formats_cubic_bezier_delay_and_property_groups() {
        let mut transition = Transition::default();
        transition.duration = 140.0;
        transition.delay = 25.0;
        transition.easing = [0.2, -0.0, 0.0, 1.0];
        transition.properties =
            TransitionProps(TransitionProps::OPACITY | TransitionProps::TRANSFORM);

        let wire = snapshot(empty_screen_style(Some(transition)));
        assert_eq!(wire.transition_duration, Some(140.0));
        assert_eq!(wire.transition_delay, Some(25.0));
        assert_eq!(
            wire.transition_timing_function.as_deref(),
            Some("cubic-bezier(0.2, 0, 0, 1)")
        );
        assert_eq!(
            wire.transition_property.as_deref(),
            Some("opacity, transform")
        );
    }

    #[test]
    fn formats_spring_without_substituting_settle_duration() {
        let mut transition = Transition::default();
        transition.duration = 0.0;
        transition.delay = 15.0;
        transition.spring = Some(Spring {
            stiffness: 620.0,
            damping: 36.0,
            mass: 1.5,
            ..Spring::default()
        });
        transition.properties = TransitionProps(TransitionProps::TRANSFORM);

        let wire = snapshot(empty_screen_style(Some(transition)));
        assert_eq!(wire.transition_duration, Some(0.0));
        assert_eq!(wire.transition_delay, Some(15.0));
        assert_eq!(
            wire.transition_timing_function.as_deref(),
            Some("spring(620, 36, 1.5)")
        );
        assert_eq!(wire.transition_property.as_deref(), Some("transform"));
    }

    #[test]
    fn formats_all_none_and_every_property_group() {
        assert_eq!(format_transition_property(TransitionProps(0)), "none");
        assert_eq!(
            format_transition_property(TransitionProps(TransitionProps::ALL)),
            "all"
        );
        assert_eq!(
            format_transition_property(TransitionProps(
                TransitionProps::COLORS
                    | TransitionProps::OPACITY
                    | TransitionProps::TRANSFORM
                    | TransitionProps::SHADOW
                    | TransitionProps::SHAPE
                    | TransitionProps::CLIP_PATH
                    | TransitionProps::MASK
            )),
            "colors, opacity, transform, shadow, shape, clip-path, mask-image"
        );
        assert_eq!(
            format_transition_property(TransitionProps(TransitionProps::FILTER)),
            "filter"
        );
    }
}
