//! A text cut or wrapped a fraction of a pixel before it would be whole, whose
//! box then gets the room: it shows what it would in a new box of that width,
//! though its frame can be the one it had.

use super::*;

/// Points a character takes.
const CHAR: f32 = 7.3;

/// Words of [`CHAR`] a character that wrap at spaces, cut at a limit of lines.
/// A layout holds what it shows ([`Shown`]).
#[derive(Default)]
struct ShowsEngine {
    greedy: bool,
    /// Whether it rounds the widths it measures up to a whole point, as some
    /// platforms do.
    rounds: bool,
    /// Whether it tells the width on one line as it is, though it `rounds`.
    exact_advance: bool,
    /// How often a text was measured without a width.
    whole: Rc<Cell<u32>>,
}

/// The word each line starts with, and whether the text is cut.
type Shown = (Vec<usize>, bool);

struct Words {
    chars: Vec<f32>,
    max_lines: usize,
}

impl Words {
    fn lines(&self, max: f32) -> (f32, Shown) {
        let (mut line, mut widest, mut starts) = (0.0f32, 0.0f32, vec![0]);
        for (i, word) in self.chars.iter().map(|chars| chars * CHAR).enumerate() {
            let wider = if i > 0 { line + CHAR + word } else { word };
            if i > 0 && wider > max + 1.0e-3 {
                widest = widest.max(line);
                line = word;
                starts.push(i);
            } else {
                line = wider;
            }
        }
        widest = widest.max(line);
        let limit = self.max_lines;
        let cut = limit > 0 && (starts.len() > limit || widest > max + 1.0e-3);
        if cut {
            starts.truncate(limit);
            widest = widest.min(max);
        }
        (widest, (starts, cut))
    }
}

impl TextEngine for ShowsEngine {
    type Prepared = Words;

    fn prepare(&self, text: &AttributedText) -> Words {
        let words = text.text.split(' ');
        Words {
            chars: words.map(|word| word.chars().count() as f32).collect(),
            max_lines: text.max_lines as usize,
        }
    }

    fn measure(&self, words: &Words, max: Option<Points>) -> Size<Points> {
        if max.is_none() {
            self.whole.set(self.whole.get() + 1);
        }
        let (width, (starts, _)) = words.lines(max.map_or(f32::INFINITY, |max| max.0));
        let width = if self.rounds {
            width.ceil().min(max.map_or(f32::INFINITY, |max| max.0))
        } else {
            width
        };
        size_pt(width, starts.len() as f32 * 16.0)
    }

    fn measure_advance(&self, words: &Words) -> Points {
        if !self.exact_advance {
            return self.measure(words, None).width;
        }
        self.whole.set(self.whole.get() + 1);
        Points(words.lines(f32::INFINITY).0)
    }

    fn breaks_lines_greedily(&self) -> bool {
        self.greedy
    }

    fn layout(&self, words: &Words, size: Size<Points>) -> TextLayout {
        TextLayout(Arc::new(words.lines(size.width.0).1))
    }
}

type Styles = &'static [(&'static str, StyleValue<'static>)];

/// How a text takes its width from a box around it: the direction of the box,
/// and the text's own style.
const PLACES: &[(&str, Styles)] = {
    use StyleValue::{Number, Str};
    &[
        ("column", &[]),
        ("column", &[("width", Str("100%"))]),
        (
            "column",
            &[("maxWidth", Str("100%")), ("alignSelf", Str("flex-start"))],
        ),
        (
            "column",
            &[
                ("position", Str("absolute")),
                ("left", Number(0.0)),
                ("right", Number(0.0)),
            ],
        ),
        (
            "row",
            &[
                ("flexGrow", Number(1.0)),
                ("flexBasis", Number(0.0)),
                ("minWidth", Number(0.0)),
            ],
        ),
        ("row", &[("flexShrink", Number(1.0))]),
    ]
};

fn box_op(direction: &'static str, width: f32) -> Op {
    style_op(
        2,
        &[
            ("flexDirection", StyleValue::Str(direction)),
            ("alignSelf", StyleValue::Str("flex-start")),
            ("minHeight", StyleValue::Number(60.0)),
            ("marginLeft", StyleValue::Number(0.2)),
            ("width", StyleValue::Number(width)),
        ],
    )
}

