//! The theme's base font size (the token `font-size`): the size of one
//! `rem`. Text at the default size and lengths in `rem` follow it, lengths
//! in points do not, as `Theme::font_size` does in GPUI Kit.

use super::{views::root_host, *};
use crate::{
    element::{Root, Tokens, rems},
    geometry::px,
    prelude::*,
};

/// [`crate::element::tokens::sample`] at the base font size `size`.
fn sized(size: f32) -> Tokens {
    let mut tokens = crate::element::tokens::sample();
    tokens.set_number("font-size", size);
    tokens
}

/// The width and the height of view `id`.
fn size_of(c: &Core<FakeEngine>, id: NodeId) -> (f32, f32) {
    let frame = c.nodes[c.key(id).unwrap() as usize].frame;
    (frame.size.width.0, frame.size.height.0)
}

/// The font size text `id` is drawn at.
fn font_size(c: &Core<FakeEngine>, id: NodeId) -> f32 {
    c.font_size_at(c.key(id).unwrap())
}

/// What `classes` make a view's size at the base font sizes 16, 20 and 16
/// again.
#[track_caller]
fn class_sizes(classes: &str, at_16: (f32, f32), at_20: (f32, f32)) {
    let mut c = core();
    view_with_classes(&mut c, 2, classes);
    c.commit().unwrap();
    assert_eq!(size_of(&c, 2), at_16, "{classes} at 16");
    for (size, expected) in [(20.0, at_20), (16.0, at_16)] {
        c.set_tokens(sized(size));
        c.commit();
        assert_eq!(size_of(&c, 2), expected, "{classes} at {size}");
    }
}

#[test]
fn classes_in_rem_follow_and_those_in_points_stay() {
    class_sizes("w-10 h-4", (40.0, 16.0), (50.0, 20.0));
    class_sizes("w-[2rem] h-[calc(1rem+4px)]", (32.0, 20.0), (40.0, 24.0));
    class_sizes("w-[30px] h-[7px]", (30.0, 7.0), (30.0, 7.0));
    class_sizes("max-w-3xs w-full h-px", (256.0, 1.0), (320.0, 1.0));
    class_sizes("basis-3xs shrink-0 w-px", (1.0, 256.0), (1.0, 320.0));
    // The window's breakpoints stay: `sm` is 640 points, the window 320.
    class_sizes("w-1 h-1 sm:w-2", (4.0, 4.0), (5.0, 5.0));
    class_sizes("w-1 h-1 min-[20rem]:w-2", (8.0, 4.0), (10.0, 5.0));
}

#[test]
fn inline_styles_in_rem_follow_and_those_in_points_stay() {
    use StyleValue::{Number, Str};
    let mut c = core();
    views(
        &mut c,
        &[(2, ROOT_ID, ""), (3, ROOT_ID, ""), (4, ROOT_ID, "p-1")],
    );
    let ops = vec![
        style_op(2, &[("flex", Str("0 0 2rem")), ("width", Number(10.0))]),
        style_op(3, &[("flex", Str("0 0 40px")), ("width", Number(8.0))]),
        // Beside classes.
        style_op(4, &[("flex", Str("0 0 3rem")), ("width", Number(30.0))]),
    ];
    apply(&mut c, ops);
    let at_16 = [(10.0, 32.0), (8.0, 40.0), (30.0, 48.0)];
    let at_20 = [(10.0, 40.0), (8.0, 40.0), (30.0, 60.0)];
    let shown = |c: &Core<FakeEngine>| [2, 3, 4].map(|id| size_of(c, id));
    c.commit().unwrap();
    assert_eq!(shown(&c), at_16);
    c.set_tokens(sized(20.0));
    c.commit().unwrap();
    assert_eq!(shown(&c), at_20);
    // One set at that size.
    apply(
        &mut c,
        vec![style_op(
            2,
            &[("flex", Str("0 0 1rem")), ("width", Number(10.0))],
        )],
    );
    c.commit().unwrap();
    assert_eq!(size_of(&c, 2), (10.0, 20.0));
    c.set_tokens(sized(16.0));
    c.commit().unwrap();
    assert_eq!(size_of(&c, 2), (10.0, 16.0));
}

