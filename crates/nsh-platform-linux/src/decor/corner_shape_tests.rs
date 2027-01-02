//! Native regression coverage for shared corner-shape decoration paths.

use std::sync::Arc;

use super::*;
use crate::{gtk_test, view::NshView};

fn render(renderer: &gsk::Renderer, draw: impl FnOnce(&gtk::Snapshot)) -> Vec<u8> {
    forget_freed_nodes_textures(renderer);
    let snapshot = gtk::Snapshot::new();
    draw(&snapshot);
    let node = snapshot.to_node().expect("a drawing");
    let texture = renderer.render_texture(
        &node,
        Some(&graphene::Rect::new(-30.0, -30.0, 260.0, 160.0)),
    );
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
    downloader.download_bytes().0.to_vec()
}

fn matches(actual: &[u8], expected: &[u8], label: &str, shape: Corners<CornerShape>) {
    assert_eq!(actual.len(), expected.len());
    let error = actual
        .iter()
        .zip(expected)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(error <= 3, "{label}, {shape:?}: channel error {error}");
}

#[test]
fn mixed_corner_shapes_keep_clockwise_order_and_rectangular_hit_area() {
    gtk_test::run(|| {
        let view = NshView::new(1, nsh_core::ViewKind::View);
        view.state_mut().frame = gtk_test::frame(0.0, 0.0, 200.0, 100.0);
        view.state_mut().style.border_radius = Points(20.0);
        // GTK only dispatches contains() to a drawable widget.
        let window = gtk::Window::new();
        window.set_child(Some(&view));
        window.set_default_size(200, 100);
        window.present();
        assert!(gtk_test::wait_until(|| view.is_mapped() && view.width() > 0));
        let corners = [
            CornerShape::SCOOP,
            CornerShape::NOTCH,
            CornerShape::SQUIRCLE,
            CornerShape::BEVEL,
        ];
        view.state_mut().style.set_corner_shape(corners);
        let path = Shape::of(&view.state()).unwrap().path();
        // Distances from the physical corners distinguish both concave shapes
        // and both convex shapes, independently of the shared path reference.
        for (distance, expected) in [
            (8.0, [false, false, true, false]),
            (14.0, [false, false, true, true]),
            (18.0, [true, false, true, true]),
        ] {
            for (index, (x, y)) in [
                (distance, distance),
                (200.0 - distance, distance),
                (200.0 - distance, 100.0 - distance),
                (distance, 100.0 - distance),
            ]
            .into_iter()
            .enumerate()
            {
                assert_eq!(
                    path.in_fill(&graphene::Point::new(x, y), gsk::FillRule::Winding),
                    expected[index],
                    "corner {index}, distance {distance}"
                );
                // cornerShape only changes painting; GTK picking still sees
                // the box unless an explicit clipPath excludes the point.
                assert!(view.contains(x as f64, y as f64));
            }
        }
        assert_eq!(view.state().radii(), [20.0; 4]);
        window.destroy();
    })
    .expect("run this native regression test with xvfb-run -a");
}