/// `words` (3), `style`d, in a box (2) `width` wide on a screen of 2 pixels a
/// point.
fn boxed(
    engine: ShowsEngine,
    (direction, place): (&'static str, Styles),
    words: &str,
    style: Styles,
    width: f32,
) -> (Core<ShowsEngine>, Shown) {
    let mut c = Core::new(engine, size_pt(1000.0, 480.0));
    at_ratio(&mut c, 2.0);
    let style: Vec<_> = place.iter().chain(style).copied().collect();
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    let ops = vec![
        Op::Create {
            id: 2,
            tag: Tag::View,
        },
        Op::Create {
            id: 3,
            tag: Tag::Text,
        },
        Op::CreateText {
            id: 4,
            text: words.into(),
        },
        insert(3, 4),
        insert(2, 3),
        box_op(direction, width),
        style_op(3, &style),
        insert(ROOT_ID, 2),
    ];
    apply(&mut c, ops);
    let shown = shown(c.commit()).unwrap();
    (c, shown)
}

/// What `batch` shows of the text now, if it mounts it again.
fn shown(batch: Option<MountBatch>) -> Option<Shown> {
    let text = |item| match item {
        MountItem::Text { id: 3, layout, .. } => layout.downcast::<Shown>().cloned(),
        _ => None,
    };
    batch?.items.into_iter().filter_map(text).last()
}

const ONE_LINE: Styles = &[("numberOfLines", StyleValue::Number(1.0))];

#[test]
fn a_text_with_room_again_is_shown_as_in_a_new_box() {
    let two_lines: Styles = &[("numberOfLines", StyleValue::Number(2.0))];
    let low: Styles = &[("height", StyleValue::Number(20.0))];
    let center: Styles = &[("textAlign", StyleValue::Str("center"))];
    let mut cut = 0;
    for greedy in [false, true] {
        for &place in PLACES {
            for (words, style) in [
                ("label", ONE_LINE),
                ("aaaa bbbb", ONE_LINE),
                ("aaaa bbbb", two_lines),
                ("aaaa bbbb", &[]),
                ("aaaa bbbb", center),
                ("aaaa bbbb", low),
            ] {
                let whole = words.len() as f32 * CHAR;
                for less in [0.07, 0.2, 0.41, 0.7] {
                    for more in [0.002, 0.1, 0.3, 0.6, 100.0] {
                        let engine = || ShowsEngine {
                            greedy,
                            ..ShowsEngine::default()
                        };
                        let (narrow, wide) = (whole - less, whole + more);
                        let (mut c, before) = boxed(engine(), place, words, style, narrow);
                        let (_, new) = boxed(engine(), place, words, style, wide);
                        cut += usize::from(before != new);
                        c.apply(box_op(place.0, wide)).unwrap();
                        let mut after = shown(c.commit()).unwrap_or(before);
                        let at = format!(
                            "{words:?} {style:?} {place:?}, {narrow} to {wide}, greedy {greedy}"
                        );
                        assert_eq!(after, new, "{at}");
                        // Narrow and wide again, now with a width it knows.
                        for width in [narrow, wide] {
                            c.apply(box_op(place.0, width)).unwrap();
                            after = shown(c.commit()).unwrap_or(after);
                        }
                        assert_eq!(after, new, "{at}, again");
                    }
                }
            }
        }
    }
    assert!(cut > 1000, "{cut}");
}

/// An engine that measures in whole points says a text is up to a point wider
/// than it is: with a fraction of that it is whole all the same.
#[test]
fn a_text_measured_in_whole_points_is_whole_with_a_fraction_more() {
    let mut cut = 0;
    for exact_advance in [false, true] {
        for &place in PLACES {
            let engine = || ShowsEngine {
                rounds: true,
                exact_advance,
                ..ShowsEngine::default()
            };
            // It takes 36.5 points.
            for (narrow, wide) in [(36.4, 36.54), (36.3, 36.7), (36.4, 100.0)] {
                let (mut c, before) = boxed(engine(), place, "label", ONE_LINE, narrow);
                assert_eq!(before, (vec![0], true));
                let (_, new) = boxed(engine(), place, "label", ONE_LINE, wide);
                cut += usize::from(before != new);
                c.apply(box_op(place.0, wide)).unwrap();
                let after = shown(c.commit()).unwrap_or(before);
                let at = format!("{place:?}, {narrow} to {wide}, exact {exact_advance}");
                assert_eq!(after, new, "{at}");
            }
        }
    }
    assert_eq!(cut, 2 * 3 * PLACES.len());
}

/// The width of a text on one line is asked for once, as its box first gets
/// wider in the same frame, and not for a text far wider than its box.
#[test]
fn the_whole_width_of_a_text_is_measured_once() {
    let paragraph = "some words that wrap over a few lines of it".repeat(4);
    for (words, style, times) in [
        ("aaaa bbbb", ONE_LINE, 1),
        ("aaaa bbbb", &[][..], 0),
        (&paragraph, ONE_LINE, 0),
        (&paragraph, &[], 0),
    ] {
        let engine = ShowsEngine::default();
        let whole = engine.whole.clone();
        let (mut c, _) = boxed(engine, PLACES[0], words, style, 100.0);
        // The height of a line, and nothing else.
        whole.set(0);
        for step in 1..=60 {
            c.apply(box_op("column", 100.0 + step as f32 * 0.1))
                .unwrap();
            c.commit();
        }
        assert!(whole.get() <= times + 1, "{words:?}: {}", whole.get());
        let known = whole.get();
        for step in 0..60 {
            c.apply(box_op("column", 106.0 + step as f32 * 0.1))
                .unwrap();
            c.commit();
        }
        assert_eq!(whole.get(), known, "{words:?}");
    }
}

#[test]
fn a_text_with_any_right_to_left_character_is_found() {
    let found = |c: &char| has_right_to_left(&format!("a{c}b"));
    let all = || '\u{80}'..=char::MAX;
    assert!(
        all()
            .filter(found)
            .eq(all().filter(|c| is_right_to_left(*c)))
    );
    assert!(!has_right_to_left("plain words"));
}
