//! Views in a line of text that take another width later: the text is as wide,
//! and they wrap, as if they had been so from the start.

use super::{
    inline_margins::{
        LABEL, TEXT, VIEW, create, frame, insert, paragraph, paragraph_in, raw, settled,
    },
    *,
};

const LABEL_TEXT: NodeId = 12;
const LABELS: [&str; 6] = [
    "hello world and more",
    "hi",
    "hello world",
    "hello",
    "a label that takes far more than the room there is in the window for it, on several lines",
    "hello",
];

/// The last frames of the text, its view and the label in it.
fn frames(batch: &MountBatch) -> [(f32, f32, f32, f32); 3] {
    [TEXT, VIEW, LABEL].map(|id| frame(batch, id))
}

/// Lines of whole words, 5 a character, and texts as wide as their longest
/// line, as those of the platforms: a view that wraps its label is narrower
/// than the width it was laid out in.
struct LongestLine;

impl TextEngine for LongestLine {
    type Prepared = AttributedText;

    fn prepare(&self, text: &AttributedText) -> AttributedText {
        text.clone()
    }

    fn measure(&self, text: &AttributedText, max_width: Option<Points>) -> Size<Points> {
        let max = max_width.map_or(f32::INFINITY, |w| w.0);
        let mut views = text.attachments.iter();
        let (mut longest, mut x) = (0.0f32, 0.0);
        let (mut height, mut line) = (0.0, 12.0f32);
        for word in text.text.split_inclusive(' ') {
            let mut width = 0.0;
            let mut tall = 12.0f32;
            for c in word.trim_end().chars() {
                let view = (c == crate::text::ATTACHMENT_CHAR)
                    .then(|| views.next().expect("a view for each"));
                width += view.map_or(5.0, |view| view.width.0);
                tall = tall.max(view.map_or(0.0, |view| view.height.0));
            }
            if x > 0.0 && x + width > max {
                height += line;
                (x, line) = (0.0, 12.0);
            }
            x += width;
            longest = longest.max(x);
            x += if word.ends_with(' ') { 5.0 } else { 0.0 };
            line = line.max(tall);
        }
        size_pt(longest, height + line)
    }

    fn layout(&self, _: &AttributedText, _: Size<Points>) -> TextLayout {
        TextLayout(Arc::new(()))
    }
}

/// Applies each of `steps`, a view's style and its label, to a text mounted
/// with the first of them, and expects what a text mounted with that step
/// shows.
#[track_caller]
fn as_from_the_start(around: &str, text: &str, before: &str, steps: &[(&str, &str)]) {
    steps_with(|| crate::ApproxTextEngine, around, text, before, steps);
}

/// [`as_from_the_start`] with the texts measured by `engine`.
#[track_caller]
fn steps_with<M: TextEngine + 'static>(
    engine: impl Fn() -> M,
    around: &str,
    text: &str,
    before: &str,
    steps: &[(&str, &str)],
) {
    let shown =
        |(view, label): (&str, &str)| paragraph(engine(), around, text, before, view, label);
    let (mut c, mut sent) = shown(steps[0]);
    for &step in &steps[1..] {
        let (view, label) = step;
        apply(
            &mut c,
            vec![
                class_op(VIEW, view),
                Op::SetText {
                    id: LABEL_TEXT,
                    text: label.into(),
                },
            ],
        );
        // Frames that stay are not sent again.
        sent.items.extend(settled(&mut c).items);
        assert_eq!(
            frames(&sent),
            frames(&shown(step).1),
            "{around:?} {text:?} {before:?} {step:?}"
        );
    }
}

/// A label that grows widens a text sized by it, up to the room there is, and
/// one that shrinks narrows it.
#[test]
fn a_label_that_changes_sizes_the_text() {
    for around in ["items-start", "flex-row", "items-start max-w-[90px]", ""] {
        for before in ["", "ab "] {
            for view in ["", "px-2", "mx-2", "max-w-[80px]", "max-w-full"] {
                let steps: Vec<_> = LABELS.iter().map(|label| (view, *label)).collect();
                as_from_the_start(around, "", before, &steps);
            }
        }
    }
}

/// So too where a label that wraps does not fill the width it was given.
#[test]
fn a_label_that_wraps_short_of_the_text_sizes_it() {
    for around in ["items-start", "flex-row", ""] {
        for before in ["", "Tag "] {
            for view in ["", "px-2", "max-w-full"] {
                let steps: Vec<_> = LABELS.iter().map(|label| (view, *label)).collect();
                steps_with(|| LongestLine, around, "", before, &steps);
            }
            let steps = ["", "px-2", "px-8", ""].map(|view| (view, "hello world"));
            steps_with(|| LongestLine, around, "", before, &steps);
        }
    }
}

/// A text cut by a maximum of its own, or of a box around it, gets as narrow as
/// the longest line of its views: that is not all the room there is for them.
#[test]
fn a_text_cut_by_a_maximum_keeps_the_room_it_has() {
    let labels = [
        "hello world and more",
        "a label on several lines",
        "wider than that one is",
        "a longer label that goes on",
        "hi",
        "eighteen letters in",
        LABELS[4],
        "hello world and more",
        "hello world",
        "hello world or more",
    ];
    let paddings = ["", "px-2", "px-5", "p-1", "px-3 border-2", "", "px-1"];
    for (around, text) in [
        ("items-start", "max-w-[90px]"),
        ("items-start max-w-[90px]", ""),
        ("items-start w-[90px]", "max-w-full"),
        ("items-start max-w-[90px]", "max-w-full"),
        ("flex-row w-[90px]", ""),
        ("items-start", "w-[90px]"),
        ("items-start w-[90px]", "w-full"),
        ("w-[90px]", ""),
    ] {
        for before in ["", "ab "] {
            for view in ["", "px-2", "mx-2", "max-w-[80px]", "max-w-full"] {
                let steps: Vec<_> = labels.iter().map(|label| (view, *label)).collect();
                steps_with(|| LongestLine, around, text, before, &steps);
            }
            for label in labels {
                let steps = paddings.map(|view| (view, label));
                steps_with(|| LongestLine, around, text, before, &steps);
            }
        }
    }
}

/// That room can get less while the text stays as narrow as it is: views that
/// change then are cut by what is left.
#[test]
fn a_text_cut_by_a_maximum_that_gets_less_cuts_its_views() {
    for text in ["", "max-w-full"] {
        for before in ["", "ab "] {
            for view in ["", "px-2", "max-w-full"] {
                for left in [85, 80, 75, 70, 40] {
                    let around = format!("items-start w-[{left}px]");
                    let shown = |around: &str, label: &str| {
                        paragraph(LongestLine, around, text, before, view, label)
                    };
                    let first = "eighteen letters in";
                    let (mut c, mut sent) = shown("items-start w-[90px]", first);
                    apply(&mut c, vec![class_op(1000, &around)]);
                    sent.items.extend(settled(&mut c).items);
                    for label in ["sixteen letters", "hello world and more", "hi", first] {
                        let set = label.into();
                        apply(
                            &mut c,
                            vec![Op::SetText {
                                id: LABEL_TEXT,
                                text: set,
                            }],
                        );
                        sent.items.extend(settled(&mut c).items);
                        assert_eq!(
                            frames(&sent),
                            frames(&shown(&around, label).1),
                            "{text:?} {before:?} {view:?} {left} {label:?}"
                        );
                    }
                }
            }
        }
    }
}

/// Also where its view takes more of what is left once the text was laid out in
/// it, as with the style of a container that got narrower.
#[test]
fn a_view_restyled_by_its_container_is_cut_by_what_is_left() {
    for (view, label) in [
        ("@max-[80px]:px-[10px]", "eleven chars twelve chars"),
        ("@max-[80px]:px-[10px]", "twelve chars"),
        ("@max-[80px]:px-[10px]", "hello world and more"),
    ] {
        let narrow = "@container items-start w-[70px]";
        let shown = |around: &str, label: &str| {
            paragraph(LongestLine, around, "max-w-full", "", view, label)
        };
        let (mut c, mut sent) = shown("@container items-start w-[90px]", "eighteen letters in");
        let set = Op::SetText {
            id: LABEL_TEXT,
            text: label.into(),
        };
        apply(&mut c, vec![class_op(1000, narrow), set]);
        while let Some(next) = c.commit() {
            sent.items.extend(next.items);
        }
        assert_eq!(
            frames(&sent),
            frames(&shown(narrow, label).1),
            "{view:?} {label:?}"
        );
    }
}