#[test]
fn text_without_a_size_follows_and_a_size_in_points_stays() {
    let mut c = core();
    apply(&mut c, boxed_text(2, "default"));
    c.commit().unwrap();
    assert_eq!(font_size(&c, 2), 14.0);
    c.set_tokens(sized(20.0));
    c.commit().unwrap();
    assert_eq!(font_size(&c, 2), 17.5);
    apply(
        &mut c,
        vec![style_op(2, &[("fontSize", StyleValue::Number(14.0))])],
    );
    c.commit();
    assert_eq!(font_size(&c, 2), 14.0);
    apply(&mut c, vec![class_op(2, "text-sm"), style_op(2, &[])]);
    c.commit();
    assert_eq!(font_size(&c, 2), 17.5);
}

#[component]
fn Presets() -> impl IntoElement {
    view()
        .w(rems(2.0))
        .h(px(24.0))
        .child(text("preset").text_sm())
        .child(text("points").text_size(px(13.0)))
}

#[test]
fn rust_styles_in_rem_follow_and_those_in_points_stay() {
    let mut c = core();
    c.mount_root(&Root::of::<Presets>());
    c.commit().unwrap();
    let ids: Vec<NodeId> = c.nodes.iter().map(|(_, n)| n.id).collect();
    let has = |c: &Core<FakeEngine>, size| ids.iter().any(|&id| size_of(c, id) == size);
    let fonts = |c: &Core<FakeEngine>, n| ids.iter().any(|&id| font_size(c, id) == n);
    assert!(has(&c, (32.0, 24.0)) && fonts(&c, 14.0) && fonts(&c, 13.0));
    c.set_tokens(sized(20.0));
    c.commit().unwrap();
    assert!(has(&c, (40.0, 24.0)) && fonts(&c, 17.5) && fonts(&c, 13.0));
    c.set_tokens(sized(16.0));
    c.commit().unwrap();
    assert!(has(&c, (32.0, 24.0)) && fonts(&c, 14.0) && fonts(&c, 13.0));
}

/// A view with a height in `rem` and bound paint, which a press changes.
#[component]
fn Painted() -> impl IntoElement {
    let on = signal(false);
    view()
        .on_press(move |_: &()| on.set(true))
        .w(px(40.0))
        .h(rems(1.0))
        .bg(move || rgb(if on.get() { 0xff0000 } else { 0x0000ff }))
        .opacity(move || if on.get() { 0.5_f32 } else { 1.0 })
        .translate_x(move || px(if on.get() { 6.0 } else { 2.0 }))
}

#[test]
fn what_a_binding_painted_stays_when_the_size_changes() {
    let mut c = core();
    c.mount_root(&Root::of::<Painted>());
    let host = root_host(&c.commit().unwrap());
    let paint = |c: &Core<FakeEngine>| {
        let view = &c.nodes[c.key(host).unwrap() as usize].view_style;
        (view.background_color, view.opacity, view.transform)
    };
    let before = paint(&c);
    c.component_event(host, EventKind::Press, &EventPayload::None);
    c.commit().unwrap();
    let painted = paint(&c);
    assert_eq!((painted.0, painted.1), (Color(0xff00_00ff), 0.5));
    assert_ne!(painted.2, before.2);
    for size in [20.0, 16.0] {
        c.set_tokens(sized(size));
        c.commit().unwrap();
        assert_eq!(size_of(&c, host), (40.0, size));
        assert_eq!(paint(&c), painted, "at {size}");
    }
}