#[test]
fn corner_shapes_share_native_background_clip_border_and_shadow_paths() {
    gtk_test::run(|| {
        use gtk::glib::translate::ToGlibPtr;

        let view = NshView::new(1, nsh_core::ViewKind::View);
        view.state_mut().frame = gtk_test::frame(0.0, 0.0, 200.0, 100.0);
        let window = gtk::Window::new();
        window.set_child(Some(&view));
        window.set_default_size(200, 100);
        window.present();
        assert!(gtk_test::wait_until(|| view.width() > 0));
        // Use the window's renderer for both baked and reference shadows.
        // GSK_RENDERER=cairo supplies deterministic software rendering on Xvfb.
        let renderer = window.renderer().expect("a shown window has a renderer");
        let pointer = |p: &gsk::Path| -> *mut gsk::ffi::GskPath { p.to_glib_none().0 };
        let red = rgba(Color(0xff00_00ff));
        let mut previous = None;
        clear_caches();
        for corner_shape in [
            Corners::all(CornerShape::SQUIRCLE),
            Corners::all(CornerShape::BEVEL),
            Corners::all(CornerShape::NOTCH),
            Corners::all(CornerShape::SCOOP),
            Corners::all(CornerShape::SQUARE),
            Corners::from([
                CornerShape::SCOOP,
                CornerShape::NOTCH,
                CornerShape::SQUIRCLE,
                CornerShape::BEVEL,
            ]),
            Corners::from([
                CornerShape::BEVEL,
                CornerShape::SQUIRCLE,
                CornerShape::NOTCH,
                CornerShape::SCOOP,
            ]),
        ] {
            *view.state_mut().style = nsh_core::ViewStyle {
                border_radius: Points(20.0),
                background_color: Color(0xff00_00ff),
                overflow_hidden: true,
                ..Default::default()
            };
            view.state_mut().style.set_corner_shape(corner_shape);
            view.sync_overflow();
            assert_eq!(view.overflow(), gtk::Overflow::Visible);
            let state = view.state();
            assert_eq!(state.radii(), [20.0; 4], "no extra radius compensation");
            let shape = Shape::of(&state).expect("non-round corners use paths");
            assert!(!shape.continuous);
            assert_eq!(shape.corner_shape, corner_shape);
            let reference = Shape::new((0.0, 0.0, 200.0, 100.0), [20.0; 4], false)
                .with_corner_shape(corner_shape);
            let path = reference.path();
            assert_eq!(pointer(&shape.path()), pointer(&path));
            if let Some(previous) = &previous {
                assert_ne!(pointer(previous), pointer(&path), "shape is a cache input");
            }
            let expected = render(&renderer, |s| {
                s.append_fill(&path, gsk::FillRule::Winding, &red)
            });
            matches(
                &render(&renderer, |s| {
                    draw_background(s, &state, false, view.upcast_ref())
                }),
                &expected,
                "background",
                corner_shape,
            );
            matches(
                &render(&renderer, |s| {
                    push_clip(s, &state);
                    s.append_color(&red, &graphene::Rect::new(0.0, 0.0, 200.0, 100.0));
                    s.pop();
                }),
                &expected,
                "clip",
                corner_shape,
            );
            let content =
                gsk::ColorNode::new(&red, &graphene::Rect::new(-10.0, -10.0, 220.0, 120.0));
            let clip = piecewise_clip(view.upcast_ref(), &state).expect("translated clip");
            let pieces = render(&renderer, |s| {
                append_clipped(s, &clip, content.upcast_ref())
            });
            let whole = render(&renderer, |s| {
                s.push_fill(&path, gsk::FillRule::Winding);
                s.append_node(&content);
                s.pop();
            });
            assert_eq!(pieces.len(), whole.len());
            for (i, (&a, &b)) in pieces.iter().zip(&whole).enumerate() {
                // As in piecewise_continuous_clip_matches_the_path_mask, Cairo
                // can quantize partial coverage differently on smaller tiles.
                // Keep solid pixels and the seams between tiles strict.
                let tolerance = if b == 0 || b == 255 { 3 } else { 10 };
                assert!(
                    a.abs_diff(b) <= tolerance,
                    "piecewise {corner_shape:?}, byte {i}: {a} vs {b}"
                );
            }
            drop(state);

            // An existing custom inset clip still intersects the corner shape.
            let mut inset = nsh_core::ClipInset::default();
            inset.offsets = nsh_core::EdgeInsets::all(Points(7.0));
            let custom = ClipPath::Inset(inset);
            let custom_pixels = render(&renderer, |s| {
                push_clip_path(s, &custom, view.state().frame.size);
                push_clip(s, &view.state());
                s.append_color(&red, &graphene::Rect::new(0.0, 0.0, 200.0, 100.0));
                s.pop();
                s.pop();
            });
            let custom_reference = render(&renderer, |s| {
                s.push_clip(&graphene::Rect::new(7.0, 7.0, 186.0, 86.0));
                s.append_fill(&path, gsk::FillRule::Winding, &red);
                s.pop();
            });
            matches(
                &custom_pixels,
                &custom_reference,
                "custom clip",
                corner_shape,
            );
            Arc::make_mut(view.state_mut().style.effects.as_mut().unwrap()).clip_path =
                Some(custom);
            matches(
                &render(&renderer, |s| view.draw(s)),
                &custom_reference,
                "view snapshot with custom clip",
                corner_shape,
            );

            {
                let mut state = view.state_mut();
                Arc::make_mut(state.style.effects.as_mut().unwrap()).clip_path = None;
                state.style.background_color = Color::TRANSPARENT;
                state.style.borders.widths = nsh_core::EdgeInsets::all(Points(4.0));
                state.style.borders.colors = [Color(0xff00_00ff); 4];
                state.style.outline = nsh_core::Outline {
                    width: Points(3.0),
                    offset: Points(2.0),
                    color: Color(0xff00_00ff),
                    style: BorderStyle::Solid,
                };
            }
            matches(
                &render(&renderer, |s| draw_border(s, &view.state())),
                &render(&renderer, |s| {
                    s.append_fill(
                        &reference.ring(&padding_shape(&reference, [4.0; 4])),
                        gsk::FillRule::EvenOdd,
                        &red,
                    )
                }),
                "border",
                corner_shape,
            );
            matches(
                &render(&renderer, |s| draw_outline(s, &view.state())),
                &render(&renderer, |s| {
                    s.append_fill(
                        &reference
                            .moved(0.0, 0.0, 5.0)
                            .ring(&reference.moved(0.0, 0.0, 2.0)),
                        gsk::FillRule::EvenOdd,
                        &red,
                    )
                }),
                "outline",
                corner_shape,
            );
            for border_style in [BorderStyle::Dashed, BorderStyle::Dotted] {
                view.state_mut().style.borders.style = border_style;
                let line = Shape::new((2.0, 2.0, 196.0, 96.0), [18.0; 4], false)
                    .with_corner_shape(corner_shape);
                matches(
                    &render(&renderer, |s| draw_border(s, &view.state())),
                    &render(&renderer, |s| stroke(s, &line, 4.0, border_style, &red)),
                    "patterned border",
                    corner_shape,
                );
            }
            view.state_mut().style.borders.style = BorderStyle::Solid;
            for inset in [false, true] {
                let shadow = nsh_core::BoxShadow {
                    color: Color(0xff00_00ff),
                    offset_x: Points(2.0),
                    offset_y: Points(3.0),
                    spread: Points(1.0),
                    blur: Points(6.0),
                    inset,
                };
                Arc::make_mut(view.state_mut().style.effects.as_mut().unwrap()).box_shadows =
                    vec![shadow];
                let params = (2.0, 3.0, 1.0, 6.0);
                matches(
                    &render(&renderer, |s| {
                        draw_background(s, &view.state(), false, view.upcast_ref())
                    }),
                    &render(&renderer, |s| {
                        if inset {
                            draw_continuous_inset_shadow(
                                s,
                                &padding_shape(&reference, [4.0; 4]),
                                &red,
                                params,
                            );
                        } else {
                            draw_continuous_outset_shadow(s, &reference, &red, params);
                        }
                    }),
                    "shadow",
                    corner_shape,
                );
                // A changing size must keep this exact shape, not switch to
                // the legacy rounded-rectangle approximation.
                let changed = ContinuousShadow {
                    shape: Shape {
                        w: 180.0,
                        ..reference
                    },
                    color: red,
                    params,
                    inset,
                };
                let snapshot = gtk::Snapshot::new();
                changed.append(&snapshot, view.upcast_ref());
                assert_ne!(
                    snapshot.to_node().unwrap().node_type(),
                    gsk::RenderNodeType::OutsetShadowNode
                );
            }
            previous = Some(path);
        }
        // Opting back out restores the native circular fast path.
        *view.state_mut().style = nsh_core::ViewStyle {
            border_radius: Points(20.0),
            overflow_hidden: true,
            ..Default::default()
        };
        view.state_mut().style.continuous_corners = true;
        view.state_mut().style.set_corner_shape([
            CornerShape::SCOOP,
            CornerShape::ROUND,
            CornerShape::ROUND,
            CornerShape::ROUND,
        ]);
        assert!(!view.state().style.continuous_corners);
        assert!(Shape::of(&view.state()).is_some());
        view.state_mut().style.set_corner_shape(CornerShape::ROUND);
        assert!(Shape::of(&view.state()).is_none());
        view.sync_overflow();
        assert_eq!(view.overflow(), gtk::Overflow::Hidden);
        view.state_mut().style.continuous_corners = true;
        assert!(Shape::of(&view.state()).is_some());
        view.sync_overflow();
        assert_eq!(view.overflow(), gtk::Overflow::Visible);
        clear_caches();
        window.destroy();
    })
    .expect("run this native regression test with xvfb-run -a");
}