/// A text cut by a maximum of its own takes the room that a wider box around
/// it, a wider window or a larger maximum leaves it, and gives it back.
#[test]
fn a_text_cut_by_a_maximum_widens_with_its_room() {
    for engine in [false, true] {
        for around in ["items-start", "flex-row", "items-center px-2"] {
            for before in ["", "ab ", "words before it "] {
                for view in ["", "px-2", "mx-2", "max-w-full", "max-w-[120px]"] {
                    for text in ["max-w-full", "max-w-full px-2", "max-w-3/4"] {
                        let boxes = [90, 130, 120, 125, 60, 300, 90, 91, 200]
                            .map(|w| (format!("{around} w-[{w}px]"), text.to_string(), 320.0));
                        widths(engine, before, view, &boxes);
                        let windows = [90.0, 130.0, 120.0, 125.0, 60.0, 300.0, 90.0, 91.0, 200.0]
                            .map(|w| (around.to_string(), text.to_string(), w));
                        widths(engine, before, view, &windows);
                    }
                    let maxima = [
                        "max-w-[90px]",
                        "max-w-[130px]",
                        "max-w-[100px]",
                        "max-w-[101px]",
                        "max-w-[60px]",
                        "",
                        "max-w-[60px]",
                        "max-w-1/2",
                        "max-w-full",
                    ]
                    .map(|text| (around.to_string(), text.to_string(), 320.0));
                    widths(engine, before, view, &maxima);
                }
            }
        }
    }
}

/// A text whose view was dropped far from the window, as its box got wider, is
/// shown in what that leaves it.
#[test]
fn a_cut_text_widens_with_its_box_out_of_sight() {
    let label = "a label on several lines";
    let (mut c, _) = paragraph(
        crate::ApproxTextEngine,
        "items-start w-[90px]",
        "max-w-full",
        "",
        "",
        label,
    );
    let mut ops = Vec::new();
    ops.extend(create(2000, Tag::Scroll, "h-[100px]"));
    ops.extend([insert(ROOT_ID, 2000), insert(2000, 1000)]);
    for id in 2001..2061 {
        ops.extend(create(id, Tag::View, "h-[100px]"));
        ops.push(insert(2000, id));
    }
    apply(&mut c, ops);
    let scroll = |c: &mut Core<_>, y: f32| {
        c.set_scroll_offset(2000, point(Points::ZERO, Points(y)), u32::MAX);
        while c.commit().is_some() {}
    };
    while c.commit().is_some() {}
    scroll(&mut c, 2000.0);
    scroll(&mut c, 5000.0);
    let text = c.key(TEXT).unwrap();
    assert!(!c.nodes[text as usize].created);
    apply(&mut c, vec![class_op(1000, "items-start w-[200px]")]);
    while c.commit().is_some() {}
    scroll(&mut c, 0.0);
    assert!(c.nodes[text as usize].created);
    assert_eq!(c.measure(TEXT).unwrap().frame.size.width, Points(132.0));
}

/// A maximum in points that becomes a share of the box around the text, as
/// wide at first, follows that box from then on.
#[test]
fn a_maximum_that_becomes_a_share_widens_with_its_box() {
    for longest in [false, true] {
        for view in ["", "px-2"] {
            let steps = [
                (90, "max-w-[90px]"),
                (90, "max-w-full"),
                (130, "max-w-full"),
                (300, "max-w-full"),
            ]
            .map(|(w, text)| (format!("items-start w-[{w}px]"), text.to_string(), 320.0));
            widths(longest, "", view, &steps);
        }
    }
}

/// A view that is a share of a text cut by its maximum leaves that narrower
/// than the maximum each time, which is no more room for it.
#[test]
fn a_share_of_a_text_cut_by_a_maximum_settles() {
    for (around, before, label) in [
        ("flex-row w-[130px]", "", "hello"),
        ("items-start w-[130px]", "ab ", "a label on several lines"),
    ] {
        let text = "max-w-full";
        let (mut c, _) = paragraph(LongestLine, around, text, before, "max-w-1/2", label);
        assert!(c.commit().is_none(), "{around:?}");
        let (mut c, _) = paragraph(
            crate::ApproxTextEngine,
            around,
            text,
            before,
            "max-w-1/2",
            label,
        );
        assert!(c.commit().is_none(), "{around:?}");
    }
}

/// Applies each of `steps`, the style of the box around a text, its own and the
/// width of the window, to a text mounted with the first of them, and expects
/// what a text mounted with that step shows. `longest` measures its lines with
/// [`LongestLine`].
#[track_caller]
fn widths(longest: bool, before: &str, view: &str, steps: &[(String, String, f32)]) {
    if longest {
        widths_with(|| LongestLine, before, view, steps);
    } else {
        widths_with(|| crate::ApproxTextEngine, before, view, steps);
    }
}

#[track_caller]
fn widths_with<M: TextEngine + 'static>(
    engine: impl Fn() -> M,
    before: &str,
    view: &str,
    steps: &[(String, String, f32)],
) {
    let label = "a label on several lines";
    let shown = |(around, text, window): &(String, String, f32)| {
        paragraph_in(*window, engine(), around, text, before, view, label)
    };
    let (mut c, mut sent) = shown(&steps[0]);
    for step in &steps[1..] {
        let (around, text, window) = step;
        c.set_viewport(size_pt(*window, 480.0));
        apply(
            &mut c,
            vec![
                class_op(1000, around),
                class_op(TEXT, &format!("text-[10px] {text}")),
            ],
        );
        while let Some(next) = c.commit() {
            sent.items.extend(next.items);
        }
        assert_eq!(
            frames(&sent),
            frames(&shown(step).1),
            "{before:?} {view:?} {step:?}"
        );
    }
}

/// What the padding of a view grows by is not taken from its label.
#[test]
fn padding_that_changes_sizes_the_text() {
    let steps = ["", "px-2", "px-8", "p-1", "px-3 border-2", ""].map(|view| (view, "hello world"));
    for around in ["items-start", "items-start max-w-[90px]", ""] {
        for before in ["", "ab "] {
            as_from_the_start(around, "", before, &steps);
        }
    }
}

/// So does a maximum of its own that changes, which had cut it before.
#[test]
fn a_maximum_that_changes_sizes_the_text() {
    let steps = ["80", "120", "40", "200", "60"].map(|w| format!("max-w-[{w}px]"));
    let mut steps: Vec<_> = steps
        .iter()
        .map(|view| (view.as_str(), LABELS[4]))
        .collect();
    steps.push(("", LABELS[0]));
    for around in ["items-start", "items-start max-w-[90px]", ""] {
        for before in ["", "ab "] {
            as_from_the_start(around, "", before, &steps);
        }
    }
}

/// A text as wide as a column that is sized by what is in it widens that.
#[test]
fn a_label_sizes_the_column_around_the_text() {
    let shown = |label: &str| {
        let mut c = Core::new(crate::ApproxTextEngine, size_pt(320.0, 480.0));
        let mut ops = Vec::new();
        ops.extend(create(1000, Tag::View, "items-start"));
        ops.extend(create(1002, Tag::View, ""));
        ops.extend(create(TEXT, Tag::Text, "text-[10px]"));
        ops.extend(labelled(20, label));
        ops.extend(create(30, Tag::Text, "text-[10px]"));
        ops.extend([raw(32, "A heading"), insert(30, 32)]);
        ops.extend([insert(1002, TEXT), insert(1002, 30)]);
        ops.extend([insert(1000, 1002), insert(ROOT_ID, 1000)]);
        apply(&mut c, ops);
        let batch = settled(&mut c);
        (c, batch)
    };
    let (mut c, mut sent) = shown("one");
    for label in [
        "two",
        "a label wider than the heading",
        "one",
        LABELS[4],
        "two",
    ] {
        let text = label.into();
        apply(&mut c, vec![Op::SetText { id: 24, text }]);
        sent.items.extend(settled(&mut c).items);
        let (_, fresh) = shown(label);
        for id in [1002, TEXT, 20, 22] {
            assert_eq!(frame(&sent, id), frame(&fresh, id), "{label:?} {id}");
        }
    }
}

/// A text with a width of its own keeps it, and its views wrap in it.
#[test]
fn a_text_with_a_width_keeps_it() {
    for text in ["w-[60px]", "w-full", "max-w-[60px]"] {
        for view in ["", "px-2", "max-w-full"] {
            let steps: Vec<_> = LABELS.iter().map(|label| (view, *label)).collect();
            as_from_the_start("items-start", text, "", &steps);
            as_from_the_start("items-start", text, "ab ", &steps);
        }
    }
}