#[test]
fn inline_rem_follows_beside_a_current_color_and_in_capitals() {
    use StyleValue::Str;
    let mut c = core();
    views(&mut c, &[(2, ROOT_ID, ""), (3, ROOT_ID, "")]);
    let rem = Str("0 1rem 2rem currentColor");
    let points = Str("0 20px 40px currentColor");
    apply(
        &mut c,
        vec![
            style_op(2, &[("flex", Str("0 0 2REM")), ("boxShadow", rem)]),
            style_op(3, &[("flex", Str("0 0 40px")), ("boxShadow", points)]),
        ],
    );
    c.commit().unwrap();
    assert_eq!(size_of(&c, 2).1, 32.0);
    c.set_tokens(sized(20.0));
    c.commit().unwrap();
    assert_eq!(size_of(&c, 2).1, 40.0);
    let [a, b] = [2, 3].map(|id| c.nodes[c.key(id).unwrap() as usize].view_style.clone());
    assert_eq!(a, b);
}

/// A `rem` inside a transform, a gradient or a clip path of an inline style.
#[test]
fn inline_rem_inside_a_value_follows() {
    use StyleValue::Str;
    for (key, rem, points) in [
        ("transform", "translateX(1rem)", "translateX(20px)"),
        ("clipPath", "inset(1rem)", "inset(20px)"),
        (
            "backgroundImage",
            "linear-gradient(#ff0000 1rem, #0000ff 2rem)",
            "linear-gradient(#ff0000 20px, #0000ff 40px)",
        ),
    ] {
        let mut c = core();
        views(&mut c, &[(2, ROOT_ID, ""), (3, ROOT_ID, "")]);
        let ops = [(2, rem), (3, points)].map(|(id, v)| style_op(id, &[(key, Str(v))]));
        apply(&mut c, ops.into());
        c.commit().unwrap();
        c.set_tokens(sized(20.0));
        c.commit().unwrap();
        let [a, b] = [2, 3].map(|id| c.nodes[c.key(id).unwrap() as usize].view_style.clone());
        assert_eq!(a, b, "{key}");
    }
}

/// Each kind of property with one length in `rem`, which most are kept without
/// their text: the same as the points it stands for, at every base font size.
#[test]
fn one_inline_length_in_rem_is_the_points_it_stands_for() {
    use StyleValue::Str;
    for (key, rem, at_16, at_20) in [
        ("strokeWidth", "0.125rem", "2px", "2.5px"),
        ("fontSize", "1.25rem", "20px", "25px"),
        ("fontSize", " 1.25REM ", "20px", "25px"),
        ("textIndent", "-0.5rem", "-8px", "-10px"),
        ("lineHeight", "1.5rem", "24px", "30px"),
        ("letterSpacing", "0.125rem", "2px", "2.5px"),
        ("verticalAlign", "0.5rem", "8px", "10px"),
        ("textDecorationThickness", "0.125rem", "2px", "2.5px"),
        ("flex", "0 0 1.5rem", "0 0 24px", "0 0 30px"),
        ("flex", "2 1.5REM ", "2 24px", "2 30px"),
        ("flex", "1.5rem", "24px", "30px"),
        // Not one length: it keeps its text.
        (
            "boxShadow",
            "0 0.25rem 1rem #000",
            "0 4px 16px #000",
            "0 5px 20px #000",
        ),
    ] {
        let style = |value, scale| {
            let mut patch = crate::StylePatch::default();
            patch.set(&mut Default::default(), key, Str(value)).unwrap();
            let mut style = crate::Style::default();
            patch.apply_at(&mut style, scale);
            format!("{style:?}")
        };
        for (scale, points) in [(1.0, at_16), (1.25, at_20)] {
            assert_eq!(style(rem, scale), style(points, 1.0), "{key} at {scale}");
        }
        assert_ne!(style(rem, 1.0), style(rem, 1.25), "{key}");
    }
    // Below the least one it takes: that one, at every size.
    let mut patch = crate::StylePatch::default();
    patch
        .set(
            &mut Default::default(),
            "textDecorationThickness",
            Str("-1rem"),
        )
        .unwrap();
    for scale in [1.0, 1.25] {
        let (mut style, mut zero) = <(crate::Style, crate::Style)>::default();
        patch.apply_at(&mut style, scale);
        zero.set("textDecorationThickness", Str("0")).unwrap();
        assert_eq!(format!("{style:?}"), format!("{zero:?}"), "at {scale}");
    }
}

