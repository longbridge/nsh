//! Direct2D regression tests for text inside a scaling view.

use nsh_core::{TextEngine, Transform};

use super::*;

const ZOOMS: &[f32] = &[
    1.05, 1.02, 1.015, 1.012, 1.011, 1.01, 1.008, 1.0075, 1.007, 1.0065, 1.006, 1.005, 1.0048,
    1.0046, 1.0044, 1.0042, 1.004, 1.003, 1.002, 1.0015, 1.0014, 1.0013, 1.0012, 1.0011, 1.001,
    1.0005, 1.0001, 1.0, 0.9999, 1.0, 1.0001, 1.0, 0.85, 1.0, 1.05, 1.02, 1.04, 1.0,
];

/// Scales `view` as a running animation of a bound scale does.
fn bind_scale(view: &NshView, zoom: f32) {
    let mut transform = Transform::IDENTITY;
    transform.push(TransformKind::Scale, 1.0);
    let mut state = view.state_mut();
    state.style.transform = transform;
    state.anim.transform[0] = Some(zoom);
    state.anim_scaling = true;
}

fn center_y(pixels: &[u8], width: u32, rows: std::ops::Range<u32>) -> f64 {
    let mut ink = 0.0;
    let mut y = 0.0;
    for row in rows {
        for col in 0..width {
            let w = f64::from(255 - pixels[((row * width + col) * 4) as usize]);
            ink += w;
            y += w * f64::from(row);
        }
    }
    assert!(ink > 0.0);
    y / ink
}

#[test]
fn text_scale_keeps_fractional_origins_continuous() {
    let Ok(gfx) = gfx::get() else { return };
    let engine = crate::text::DWriteTextEngine::new(crate::text::ui_family());
    // 16 points is a whole number of pixels at every scale below. Direct2D
    // draws the glyphs of a half pixel size (14 points at 125% or 175%) up to
    // half a pixel off as soon as the scale leaves 1, wherever the line is.
    let (text, layout, measured) = make_text_fixture(
        "This is a local preview. Nothing will be sent.\nNeither command is the default button.",
        16.0,
    );
    let lines = engine.lines(&layout);
    assert_eq!(lines.len(), 2);
    for dpi in [1.0, 1.25, 1.5, 1.75, 2.0] {
        let size = ((400.0 * dpi) as u32, (128.0 * dpi) as u32);
        let surface = Surface::new(Default::default());
        surface.resized(size, dpi);
        surface.root.state_mut().style.background_color = Color::rgba(255, 255, 255, 255);
        let card = view(
            Some(&surface.root),
            2,
            ViewKind::View,
            rect(0.0, 0.0, 400.0, 128.0),
        );
        let add = |id, x, y, text, layout, size: Size<Points>| {
            let v = view(
                Some(&card),
                id,
                ViewKind::Text,
                rect(x, y, size.width.0, size.height.0),
            );
            crate::text::set(&v, text, layout, Bounds::new(Point::default(), size));
            v
        };
        // Match the first baseline-to-pivot distance of the two-line dialog.
        let y = 64.0 - 36.339 / 1.5 - lines[0].ascender.0;
        let body = add(3, 20.3, y, &text, &layout, measured);
        let (small, small_layout, small_size) = make_text_fixture("Small text 中文", 12.0);
        add(
            4,
            (400.0 - small_size.width.0) / 2.0,
            88.25,
            &small,
            &small_layout,
            small_size,
        );
        let into = opaque_target_at(&gfx, size, dpi);
        let render = |zoom| {
            bind_scale(&card, zoom);
            draw_into_for_test(&surface, &gfx, &into, dpi).unwrap();
            read_opaque(&gfx, &into, size)
        };
        let resting = render(1.0);
        let split = ((y + lines[1].y.0) * dpi).round() as u32;
        let centers = |pixels: &[u8]| {
            [
                center_y(pixels, size.0, 0..split),
                center_y(pixels, size.0, split..(76.0 * dpi) as u32),
            ]
        };
        let mut previous = centers(&resting);
        let mut prior = resting.clone();
        let width = size.0 as usize;
        let right = resting
            .chunks_exact(4 * width)
            .take(split as usize)
            .filter_map(|row| row.as_chunks::<4>().0.iter().rposition(|p| p[0] < 255))
            .max()
            .unwrap();
        let mut last = 1.0_f32;
        for &zoom in ZOOMS {
            let pixels = render(zoom);
            if zoom == 1.0 {
                assert!(pixels == resting);
            }
            let current = centers(&pixels);
            // At most 0.4 px of geometric motion from the center to either edge.
            if (zoom - last).abs() * 200.0 * dpi <= 0.4 {
                let spacing = current[1] - current[0];
                let expected = (previous[1] - previous[0]) * f64::from(zoom / last);
                assert!(
                    (spacing - expected).abs() < 0.5,
                    "dpi={dpi} {last} -> {zoom}: spacing {spacing}, expected {expected}"
                );
                for (y, py) in current.into_iter().zip(previous) {
                    assert!(
                        (y - py).abs() < 0.5,
                        "dpi={dpi} {last} -> {zoom}: {py} -> {y}"
                    );
                }
                // Compare the last word against its neighbors. A centroid over
                // the whole line is sensitive to ink changes far from the word.
                let error = |offset: isize| {
                    let mut sum = 0_i64;
                    for row in 0..split as usize {
                        for col in right - (32.0 * dpi) as usize..=right + 4 {
                            let i = row * width + col;
                            let delta = i64::from(prior[i * 4])
                                - i64::from(pixels[i.checked_add_signed(offset).unwrap() * 4]);
                            sum += delta * delta;
                        }
                    }
                    sum
                };
                assert!(
                    error(0) < error(-1).min(error(1)),
                    "dpi={dpi} {last} -> {zoom}"
                );
            }
            prior = pixels;
            previous = current;
            last = zoom;
        }
        // Reproduce all three measured threshold crossings independently of
        // the machine's font metrics and default line spacing.
        if dpi == 1.5 {
            for (distance, from, to) in [
                (23.339, 1.007, 1.0065),
                (36.339, 1.0046, 1.0044),
                (8.4072, 1.012, 1.011),
            ] {
                let top = 64.0 - distance / dpi - lines[0].ascender.0;
                body.state_mut().frame.origin.y = Points(top);
                let end = ((top + lines[1].y.0) * dpi).round() as u32;
                let at = |z| center_y(&render(z), size.0, 0..end);
                let start = at(from);
                let dy = at(to) - start;
                assert!(dy.abs() < 0.5, "{from} -> {to}: {dy} px");
            }
        }
    }
}