/// `<Text>{view}{view}</Text>` with labels `labels`, in a column that leaves
/// it as wide as its content.
fn pair(labels: [&str; 2]) -> (Core<crate::ApproxTextEngine>, MountBatch) {
    let mut c = Core::new(crate::ApproxTextEngine, size_pt(320.0, 480.0));
    let mut ops = Vec::new();
    ops.extend(create(1000, Tag::View, "items-start"));
    ops.extend(create(TEXT, Tag::Text, "text-[10px]"));
    for (i, label) in labels.into_iter().enumerate() {
        ops.extend(labelled(20 + 10 * i as NodeId, label));
    }
    ops.extend([insert(1000, TEXT), insert(ROOT_ID, 1000)]);
    apply(&mut c, ops);
    let batch = settled(&mut c);
    (c, batch)
}

/// A view `id` at the end of the text, with `label` in it.
fn labelled(id: NodeId, label: &str) -> Vec<Op> {
    let mut ops = Vec::new();
    ops.extend(create(id, Tag::View, "px-1"));
    ops.extend(create(id + 2, Tag::Text, "text-[10px]"));
    ops.extend([
        raw(id + 4, label),
        insert(id + 2, id + 4),
        insert(id, id + 2),
        insert(TEXT, id),
    ]);
    ops
}

/// A view that is cut in a box that only wraps it gets the room that a wider
/// window leaves it.
#[test]
fn a_wrapped_view_with_a_maximum_gets_wider_with_the_window() {
    const HOLDER: NodeId = 40;
    let shown = |window: f32, around: &str| {
        let mut c = Core::new(LongestLine, size_pt(window, 480.0));
        let mut ops = Vec::new();
        ops.extend(create(1000, Tag::View, around));
        ops.extend(create(TEXT, Tag::Text, "text-[10px]"));
        ops.extend(create(HOLDER, Tag::View, ""));
        ops.push(Op::SetProp {
            id: HOLDER,
            prop: Prop::PassPosition(true),
        });
        ops.extend(create(VIEW, Tag::View, "max-w-full"));
        ops.extend(create(LABEL, Tag::Text, "text-[10px]"));
        ops.extend([
            raw(LABEL_TEXT, LABELS[4]),
            insert(LABEL, LABEL_TEXT),
            insert(VIEW, LABEL),
            insert(HOLDER, VIEW),
            insert(TEXT, HOLDER),
            insert(1000, TEXT),
            insert(ROOT_ID, 1000),
        ]);
        apply(&mut c, ops);
        let batch = settled(&mut c);
        (c, batch)
    };
    for around in ["", "items-start"] {
        let (mut c, mut sent) = shown(200.0, around);
        for window in [250.0, 400.0, 600.0, 160.0, 300.0] {
            c.set_viewport(size_pt(window, 480.0));
            while let Some(next) = c.commit() {
                sent.items.extend(next.items);
            }
            assert_eq!(
                frames(&sent),
                frames(&shown(window, around).1),
                "{around:?} {window}"
            );
        }
    }
}

/// Each of several views gets the room it needs, whichever of them change.
#[test]
fn views_beside_each_other_size_the_text_together() {
    let (mut c, mut sent) = pair(["one", "two"]);
    for labels in [
        ["one", "two with more words"],
        ["one with more words", "two with more words"],
        ["one", "two with even more words"],
        ["one with even more words", "two"],
        [
            "one with more words than the window has room for beside",
            "another one with more words than the window has room for",
        ],
        ["one", "two"],
    ] {
        let ops = labels
            .iter()
            .enumerate()
            .map(|(i, label)| Op::SetText {
                id: 24 + 10 * i as NodeId,
                text: (*label).into(),
            })
            .collect();
        apply(&mut c, ops);
        sent.items.extend(settled(&mut c).items);
        let (_, fresh) = pair(labels);
        for id in [TEXT, 20, 22, 30, 32] {
            assert_eq!(frame(&sent, id), frame(&fresh, id), "{labels:?} {id}");
        }
    }
}

/// A view that comes later widens a text narrower than it.
#[test]
fn a_view_that_is_added_widens_the_text() {
    let label = "a view wider than the text";
    let (_, with) = pair(["one", label]);
    let (mut c, mut sent) = {
        let mut c = Core::new(crate::ApproxTextEngine, size_pt(320.0, 480.0));
        let mut ops = Vec::new();
        ops.extend(create(1000, Tag::View, "items-start"));
        ops.extend(create(TEXT, Tag::Text, "text-[10px]"));
        ops.extend(labelled(20, "one"));
        ops.extend([insert(1000, TEXT), insert(ROOT_ID, 1000)]);
        apply(&mut c, ops);
        let batch = settled(&mut c);
        (c, batch)
    };
    apply(&mut c, labelled(30, label));
    sent.items.extend(settled(&mut c).items);
    for id in [TEXT, 20, 22, 30, 32] {
        assert_eq!(frame(&sent, id), frame(&with, id), "{id}");
    }
}

/// A view that comes into a cut text as the box around it gets another width is
/// laid out in the room there is then, and so is the one that was there.
#[test]
fn a_view_that_is_added_as_the_box_changes_takes_the_room_there_is() {
    let shown = |around: &str, text: &str, labels: &[&str]| {
        let mut c = Core::new(LongestLine, size_pt(320.0, 480.0));
        let mut ops = Vec::new();
        ops.extend(create(1000, Tag::View, around));
        ops.extend(create(TEXT, Tag::Text, &format!("text-[10px] {text}")));
        for (i, label) in labels.iter().enumerate() {
            ops.extend(labelled(20 + 10 * i as NodeId, label));
        }
        ops.extend([insert(1000, TEXT), insert(ROOT_ID, 1000)]);
        apply(&mut c, ops);
        let batch = settled(&mut c);
        (c, batch)
    };
    let boxed = |width: f32| format!("items-start w-[{width}px]");
    let widths = [
        (90.0, 170.0),
        (100.0, 300.0),
        (130.0, 200.0),
        (200.0, 90.0),
        (200.0, 150.0),
    ];
    for text in [
        "max-w-full",
        "max-w-full px-2",
        "line-clamp-2 max-w-[200px]",
        "",
    ] {
        for first in ["one", "one that needs a lot of the room"] {
            for (was, now) in widths {
                let labels = [first, "a label on several lines"];
                let (mut c, mut sent) = shown(&boxed(was), text, &labels[..1]);
                let mut ops = vec![class_op(1000, &boxed(now))];
                ops.extend(labelled(30, labels[1]));
                apply(&mut c, ops);
                sent.items.extend(settled(&mut c).items);
                let (_, fresh) = shown(&boxed(now), text, &labels);
                for id in [TEXT, 20, 22, 30, 32] {
                    let what = format!("{text:?} {first:?} {was} {now} {id}");
                    assert_eq!(frame(&sent, id), frame(&fresh, id), "{what}");
                }
            }
        }
    }
}

/// A view after one that is cut is as wide as what is in it, whatever the
/// first was cut from.
#[test]
fn a_view_beside_a_cut_one_keeps_its_own_width() {
    let mut c = Core::new(LongestLine, size_pt(320.0, 480.0));
    let mut ops = Vec::new();
    ops.extend(create(1000, Tag::View, "items-start"));
    ops.extend(create(TEXT, Tag::Text, "text-[10px] w-[100px]"));
    ops.extend(labelled(20, "a label on several lines"));
    ops.extend(labelled(30, "hi"));
    ops.push(class_op(30, "px-1 max-w-full"));
    ops.extend([insert(1000, TEXT), insert(ROOT_ID, 1000)]);
    apply(&mut c, ops);
    let mut sent = settled(&mut c);
    for width in [90.0, 80.0, 100.0] {
        assert_eq!(frame(&sent, 30).2, 18.0, "{width}");
        apply(
            &mut c,
            vec![class_op(TEXT, &format!("text-[10px] w-[{width}px]"))],
        );
        sent.items.extend(settled(&mut c).items);
    }
}