/// A value as a style keeps it: parsed, then its lengths in `rem` marked.
fn kept(key: crate::StyleKey, text: &str) -> crate::PropertyValue {
    let before = crate::css::rems_read();
    let mut value = key.parse_value(StyleValue::Str(text)).expect(text);
    value.keep_rem(key, text, before);
    value
}

/// Styles written alike share the value kept with its text; another property,
/// text or a value without a `rem` takes no part in it.
#[test]
fn values_written_alike_in_rem_are_kept_once() {
    use crate::{PropertyValue, StyleKey};
    let shared = |a: &PropertyValue, b: &PropertyValue| match (a, b) {
        (PropertyValue::Rem(a), PropertyValue::Rem(b)) => std::rc::Rc::ptr_eq(a, b),
        other => panic!("{other:?}"),
    };
    let clip = "polygon(0 0, 1rem 0, 1rem 4px)";
    let others = [
        (StyleKey::BoxShadow, "0 1px 1rem red"),
        (StyleKey::TextShadow, "0 1px 1rem red, 0 0 1px red"),
        (
            StyleKey::BackgroundImage,
            "linear-gradient(red 1rem, blue 2rem)",
        ),
        (StyleKey::ClipPath, "polygon(0 0, 2rem 0, 1rem 4px)"),
    ];
    let first = kept(StyleKey::ClipPath, clip);
    let firsts = others.map(|(key, text)| kept(key, text));
    // A row has several, which do not take each other's place.
    for _ in 0..3 {
        assert!(shared(&first, &kept(StyleKey::ClipPath, clip)));
        for ((key, text), first) in others.iter().zip(&firsts) {
            assert!(shared(first, &kept(*key, text)), "{text}");
        }
    }
    assert!(!shared(&first, &firsts[3]));
    assert_ne!(first, firsts[3]);
    // Many others in between: made again, and equal.
    for n in 0..40 {
        kept(
            StyleKey::ClipPath,
            &format!("polygon(0 0, {n}rem 0, 1px 1px)"),
        );
    }
    let again = kept(StyleKey::ClipPath, clip);
    assert!(!shared(&first, &again));
    assert_eq!(first, again);
    let points = kept(StyleKey::ClipPath, "polygon(0 0, 16px 0, 1px 4px)");
    assert!(!points.reads_rem());
}

