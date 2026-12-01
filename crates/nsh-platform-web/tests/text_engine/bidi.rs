//! Mixed-direction paragraphs draw their styled runs in visual order, and
//! hit testing uses those same positions.

use std::ops::Range;

use nsh_core::{
    AttributedText, Points, ResolvedTextStyle, TextEngine, TextLayout, geometry::point,
};

use crate::text::{WebLayout, WebTextEngine};

fn layout(parts: &[&str], rtl: bool) -> (WebTextEngine, TextLayout) {
    layout_at(parts, rtl, None)
}

fn layout_at(parts: &[&str], rtl: bool, max_width: Option<f32>) -> (WebTextEngine, TextLayout) {
    let mut text = AttributedText {
        rtl,
        ..AttributedText::default()
    };
    for (i, part) in parts.iter().enumerate() {
        text.push(
            part,
            ResolvedTextStyle {
                font_size: Points(if i == 1 { 20.0 } else { 16.0 }),
                ..ResolvedTextStyle::default()
            },
        );
    }
    let engine = WebTextEngine::default();
    let prepared = engine.prepare(&text);
    let size = engine.measure(&prepared, max_width.map(Points));
    let layout = engine.layout(&prepared, size);
    (engine, layout)
}

fn drawn_runs(layout: &TextLayout) -> Vec<(String, f32, f32, f32, Range<u32>)> {
    let layout = layout.downcast::<WebLayout>().unwrap();
    layout
        .runs
        .iter()
        .map(|run| {
            let start = run.start.unwrap();
            let font = &layout.styles[run.style as usize].font;
            let width = run.text.chars().count() as f32 * (8.0 + (font.len() % 3) as f32);
            (
                run.text.clone(),
                run.x,
                run.y,
                width,
                start..start + run.text.encode_utf16().count() as u32,
            )
        })
        .collect()
}

fn runs(layout: &TextLayout) -> Vec<(f32, Range<u32>)> {
    drawn_runs(layout)
        .into_iter()
        .map(|(_, x, _, _, range)| (x, range))
        .collect()
}

fn assert_hits_own_run(engine: &WebTextEngine, layout: &TextLayout) {
    for (_, x, y, width, range) in drawn_runs(layout) {
        let at = x + width / 2.0;
        let hit = engine.hit_test(layout, point(Points(at), Points(y + 1.0)));
        assert!(
            range.start <= hit.offset && hit.offset <= range.end,
            "point at x={at} hit offset {}, expected {range:?}",
            hit.offset
        );
    }
}

#[test]
fn rtl_paragraph_places_an_ltr_run_in_visual_order() {
    let (engine, layout) = layout(&["مرحبا ", "NSH 2026", " عالم"], true);
    let runs = runs(&layout);
    assert_eq!(runs.len(), 3);
    assert!(runs[2].0 < runs[1].0 && runs[1].0 < runs[0].0, "{runs:?}");
    assert_hits_own_run(&engine, &layout);
}

#[test]
fn ltr_paragraph_places_an_rtl_run_in_visual_order() {
    let (engine, layout) = layout(
        &[
            "Hello \u{2067}",
            "עברית \u{2066}",
            "NSH",
            "\u{2069} עולם",
            "\u{2069}",
        ],
        false,
    );
    let runs = runs(&layout);
    assert_eq!(runs.len(), 5, "{runs:?}");
    assert!(
        runs[0].0 < runs[3].0
            && runs[3].0 < runs[2].0
            && runs[2].0 < runs[1].0
            && runs[1].0 < runs[4].0,
        "{runs:?}"
    );
    assert_hits_own_run(&engine, &layout);
}

#[test]
fn wrapped_mixed_paragraph_reorders_each_line_independently() {
    let (engine, layout) = layout_at(&["مرحبا ", "NSH", " 2026 عالم"], true, Some(120.0));
    assert_eq!(engine.lines(&layout).len(), 2);
    let runs = drawn_runs(&layout);
    assert_eq!(
        runs.iter().map(|r| (r.0.as_str(), r.2)).collect::<Vec<_>>(),
        [
            ("مرحبا ", 0.0),
            ("NSH", 0.0),
            ("2026", 16.0),
            (" عالم", 16.0)
        ]
    );
    assert!(runs[1].1 < runs[0].1, "{runs:?}");
    assert!(runs[3].1 < runs[2].1, "{runs:?}");
    assert_hits_own_run(&engine, &layout);
}

#[test]
fn pure_ltr_layout_is_unchanged() {
    let (_, layout) = layout(&["plain ", "text"], false);
    assert_eq!(
        drawn_runs(&layout),
        [
            ("plain ".to_owned(), 0.0, 0.0, 60.0, 0..6),
            ("text".to_owned(), 60.0, 0.0, 40.0, 6..10),
        ]
    );
}

#[test]
fn pure_rtl_layout_is_unchanged() {
    let (_, layout) = layout(&["אב גד"], true);
    assert_eq!(
        drawn_runs(&layout),
        [("אב גד".to_owned(), 0.0, 0.0, 50.0, 0..5)]
    );
}

#[test]
fn numbers_inside_rtl_text_keep_their_digit_order() {
    let (engine, layout) = layout(&["مرحبا ", "2026", " عالم"], true);
    let runs = drawn_runs(&layout);
    assert_eq!(runs[1].0, "2026");
    assert!(runs[2].1 < runs[1].1 && runs[1].1 < runs[0].1, "{runs:?}");
    for (i, expected) in (6..10).enumerate() {
        let hit = engine.hit_test(
            &layout,
            point(Points(runs[1].1 + 1.0 + i as f32 * 10.0), Points(1.0)),
        );
        assert_eq!(hit.offset, expected);
    }
}