/// A text in a view of another text widens both.
#[test]
fn a_label_in_a_nested_text_sizes_both() {
    let shown = |label: &str| {
        let mut c = Core::new(crate::ApproxTextEngine, size_pt(320.0, 480.0));
        let mut ops = Vec::new();
        ops.extend(create(1000, Tag::View, "items-start"));
        ops.extend(create(TEXT, Tag::Text, "text-[10px] max-w-[90px]"));
        ops.extend(create(4, Tag::View, "px-1"));
        ops.extend(create(6, Tag::Text, "text-[10px]"));
        ops.extend([insert(4, 6), insert(TEXT, 4)]);
        ops.extend(create(20, Tag::View, "px-1"));
        ops.extend(create(22, Tag::Text, "text-[10px]"));
        ops.extend([
            raw(24, label),
            insert(22, 24),
            insert(20, 22),
            insert(6, 20),
        ]);
        ops.extend([insert(1000, TEXT), insert(ROOT_ID, 1000)]);
        apply(&mut c, ops);
        let batch = settled(&mut c);
        (c, batch)
    };
    let (mut c, mut sent) = shown(LABELS[0]);
    for label in LABELS {
        let text = label.into();
        apply(&mut c, vec![Op::SetText { id: 24, text }]);
        while let Some(next) = c.commit() {
            sent.items.extend(next.items);
        }
        let (_, fresh) = shown(label);
        for id in [TEXT, 4, 6, 20, 22] {
            assert_eq!(frame(&sent, id), frame(&fresh, id), "{label:?} {id}");
        }
        // 90 less the padding of the view around it.
    }
}

/// [`LongestLine`], counting how often a text without views in it is laid out.
struct Counted(Rc<Cell<u32>>);

impl TextEngine for Counted {
    type Prepared = AttributedText;

    fn prepare(&self, text: &AttributedText) -> AttributedText {
        text.clone()
    }

    fn measure(&self, text: &AttributedText, max_width: Option<Points>) -> Size<Points> {
        LongestLine.measure(text, max_width)
    }

    fn layout(&self, text: &AttributedText, size: Size<Points>) -> TextLayout {
        self.0
            .set(self.0.get() + u32::from(text.attachments.is_empty()));
        LongestLine.layout(text, size)
    }
}

/// A label that grows to more than one line is laid out at once in what its
/// text leaves it, not on one line first.
#[test]
fn a_label_that_starts_to_wrap_is_laid_out_once() {
    for (around, text, before) in [
        // As wide as the window, whatever is in it.
        ("", "", "Some words before "),
        // Sized by its view, up to its own maximum.
        ("items-start", "max-w-[200px]", ""),
        ("items-start", "max-w-full", ""),
    ] {
        let laid = Rc::new(Cell::new(0));
        let shown = |label| paragraph(Counted(laid.clone()), around, text, before, "px-2", label);
        let (mut c, mut sent) = shown("hello");
        for label in [LABELS[4], "hello", LABELS[4]] {
            laid.set(0);
            let op = Op::SetText {
                id: LABEL_TEXT,
                text: label.into(),
            };
            apply(&mut c, vec![op]);
            sent.items.extend(settled(&mut c).items);
            assert_eq!(laid.get(), 1, "{around:?} {text:?} {label:?}");
            assert_eq!(frames(&sent), frames(&shown(label).1), "{text:?} {label:?}");
        }
    }
}

/// Margins that take what is left of a column leave a text as wide as what is
/// in it.
#[test]
fn a_label_between_auto_margins_sizes_the_text() {
    for around in ["", "w-[300px]", "items-start"] {
        for text in ["mx-auto", "ml-auto", "mr-auto max-w-[200px]"] {
            for view in ["", "px-2", "max-w-full"] {
                let steps: Vec<_> = LABELS.iter().map(|label| (view, *label)).collect();
                steps_with(|| LongestLine, around, text, "", &steps);
            }
        }
    }
}

/// A view that changes together with the maximum and the padding of its text is
/// cut by what these leave it now, also where the one beside it needs more. And
/// both take their own widths again once the text has no maximum any longer.
#[test]
fn a_view_that_changes_with_its_text_takes_the_room_there_is() {
    struct Step {
        text: &'static str,
        view: &'static str,
    }
    let class = |text: &str| format!("text-[10px] {text}");
    let shown = |around: &str, step: &Step, label: &str, beside: (&str, &str)| {
        let mut c = Core::new(LongestLine, size_pt(320.0, 480.0));
        let mut ops = Vec::new();
        ops.extend(create(1000, Tag::View, around));
        ops.extend(create(TEXT, Tag::Text, &class(step.text)));
        ops.extend(labelled(20, label));
        ops.extend([raw(50, " after"), insert(TEXT, 50)]);
        ops.extend(labelled(30, beside.1));
        ops.extend([class_op(20, step.view), class_op(30, beside.0)]);
        ops.extend([insert(1000, TEXT), insert(ROOT_ID, 1000)]);
        apply(&mut c, ops);
        let batch = settled(&mut c);
        (c, batch)
    };
    let step = |text, view| Step { text, view };
    for (around, was, now, label, beside) in [
        (
            "items-center w-[110px]",
            step("px-2", "my-1"),
            step("max-w-full", "mx-2"),
            "a label on several lines",
            ("max-w-[80px]", "hello"),
        ),
        (
            "items-start w-[130px]",
            step("px-2", "mr-3 -ml-1"),
            step("absolute max-w-full", "px-2"),
            LABELS[4],
            ("mx-2", "hello world"),
        ),
        (
            "items-center w-[110px]",
            step("", "my-1"),
            step("max-w-full", "mx-2"),
            "a label on several lines",
            ("max-w-[80px]", "hello"),
        ),
        // Padding in percent is of the box it is laid out in.
        (
            "flex-row w-[200px]",
            step("max-w-full mx-2", "px-2"),
            step("max-w-full px-[10%]", "px-3"),
            LABELS[4],
            ("mx-2", "hi"),
        ),
        // As wide as the box without the maximum too.
        (
            "self-start w-[60px]",
            step("line-clamp-1", "mx-2"),
            step("truncate max-w-full", "mx-1"),
            "hello world and more",
            ("items-end p-1", "a label on several lines"),
        ),
    ] {
        let (mut c, mut sent) = shown(around, &was, label, beside);
        for now in [&now, &was, &now, &was] {
            let ops = vec![class_op(TEXT, &class(now.text)), class_op(20, now.view)];
            apply(&mut c, ops);
            sent.items.extend(settled(&mut c).items);
            let (_, fresh) = shown(around, now, label, beside);
            for id in [TEXT, 20, 22, 30, 32] {
                let what = format!("{around:?} {:?} {:?} {id}", now.text, now.view);
                assert_eq!(frame(&sent, id), frame(&fresh, id), "{what}");
            }
        }
    }
}