/// A transform, an `inset()` and filters keep which of their lengths are in
/// `rem`, without their text: the same value as their text parsed at the size.
#[test]
fn lengths_marked_as_rem_are_those_written_so() {
    use crate::{PropertyValue as V, StyleKey as K};
    let marked = [
        (K::Transform, "translateX(1rem)"),
        (K::Transform, "translate(16px, 1rem)"),
        (K::Transform, "translate(1rem, 16px)"),
        (K::Transform, "translate(0, -1.5REM) rotate(16deg)"),
        (K::Transform, "scale(16) translateX(1rem) scale(2, 3)"),
        (K::Transform, "scale(0) translateX( 1rem ) translateY(50%)"),
        (
            K::Transform,
            "skew(1deg, 2deg) perspective(50rem) rotateY(.25turn)",
        ),
        (
            K::Transform,
            "translateX(1e1rem) translateX(+1rem) translateX(12pt)",
        ),
        (K::Transform, "translate(1rem\u{a0}, 1rem)"),
        (K::Translate, "1rem"),
        (K::Translate, "16px 1rem"),
        (K::Translate, "50% 1rem"),
        (K::ClipPath, "inset(1rem)"),
        (K::ClipPath, "inset(16px 1rem)"),
        (K::ClipPath, "inset(1rem 16px 50%)"),
        (K::ClipPath, "inset(0 1rem 0 16px round 1rem)"),
        (K::ClipPath, "inset(16px round 16px 1rem 4px)"),
        (K::Filter, "blur(1rem)"),
        (
            K::Filter,
            "brightness(16) blur(1rem) hue-rotate(16deg) blur(16px)",
        ),
        (K::BackdropFilter, "saturate(180%) blur(0.5rem)"),
        (K::Filter, "brightness() blur() blur(1rem)"),
        (K::Filter, "blur(1rem) drop-shadow(0 1px 1rem #1e1e16)"),
        (K::Filter, "drop-shadow(-1rem #1e1e16 16px)"),
        (K::BackdropFilter, "drop-shadow(1rem 16px 2px) blur(2px)"),
        (K::ClipPath, "inset(calc(1px + 50%) 1rem)"),
        (K::ClipPath, "inset(calc(1rem + 4px) 2rem)"),
        (K::ClipPath, "inset(0rem)"),
        (
            K::ClipPath,
            "inset(1rem calc((50% - 1rem) * 2) 16px calc(8px - 1rem / 2))",
        ),
        (K::ClipPath, "inset(1px 2px 3px 1rem round 1px 1rem)"),
        (K::TextShadow, "0 1px 1rem #ff0000"),
        (K::TextShadow, "#ff0000 16px -1rem"),
        (K::MarginTop, "calc(0.5rem + env(safe-area-inset-top))"),
        (K::MarginLeft, "calc(env(safe-area-inset-left) + -1rem)"),
        (K::Padding, "calc(env(safe-area-inset-bottom) + 1REM)"),
        (
            K::GridTemplateColumns,
            "minmax(10rem, 24fr) minmax(4rem, 4fr)",
        ),
        (
            K::GridTemplateRows,
            "[a] 1rem [b] repeat(2, [c] minmax(0, 2rem) 0px) fit-content(3rem) 50% auto",
        ),
    ];
    // Kept with their text: a number of theirs is no length of the value.
    let written = [
        (K::ClipPath, "inset(calc(1rem + 4px) 2rem round 1rem)"),
        (K::ClipPath, "polygon(0 0, 1rem 0, 1rem 16px)"),
        (K::TextShadow, "0 1px 1rem #ff0000, 0 1px 4px #00ff00"),
        (K::MarginTop, "calc(1rem + env(unknown, 1px))"),
        (K::MarginTop, "env(unknown, 1rem)"),
        (K::GridTemplateColumns, "1rem 16px"),
        (K::GridTemplateColumns, "repeat(2, 1rem minmax(4px, 1fr))"),
    ];
    // More than there are bits for.
    let many = |one: &str| [one; 33].join(" ");
    let (moves, blurs) = (many("translateX(1rem)"), many("blur(1rem)"));
    let written = (written.into_iter())
        .chain([(K::Transform, &*moves), (K::Filter, &*blurs)])
        .collect::<Vec<_>>();
    let texts = marked.iter().map(|v| (v, true));
    for (&(key, text), marks) in texts.chain(written.iter().map(|v| (v, false))) {
        let value = kept(key, text);
        assert!(value.reads_rem(), "{text}");
        let kind = matches!(
            value,
            V::TransformRems(..)
                | V::InsetRems(..)
                | V::InsetSums(..)
                | V::FilterRems(..)
                | V::TextShadowRems(..)
                | V::EnvRems(..)
                | V::GridRems(_)
        );
        assert_eq!(kind, marks, "{text}");
        for size in [16.0, 20.0, 32.0] {
            let at = value.at_rem(key, px(size)).unwrap().unwrap();
            assert_eq!(
                at,
                key.parse_at(text, px(size)).unwrap(),
                "{text} at {size}"
            );
        }
        // A style takes 16 steps.
        if matches!(&value, V::Rem(written) if written.1.len() > 200 && key == K::Transform) {
            continue;
        }
        let (mut plain, mut again) = (crate::Style::default(), crate::Style::default());
        plain.set(key.name(), StyleValue::Str(text)).unwrap();
        again.apply_value(key, &value).unwrap();
        assert_eq!(format!("{plain:?}"), format!("{again:?}"), "{text}");
    }
    // Its part in `rem` is more than a number holds; the length is not.
    let text = "inset(calc((1.25e37rem - 2e38px) * 4))";
    let value = kept(K::ClipPath, text);
    assert_eq!(
        value.at_rem(K::ClipPath, px(16.0)).unwrap().unwrap(),
        K::ClipPath.parse_at(text, px(16.0)).unwrap()
    );
    for (key, text) in [
        (K::Transform, "translateX(16px)"),
        (K::Filter, "blur(2px)"),
        (K::GridTemplateColumns, "16px 1fr"),
    ] {
        assert!(!kept(key, text).reads_rem(), "{text}");
    }
}

