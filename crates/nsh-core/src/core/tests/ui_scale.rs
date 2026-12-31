//! The UI scale (`ui_scale.rs`): the app lays out in its own points and the
//! platform gets its own, frames and lines on device pixels; at 1.0 the
//! batches are the ones the core always made.

use super::*;
use crate::{
    Prop,
    animation::{MathOp, Operand},
    geometry::{point, px},
    prelude::*,
    scroll::KeyMove,
    text::ApproxTextEngine,
    transform::TransformKind,
};

fn approx() -> Core<ApproxTextEngine> {
    let mut c = Core::new(ApproxTextEngine, size_pt(320.0, 480.0));
    c.set_tokens(crate::element::tokens::sample());
    c
}

/// The app's pixel ratio at UI scale `scale` on a display of `device`
/// pixels per point, as the engine hands it to the core
/// ([`crate::platform::Environment::at_ui_scale`]).
fn at_ratio<M: TextEngine>(c: &mut Core<M>, device: f32, scale: f32) {
    c.set_environment(crate::element::Environment {
        pixel_ratio: device * scale,
        ..Default::default()
    });
}

/// A view with a border, a radius, a shadow and a translation, a text and
/// a scroll view: one of each kind of length the platform draws.
fn scene() -> Vec<Op> {
    use StyleValue::*;
    vec![
        Op::Create {
            id: 2,
            tag: Tag::View,
        },
        style_op(
            2,
            &[
                ("width", Number(100.0)),
                ("height", Number(40.0)),
                ("marginLeft", Number(10.0)),
                ("marginTop", Number(10.0)),
                ("borderWidth", Number(0.5)),
                ("borderRadius", Number(8.0)),
                ("boxShadow", Str("0 2px 4px rgba(0,0,0,0.5)")),
                (
                    "backgroundImage",
                    Str("radial-gradient(12px 50%, red, blue)"),
                ),
                ("transform", Str("translateX(4px) rotate(10deg)")),
            ],
        ),
        Op::Insert {
            parent: ROOT_ID,
            child: 2,
            before: None,
        },
        Op::Create {
            id: 4,
            tag: Tag::Text,
        },
        style_op(
            4,
            &[("fontSize", Number(14.0)), ("alignSelf", Str("flex-start"))],
        ),
        Op::CreateText {
            id: 5,
            text: "abcd".into(),
        },
        Op::Insert {
            parent: 4,
            child: 5,
            before: None,
        },
        Op::Insert {
            parent: ROOT_ID,
            child: 4,
            before: None,
        },
        Op::Create {
            id: 6,
            tag: Tag::Scroll,
        },
        style_op(6, &[("height", Number(100.0))]),
        Op::Insert {
            parent: ROOT_ID,
            child: 6,
            before: None,
        },
        Op::Create {
            id: 8,
            tag: Tag::View,
        },
        style_op(8, &[("height", Number(1000.0))]),
        Op::Insert {
            parent: 6,
            child: 8,
            before: None,
        },
    ]
}

/// The batch of `scene` on a core whose UI scale was set to `scale` first
/// (`None`: never set), as text to compare.
fn scene_batch(scale: Option<f32>) -> String {
    let mut c = approx();
    at_ratio(&mut c, 2.0, 1.0);
    if let Some(scale) = scale {
        c.set_ui_scale(scale);
    }
    apply(&mut c, scene());
    let first = c.commit().unwrap();
    apply(
        &mut c,
        vec![style_op(2, &[("borderRadius", StyleValue::Number(12.0))])],
    );
    let second = c.commit().unwrap();
    format!("{:?}\n{:?}", first.items, second.items)
}

#[test]
fn at_one_the_batches_are_byte_for_byte_the_same() {
    let before = scene_batch(None);
    assert_eq!(scene_batch(Some(1.0)), before);
    // Scales that are not finite and positive count as 1.0.
    for scale in [f32::NAN, f32::INFINITY, 0.0, -1.25] {
        assert_eq!(scene_batch(Some(scale)), before, "scale {scale}");
    }
}

#[test]
fn scales_are_held_to_their_range() {
    let mut c = core();
    for (scale, held) in [
        (1.25, 1.25),
        (0.8, 0.8),
        (0.1, 0.5),
        (9.0, 3.0),
        (f32::NAN, 1.0),
        (0.0, 1.0),
        (-2.0, 1.0),
    ] {
        c.set_ui_scale(scale);
        assert_eq!(c.ui_scale(), held, "scale {scale}");
    }
}

/// The frames of the scene at `scale` on a display of `device` pixels per
/// point: the layout in the app's points, the frames sent in the
/// platform's.
fn frames_at(scale: f32, device: f32) -> (MountBatch, Core<ApproxTextEngine>) {
    let mut c = approx();
    at_ratio(&mut c, device, scale);
    c.set_ui_scale(scale);
    apply(&mut c, scene());
    let batch = c.commit().unwrap();
    (batch, c)
}

#[test]
fn layout_runs_in_the_apps_points_and_frames_go_in_the_platforms() {
    for (scale, device) in [(1.0, 2.0), (1.25, 2.0), (0.8, 1.0), (1.5, 1.0)] {
        let (batch, c) = frames_at(scale, device);
        // The app sees its own points: the viewport is the platform's
        // divided by the scale, and the view is as large as it asked.
        let measured = c.measure(2).unwrap();
        assert_eq!(measured.frame.size, size_pt(100.0, 40.0), "scale {scale}");
        assert_eq!(measured.frame.origin, point(px(10.0), px(10.0)));
        // The platform gets them times the scale.
        let frame = frame_of(&batch, 2).unwrap();
        assert_eq!(frame.origin, point(px(10.0 * scale), px(10.0 * scale)));
        assert_eq!(frame.size, size_pt(100.0 * scale, 40.0 * scale));
    }
}

#[test]
fn frames_land_on_device_pixels() {
    use StyleValue::*;
    // 1.25 times 0.3 points is 0.375 points, 0.75 of a pixel on a 2x
    // display: the edge goes to the nearest pixel.
    let mut c = approx();
    at_ratio(&mut c, 2.0, 1.25);
    c.set_ui_scale(1.25);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            style_op(
                2,
                &[
                    ("marginLeft", Number(0.3)),
                    ("width", Number(10.3)),
                    ("height", Number(10.0)),
                ],
            ),
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    let frame = frame_of(&batch, 2).unwrap();
    let pixels = |p: Points| p.0 * 2.0;
    for edge in [frame.origin.x, frame.origin.x + frame.size.width] {
        assert_eq!(pixels(edge), pixels(edge).round(), "{edge:?} is on a pixel");
    }
    // Left edge 0.3 * 2.5 = 0.75 device pixels: 1; right edge 10.6 * 2.5 =
    // 26.5: 27 (rounded half away from zero).
    assert_eq!(frame.origin.x, px(0.5));
    assert_eq!(frame.size.width, px(13.0));
}

#[test]
fn borders_keep_whole_pixels_and_hairlines_stay_visible() {
    let border = |scale: f32, device: f32, width: f32| {
        let mut c = approx();
        at_ratio(&mut c, device, scale);
        c.set_ui_scale(scale);
        apply(
            &mut c,
            vec![
                Op::Create {
                    id: 2,
                    tag: Tag::View,
                },
                style_op(
                    2,
                    &[
                        ("width", StyleValue::Number(20.0)),
                        ("height", StyleValue::Number(20.0)),
                        ("borderWidth", StyleValue::Number(width)),
                    ],
                ),
                Op::Insert {
                    parent: ROOT_ID,
                    child: 2,
                    before: None,
                },
            ],
        );
        let batch = c.commit().unwrap();
        batch
            .items
            .iter()
            .find_map(|i| match i {
                MountItem::ViewStyle { id: 2, style } => Some(style.borders.widths.top),
                _ => None,
            })
            .unwrap()
    };
    // 1 point at 1.25 on a 1x display would be 1.25 pixels: 1 pixel.
    assert_eq!(border(1.25, 1.0, 1.0), px(1.0));
    // 1 point at 0.8 on a 1x display would be 0.8 pixels: still 1.
    assert_eq!(border(0.8, 1.0, 1.0), px(1.0));
    // A hairline (half a point on a 2x display) at 0.8 stays one pixel.
    assert_eq!(border(0.8, 2.0, 0.5), px(0.5));
    // 2 points at 1.25 on a 2x display are 5 pixels.
    assert_eq!(border(1.25, 2.0, 2.0), px(2.5));
    // The same minimum applies without UI zoom. Fractional pixels above
    // the minimum round down even when nearest rounding would add a pixel.
    assert_eq!(border(1.0, 2.0, 0.3), px(0.5));
    assert_eq!(border(1.5, 1.0, 1.0), px(1.0));
    assert_eq!(border(1.75, 1.0, 1.0), px(1.0));
    assert_eq!(border(1.25, 2.0, 1.0), px(1.0));
}