/// A view whose width gets a percentage of the text's takes it of the width that
/// the text has with the view beside it, which changes in the same commit.
#[test]
fn a_percentage_beside_a_view_that_widens_its_text_is_of_the_wider_text() {
    // The classes of the text and of both views.
    type Step = [&'static str; 3];
    let shown = |around: &str, step: &Step, labels: [&str; 2]| {
        let mut c = Core::new(LongestLine, size_pt(320.0, 480.0));
        let mut ops = Vec::new();
        ops.extend(create(1000, Tag::View, around));
        ops.extend(create(TEXT, Tag::Text, ""));
        ops.extend(labelled(20, labels[0]));
        ops.extend([raw(50, " after"), insert(TEXT, 50)]);
        ops.extend(labelled(30, labels[1]));
        ops.extend(classes(step));
        ops.extend([insert(1000, TEXT), insert(ROOT_ID, 1000)]);
        // What keeps a text in a row from all of its maximum.
        ops.extend(create(1001, Tag::View, "w-[60px] shrink-0"));
        if around.starts_with("flex-row") {
            ops.push(insert(1000, 1001));
        }
        apply(&mut c, ops);
        let batch = settled(&mut c);
        (c, batch)
    };
    fn classes(step: &Step) -> [Op; 3] {
        let text = format!("text-[10px] {}", step[0]);
        [
            class_op(TEXT, &text),
            class_op(20, step[1]),
            class_op(30, step[2]),
        ]
    }
    let several = "a label on several lines";
    for (around, was, now, labels) in [
        // One is cut: it is of all that the text may take.
        (
            "items-center w-[110px]",
            ["max-w-full px-[10%]", "", "max-w-full"],
            ["max-w-full", "px-8 mx-1", "w-1/2"],
            ["hello world", "hello"],
        ),
        (
            "items-start w-[130px]",
            ["px-2", "my-1", "my-1"],
            ["max-w-[90px] px-3", "border-2", "w-1/2"],
            [several, "hello world"],
        ),
        // So it is where the text cannot take its maximum.
        (
            "flex-row w-[220px]",
            ["max-w-full min-w-0 shrink", "max-w-[40px]", ""],
            ["max-w-full min-w-0 shrink", "", "w-1/2"],
            [LABELS[4], "hi"],
        ),
        (
            "items-start w-[130px]",
            ["max-w-[200px]", "max-w-[40px]", ""],
            ["max-w-[200px]", "", "w-1/2"],
            [LABELS[4], "hi"],
        ),
        // Neither is: it is of what both leave the text.
        (
            "items-start w-[130px] border-2",
            ["max-w-[80px] px-2 box-content", "max-w-[80px]", ""],
            ["max-w-full border-2", "px-2", "w-1/2"],
            ["hello world and more", "hello world and more"],
        ),
        (
            "items-start w-[90px] px-2",
            ["absolute max-w-full px-3", "border-2", ""],
            ["absolute max-w-full", "mr-3 -ml-1", "w-1/2"],
            ["hello world", "hi"],
        ),
    ] {
        let (mut c, mut sent) = shown(around, &was, labels);
        apply(&mut c, classes(&now).into());
        sent.items.extend(settled(&mut c).items);
        let (_, fresh) = shown(around, &now, labels);
        for id in [TEXT, 20, 22, 30, 32] {
            let what = format!("{around:?} {now:?} {id}");
            assert_eq!(frame(&sent, id), frame(&fresh, id), "{what}");
        }
    }
}

/// A text that got less room while it was hidden does not lay out its view in
/// that once it shows without the maximum that was of it.
#[test]
fn a_view_that_changes_in_a_hidden_text_is_not_cut_once_it_shows() {
    let long = LABELS[4];
    let shown = |text: &str, view: &str, label: &str, both: bool| {
        let mut c = Core::new(LongestLine, size_pt(320.0, 480.0));
        let mut ops = Vec::new();
        ops.extend(create(1000, Tag::View, "items-end w-[160px]"));
        ops.extend(create(TEXT, Tag::Text, &format!("text-[10px] {text}")));
        ops.extend(labelled(20, label));
        ops.push(class_op(20, view));
        if both {
            ops.extend(labelled(30, "a label on several lines"));
        }
        ops.extend([insert(1000, TEXT), insert(ROOT_ID, 1000)]);
        apply(&mut c, ops);
        let batch = settled(&mut c);
        (c, batch)
    };
    let (mut c, mut sent) = shown("absolute max-w-full", "mr-3 -ml-1", "a", true);
    for ops in [
        vec![class_op(TEXT, "text-[10px] absolute max-w-full hidden")],
        vec![class_op(1000, "items-end w-[50px]")],
        vec![Op::SetText {
            id: 24,
            text: long.into(),
        }],
        vec![
            class_op(TEXT, "text-[10px] line-clamp-1 hidden"),
            Op::Remove {
                parent: TEXT,
                child: 30,
            },
        ],
        vec![
            class_op(TEXT, "text-[10px] line-clamp-1"),
            class_op(20, "px-8 mx-1"),
        ],
    ] {
        apply(&mut c, ops);
        sent.items.extend(settled(&mut c).items);
    }
    let (mut fresh, mut want) = shown("line-clamp-1", "px-8 mx-1", long, false);
    apply(&mut fresh, vec![class_op(1000, "items-end w-[50px]")]);
    want.items.extend(settled(&mut fresh).items);
    for id in [TEXT, 20, 22] {
        assert_eq!(frame(&sent, id), frame(&want, id), "{id}");
    }
}

/// A label that grows while the box around its text does is cut by what a view
/// beside the text leaves it, not by all of that box.
#[test]
fn a_label_that_grows_with_its_box_leaves_room_beside_it() {
    const BESIDE: NodeId = 40;
    let shown = |around: &str, label: &str| {
        let text = "max-w-full min-w-0 shrink";
        let (mut c, mut sent) = paragraph(LongestLine, around, text, "", "", label);
        let mut ops = vec![insert(1000, BESIDE)];
        ops.splice(..0, create(BESIDE, Tag::View, "w-[60px] shrink-0"));
        apply(&mut c, ops);
        sent.items.extend(settled(&mut c).items);
        (c, sent)
    };
    let (mut c, mut sent) = shown("flex-row w-[200px]", "hello");
    let wider = "flex-row w-[220px]";
    let text = LABELS[4].into();
    let op = Op::SetText {
        id: LABEL_TEXT,
        text,
    };
    apply(&mut c, vec![class_op(1000, wider), op]);
    sent.items.extend(settled(&mut c).items);
    assert_eq!(frames(&sent), frames(&shown(wider, LABELS[4]).1));
    assert!(frame(&sent, VIEW).2 <= 160.0);
}

/// A view that leaves a text, or comes from somewhere else, is laid out in the
/// width of what it is put in, on its own or in a span. Another view stays in
/// each text: its attachments were fitted to the width it has by then.
#[test]
fn a_view_put_in_a_text_takes_its_width() {
    const LONG: &str = "a label on several lines that is wider than the window is";
    const BOXES: [&str; 2] = ["w-[60px]", "w-[200px]"];
    const COLUMN: NodeId = 50;
    const OTHER: NodeId = 51;
    const SPAN: NodeId = 70;
    // The text in a box, and another one in a column that is 120 wide.
    let page = |class: &str, home: NodeId, spanned: bool| {
        let mut c = Core::new(LongestLine, size_pt(320.0, 480.0));
        let mut ops = Vec::new();
        for (around, class, text, stays) in
            [(1000, class, TEXT, 20), (COLUMN, "w-[120px]", OTHER, 60)]
        {
            ops.extend(create(around, Tag::View, class));
            ops.extend(create(text, Tag::Text, "text-[10px]"));
            ops.extend(create(stays, Tag::View, "px-2"));
            ops.extend(create(stays + 1, Tag::Text, "text-[10px]"));
            ops.extend([
                raw(stays + 2, "hi"),
                insert(stays + 1, stays + 2),
                insert(stays, stays + 1),
                insert(text, stays),
                insert(around, text),
                insert(ROOT_ID, around),
            ]);
        }
        ops.extend(create(VIEW, Tag::View, "px-2"));
        ops.extend(create(LABEL, Tag::Text, "text-[10px]"));
        ops.extend([raw(LABEL_TEXT, LONG), insert(LABEL, LABEL_TEXT)]);
        ops.push(insert(VIEW, LABEL));
        let moved = if spanned {
            ops.extend(create(SPAN, Tag::Text, "text-[10px]"));
            ops.push(insert(SPAN, VIEW));
            SPAN
        } else {
            VIEW
        };
        ops.push(insert(home, moved));
        apply(&mut c, ops);
        let sent = settled(&mut c);
        (c, sent, moved)
    };
    for spanned in [false, true] {
        for [from, to] in [BOXES, [BOXES[1], BOXES[0]]] {
            // Taken out while the box changes, and put back.
            let (mut c, mut sent, moved) = page(from, TEXT, spanned);
            let out = Op::Remove {
                parent: TEXT,
                child: moved,
            };
            for op in [out, class_op(1000, to), insert(TEXT, moved)] {
                apply(&mut c, vec![op]);
                sent.items.extend(settled(&mut c).items);
            }
            let (_, fresh, _) = page(to, TEXT, spanned);
            assert_eq!(frames(&sent), frames(&fresh), "back in {to}, {spanned}");
        }
        for (home, goes) in [(OTHER, TEXT), (COLUMN, TEXT), (TEXT, OTHER), (TEXT, COLUMN)] {
            for class in BOXES {
                let (mut c, mut sent, moved) = page(class, home, spanned);
                apply(&mut c, vec![insert(goes, moved)]);
                sent.items.extend(settled(&mut c).items);
                let (_, fresh, _) = page(class, goes, spanned);
                assert_eq!(
                    frames(&sent),
                    frames(&fresh),
                    "{home} to {goes}, {class}, {spanned}"
                );
            }
        }
    }
}

/// A view that the box of its text cut is put back once that box is wider: the
/// text, as wide as it, has room for more than the width it is laid out for.
#[test]
fn a_view_put_back_takes_the_room_there_is_by_then() {
    const LABEL_THERE: &str = "a label on several lines";
    for text in ["", "max-w-full", "max-w-[150px]", "mx-auto max-w-full"] {
        for around in ["", "items-start", "self-start", "flex-row"] {
            let boxed = |width: &str| format!("{around} {width}");
            let page =
                |width: &str| paragraph(LongestLine, &boxed(width), text, "", "px-2", LABEL_THERE);
            let (mut c, mut sent) = page("w-[60px]");
            let out = Op::Remove {
                parent: TEXT,
                child: VIEW,
            };
            let wider = class_op(1000, &boxed("w-[200px]"));
            for op in [out, wider, insert(TEXT, VIEW)] {
                apply(&mut c, vec![op]);
                sent.items.extend(settled(&mut c).items);
            }
            let fresh = page("w-[200px]").1;
            assert_eq!(frames(&sent), frames(&fresh), "{around:?} {text:?}");
        }
    }
}

/// Nor is the box around a text a limit where the text can be wider than it is,
/// or where it is itself as wide as the text; and one that comes with a wider
/// view gets the room that one makes.
#[test]
fn a_view_put_back_is_cut_by_nothing_else() {
    const LABEL_THERE: &str = "a label on several lines";
    const BETWEEN: NodeId = 40;
    // Not every step changes what is shown.
    let rest = |c: &mut Core<LongestLine>, sent: &mut MountBatch| {
        while let Some(next) = c.commit() {
            sent.items.extend(next.items);
        }
    };
    // With a box between, if it has a class, and a view after it, if any.
    let page = |around: &str, between: &str, text: &str, after: &str| {
        let (mut c, mut sent) = paragraph(LongestLine, around, text, "", "px-2", LABEL_THERE);
        let mut ops = Vec::from(create(20, Tag::View, ""));
        ops.extend(create(21, Tag::Text, "text-[10px]"));
        ops.extend([raw(22, after), insert(21, 22), insert(20, 21)]);
        if !after.is_empty() {
            ops.push(insert(TEXT, 20));
        }
        if !between.is_empty() {
            ops.extend(create(BETWEEN, Tag::View, between));
            ops.extend([insert(BETWEEN, TEXT), insert(1000, BETWEEN)]);
        }
        apply(&mut c, ops);
        rest(&mut c, &mut sent);
        (c, sent)
    };
    let out = || Op::Remove {
        parent: TEXT,
        child: VIEW,
    };
    let wide = |class: &str| class_op(TEXT, &format!("text-[10px] {class}"));

    for around in ["flex-row w-[40px]", "items-start w-[40px]"] {
        let (mut c, mut sent) = page(around, "", "max-w-[60px]", "");
        for op in [out(), wide("max-w-[150px]"), insert(TEXT, VIEW)] {
            apply(&mut c, vec![op]);
            rest(&mut c, &mut sent);
        }
        let fresh = page(around, "", "max-w-[150px]", "").1;
        assert_eq!(frames(&sent), frames(&fresh), "{around}");
    }
    for (between, text) in [("max-w-full", "max-w-full"), ("max-w-full", "max-w-3/4")] {
        let (mut c, mut sent) = page("items-start w-[60px]", between, text, "");
        let wider = class_op(1000, "items-start w-[200px]");
        for op in [out(), wider, insert(TEXT, VIEW)] {
            apply(&mut c, vec![op]);
            rest(&mut c, &mut sent);
        }
        let fresh = page("items-start w-[200px]", between, text, "").1;
        assert_eq!(frames(&sent), frames(&fresh), "{text}");
    }
    let after = [
        "another label",
        "a label that is wider than the text can be",
    ];
    for (text, later, after) in [
        ("", "", after[0]),
        ("max-w-[60px]", "max-w-[150px]", after[0]),
        ("max-w-[60px]", "max-w-[150px]", after[1]),
    ] {
        let (mut c, mut sent) = page("items-start w-[60px]", "", text, "");
        let wider = class_op(1000, "items-start w-[200px]");
        let both = vec![
            insert(TEXT, VIEW),
            raw(23, after),
            insert(21, 23),
            insert(TEXT, 20),
        ];
        for ops in [vec![out()], vec![wider, wide(later)], both] {
            apply(&mut c, ops);
            rest(&mut c, &mut sent);
        }
        let mut fresh = page("items-start w-[200px]", "", later, after);
        assert_eq!(frames(&sent), frames(&fresh.1), "{later} {after}");
        // Also what limits it from then on.
        for (c, sent) in [(&mut c, &mut sent), (&mut fresh.0, &mut fresh.1)] {
            let label = "another label on several lines";
            apply(
                c,
                vec![Op::SetText {
                    id: 12,
                    text: label.into(),
                }],
            );
            rest(c, sent);
        }
        assert_eq!(frames(&sent), frames(&fresh.1), "{later} {after}, later");
    }
}

/// The width a text had for the views it held is not one for a view from another
/// text, though the text comes out as wide.
#[test]
fn a_view_that_replaces_another_is_fitted() {
    let page =
        |around: &str, label: &str| paragraph(LongestLine, around, "max-w-full", "", "px-0", label);
    let (mut c, mut sent) = page("items-start w-[60px]", "nine char nine char");
    let mut ops = Vec::from(create(1001, Tag::View, "items-start w-[60px]"));
    ops.extend(create(50, Tag::Text, "text-[10px] max-w-full"));
    ops.extend(create(20, Tag::View, "px-0"));
    ops.extend(create(21, Tag::Text, "text-[10px]"));
    let label = "eleven char eleven char";
    ops.extend([raw(22, label), insert(21, 22), insert(20, 21)]);
    ops.extend([insert(50, 20), insert(1001, 50), insert(ROOT_ID, 1001)]);
    apply(&mut c, ops);
    sent.items.extend(settled(&mut c).items);
    let out = Op::Remove {
        parent: TEXT,
        child: VIEW,
    };
    for ops in [
        vec![out, class_op(1000, "items-start w-[45px]")],
        vec![insert(TEXT, 20)],
    ] {
        apply(&mut c, ops);
        sent.items.extend(settled(&mut c).items);
    }
    let fresh = page("items-start w-[45px]", label).1;
    assert_eq!(frame(&sent, TEXT), frame(&fresh, TEXT));
    assert_eq!(frame(&sent, 20), frame(&fresh, VIEW));
}

/// The maximum of a text is not what cuts a view where the box around it is less:
/// that box gets wider while the view is out.
#[test]
fn a_view_put_back_is_cut_by_its_box_or_its_text() {
    const LABEL_THERE: &str = "a label on several lines that is longer than any of its boxes";
    for text in ["max-w-[250px]", "max-w-[150px]", "max-w-full"] {
        for between in ["max-w-full", "max-w-full flex-row"] {
            let page = |width: &str| {
                let around = format!("items-start {width}");
                let (mut c, mut sent) =
                    paragraph(LongestLine, &around, text, "", "px-2", LABEL_THERE);
                let mut ops = Vec::from(create(40, Tag::View, between));
                ops.extend([insert(40, TEXT), insert(1000, 40)]);
                apply(&mut c, ops);
                while let Some(next) = c.commit() {
                    sent.items.extend(next.items);
                }
                (c, sent)
            };
            for [from, to] in [[200, 300], [300, 200], [100, 200]] {
                let [from, to] = [from, to].map(|w| format!("w-[{w}px]"));
                let (mut c, mut sent) = page(&from);
                let out = Op::Remove {
                    parent: TEXT,
                    child: VIEW,
                };
                let sized = class_op(1000, &format!("items-start {to}"));
                for op in [out, sized, insert(TEXT, VIEW)] {
                    apply(&mut c, vec![op]);
                    while let Some(next) = c.commit() {
                        sent.items.extend(next.items);
                    }
                }
                assert_eq!(
                    frames(&sent),
                    frames(&page(&to).1),
                    "{text}, {between}, {from} to {to}"
                );
            }
        }
    }
}

/// Percentages of a text as wide as its content make it wider once: a view that
/// has one is no wider each time it is put back.
#[test]
fn a_share_put_back_does_not_grow() {
    for view in ["w-1/2", "w-full", "px-2 w-3/4", "max-w-1/2"] {
        let around = "items-start w-[300px]";
        let words = "words before it ";
        let (mut c, mut sent) = paragraph(LongestLine, around, "", words, view, "a label");
        let widths = |sent: &MountBatch| (frame(sent, TEXT).2, frame(sent, VIEW).2);
        let first = widths(&sent);
        for round in 0..3 {
            let out = Op::Remove {
                parent: TEXT,
                child: VIEW,
            };
            for op in [out, insert(TEXT, VIEW)] {
                apply(&mut c, vec![op]);
                sent.items.extend(settled(&mut c).items);
            }
            assert_eq!(widths(&sent), first, "{view}, {round}");
        }
    }
}

/// A share of the width of another text says nothing of this one: neither of one
/// that had no view yet, nor of one that is narrower than the view was there.
#[test]
fn a_share_from_another_text_is_one_of_this() {
    const OTHER: NodeId = 50;
    for (around, class, other) in [
        ("items-start w-[400px]", "", ""),
        ("items-start w-[80px]", "max-w-full", "w-[80px] h-[10px]"),
    ] {
        let page = |home: NodeId| {
            let mut c = Core::new(LongestLine, size_pt(480.0, 480.0));
            let mut ops = Vec::new();
            for (around, class, text) in [(1000, around, TEXT), (1001, "w-[300px]", OTHER)] {
                ops.extend(create(around, Tag::View, class));
                ops.push(insert(ROOT_ID, around));
                ops.extend(create(text, Tag::Text, "text-[10px]"));
                ops.push(insert(around, text));
            }
            ops.push(class_op(TEXT, &format!("text-[10px] {class}")));
            ops.extend([raw(3, "words here "), insert(TEXT, 3)]);
            if !other.is_empty() {
                ops.extend(create(20, Tag::View, other));
                ops.extend([insert(TEXT, 20), raw(4, " "), insert(TEXT, 4)]);
            }
            ops.extend(create(VIEW, Tag::View, "w-1/2"));
            ops.extend(create(LABEL, Tag::Text, "text-[10px]"));
            ops.extend([raw(LABEL_TEXT, "a label"), insert(LABEL, LABEL_TEXT)]);
            ops.extend([insert(VIEW, LABEL), insert(home, VIEW)]);
            apply(&mut c, ops);
            let sent = settled(&mut c);
            (c, sent)
        };
        let (mut c, mut sent) = page(OTHER);
        assert_eq!(frame(&sent, VIEW).2, 150.0);
        apply(&mut c, vec![insert(TEXT, VIEW)]);
        sent.items.extend(settled(&mut c).items);
        let fresh = page(TEXT).1;
        assert_eq!(frames(&sent), frames(&fresh), "{around}");
    }
}

/// A share of a box leaves the margins beside it, in a column; and a view of a
/// width of its own in the text does not say that others were cut in it.
#[test]
fn a_view_put_back_has_the_room_beside_margins_and_others() {
    const LABEL_THERE: &str = "a label on several lines that is longer than any of its boxes";
    for text in ["mx-4 max-w-full", "mx-2 max-w-3/4"] {
        let page = |width: &str| {
            let around = format!("items-start {width}");
            paragraph(LongestLine, &around, text, "", "px-2", LABEL_THERE)
        };
        let (mut c, mut sent) = page("w-[180px]");
        let out = Op::Remove {
            parent: TEXT,
            child: VIEW,
        };
        let wider = class_op(1000, "items-start w-[200px]");
        for op in [out, wider, insert(TEXT, VIEW)] {
            apply(&mut c, vec![op]);
            sent.items.extend(settled(&mut c).items);
        }
        assert_eq!(frames(&sent), frames(&page("w-[200px]").1), "{text}");
    }

    // From a text in a narrow box to one that is as wide, for a view in it.
    const OTHER: NodeId = 50;
    let page = |home: NodeId| {
        let mut c = Core::new(LongestLine, size_pt(480.0, 480.0));
        let mut ops = Vec::new();
        for (around, class, text) in [
            (1000, "items-start w-[300px]", TEXT),
            (1001, "w-[100px]", OTHER),
        ] {
            ops.extend(create(around, Tag::View, class));
            ops.extend(create(text, Tag::Text, "text-[10px]"));
            ops.extend([insert(around, text), insert(ROOT_ID, around)]);
        }
        ops.extend(create(20, Tag::View, "w-[100px] h-[10px]"));
        ops.extend([raw(3, " "), insert(TEXT, 20), insert(TEXT, 3)]);
        ops.extend(create(VIEW, Tag::View, ""));
        ops.extend(create(LABEL, Tag::Text, "text-[10px]"));
        ops.extend([
            raw(LABEL_TEXT, "a label on several lines"),
            insert(LABEL, LABEL_TEXT),
            insert(VIEW, LABEL),
            insert(home, VIEW),
        ]);
        apply(&mut c, ops);
        let sent = settled(&mut c);
        (c, sent)
    };
    let (mut c, mut sent) = page(OTHER);
    apply(&mut c, vec![insert(TEXT, VIEW)]);
    sent.items.extend(settled(&mut c).items);
    assert_eq!(frames(&sent), frames(&page(TEXT).1));
}

/// A text with view 30 and, where it is `there`, the view with a long label
/// after it.
fn with_another(
    around: &str,
    text: &str,
    other: &str,
    there: bool,
) -> (Core<LongestLine>, MountBatch) {
    let mut c = Core::new(LongestLine, size_pt(480.0, 480.0));
    let mut ops = Vec::from(create(1000, Tag::View, around));
    ops.extend(create(TEXT, Tag::Text, text));
    // As wide as the box where that cuts the other one: the text stays as wide.
    ops.extend(create(30, Tag::View, other));
    ops.extend(create(VIEW, Tag::View, ""));
    ops.extend(create(LABEL, Tag::Text, "text-[10px]"));
    let label = "a label on several lines that is longer than any";
    ops.extend([raw(LABEL_TEXT, label), insert(LABEL, LABEL_TEXT)]);
    ops.extend([
        insert(VIEW, LABEL),
        raw(31, " "),
        insert(TEXT, 30),
        insert(TEXT, 31),
    ]);
    if there {
        ops.push(insert(TEXT, VIEW));
    }
    ops.extend([insert(1000, TEXT), insert(ROOT_ID, 1000)]);
    apply(&mut c, ops);
    let sent = settled(&mut c);
    (c, sent)
}

/// The view that was cut is out, not the one that stays: what is known of the
/// text while it is says nothing of the one that comes back.
#[test]
fn a_cut_view_comes_back_beside_one_that_stayed() {
    const STAYS: &str = "w-[100px] h-[10px]";
    for (text, then) in [
        ("shrink min-w-0", STAYS),
        ("shrink min-w-0 max-w-[250px]", STAYS),
        // One that changes in the same commit.
        ("shrink min-w-0", "w-[100px] h-[11px]"),
        ("shrink min-w-0 max-w-[250px]", "w-[100px] h-[11px]"),
    ] {
        let page = |width: &str, other: &str| {
            let around = format!("flex-row {width}");
            with_another(&around, &format!("text-[10px] {text}"), other, true)
        };
        let (mut c, mut sent) = page("w-[100px]", STAYS);
        let out = Op::Remove {
            parent: TEXT,
            child: VIEW,
        };
        let wider = class_op(1000, "flex-row w-[300px]");
        let mut back = vec![insert(TEXT, VIEW)];
        if then != STAYS {
            back.push(class_op(30, then));
        }
        for ops in [vec![out], vec![wider], back] {
            apply(&mut c, ops);
            sent.items.extend(settled(&mut c).items);
        }
        let fresh = page("w-[300px]", then).1;
        assert_eq!(frames(&sent), frames(&fresh), "{text} {then}");
        assert_eq!(frame(&sent, 30), frame(&fresh, 30), "{text} {then}");
    }
}

/// A view with a width of its own that is put back is no reason to cut one
/// that comes after it.
#[test]
fn a_view_with_a_width_put_back_cuts_no_other() {
    let page = |width: &str, there: bool| {
        let around = format!("flex-row {width}");
        let text = "text-[10px] shrink min-w-0";
        with_another(&around, text, "w-[120px] max-w-full h-[10px]", there)
    };
    let (mut c, mut sent) = page("w-[100px]", false);
    let out = Op::Remove {
        parent: TEXT,
        child: 30,
    };
    let back = Op::Insert {
        parent: TEXT,
        child: 30,
        before: Some(31),
    };
    for ops in [
        vec![out],
        vec![back],
        vec![class_op(1000, "flex-row w-[300px]"), insert(TEXT, VIEW)],
    ] {
        apply(&mut c, ops);
        sent.items.extend(settled(&mut c).items);
    }
    let fresh = page("w-[300px]", true).1;
    assert_eq!(frame(&sent, VIEW), frame(&fresh, VIEW));
    assert_eq!(frame(&sent, 30), frame(&fresh, 30));
}

/// A text that loses its view before it is ever shown counts as one without,
/// and as one with again when the view is back.
#[test]
fn a_view_put_back_out_of_sight_is_listed_once() {
    let label = "a label on several lines";
    let (mut c, _) = paragraph(crate::ApproxTextEngine, "", "", "", "", "");
    let mut ops = Vec::new();
    ops.extend(create(2000, Tag::Scroll, "h-[100px]"));
    ops.push(insert(ROOT_ID, 2000));
    for id in 2001..2061 {
        ops.extend(create(id, Tag::View, "h-[100px]"));
        ops.push(insert(2000, id));
    }
    ops.extend(create(3000, Tag::View, "items-start w-[90px]"));
    ops.extend(create(3001, Tag::Text, "text-[10px] max-w-full"));
    ops.extend(create(3002, Tag::View, ""));
    ops.extend(create(3003, Tag::Text, "text-[10px]"));
    ops.extend([
        raw(3004, label),
        insert(3003, 3004),
        insert(3002, 3003),
        insert(3001, 3002),
        insert(3000, 3001),
        insert(2000, 3000),
    ]);
    let run = |c: &mut Core<_>, ops: Vec<Op>| {
        apply(c, ops);
        while c.commit().is_some() {}
    };
    run(&mut c, ops);
    let text = c.key(3001).unwrap();
    let listed = |c: &Core<_>| c.attachment_blocks.iter().filter(|&&k| k == text).count();
    assert!(!c.nodes[text as usize].created);
    assert_eq!(listed(&c), 1);
    let out = || {
        vec![Op::Remove {
            parent: 3001,
            child: 3002,
        }]
    };
    for _ in 0..2 {
        run(&mut c, out());
        assert_eq!(listed(&c), 0);
        run(&mut c, vec![insert(3001, 3002)]);
        assert_eq!(listed(&c), 1);
    }
    run(&mut c, out());
    c.set_scroll_offset(2000, point(Points::ZERO, Points(6000.0)), u32::MAX);
    while c.commit().is_some() {}
    assert!(c.nodes[text as usize].created);
    let wide = class_op(3000, "items-start w-[200px]");
    run(&mut c, vec![wide, insert(3001, 3002)]);
    assert_eq!(listed(&c), 1);
    assert_eq!(c.measure(3001).unwrap().frame.size.width, Points(132.0));
}

/// A view put back beside one that changed while it was out has the width it
/// would have had if it had stayed. Not yet: it wraps in what the text was wide
/// without it.
#[test]
#[ignore = "known: it is cut beside another view between auto margins in a grid"]
fn a_view_put_back_beside_one_that_changed_is_not_cut() {
    let page = |other: &str| {
        let mut c = Core::new(LongestLine, size_pt(320.0, 480.0));
        let mut ops = Vec::from(create(1000, Tag::View, "grid w-[60px]"));
        ops.extend(create(TEXT, Tag::Text, "text-[10px] ml-auto"));
        ops.extend([raw(3, "ab "), insert(TEXT, 3)]);
        for (id, label) in [(VIEW, "hello world and more"), (20, other)] {
            ops.extend(create(id, Tag::View, ""));
            ops.extend(create(id + 1, Tag::Text, "text-[10px]"));
            ops.extend([raw(id + 2, label), insert(id + 1, id + 2)]);
            ops.extend([insert(id, id + 1), insert(TEXT, id)]);
        }
        ops.extend([insert(1000, TEXT), insert(ROOT_ID, 1000)]);
        apply(&mut c, ops);
        let sent = settled(&mut c);
        (c, sent)
    };
    let (mut c, mut sent) = page("hello");
    let out = Op::Remove {
        parent: TEXT,
        child: VIEW,
    };
    let other = Op::SetText {
        id: 22,
        text: "hello world".into(),
    };
    let back = Op::Insert {
        parent: TEXT,
        child: VIEW,
        before: Some(20),
    };
    for ops in [vec![out], vec![other], vec![back]] {
        apply(&mut c, ops);
        sent.items.extend(settled(&mut c).items);
    }
    let fresh = page("hello world").1;
    assert_eq!(frame(&sent, VIEW), frame(&fresh, VIEW));
    assert_eq!(frame(&sent, TEXT), frame(&fresh, TEXT));
}

/// A web view that takes the place of a text whose views were fitted keeps
/// that it was sent a command: the next commit forgets only what was fitted.
#[test]
fn a_page_made_in_the_place_of_a_fitted_text_keeps_its_command() {
    const PAGE: NodeId = 40;
    let around = "items-start w-[110px]";
    let (mut c, _) = paragraph(LongestLine, around, "max-w-full", "", "", LABELS[4]);
    apply(&mut c, vec![class_op(1000, "items-start w-[200px]")]);
    c.commit().expect("the text got more room");
    let key = c.key(TEXT).unwrap();
    assert!(c.attachments_fitted.contains(&key));

    let remove = Op::Remove {
        parent: 1000,
        child: TEXT,
    };
    apply(&mut c, vec![remove, Op::Release { id: TEXT }]);
    apply(&mut c, create(PAGE, Tag::WebView, "").into());
    assert_eq!(c.key(PAGE).unwrap(), key, "the page has the text's key");
    let command = Command::Reload;
    apply(
        &mut c,
        vec![insert(1000, PAGE), Op::Command { id: PAGE, command }],
    );
    assert!(c.item_held(PAGE));
    c.commit();
    assert!(c.item_held(PAGE));
}

/// A text out of sight is laid out again once it shows, so its views do not keep
/// the room it had before its maximum went.
#[test]
fn a_view_that_changes_in_a_text_out_of_sight_is_not_cut_once_it_shows() {
    const LIST: u32 = 2000;
    let long = "a label on several lines";
    // Beside one wider than the maximum, beside one that fits, and alone.
    for beside in [Some("hello world"), Some("x"), None] {
        let shown = |view: &str, label: &str| {
            let mut c = Core::new(LongestLine, size_pt(320.0, 480.0));
            let mut ops = Vec::new();
            ops.extend(create(LIST, Tag::Scroll, "h-[100px]"));
            ops.extend(create(1000, Tag::View, "items-start"));
            ops.extend(create(TEXT, Tag::Text, "text-[10px]"));
            ops.extend(labelled(20, label));
            if let Some(beside) = beside {
                ops.extend(labelled(30, beside));
            }
            ops.push(class_op(20, view));
            ops.extend([
                insert(1000, TEXT),
                insert(LIST, 1000),
                insert(ROOT_ID, LIST),
            ]);
            for id in LIST + 1..LIST + 61 {
                ops.extend(create(id, Tag::View, "h-[100px]"));
                ops.push(insert(LIST, id));
            }
            apply(&mut c, ops);
            while c.commit().is_some() {}
            c
        };
        let scroll = |c: &mut Core<_>, y: f32| {
            c.set_scroll_offset(LIST, point(Points::ZERO, Points(y)), u32::MAX);
            while c.commit().is_some() {}
        };
        let mut c = shown("px-1", "a");
        scroll(&mut c, 2000.0);
        scroll(&mut c, 5000.0);
        let text = c.key(TEXT).unwrap();
        assert!(!c.nodes[text as usize].created, "its view is given back");
        for ops in [
            vec![
                class_op(TEXT, "text-[10px] max-w-[50px]"),
                Op::SetText {
                    id: 24,
                    text: long.into(),
                },
            ],
            vec![class_op(TEXT, "text-[10px]"), class_op(20, "px-2")],
        ] {
            apply(&mut c, ops);
            while c.commit().is_some() {}
        }
        scroll(&mut c, 0.0);
        let fresh = shown("px-2", long);
        let width = |c: &Core<_>, id| c.measure(id).unwrap().frame.size.width;
        for id in [TEXT, 20] {
            assert_eq!(width(&c, id), width(&fresh, id), "{id} beside {beside:?}");
        }
    }
}

/// So is the only view of a hidden text, whose maximum goes as it shows.
#[test]
fn the_only_view_of_a_hidden_text_is_not_cut_once_it_shows() {
    let long = "hello world and more";
    let (mut c, mut sent) = paragraph(LongestLine, "items-start", "max-w-[50px]", "", "", "hi");
    for ops in [
        vec![class_op(TEXT, "text-[10px] max-w-[50px] hidden")],
        vec![Op::SetText {
            id: LABEL_TEXT,
            text: long.into(),
        }],
        vec![class_op(TEXT, "text-[10px]"), class_op(VIEW, "px-1")],
    ] {
        apply(&mut c, ops);
        sent.items.extend(settled(&mut c).items);
    }
    let (_, fresh) = paragraph(LongestLine, "items-start", "", "", "px-1", long);
    assert_eq!(frames(&sent), frames(&fresh));
}