#[test]
fn text_scale_reference_preserves_placement_and_translation() {
    let card = view(None, 2, ViewKind::View, rect(0.0, 0.0, 548.0, 320.0));
    let parent = Mat4::new().translate(80.25, 99.75);
    let place = Mat4::new().translate(0.75, 0.25);
    let child = Mat4::new().translate(24.125, -3.375);
    for &zoom in ZOOMS {
        let mut style = Transform::IDENTITY;
        style.push(TransformKind::TranslateX, 0.375);
        style.push(TransformKind::ScaleX, 1.0);
        style.push(TransformKind::TranslateY, -0.25);
        style.push(TransformKind::ScaleY, 1.0);
        card.state_mut().style.transform = style;
        card.state_mut().anim.transform[1] = Some(zoom);
        card.state_mut().anim.transform[3] = Some(2.0 - zoom);
        card.state_mut().anim_scaling = true;
        let state = card.state();
        let t = state.transform().unwrap();
        assert_eq!(t.placed(&place), Mat4::mul(&t, &place));
        let world = t.then(&place).then(&parent);
        let origin = text_reference(None, &state, &parent, &place, Some(&t));
        let at = |scale, origin| Upright { scale, origin };
        assert_eq!(
            origin.or(world.upright()),
            Some(at((1.0, 1.0), (81.375, 99.75)))
        );
        let nested = text_reference(origin, &state, &world, &child, Some(&t));
        let actual = t.then(&child).then(&world);
        assert_eq!(
            nested.or(actual.upright()),
            Some(at((1.0, 1.0), (105.875, 96.125)))
        );
    }
    for (kind, value) in [
        (TransformKind::Rotate, 30.0),
        (TransformKind::SkewX, 10.0),
        (TransformKind::ScaleX, -1.0),
    ] {
        let mut style = Transform::IDENTITY;
        style.push(kind, value);
        card.state_mut().style.transform = style;
        let state = card.state();
        assert!(
            text_reference(
                Some(Upright::IDENTITY),
                &state,
                &parent,
                &place,
                state.transform().as_ref()
            )
            .is_none()
        );
    }
}