#[test]
fn view_styles_scale_their_lengths() {
    let (batch, _) = frames_at(1.25, 2.0);
    let style = batch
        .items
        .iter()
        .find_map(|i| match i {
            MountItem::ViewStyle { id: 2, style } => Some(style.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(style.border_radius, px(10.0));
    let effects = style.effects.as_ref().unwrap();
    let shadow = effects.box_shadows[0];
    let crate::GradientKind::Radial { circle, size, x, y } = effects.background_images[0].kind
    else {
        panic!();
    };
    assert_eq!(
        size.radii(circle, point(x, y), size_pt(125.0, 50.0)),
        size_pt(15.0, 25.0)
    );
    assert_eq!((shadow.offset_y, shadow.blur), (px(2.5), px(5.0)));
    let ops = style.transform.ops();
    assert_eq!(ops[0].kind, TransformKind::TranslateX);
    assert_eq!(ops[0].value, 5.0);
    // Angles are no lengths.
    assert_eq!(ops[1].value, 10.0);
}

/// The font size of text `id` sent in `batch`.
fn font_size(batch: &MountBatch, id: NodeId) -> Option<f32> {
    batch.items.iter().find_map(|i| match i {
        MountItem::Text { id: i, text, .. } if *i == id => Some(text.spans[0].style.font_size.0),
        _ => None,
    })
}

#[test]
fn text_is_typeset_at_the_size_it_is_drawn_at() {
    for scale in [1.0, 1.25, 0.8] {
        let (batch, c) = frames_at(scale, 2.0);
        assert_eq!(font_size(&batch, 4), Some(14.0 * scale), "scale {scale}");
        // The app measures the text in its own points: as wide at every
        // scale (the approximate engine's advance is 0.55 of the font).
        let measured = c.measure(4).unwrap().frame;
        assert!(
            (measured.size.width.0 - 4.0 * 14.0 * 0.55).abs() < 0.5,
            "scale {scale}: {:?}",
            measured.size
        );
        let frame = frame_of(&batch, 4).unwrap();
        assert!((frame.size.width.0 - measured.size.width.0 * scale).abs() < 0.5);
    }
}

#[test]
fn the_font_scale_and_the_ui_scale_multiply() {
    let mut c = approx();
    at_ratio(&mut c, 2.0, 1.25);
    c.set_ui_scale(1.25);
    c.set_font_scale(2.0);
    apply(&mut c, scene());
    let batch = c.commit().unwrap();
    assert_eq!(font_size(&batch, 4), Some(14.0 * 2.0 * 1.25));
    // The app's layout grows with the font scale only.
    let measured = c.measure(4).unwrap().frame;
    assert!((measured.size.width.0 - 4.0 * 28.0 * 0.55).abs() < 0.5);
}

#[test]
fn changing_the_scale_remounts_and_keeps_scroll_offsets() {
    let mut c = approx();
    at_ratio(&mut c, 2.0, 1.0);
    apply(&mut c, scene());
    c.commit().unwrap();
    c.set_scroll_offset(6, point(px(0.0), px(200.0)), u32::MAX);
    c.commit();

    at_ratio(&mut c, 2.0, 1.25);
    c.set_ui_scale(1.25);
    let batch = c.commit().unwrap();
    // Views stay: nothing is created again.
    assert!(
        !batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Create { .. }))
    );
    assert_eq!(
        frame_of(&batch, 2).unwrap().size,
        size_pt(125.0, 50.0),
        "every frame is sent again"
    );
    assert_eq!(font_size(&batch, 4), Some(17.5));
    // The platform hears the new scale for what it feeds the animations.
    assert!(batch.items.iter().any(|i| matches!(
        i,
        MountItem::Animation(AnimationOp::SetInputScale { scale }) if *scale == 1.25
    )));
    // The scroll view shows the same content at its top: 200 app points
    // are 250 of the platform's.
    let scrolled = batch.items.iter().find_map(|i| match i {
        MountItem::Command {
            id: 6,
            command: Command::ScrollTo { y, .. },
        } => Some(*y),
        _ => None,
    });
    assert_eq!(scrolled, Some(px(250.0)));
    // The app still reads its own offset.
    assert_eq!(c.measure(2).unwrap().frame.size, size_pt(100.0, 40.0));
}

/// A scroll view under a bar of the platform's (an iOS large title) rests
/// at minus the bar's height. The bar does not grow with the scale, so the
/// view stays there, through several changes the platform reports nothing
/// of. The app's own `contentInset` before it does grow.
#[test]
fn a_scroll_view_resting_in_the_platforms_inset_stays_there() {
    for (own, bar) in [(0.0, 168.0), (50.0, 0.0), (50.0, 168.0)] {
        let mut c = approx();
        apply(&mut c, scene());
        c.commit().unwrap();
        let key = c.key(6).unwrap();
        let scroll = c.nodes[key as usize].scroll.as_mut().unwrap();
        scroll.behavior.content_inset.top = Points(own);
        // In steps shorter than the view: a longer one is a jump to the
        // start, which the core holds at the inset it knows.
        for part in [0.25, 0.5, 0.75, 1.0] {
            let y = px((-own - bar) * part);
            c.set_scroll_offset(6, point(px(0.0), y), u32::MAX);
        }
        c.commit();
        for scale in [0.875, 1.25, 1.0] {
            c.set_ui_scale(scale);
            let batch = c.commit().unwrap();
            let y = batch.items.iter().find_map(|i| match i {
                MountItem::Command {
                    id: 6,
                    command: Command::ScrollTo { y, .. },
                } => Some(y.0),
                _ => None,
            });
            let rest = -own * scale - bar;
            assert!(
                (y.unwrap() - rest).abs() < 0.01,
                "{own} {bar} {scale}: {y:?}"
            );
        }
    }
}

/// Several changes before a commit (a zoom slider) keep the offset once, at
/// the last scale.
#[test]
fn changes_of_one_turn_keep_the_offset_at_the_last_scale() {
    for (offset, at_rest) in [(-168.0, -168.0), (200.0, 175.0)] {
        let mut c = approx();
        apply(&mut c, scene());
        c.commit().unwrap();
        for part in [0.25, 0.5, 0.75, 1.0] {
            c.set_scroll_offset(6, point(px(0.0), px(offset * part)), u32::MAX);
        }
        c.commit();
        for scale in [1.25, 2.0, 0.875] {
            c.set_ui_scale(scale);
        }
        let batch = c.commit().unwrap();
        let scrolled: Vec<_> = (batch.items.iter())
            .filter_map(|i| match i {
                MountItem::Command {
                    id: 6,
                    command: Command::ScrollTo { y, .. },
                } => Some(y.0),
                _ => None,
            })
            .collect();
        assert_eq!(scrolled.len(), 1, "{scrolled:?}");
        assert!((scrolled[0] - at_rest).abs() < 0.01, "{scrolled:?}");
    }
}

/// List 2 ([`estimated_list`]) and the platform's scroll view for it, which
/// keeps its own points.
struct ZoomedList {
    c: Core<FakeEngine>,
    y: f32,
    applied: u32,
    content: f32,
    next_id: u32,
    cells: Vec<u32>,
}

impl ZoomedList {
    /// The list with `props`, its rows 50 points tall, scrolled to `y`.
    fn new(props: Vec<Prop>, y: Option<f32>) -> Self {
        let mut c = core();
        estimated_list(&mut c);
        let props = props.into_iter().map(|prop| Op::SetProp { id: 2, prop });
        apply(&mut c, props.collect());
        let mut list = Self {
            c,
            y: 0.0,
            applied: 0,
            content: 0.0,
            next_id: 100,
            cells: Vec::new(),
        };
        list.settle(&|_| 50.0);
        if let Some(y) = y {
            list.y = y;
            let applied = list.applied;
            list.c.set_scroll_offset(2, point(px(0.0), px(y)), applied);
            list.settle(&|_| 50.0);
        }
        list
    }

    /// Commits, scrolls as the platform does and reports where that is, and
    /// renders the rows the list binds, until nothing changes.
    fn settle(&mut self, height: &dyn Fn(u32) -> f32) {
        for _ in 0..50 {
            let batch = self.c.commit();
            let scale = self.c.ui_scale();
            let before = self.applied;
            for item in batch.iter().flat_map(|b| &b.items) {
                match item {
                    MountItem::ScrollContent { id: 2, size } => self.content = size.height.0,
                    MountItem::ScrollBy { id: 2, dy, .. } => {
                        self.y += dy.0;
                        self.applied += 1;
                    }
                    MountItem::Command {
                        id: 2,
                        command: Command::ScrollTo { y, .. },
                    } => {
                        self.y = y.0;
                        self.applied += 1;
                    }
                    _ => {}
                }
                let end = (self.content - 400.0 * scale).max(0.0);
                self.y = self.y.clamp(0.0, end);
            }
            if self.applied != before {
                let at = point(px(0.0), px(self.y / scale));
                self.c.set_scroll_offset(2, at, self.applied);
            }
            let bound = render_sized_binds(
                &mut self.c,
                &mut self.next_id,
                &mut self.cells,
                height,
                usize::MAX,
            );
            if batch.is_none() && self.applied == before && bound == 0 {
                return;
            }
        }
        panic!("the list never settled");
    }

    fn zoom(&mut self, scale: f32) {
        self.c.set_ui_scale(scale);
        self.settle(&|_| 50.0);
    }

    /// Where the platform shows the list, in the app's points.
    fn shown(&self) -> f32 {
        self.y / self.c.ui_scale()
    }

    /// The core's offset is the platform's.
    fn assert_agrees(&self) {
        let key = self.c.key(2).unwrap();
        let offset = self.c.nodes[key as usize].list.as_ref().unwrap().offset;
        assert!((offset - self.shown()).abs() < 0.01, "{offset} {}", self.y);
    }
}

/// A list keeps the row at its start, near it and far down, where the
/// platform's old offset showed rows the list had not made.
#[test]
fn a_list_keeps_the_rows_it_shows() {
    for y in [200.0, 3010.0, 4600.0] {
        let mut list = ZoomedList::new(vec![], Some(y));
        for scale in [2.0, 0.5, 1.25, 1.0] {
            list.zoom(scale);
            assert!((list.shown() - y).abs() < 0.01, "{y} {scale}: {}", list.y);
            list.assert_agrees();
        }
    }
}

/// A report of where the platform was before the change, which the engine
/// divides by the new scale, does not move the list, also while it is hidden
/// and its layout waits. A scroll of the app's meanwhile does.
#[test]
fn a_report_from_before_the_scale_does_not_move_a_list() {
    let mut list = ZoomedList::new(vec![], Some(1000.0));
    list.c.set_ui_scale(2.0);
    let old = point(px(0.0), px(500.0));
    list.c.set_scroll_offset(2, old, list.applied);
    list.settle(&|_| 50.0);
    assert_eq!(list.y, 2000.0);
    list.assert_agrees();

    let display = |v: &'static str| style_op(2, &[("display", StyleValue::Str(v))]);
    for (app, shown) in [(None, 1000.0), (Some(300.0), 300.0)] {
        let mut list = ZoomedList::new(vec![], Some(1000.0));
        list.c.apply(display("none")).unwrap();
        list.settle(&|_| 50.0);
        list.zoom(0.5);
        let mut at = 700.0;
        if let Some(y) = app {
            let (x, y, animated) = (px(0.0), px(y), false);
            let command = Command::ScrollTo { x, y, animated };
            list.c.apply(Op::Command { id: 2, command }).unwrap();
            list.settle(&|_| 50.0);
            at = list.shown();
        }
        let at = point(px(0.0), px(at));
        list.c.set_scroll_offset(2, at, list.applied);
        list.c.apply(display("flex")).unwrap();
        list.settle(&|_| 50.0);
        assert_eq!(list.shown(), shown);
        list.assert_agrees();
    }
}

/// At its start a list has nothing to keep: it gets no scroll.
#[test]
fn a_list_at_its_start_is_not_scrolled() {
    let mut list = ZoomedList::new(vec![], None);
    let before = list.applied;
    list.zoom(2.0);
    assert_eq!((list.y, list.applied), (0.0, before));
}

/// Rows above the viewport that wrap onto more lines in the narrower app
/// move the offset sent, once.
#[test]
fn a_list_anchors_the_rows_a_scale_wraps_again() {
    let mut list = ZoomedList::new(vec![], Some(1000.0));
    // Rows 15 to 19, above row 20 at the viewport's start.
    let above: Vec<_> = (15..20).map(|i| cell_showing(&list.c, 2, i)).collect();
    list.c.set_ui_scale(1.25);
    for cell in above {
        let taller = style_op(cell, &[("height", StyleValue::Number(70.0))]);
        list.c.apply(taller).unwrap();
    }
    list.settle(&|i| if (15..20).contains(&i) { 70.0 } else { 50.0 });
    assert!((list.shown() - 1100.0).abs() < 0.01, "{}", list.shown());
    list.assert_agrees();
}

/// Lists that rest at their end, inverted or following it, stay there.
#[test]
fn a_list_at_its_end_stays_there() {
    let bottom = Prop::ListAlignment(crate::ListAlignment::Bottom);
    for (prop, y, scales) in [
        (Prop::Inverted(true), None, [2.0, 0.5]),
        (
            Prop::FollowEnd(Some(px(32.0)), false),
            Some(4600.0),
            [0.5, 2.0],
        ),
        (bottom, None, [1.25, 0.5]),
    ] {
        let mut list = ZoomedList::new(vec![prop], y);
        for scale in scales {
            list.zoom(scale);
            assert!((list.shown() - 4600.0).abs() < 0.01, "{}", list.shown());
            list.assert_agrees();
        }
    }
}

/// A scroll of the app's in the turn that changes the scale comes last, and
/// one under way to a row ends at that row.
#[test]
fn a_list_goes_where_the_app_scrolls_it() {
    let to = |index, animated| Op::Command {
        id: 2,
        command: Command::ScrollToIndex {
            index,
            animated,
            view_position: crate::geometry::Percentage(0.0),
            view_offset: px(0.0),
        },
    };
    for animated in [false, true] {
        let mut list = ZoomedList::new(vec![], Some(1000.0));
        list.c.apply(to(60, animated)).unwrap();
        list.zoom(1.25);
        assert!((list.shown() - 3000.0).abs() < 0.01, "{}", list.shown());
        list.assert_agrees();

        list.c.apply(to(30, animated)).unwrap();
        // The platform only starts the scroll.
        list.c.commit();
        list.applied += 1;
        list.zoom(2.0);
        assert!((list.shown() - 1500.0).abs() < 0.01, "{}", list.shown());
        list.assert_agrees();
    }
}

/// Scroll view 2 of 100 rows of wrapping text (nodes 10, 12, ..) and the
/// platform's scroll view for it, which keeps its own points.
struct ZoomedPage {
    c: Core<ApproxTextEngine>,
    y: f32,
    applied: u32,
    content: f32,
    sent: Vec<String>,
}

const ROWS: u32 = 100;

impl ZoomedPage {
    /// The page scrolled to `y`, a step at a time as the user does.
    fn new(culling: bool, y: f32) -> Self {
        let mut c = approx();
        c.set_content_culling(culling);
        let insert = |parent, child| Op::Insert {
            parent,
            child,
            before: None,
        };
        let mut ops = vec![
            Op::Create {
                id: 2,
                tag: Tag::Scroll,
            },
            style_op(2, &[("height", StyleValue::Str("100%"))]),
            Op::Create {
                id: 3,
                tag: Tag::View,
            },
            insert(2, 3),
            insert(ROOT_ID, 2),
        ];
        for i in 0..ROWS {
            let (id, text) = (10 + i * 2, 11 + i * 2);
            ops.extend([
                Op::Create { id, tag: Tag::Text },
                Op::CreateText {
                    id: text,
                    text: "lorem ipsum ".repeat(1 + (i as usize * 7) % 13),
                },
                insert(id, text),
                insert(3, id),
            ]);
        }
        apply(&mut c, ops);
        let mut page = Self {
            c,
            y: 0.0,
            applied: 0,
            content: 0.0,
            sent: Vec::new(),
        };
        page.settle();
        while page.y < y {
            page.y = (page.y + 100.0).min(y);
            page.report();
            page.settle();
        }
        page
    }

    fn report(&mut self) {
        let at = point(px(0.0), px(self.y / self.c.ui_scale()));
        self.c.set_scroll_offset(2, at, self.applied);
    }

    /// Scrolls as the platform does.
    fn apply(&mut self, batch: &MountBatch) {
        for item in &batch.items {
            match item {
                MountItem::ScrollContent { id: 2, size } => self.content = size.height.0,
                MountItem::ScrollBy { id: 2, dy, .. } => {
                    self.y += dy.0;
                    self.applied += 1;
                    self.sent.push(format!("by {}", dy.0));
                }
                MountItem::Command {
                    id: 2,
                    command: Command::ScrollTo { y, .. },
                } => {
                    self.y = y.0;
                    self.applied += 1;
                    self.sent.push(format!("to {}", y.0));
                }
                _ => {}
            }
            self.y = self.y.clamp(0.0, (self.content - 480.0).max(0.0));
        }
    }

    fn settle(&mut self) {
        self.sent.clear();
        for _ in 0..50 {
            let Some(batch) = self.c.commit() else {
                return;
            };
            let before = self.applied;
            self.apply(&batch);
            if self.applied != before {
                self.report();
            }
        }
        panic!("the page never settled");
    }

    /// As the engine does (`set_ui_scale` in nsh-engine).
    fn zoom(&mut self, scale: f32) {
        self.c.set_ui_scale(scale);
        self.c.set_viewport(size_pt(320.0, 480.0) / scale);
        self.settle();
    }

    /// How far below the viewport's start `row` is on the platform, in the
    /// app's points.
    fn row_at(&self, row: u32) -> f32 {
        let key = self.c.key(10 + row * 2).unwrap();
        self.c.nodes[key as usize].frame.origin.y.0 - self.y / self.c.ui_scale()
    }

    /// The first row shown on the platform, which the viewport's start may
    /// cut, and where.
    fn shown(&self) -> (u32, f32) {
        let after = (1..ROWS).find(|&row| self.row_at(row) > 0.01);
        let row = after.expect("a row shows") - 1;
        (row, self.row_at(row))
    }

    /// The row is where it was, and the core knows where the platform is.
    fn assert_shows(&self, (row, y): (u32, f32)) {
        let now = self.row_at(row);
        assert!(
            (now - y).abs() < 0.05,
            "row {row}: {y} {now} {:?}",
            self.sent
        );
        let key = self.c.key(2).unwrap();
        let offset = self.c.nodes[key as usize].scroll.as_ref().unwrap().offset.1;
        assert!((offset * self.c.ui_scale() - self.y).abs() < 0.05);
    }
}

/// Rows above the viewport that wrap onto more lines in the narrower app
/// do not move the ones a scroll view shows, and it gets one scroll.
#[test]
fn a_scroll_view_keeps_the_rows_a_scale_wraps_again() {
    for culling in [false, true] {
        for y in [1000.0, 3000.0] {
            let mut page = ZoomedPage::new(culling, y);
            for scale in [1.25, 1.5625, 1.25, 1.0, 0.8] {
                let before = page.shown();
                page.zoom(scale);
                page.assert_shows(before);
                let whole = page.sent.iter().filter(|s| s.starts_with("to")).count();
                assert_eq!(whole, 1, "{:?}", page.sent);
                if !culling {
                    assert_eq!(page.sent.len(), 1, "{:?}", page.sent);
                }
            }
        }
    }
}

/// Several changes before a commit keep the row from before the first, also
/// when the platform reports between them where the old scale left it.
#[test]
fn a_scroll_view_keeps_its_rows_through_changes_of_one_turn() {
    for culling in [false, true] {
        let mut page = ZoomedPage::new(culling, 3000.0);
        let before = page.shown();
        for scale in [1.1, 1.5625, 1.25] {
            page.c.set_ui_scale(scale);
            page.c.set_viewport(size_pt(320.0, 480.0) / scale);
            page.report();
        }
        page.settle();
        page.assert_shows(before);
    }
}

/// The app's own scroll in the turn that changes the scale is not moved by
/// the rows that wrap again.
#[test]
fn a_scroll_view_goes_where_the_app_scrolls_it() {
    for culling in [false, true] {
        for before in [false, true] {
            let mut page = ZoomedPage::new(culling, 3000.0);
            let (x, y, animated) = (px(0.0), px(700.0), false);
            let command = Command::ScrollTo { x, y, animated };
            let scroll = Op::Command { id: 2, command };
            if !before {
                page.c.set_ui_scale(1.25);
            }
            page.c.apply(scroll).unwrap();
            page.c.set_ui_scale(1.25);
            page.c.set_viewport(size_pt(320.0, 480.0) / 1.25);
            let batch = page.c.commit().unwrap();
            page.apply(&batch);
            assert_eq!(page.y, 875.0, "{culling} {before} {:?}", page.sent);
        }
    }
}

/// A reveal in the turn starts from the offset the view keeps, not from a
/// scroll of the app's the platform had not reported when the scale changed.
#[test]
fn a_reveal_starts_from_the_offset_a_scroll_view_keeps() {
    for row in (5..ROWS).step_by(5) {
        let mut page = ZoomedPage::new(false, 1000.0);
        let (x, y, animated) = (px(0.0), px(3000.0), false);
        let command = Command::ScrollTo { x, y, animated };
        page.c.apply(Op::Command { id: 2, command }).unwrap();
        page.c.commit().unwrap();
        page.c.set_ui_scale(1.25);
        page.c.set_viewport(size_pt(320.0, 480.0) / 1.25);
        let id = 10 + row * 2;
        let nearest = crate::RevealOptions::default().vertical(crate::ScrollAlignment::Nearest);
        let command = Command::Reveal(nearest);
        page.c.apply(Op::Command { id, command }).unwrap();
        let batch = page.c.commit().unwrap();
        page.apply(&batch);
        let at = page.row_at(row);
        assert!(
            at > -0.05 && at < 480.0 / 1.25,
            "row {row}: {at} {:?}",
            page.sent
        );
    }
}

/// Nor by a plain resize in its turn.
#[test]
fn a_scroll_of_the_apps_wins_over_a_resize() {
    for culling in [false, true] {
        let mut page = ZoomedPage::new(culling, 3000.0);
        let (x, y, animated) = (px(0.0), px(700.0), false);
        let command = Command::ScrollTo { x, y, animated };
        page.c.apply(Op::Command { id: 2, command }).unwrap();
        page.c.set_viewport(size_pt(250.0, 480.0));
        let batch = page.c.commit().unwrap();
        page.apply(&batch);
        assert_eq!(page.y, 700.0, "{culling} {:?}", page.sent);
    }
}

/// A view the user flung to its end, whose layout did not change since, ends
/// up at its end.
#[test]
fn a_scroll_view_pinned_to_its_end_stays_there() {
    for scale in [0.8, 1.25] {
        let mut page = ZoomedPage::new(false, 0.0);
        page.y = page.content - 480.0;
        page.report();
        page.settle();
        page.zoom(scale);
        assert_eq!(page.y, page.content - 480.0, "{scale} {:?}", page.sent);
    }
}

/// The End key pressed in the turn wins over the offset the view keeps, and
/// over an earlier scroll of the app's when the layout moves the end.
#[test]
fn the_end_key_wins_over_a_kept_offset() {
    for zoom in [true, false] {
        let mut page = ZoomedPage::new(false, 1000.0);
        desktop_keys(&mut page.c, false);
        if zoom {
            page.c.key_scrolled(2, KeyMove::End);
            page.c.set_ui_scale(1.25);
            page.c.set_viewport(size_pt(320.0, 480.0) / 1.25);
        } else {
            let (x, y, animated) = (px(0.0), px(700.0), false);
            let command = Command::ScrollTo { x, y, animated };
            page.c.apply(Op::Command { id: 2, command }).unwrap();
            page.c.key_scrolled(2, KeyMove::End);
            page.c.set_viewport(size_pt(250.0, 480.0));
        }
        page.settle();
        assert_eq!(page.y, page.content - 480.0, "{zoom} {:?}", page.sent);
    }
}

/// A view at its start for the first change of a turn, which the user
/// scrolled before the second, keeps where that took it.
#[test]
fn a_scroll_between_changes_of_one_turn_is_kept() {
    let mut page = ZoomedPage::new(false, 0.0);
    page.c.set_ui_scale(1.25);
    page.c.set_viewport(size_pt(320.0, 480.0) / 1.25);
    page.y = 125.0;
    page.report();
    page.c.set_ui_scale(1.5);
    page.c.set_viewport(size_pt(320.0, 480.0) / 1.5);
    page.settle();
    assert_eq!(page.y, 150.0, "{:?}", page.sent);
}

thread_local! {
    static NARROW: std::cell::Cell<Option<Signal<bool>>> = const { std::cell::Cell::new(None) };
}

/// A page whose scroll view goes when it is narrow.
#[component]
fn Responsive() -> impl IntoElement {
    let narrow = signal(false);
    NARROW.with(|n| n.set(Some(narrow)));
    dynamic(move || {
        let page = view();
        if narrow.get() {
            return page;
        }
        page.child(
            scroll()
                .h(px(100.0))
                .child(view().h(px(300.0)))
                .child(view().h(px(3000.0))),
        )
    })
}

/// The view can go in the commit after the change itself, as at a
/// breakpoint of the app's.
#[test]
fn a_scroll_view_the_commit_drops_gets_no_scroll() {
    let mut c = core();
    c.mount_root(&crate::element::Root::new::<Responsive>(|| ()));
    let batch = c.commit().unwrap();
    let id = (batch.items.iter())
        .find_map(|i| match i {
            MountItem::ScrollContent { id, .. } => Some(*id),
            _ => None,
        })
        .unwrap();
    c.set_scroll_offset(id, point(px(0.0), px(500.0)), 0);
    c.commit();
    let _entered = c.components.runtime.enter();
    c.set_ui_scale(1.25);
    NARROW.with(std::cell::Cell::get).unwrap().set(true);
    let batch = c.commit().unwrap();
    assert!(c.key(id).is_err());
    let scrolls = |i: &MountItem| matches!(i, MountItem::Command { .. });
    assert!(!batch.items.iter().any(scrolls), "{:?}", batch.items);
}

/// The row a scroll view showed can go in the turn that changes the scale:
/// the view keeps its offset.
#[test]
fn a_scroll_view_keeps_its_offset_when_its_row_goes() {
    let mut page = ZoomedPage::new(false, 1000.0);
    let (row, _) = page.shown();
    page.c.set_ui_scale(1.25);
    let gone = Op::Remove {
        parent: 3,
        child: 10 + row * 2,
    };
    page.c.apply(gone).unwrap();
    page.settle();
    assert_eq!(page.y, 1250.0);
}

/// A scroll command of the app's in the turn that changes the scale comes
/// after the one that keeps the offset, so it is where the view ends up.
#[test]
fn a_scroll_command_wins_over_keeping_the_offset() {
    let mut c = approx();
    apply(&mut c, scene());
    c.commit().unwrap();
    c.set_scroll_offset(6, point(px(0.0), px(200.0)), u32::MAX);
    c.commit();
    c.apply(Op::Command {
        id: 6,
        command: Command::ScrollTo {
            x: px(0.0),
            y: px(80.0),
            animated: false,
        },
    })
    .unwrap();
    c.set_ui_scale(1.25);
    let batch = c.commit().unwrap();
    let scrolled: Vec<_> = (batch.items.iter())
        .filter_map(|i| match i {
            MountItem::Command {
                id: 6,
                command: Command::ScrollTo { y, .. },
            } => Some(*y),
            _ => None,
        })
        .collect();
    assert_eq!(scrolled.last(), Some(&px(100.0)), "{scrolled:?}");
}

#[test]
fn animated_lengths_are_bound_through_a_scaled_node() {
    let mut c = core();
    at_ratio(&mut c, 2.0, 1.25);
    c.set_ui_scale(1.25);
    let mut s = Style::default();
    s.view.transform.push(TransformKind::TranslateX, 0.0);
    s.animated.push((AnimationProp::Transform(0), 7));
    s.animated.push((AnimationProp::Opacity, 9));
    apply(
        &mut c,
        vec![
            Op::Animation(AnimationOp::CreateValue {
                node: 7,
                value: 4.0,
            }),
            Op::Animation(AnimationOp::CreateValue {
                node: 9,
                value: 1.0,
            }),
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::SetStyle {
                id: 2,
                style: Box::new(s),
                patch: StylePatch::default(),
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    let bindings = batch
        .items
        .iter()
        .find_map(|i| match i {
            MountItem::AnimationBindings { id: 2, bindings } => Some(bindings.clone()),
            _ => None,
        })
        .unwrap();
    let bound = |prop| bindings.iter().find(|(p, _)| *p == prop).map(|b| b.1);
    // Opacity is no length: bound to the app's node.
    assert_eq!(bound(AnimationProp::Opacity), Some(9));
    // The translation is bound to the app's node times the scale.
    let proxy = bound(AnimationProp::Transform(0)).unwrap();
    assert_ne!(proxy, 7);
    let (scale_node, at) = batch
        .items
        .iter()
        .enumerate()
        .find_map(|(at, i)| match i {
            MountItem::Animation(AnimationOp::CreateMath {
                node,
                op: MathOp::Mul,
                a: Operand::Node(7),
                b: Operand::Node(scale),
            }) if *node == proxy => Some((*scale, at)),
            _ => None,
        })
        .unwrap();
    assert!(batch.items[..at].iter().any(|i| matches!(
        i,
        MountItem::Animation(AnimationOp::CreateValue { node, value })
            if *node == scale_node && *value == 1.25
    )));

    // A new scale sets the scale node; releasing the app's node releases
    // the proxy too.
    c.set_ui_scale(1.5);
    apply(
        &mut c,
        vec![Op::Animation(AnimationOp::Release { node: 7 })],
    );
    let batch = c.commit().unwrap();
    assert!(batch.items.iter().any(|i| matches!(
        i,
        MountItem::Animation(AnimationOp::Set { node, value })
            if *node == scale_node && *value == 1.5
    )));
    assert!(batch.items.iter().any(|i| matches!(
        i,
        MountItem::Animation(AnimationOp::Release { node }) if *node == proxy
    )));
}

#[test]
fn events_come_back_in_the_apps_points() {
    let mut payload = EventPayload::Mouse(crate::MouseEvent {
        position: point(px(25.0), px(50.0)),
        page_position: point(px(125.0), px(250.0)),
        ..Default::default()
    });
    payload.unscale(1.25);
    let EventPayload::Mouse(e) = &payload else {
        unreachable!()
    };
    assert_eq!(e.position, point(px(20.0), px(40.0)));
    assert_eq!(e.page_position, point(px(100.0), px(200.0)));

    let mut aux = EventPayload::AuxClick(
        crate::AuxClickEvent::new(
            point(px(25.0), px(50.0)),
            point(px(125.0), px(250.0)),
            Default::default(),
            crate::AuxClickButton::Other(5),
        )
        .with_press_target(7, 42),
    );
    aux.unscale(1.25);
    let EventPayload::AuxClick(aux) = &aux else {
        unreachable!()
    };
    assert_eq!(aux.position, point(px(20.0), px(40.0)));
    assert_eq!(aux.page_position, point(px(100.0), px(200.0)));
    assert_eq!(aux.button, crate::AuxClickButton::Other(5));
    assert_eq!(aux.press_target, Some((7, 42)));

    // A map's points, sizes and bounds are lengths; its numbers are not.
    let mut payload = EventPayload::Map(vec![
        ("offset", PayloadValue::Point(point(px(8.0), px(16.0)))),
        ("size", PayloadValue::Size(size_pt(80.0, 40.0))),
        ("index", PayloadValue::Number(3.0)),
    ]);
    payload.unscale(0.8);
    let EventPayload::Map(fields) = &payload else {
        unreachable!()
    };
    assert_eq!(fields[0].1, PayloadValue::Point(point(px(10.0), px(20.0))));
    assert_eq!(fields[1].1, PayloadValue::Size(size_pt(100.0, 50.0)));
    assert_eq!(fields[2].1, PayloadValue::Number(3.0));

    // The room the window's buttons take in the app's own title bar.
    let mut payload = EventPayload::Window(Box::new(crate::desktop::WindowEvent::TitleBar(
        crate::geometry::Edges {
            top: px(50.0),
            left: px(75.0),
            ..Default::default()
        },
    )));
    payload.unscale(1.25);
    assert!(matches!(
        &payload,
        EventPayload::Window(event) if matches!(
            **event,
            crate::desktop::WindowEvent::TitleBar(area)
                if area.top == px(40.0) && area.left == px(60.0)
        )
    ));
}

/// The height a window that fits its content's height asks for, the
/// content `content` points tall at UI scale `scale` ([`Core::fit_window`]).
fn fitted_height(content: f32, scale: f32) -> Option<f32> {
    use StyleValue::{Number, Str};

    use crate::desktop::{
        DesktopCommand, OpenWindow, SizeToContent, WindowAttributes, WindowRequest,
    };

    let mut c = approx();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    if scale != 1.0 {
        c.set_ui_scale(scale);
    }
    let mut open = OpenWindow {
        implicit: true,
        ..OpenWindow::default()
    };
    open.options.id = "main".into();
    open.options.default_size = Some(size_pt(600.0, 300.0));
    open.options.attributes = WindowAttributes {
        size_to_content: Some(SizeToContent::Height),
        ..Default::default()
    };
    add(&mut c, 2, Tag::Modal, ROOT_ID, &[]);
    add(
        &mut c,
        3,
        Tag::View,
        2,
        &[("width", Str("100%")), ("height", Number(content))],
    );
    apply(
        &mut c,
        vec![Op::Command {
            id: 2,
            command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
        }],
    );
    let batch = c.commit()?;
    batch.items.iter().find_map(|item| match item {
        MountItem::Command {
            id: 2,
            command: Command::Desktop(command),
        } => match &**command {
            DesktopCommand::Request(WindowRequest::SetContentSize { height, .. }) => {
                height.map(|h| h.0)
            }
            _ => None,
        },
        _ => None,
    })
}

/// A window fits whole points of the screen that hold its content, rounded
/// once after the scale and without the error of `f32`; at 1.0 as before.
#[test]
fn a_fitted_window_is_whole_points_of_its_content_rounded_once() {
    // Rounded before the scale too, it would be 52.
    assert_eq!(fitted_height(25.1, 2.0), Some(51.0));
    // `30.000002` in `f32`.
    assert_eq!(fitted_height(25.0, 1.2), Some(30.0));
    assert_eq!(fitted_height(25.1, 1.2), Some(31.0));
    assert_eq!(fitted_height(100.0, 1.5), Some(150.0));
    assert_eq!(fitted_height(25.1, 1.0), Some(26.0));
    assert_eq!(fitted_height(25.0, 1.0), Some(25.0));
}

/// A window backend (a host's own windows, a test's fake) gets a window's
/// commands without the batch, which is converted as a whole: they are
/// converted on their way to it.
#[test]
fn a_window_backend_gets_the_bar_in_the_screens_points() {
    use std::sync::{Arc, Mutex};

    use crate::desktop::{
        DesktopCommand, OpenWindow, TitleBarOptions, TitleBarStyle, WindowAttributes, WindowBackend,
    };

    #[derive(Default)]
    struct Recorder(Mutex<Vec<DesktopCommand>>);
    impl WindowBackend for Recorder {
        fn command(&self, _: NodeId, command: &DesktopCommand) {
            self.0.lock().unwrap().push(command.clone());
        }
    }

    let backend = Arc::new(Recorder::default());
    let mut c = approx();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    c.set_window_backend(Some(backend.clone()));
    c.set_ui_scale(1.5);
    let bar = |height: f32, x: f32, y: f32| TitleBarOptions {
        style: TitleBarStyle::Hidden,
        height: Some(px(height)),
        controls_offset: Some(point(px(x), px(y))),
        ..Default::default()
    };
    let mut open = OpenWindow::default();
    open.options.id = "panel".into();
    open.options.default_size = Some(size_pt(400.0, 300.0));
    open.options.attributes = WindowAttributes {
        title_bar: Some(bar(40.0, 16.0, 12.0)),
        ..Default::default()
    };
    add(&mut c, 2, Tag::Modal, ROOT_ID, &[]);
    apply(
        &mut c,
        vec![Op::Command {
            id: 2,
            command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
        }],
    );
    let _ = c.commit();
    let opened = backend
        .0
        .lock()
        .unwrap()
        .iter()
        .find_map(|command| match command {
            DesktopCommand::OpenWindow(open) => Some(open.options.attributes.title_bar),
            _ => None,
        });
    assert_eq!(opened, Some(Some(bar(60.0, 24.0, 18.0))));

    backend.0.lock().unwrap().clear();
    c.set_ui_scale(2.0);
    let _ = c.commit();
    assert_eq!(
        *backend.0.lock().unwrap(),
        [DesktopCommand::SetAttributes(Box::new(WindowAttributes {
            title_bar: Some(bar(80.0, 32.0, 24.0)),
            ..Default::default()
        }))]
    );
}

/// A window's frame is in the screen's points at every scale; the bar the
/// app draws in it and the content it fits are in the app's, and go out
/// again when the scale changes.
#[test]
fn a_windows_own_bar_and_fitted_content_follow_the_scale() {
    use StyleValue::{Number, Str};

    use crate::desktop::{
        DesktopCommand, OpenWindow, SizeToContent, TitleBarOptions, TitleBarStyle,
        WindowAttributes, WindowRequest,
    };

    let mut c = approx();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    c.set_ui_scale(1.5);
    let bar = |height: f32, x: f32, y: f32| TitleBarOptions {
        style: TitleBarStyle::Hidden,
        height: Some(px(height)),
        controls_offset: Some(point(px(x), px(y))),
        ..Default::default()
    };
    let min_size = Some(Some(size_pt(480.0, 200.0)));
    let mut open = OpenWindow {
        implicit: true,
        ..OpenWindow::default()
    };
    open.options.id = "main".into();
    open.options.default_size = Some(size_pt(600.0, 300.0));
    open.options.attributes = WindowAttributes {
        min_size,
        size_to_content: Some(SizeToContent::Height),
        title_bar: Some(bar(40.0, 16.0, 12.0)),
        ..Default::default()
    };
    add(&mut c, 2, Tag::Modal, ROOT_ID, &[]);
    add(
        &mut c,
        3,
        Tag::View,
        2,
        &[("width", Str("100%")), ("height", Number(100.0))],
    );
    apply(
        &mut c,
        vec![Op::Command {
            id: 2,
            command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
        }],
    );
    let commands = |batch: &MountBatch| -> Vec<DesktopCommand> {
        batch
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    id: 2,
                    command: Command::Desktop(command),
                } => Some((**command).clone()),
                _ => None,
            })
            .collect()
    };
    let fitted = |height: f32| {
        DesktopCommand::Request(WindowRequest::SetContentSize {
            width: None,
            height: Some(px(height)),
        })
    };

    let batch = c.commit().unwrap();
    let sent = commands(&batch);
    let opened = sent.iter().find_map(|command| match command {
        DesktopCommand::OpenWindow(open) => Some(&open.options),
        _ => None,
    });
    let options = opened.expect("the window opens");
    assert_eq!(options.default_size, Some(size_pt(600.0, 300.0)));
    assert_eq!(options.attributes.min_size, min_size);
    assert_eq!(options.attributes.title_bar, Some(bar(60.0, 24.0, 18.0)));
    assert!(sent.contains(&fitted(150.0)), "{sent:?}");
    // Laid out as wide as it opens, before the platform reports its size.
    assert_eq!(frame_of(&batch, 3).map(|f| f.size.width), Some(px(600.0)));

    c.set_ui_scale(2.0);
    let batch = c.commit().unwrap();
    let sent = commands(&batch);
    assert_eq!(
        sent,
        [
            DesktopCommand::SetAttributes(Box::new(WindowAttributes {
                title_bar: Some(bar(80.0, 32.0, 24.0)),
                ..Default::default()
            })),
            fitted(200.0),
        ]
    );
    assert_eq!(frame_of(&batch, 3).map(|f| f.size.width), Some(px(600.0)));
}

#[test]
fn a_press_at_a_scaled_view_lands_on_it() {
    // The platform hit tests its views at their scaled frames and reports
    // the press in its points; converted back, it is inside the view's
    // bounds the app measures.
    for scale in [1.0, 1.25, 0.8] {
        let (batch, c) = frames_at(scale, 2.0);
        let frame = frame_of(&batch, 2).unwrap();
        let center = point(
            frame.origin.x + frame.size.width / 2.0,
            frame.origin.y + frame.size.height / 2.0,
        );
        let mut payload = EventPayload::Press(crate::PressEvent {
            position: center,
            page_position: center,
            ..Default::default()
        });
        payload.unscale(scale);
        let EventPayload::Press(press) = &payload else {
            unreachable!()
        };
        let measured = c.measure(2).unwrap();
        let bounds = Bounds {
            origin: measured.page,
            size: measured.frame.size,
        };
        assert!(
            bounds.contains(&press.page_position),
            "scale {scale}: {:?} in {bounds:?}",
            press.page_position
        );
        assert_eq!(press.page_position, point(px(60.0), px(30.0)));
    }
}

#[test]
fn popup_menu_anchor_scales_back_to_the_platforms_points() {
    use crate::desktop::{DesktopCommand, MenuItem};

    for scale in [1.0, 1.25, 0.8] {
        let mut c = approx();
        at_ratio(&mut c, 2.0, scale);
        c.set_ui_scale(scale);
        let _ = c.commit().unwrap();

        // A context menu event arrives at platform point (100, 60); the core
        // hands it to the app in app points, and a PopupMenu anchored at that
        // page_position returns to platform point (100, 60).
        let mut payload = EventPayload::ContextMenu(crate::ContextMenuEvent {
            position: point(px(25.0), px(15.0)),
            page_position: point(px(100.0), px(60.0)),
            ..Default::default()
        });
        payload.unscale(scale);
        let EventPayload::ContextMenu(event) = payload else {
            unreachable!()
        };

        let items: Arc<[MenuItem]> = Arc::from([MenuItem::Separator]);
        apply(
            &mut c,
            vec![
                Op::Command {
                    id: ROOT_ID,
                    command: Command::Desktop(Box::new(DesktopCommand::PopupMenu {
                        items: items.clone(),
                        at: Some(event.page_position),
                    })),
                },
                Op::Command {
                    id: ROOT_ID,
                    command: Command::Desktop(Box::new(DesktopCommand::PopupMenu {
                        items,
                        at: None,
                    })),
                },
            ],
        );
        let batch = c.commit().unwrap();
        let anchors: Vec<Option<Point<Points>>> = batch
            .items
            .iter()
            .filter_map(|item| match item {
                MountItem::Command {
                    command: Command::Desktop(desktop),
                    ..
                } => match desktop.as_ref() {
                    DesktopCommand::PopupMenu { at, .. } => Some(*at),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(
            anchors,
            vec![Some(point(px(100.0), px(60.0))), None],
            "scale {scale}"
        );
    }
}

#[test]
fn view_props_pan_activation_and_ripple_scale_with_ui_scale() {
    use crate::props::{PanActivation, PanDirection, Ripple};

    let mut c = approx();
    at_ratio(&mut c, 2.0, 1.0);
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 3, Tag::View, ROOT_ID, &[]);
    apply(
        &mut c,
        vec![
            Op::SetProp {
                id: 2,
                prop: Prop::PanActivation(Some(PanActivation {
                    active_offset_x: Some(px(12.0)),
                    active_offset_y: Some(px(16.0)),
                    fail_offset_x: Some(px(8.0)),
                    fail_offset_y: Some(px(20.0)),
                    direction: Some(PanDirection::Right),
                    edge: None,
                })),
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Ripple(Some(Ripple {
                    color: None,
                    borderless: false,
                    radius: Some(px(24.0)),
                    foreground: false,
                })),
            },
            Op::SetProp {
                id: 3,
                prop: Prop::PanActivation(Some(PanActivation {
                    active_offset_x: Some(px(10.0)),
                    active_offset_y: None,
                    fail_offset_x: None,
                    fail_offset_y: Some(px(6.0)),
                    direction: None,
                    edge: None,
                })),
            },
            Op::SetProp {
                id: 3,
                prop: Prop::Ripple(Some(Ripple {
                    color: None,
                    borderless: true,
                    radius: None,
                    foreground: true,
                })),
            },
        ],
    );

    let props_of = |batch: &MountBatch, target: NodeId| {
        batch.items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == target => Some((**props).clone()),
            _ => None,
        })
    };

    for scale in [1.0, 1.25, 0.8] {
        at_ratio(&mut c, 2.0, scale);
        c.set_ui_scale(scale);
        let batch = c.commit().unwrap();

        let p2 = props_of(&batch, 2).expect("view 2 ViewProps");
        assert_eq!(
            p2.pan_activation,
            Some(PanActivation {
                active_offset_x: Some(px(12.0 * scale)),
                active_offset_y: Some(px(16.0 * scale)),
                fail_offset_x: Some(px(8.0 * scale)),
                fail_offset_y: Some(px(20.0 * scale)),
                direction: Some(PanDirection::Right),
                edge: None,
            }),
            "scale {scale}"
        );
        assert_eq!(
            p2.ripple.and_then(|r| r.radius),
            Some(px(24.0 * scale)),
            "scale {scale}"
        );

        let p3 = props_of(&batch, 3).expect("view 3 ViewProps");
        assert_eq!(
            p3.pan_activation,
            Some(PanActivation {
                active_offset_x: Some(px(10.0 * scale)),
                active_offset_y: None,
                fail_offset_x: None,
                fail_offset_y: Some(px(6.0 * scale)),
                direction: None,
                edge: None,
            }),
            "scale {scale}"
        );
        assert_eq!(p3.ripple.and_then(|r| r.radius), None, "scale {scale}");
    }
}

#[test]
fn overlay_anchor_bounds_scale_with_ui_scale_and_remount() {
    use StyleValue::Number;

    let mut c = approx();
    at_ratio(&mut c, 2.0, 1.0);
    add(
        &mut c,
        4,
        Tag::View,
        ROOT_ID,
        &[
            ("width", Number(80.0)),
            ("height", Number(40.0)),
            ("marginLeft", Number(120.0)),
            ("marginTop", Number(40.0)),
        ],
    );
    // Overlay has no `node.props` of its own: its `overlay_anchor` comes
    // purely from `OverlayState::native_anchor`.
    add(&mut c, 10, Tag::Overlay, 4, &[]);
    add(
        &mut c,
        12,
        Tag::View,
        10,
        &[("width", Number(160.0)), ("height", Number(80.0))],
    );
    apply(
        &mut c,
        vec![
            Op::SetProp {
                id: 10,
                prop: Prop::Overlay(crate::OverlayProp::Anchor(
                    crate::overlay::OverlayAnchor::Node(4),
                )),
            },
            Op::SetProp {
                id: 10,
                prop: Prop::Overlay(crate::OverlayProp::Align(crate::overlay::Align::Start)),
            },
        ],
    );
    c.set_root_overlay_room(ROOT_ID, Some(size_pt(1920.0, 1080.0)));

    let anchor_bounds = |batch: &MountBatch| {
        batch.items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id: 10, props } => props.overlay_anchor.map(|a| a.bounds),
            _ => None,
        })
    };

    for scale in [1.0, 1.25, 0.8] {
        at_ratio(&mut c, 2.0, scale);
        c.set_ui_scale(scale);
        let batch = c.commit().unwrap();
        let view4_frame = frame_of(&batch, 4).expect("anchor frame");
        assert_eq!(
            anchor_bounds(&batch),
            Some(view4_frame),
            "overlay_anchor.bounds should match anchor's mounted frame at scale {scale}"
        );
        assert_eq!(
            view4_frame,
            rect(120.0 * scale, 40.0 * scale, 80.0 * scale, 40.0 * scale),
            "scale {scale}"
        );
    }
}