/// A line height in `rems()` that a `Style` was given as a value.
#[test]
fn a_line_height_in_rems_of_a_style_follows() {
    use crate::{LineHeight, PropertyValue, StyleKey, geometry::rems};
    let value = PropertyValue::LineHeight(LineHeight::Rems(rems(1.5).0));
    let mut patch = crate::StylePatch::default();
    let decl = crate::StyleDecl::Set(StyleKey::LineHeight, value);
    patch
        .push(&mut Default::default(), decl)
        .expect("a line height");
    assert!(patch.reads_rem());
    for (scale, points) in [(1.0, 24.0), (1.25, 30.0)] {
        let mut style = crate::Style::default();
        patch.apply_at(&mut style, scale);
        let mut expected = crate::Style::default();
        expected
            .set(
                StyleKey::LineHeight.name(),
                StyleValue::Str(&format!("{points}px")),
            )
            .unwrap();
        assert_eq!(format!("{style:?}"), format!("{expected:?}"), "at {scale}");
    }
}

/// Borders and radii in points keep theirs, and a host's UI scale multiplies
/// with the base font size as it does with 16.
#[test]
fn borders_and_radii_in_points_stay_and_a_ui_scale_multiplies() {
    let mut c = core();
    view_with_classes(&mut c, 2, "w-10 h-[30px] border-2 rounded-[6px]");
    view_with_classes(&mut c, 3, "w-10 h-[30px] rounded-[0.5rem]");
    c.commit().unwrap();
    let look = |c: &Core<FakeEngine>, id| {
        let view = &c.nodes[c.key(id).unwrap() as usize].view_style;
        (view.borders, view.border_radius, view.corner_radius)
    };
    let (points, rem) = (look(&c, 2), look(&c, 3));
    c.set_tokens(sized(20.0));
    c.commit().unwrap();
    assert_eq!(size_of(&c, 2), (50.0, 30.0));
    assert_eq!(look(&c, 2), points);
    assert_ne!(look(&c, 3), rem);
    c.set_ui_scale(1.5);
    let batch = c.commit().unwrap();
    // The app's points are the same, the platform's 1.5 times as many.
    assert_eq!(size_of(&c, 2), (50.0, 30.0));
    let sent = batch.items.iter().find_map(|item| match item {
        MountItem::Frame { id: 2, frame, .. } => Some(frame.size),
        _ => None,
    });
    assert_eq!(sent, Some(size_pt(75.0, 45.0)));
}

#[test]
fn a_theme_without_a_base_font_size_keeps_it() {
    let mut c = core();
    view_with_classes(&mut c, 2, "w-10 h-4");
    c.set_tokens(sized(20.0));
    c.commit().unwrap();
    c.set_tokens(Tokens::default());
    c.commit();
    assert_eq!(size_of(&c, 2), (50.0, 20.0));
    assert_eq!(c.tokens().number("font-size"), Some(20.0));
    // One that is no size counts as the default.
    for size in [0.0, -4.0, f32::NAN, f32::INFINITY] {
        c.set_tokens(sized(size));
        c.commit();
        assert_eq!(size_of(&c, 2), (40.0, 16.0), "{size}");
    }
    // An embedding app's size goes over the app's, and leaves with it.
    c.set_host_tokens(Some(sized(24.0)));
    c.commit();
    assert_eq!(size_of(&c, 2), (60.0, 24.0));
}

/// A terminal's frames are whole character cells.
#[test]
fn a_terminal_takes_no_base_font_size() {
    let mut c = core();
    c.set_tokens(sized(20.0));
    c.cell_changed(Some(Size::new(px(8.0), px(16.0))), false);
    view_with_classes(&mut c, 2, "w-10 h-4");
    c.commit().unwrap();
    assert_eq!(size_of(&c, 2), (40.0, 16.0));
}