#[test]
fn a_scale_that_stands_still_keeps_its_text_on_device_pixels() {
    let place = Mat4::new().translate(0.75, 0.25);
    let card = view(None, 2, ViewKind::View, rect(0.0, 0.0, 200.0, 80.0));
    let mut style = Transform::IDENTITY;
    style.push(TransformKind::Scale, 0.8);
    card.state_mut().style.transform = style;
    let still = card.state().transform();
    let reference = |inherited| {
        let state = card.state();
        text_reference(
            inherited,
            &state,
            &Mat4::new(),
            &place,
            state.transform().as_ref(),
        )
    };
    assert!(reference(None).is_none());
    // Inside a scale that moves, its own stays in what text aligns to.
    let inside = reference(Some(Upright::IDENTITY)).unwrap();
    assert_eq!(inside.scale.0, 0.8);
    // A color transition moves no scale.
    let surface = Surface::new(Default::default());
    let restyle = |change: &dyn Fn(&mut nsh_core::ViewStyle)| {
        let old = (*card.state().style).clone();
        change(&mut card.state_mut().style);
        crate::transition::style_changed(&surface, &card, &old);
    };
    let mut transition = nsh_core::Transition::default();
    transition.duration = 1000.0;
    card.state_mut().style.transition = Some(transition);
    restyle(&|style| style.background_color = Color::BLACK);
    assert!(card.state().live.is_some());
    assert!(reference(None).is_none());
    // A transition of the scale does: text aligns as at its target.
    let to = |scale| {
        restyle(&|style: &mut nsh_core::ViewStyle| {
            style.transform = Transform::IDENTITY;
            style.transform.push(TransformKind::Scale, scale);
        });
        assert_eq!(card.state().transform(), still);
        reference(None).unwrap().scale.0
    };
    assert_eq!(to(1.0), 1.0);
    assert_eq!(to(1.5), 1.5);
}

/// The scale of a view a driver runs is moving until the driver stops, also
/// while another one keeps the frames coming.
#[test]
fn a_bound_scale_moves_only_while_its_driver_runs() {
    use nsh_core::{
        MountBatch, MountItem, ROOT_ID,
        animation::{AnimationOp, AnimationProp, Driver, Easing},
    };
    let surface = Surface::new(Default::default());
    let mut style = nsh_core::ViewStyle::default();
    style.transform.push(TransformKind::Scale, 1.0);
    let start = |node, animation, to, duration_ms| {
        MountItem::Animation(AnimationOp::Start {
            node,
            animation,
            driver: Driver::Timing {
                to,
                duration_ms,
                easing: Easing::Linear,
                delay_ms: 0.0,
                frame_rate: None,
            },
        })
    };
    let mut items = Vec::new();
    for (id, node) in [(2, 10), (3, 11)] {
        items.extend([
            MountItem::Animation(AnimationOp::CreateValue { node, value: 1.0 }),
            MountItem::Create {
                id,
                kind: ViewKind::View,
            },
            MountItem::Insert {
                parent: ROOT_ID,
                child: id,
                before: None,
            },
            MountItem::ViewStyle {
                id,
                style: Box::new(style.clone()),
            },
            MountItem::AnimationBindings {
                id,
                bindings: vec![(AnimationProp::Transform(0), node)],
            },
        ]);
    }
    items.extend([start(10, 1, 1.5, 100.0), start(11, 2, 2.0, 300.0)]);
    surface.apply_for_test(&MountBatch { items });
    let at = |time| {
        surface.anim.borrow_mut().tick(time);
        surface.write_animations();
        [2, 3].map(|id| surface.view(id).unwrap().state().anim_scaling)
    };
    at(10.0);
    assert_eq!(at(10.05), [true, true]);
    at(10.1);
    at(10.15);
    assert_eq!(at(10.2), [false, true]);
    let view = surface.view(2).unwrap();
    assert!(view.state().transform().is_some());
    assert!(view.state().resting_scale().is_none());
    assert_eq!(at(10.3), [false, false]);
    surface.stop();
}