#[test]
fn text_selection_margins_follow_auto_margins_and_ui_scale() {
    use crate::StyleValue::{Number, Str};
    let mut c = approx();
    at_ratio(&mut c, 2.0, 1.0);
    add(
        &mut c,
        2,
        Tag::View,
        ROOT_ID,
        &[("width", Number(300.0)), ("flexDirection", Str("column"))],
    );
    add(
        &mut c,
        3,
        Tag::Text,
        2,
        &[("marginLeft", Str("auto")), ("marginRight", Str("auto"))],
    );
    add(&mut c, 4, Tag::Text, 2, &[("marginLeft", Str("auto"))]);
    add(&mut c, 5, Tag::Text, 2, &[("marginLeft", Number(40.0))]);
    apply(
        &mut c,
        vec![
            Op::SetText {
                id: 3,
                text: "Center".into(),
            },
            Op::SetText {
                id: 4,
                text: "Right".into(),
            },
            Op::SetText {
                id: 5,
                text: "Fixed".into(),
            },
        ],
    );
    let batch = c.commit().unwrap();
    let margins_of = |batch: &MountBatch, target: NodeId| {
        batch.items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == target => Some(props.selection_margins),
            _ => None,
        })
    };
    let f3 = frame_of(&batch, 3).expect("center text frame");
    let m3 = margins_of(&batch, 3).expect("center text auto margins");
    assert!(
        m3.0.0 > 0.0 && m3.1.0 > 0.0,
        "expected symmetric auto margins, got {m3:?}"
    );
    assert!((f3.size.width.0 + m3.0.0 + m3.1.0 - 300.0).abs() <= 1.0);

    let f4 = frame_of(&batch, 4).expect("right text frame");
    let m4 = margins_of(&batch, 4).expect("right text auto margins");
    assert!(
        m4.0.0 > 0.0 && m4.1 == Points::ZERO,
        "expected left-only auto margin, got {m4:?}"
    );
    assert!((f4.size.width.0 + m4.0.0 - 300.0).abs() <= 1.0);

    // Explicit non-auto margins must not expand selection hit frames.
    assert_eq!(margins_of(&batch, 5), None);

    // UI scale remounts selection margins in platform points.
    at_ratio(&mut c, 2.0, 1.5);
    c.set_ui_scale(1.5);
    let scaled = c.commit().unwrap();
    let m3_scaled = margins_of(&scaled, 3).expect("scaled center margins");
    let m4_scaled = margins_of(&scaled, 4).expect("scaled right margins");
    assert!((m3_scaled.0.0 - m3.0.0 * 1.5).abs() <= 0.5);
    assert!((m3_scaled.1.0 - m3.1.0 * 1.5).abs() <= 0.5);
    assert!((m4_scaled.0.0 - m4.0.0 * 1.5).abs() <= 0.5);
    assert_eq!(m4_scaled.1, Points::ZERO);
}

#[test]
fn culled_aligned_text_emits_selection_margins_on_first_display_and_after_offscreen_resize() {
    use crate::StyleValue::{Number, Str};

    let mut c = approx();
    c.set_content_culling(true);
    at_ratio(&mut c, 2.0, 1.0);
    add(
        &mut c,
        2,
        Tag::Scroll,
        ROOT_ID,
        &[("width", Number(300.0)), ("height", Number(100.0))],
    );
    // Push the aligned texts far below the viewport so content culling holds them back.
    add(&mut c, 3, Tag::View, 2, &[("height", Number(2000.0))]);
    add(
        &mut c,
        4,
        Tag::View,
        2,
        &[("width", Number(300.0)), ("flexDirection", Str("column"))],
    );
    add(
        &mut c,
        5,
        Tag::Text,
        4,
        &[("marginLeft", Str("auto")), ("marginRight", Str("auto"))],
    );
    add(&mut c, 6, Tag::Text, 4, &[("marginLeft", Str("auto"))]);
    apply(
        &mut c,
        vec![
            Op::SetText {
                id: 5,
                text: "Center".into(),
            },
            Op::SetText {
                id: 6,
                text: "Right".into(),
            },
        ],
    );

    let created = |batch: &MountBatch, target: NodeId| {
        batch
            .items
            .iter()
            .any(|item| matches!(item, MountItem::Create { id, .. } if *id == target))
    };
    let deleted = |batch: &MountBatch, target: NodeId| {
        batch
            .items
            .iter()
            .any(|item| matches!(item, MountItem::Delete { id } if *id == target))
    };
    let margins_of = |batch: &MountBatch, target: NodeId| {
        batch.items.iter().rev().find_map(|item| match item {
            MountItem::ViewProps { id, props } if *id == target => Some(props.selection_margins),
            _ => None,
        })
    };

    // Initial commit at y=0: both aligned texts are culled off-screen.
    let initial = c.commit().unwrap();
    assert!(!created(&initial, 5) && !created(&initial, 6));

    // Scroll down so both texts materialize for the first time: selection_margins
    // must arrive immediately in that same commit without a follow-up relayout.
    c.set_scroll_offset(2, crate::geometry::point(Points::ZERO, Points(2000.0)), 0);
    let first_show = c.commit().unwrap();
    assert!(created(&first_show, 5) && created(&first_show, 6));
    let f5 = frame_of(&first_show, 5).expect("center frame on first display");
    let m5 = margins_of(&first_show, 5).expect("center selection_margins on first display");
    assert!(
        m5.0.0 > 0.0 && m5.1.0 > 0.0,
        "expected symmetric margins, got {m5:?}"
    );
    assert!((f5.size.width.0 + m5.0.0 + m5.1.0 - 300.0).abs() <= 1.0);

    let f6 = frame_of(&first_show, 6).expect("right frame on first display");
    let m6 = margins_of(&first_show, 6).expect("right selection_margins on first display");
    assert!(
        m6.0.0 > 0.0 && m6.1 == Points::ZERO,
        "expected left-only margin, got {m6:?}"
    );
    assert!((f6.size.width.0 + m6.0.0 - 300.0).abs() <= 1.0);

    // Scroll back to top so both texts are reclaimed (culled again), widen the
    // column while they are off-screen, then scroll back down.
    c.set_scroll_offset(2, crate::geometry::point(Points::ZERO, Points::ZERO), 0);
    let reclaimed = c.commit().unwrap();
    assert!(deleted(&reclaimed, 5) && deleted(&reclaimed, 6));

    apply(
        &mut c,
        vec![
            style_op(2, &[("width", Number(500.0)), ("height", Number(100.0))]),
            style_op(
                4,
                &[("width", Number(500.0)), ("flexDirection", Str("column"))],
            ),
        ],
    );
    let resized_offscreen = c.commit().unwrap();
    assert!(!created(&resized_offscreen, 5) && !created(&resized_offscreen, 6));

    c.set_scroll_offset(2, crate::geometry::point(Points::ZERO, Points(2000.0)), 0);
    let reshow = c.commit().unwrap();
    assert!(created(&reshow, 5) && created(&reshow, 6));
    let f5_wide = frame_of(&reshow, 5).expect("center frame after offscreen resize");
    let m5_wide = margins_of(&reshow, 5).expect("updated center selection_margins");
    assert!((f5_wide.size.width.0 + m5_wide.0.0 + m5_wide.1.0 - 500.0).abs() <= 1.0);
    assert!(m5_wide.0.0 > m5.0.0 + 90.0);

    let f6_wide = frame_of(&reshow, 6).expect("right frame after offscreen resize");
    let m6_wide = margins_of(&reshow, 6).expect("updated right selection_margins");
    assert!((f6_wide.size.width.0 + m6_wide.0.0 - 500.0).abs() <= 1.0);
    assert_eq!(m6_wide.1, Points::ZERO);
    assert!(m6_wide.0.0 > m6.0.0 + 190.0);
}
