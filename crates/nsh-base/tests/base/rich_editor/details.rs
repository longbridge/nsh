//! `details`: a block whose content folds away behind a summary line. The
//! summary is a block of its own, edited in place; the fold is the view's,
//! so it is not an edit, undo does not take it back, and a read-only
//! editor folds too. A caret never stays where nothing is drawn.

use super::*;

fn details(summary: &str, open: bool, text: &str) -> Value {
    json!({
        "type": "details",
        "attrs": { "open": open },
        "content": [
            {
                "type": "detailsSummary",
                "content": [{ "type": "text", "text": summary }]
            },
            {
                "type": "detailsContent",
                "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": text }] }]
            }
        ]
    })
}

fn details_doc(summary: &str, open: bool, text: &str) -> Value {
    json!({ "type": "doc", "content": [details(summary, open, text)] })
}

fn details_then_paragraph() -> Value {
    json!({
        "type": "doc",
        "content": [details("标题", true, "里"), { "type": "paragraph", "content": [{ "type": "text", "text": "后" }] }]
    })
}

/// Where the drawn caret stands, once it is there: the middle of its box,
/// so the half width it is drawn with does not count.
fn caret_at(app: &mut Headless) -> f32 {
    let caret = |s: &nsh_testing::Screen| s.layout("id:rich-editor-caret").ok().flatten();
    app.wait_until("the caret", Duration::from_secs(5), |s| caret(s).is_some())
        .unwrap();
    let caret = caret(app.screen()).expect("the caret is drawn");
    caret.bounds.origin.x.0 + caret.bounds.size.width.0 * 0.5
}

/// The drawn text `line`, and the box it is drawn in.
fn drawn(app: &Headless, line: &str) -> nsh_testing::LayoutNode {
    app.screen()
        .layout_nodes()
        .into_iter()
        .find(|node| node.text.as_ref().is_some_and(|t| t.text.text == line))
        .unwrap_or_else(|| panic!("{line} is drawn"))
}

/// Where the caret stands after `count` characters of the drawn text
/// `line`: its left edge plus that many advances.
fn edge_of(app: &Headless, line: &str, count: usize) -> f32 {
    let text = drawn(app, line);
    text.bounds.origin.x.0 + char_advance(&text.text.expect("drawn text").text) * count as f32
}

/// What the editor's sink holds, not the document its accessibility value
/// reads.
fn sink(app: &Headless) -> Option<String> {
    app.screen()
        .input_field_text("id:editor")
        .unwrap()
        .map(str::to_owned)
}

#[test]
fn an_open_details_shows_its_summary_and_its_content() {
    let mut app = start(details_doc("标题", true, "里"));
    see(&mut app, "标题");
    assert!(app.shows("里"), "the content of an open details shows");
}

#[test]
fn a_closed_details_shows_its_summary_only() {
    let mut app = start(details_doc("标题", false, "里"));
    see(&mut app, "标题");
    assert!(!app.shows("里"), "a closed details hides its content");
}

#[test]
fn a_press_on_the_marker_closes_it_and_another_opens_it_again() {
    let mut app = start(details_doc("标题", true, "里"));
    assert!(app.shows("里"));
    app.press("label:标题").unwrap();
    app.wait_for_gone("text:里", Duration::from_secs(2))
        .expect("the content goes away when the marker is pressed");
    app.press("label:标题").unwrap();
    see(&mut app, "里");
}

#[test]
fn the_summary_is_edited_in_place() {
    let mut app = start(details_doc("标题", true, "里"));
    // The first press puts the caret in the summary, as in any text block.
    app.type_text("id:editor", "").unwrap();
    see(&mut app, "Sel 2-2");
    app.type_text("id:editor", "字").unwrap();
    see(&mut app, "字标题");
}

#[test]
fn a_fold_is_not_an_edit() {
    let mut app = start(details_doc("标题", true, "里"));
    app.press("label:标题").unwrap();
    app.wait_for_gone("text:里", Duration::from_secs(2))
        .expect("the content goes away");
    // Nothing to undo: the fold made no transaction. The document still
    // holds the content, and undo leaves the fold where it is.
    keys(&mut app, &["ctrl+z"]);
    app.wait(Duration::from_millis(100)).unwrap();
    assert!(!app.shows("里"), "undo does not unfold it");
    see(&mut app, "Doc \"标题|里\"");
}

#[test]
fn a_read_only_editor_folds_too() {
    let mut app = start_read_only(details_doc("标题", true, "里"));
    assert!(app.shows("里"));
    app.press("label:标题").unwrap();
    app.wait_for_gone("text:里", Duration::from_secs(2))
        .expect("a read-only editor folds");
}

#[test]
fn closing_takes_the_caret_to_the_summary_line() {
    let mut app = start(details_then_paragraph());
    app.press("text:里").expect("the content takes a press");
    see(&mut app, "Sel 8-8");
    app.press("label:标题").unwrap();
    app.wait_for_gone("text:里", Duration::from_secs(2))
        .expect("the content goes away");
    // The end of the summary line, which is drawn, not the content it hides.
    see(&mut app, "Sel 4-4");
}

#[test]
fn closing_the_last_details_keeps_the_caret_drawn() {
    let mut app = start(details_doc("标题", true, "里"));
    app.press("text:里").expect("the content takes a press");
    app.press("label:标题").unwrap();
    app.wait_for_gone("text:里", Duration::from_secs(2))
        .expect("the content goes away");
    see(&mut app, "Sel 4-4");
}

#[test]
fn a_closed_details_after_another_keeps_the_caret_drawn() {
    let mut app = start(json!({
        "type": "doc",
        "content": [details("一", true, "藏"), details("二", false, "隐")]
    }));
    app.press("text:藏").expect("the content takes a press");
    // Closing the first: the caret would land in the second's hidden text.
    app.press("label:一").unwrap();
    app.wait_for_gone("text:藏", Duration::from_secs(2))
        .expect("the content goes away");
    see(&mut app, "Sel 3-3");
}

#[test]
fn keys_do_not_put_the_caret_into_closed_content() {
    let mut app = start(json!({
        "type": "doc",
        "content": [
            { "type": "paragraph", "content": [{ "type": "text", "text": "前" }] },
            details("标题", false, "里")
        ]
    }));
    app.press("text:前").expect("the paragraph takes a press");
    see(&mut app, "Sel 2-2");
    // Off the end of the paragraph the summary line comes first, then the
    // closed block's hidden content: the caret stops at the line's end and
    // goes no further in.
    keys(&mut app, &["ArrowRight"; 6]);
    see(&mut app, "Sel 7-7");
}

/// The caret in a summary line stands where the summary's text is drawn:
/// the marker before it belongs to the `details` block, so the line's text
/// starts past it.
#[test]
fn a_caret_in_a_summary_stands_where_its_text_is() {
    let mut app = start(details_then_paragraph());
    app.press("text:标题").expect("the summary takes a press");
    keys(&mut app, &["home"]);
    see(&mut app, "Sel 2-2");
    assert!(
        (caret_at(&mut app) - edge_of(&app, "标题", 0)).abs() <= 1.0,
        "the caret at the start of the summary is at its text's first character"
    );
    keys(&mut app, &["end"]);
    see(&mut app, "Sel 4-4");
    assert!(
        (caret_at(&mut app) - edge_of(&app, "标题", 2)).abs() <= 1.0,
        "the caret at the end of the summary is past its text's last character"
    );
}

/// A press in the summary's text lands where that text is drawn: the
/// marker before it is the `details` block's, so the line's text starts
/// past it.
#[test]
fn a_press_in_a_summary_lands_where_its_text_is() {
    let mut app = start(details_then_paragraph());
    let text = drawn(&app, "标题").text.expect("drawn text");
    // Just past the left edge of the second character.
    let at = Point::new(px(char_advance(&text.text) + 1.0), px(2.0));
    app.wait(Duration::from_millis(600)).unwrap();
    app.press_at("text:标题", at).unwrap();
    see(&mut app, "Sel 3-3");
}

/// Closing takes the caret out of the content it hides, to the end of the
/// summary line: drawn where that text is, not where the caret stood.
#[test]
fn closing_draws_the_caret_at_the_end_of_the_summarys_text() {
    let mut app = start(details_then_paragraph());
    app.press("text:里").expect("the content takes a press");
    keys(&mut app, &["end"]);
    see(&mut app, "Sel 8-8");
    app.press("label:标题").unwrap();
    app.wait_for_gone("text:里", Duration::from_secs(2))
        .expect("the content goes away");
    see(&mut app, "Sel 4-4");
    assert!(
        (caret_at(&mut app) - edge_of(&app, "标题", 2)).abs() <= 1.0,
        "the caret closing leaves is at the end of the summary's text"
    );
}

/// The sink holds the text before the caret for an input method: it
/// follows the caret a fold moves, as it follows one a key moves.
#[test]
fn closing_takes_the_sinks_text_to_the_summary_line() {
    let mut app = start_on(details_then_paragraph(), Os::MacOs, true);
    app.press("text:里").expect("the content takes a press");
    keys(&mut app, &["end"]);
    see(&mut app, "Sel 8-8");
    assert_eq!(sink(&app).as_deref(), Some("里"));
    app.press("label:标题").unwrap();
    app.wait_for_gone("text:里", Duration::from_secs(2))
        .expect("the content goes away");
    see(&mut app, "Sel 4-4");
    assert_eq!(sink(&app).as_deref(), Some("标题"));
}

/// A key that stops at a closed block moves the caret as a fold does: the
/// sink's text goes with it.
#[test]
fn a_key_stopping_at_a_closed_block_takes_the_sinks_text_there() {
    let mut app = start_on(
        json!({
            "type": "doc",
            "content": [
                { "type": "paragraph", "content": [{ "type": "text", "text": "前" }] },
                details("标题", false, "里")
            ]
        }),
        Os::MacOs,
        true,
    );
    app.press("text:前").expect("the paragraph takes a press");
    see(&mut app, "Sel 2-2");
    // Off the end of the paragraph the summary line comes first, then the
    // closed block's hidden content: the caret stops at the line's end.
    keys(&mut app, &["ArrowRight"; 6]);
    see(&mut app, "Sel 7-7");
    assert_eq!(sink(&app).as_deref(), Some("标题"));
}

#[test]
fn a_caret_deep_in_a_closed_details_goes_to_the_outer_summary() {
    let mut app = start(json!({
        "type": "doc",
        "content": [{
            "type": "details",
            "attrs": { "open": true },
            "content": [
                { "type": "detailsSummary", "content": [{ "type": "text", "text": "外" }] },
                { "type": "detailsContent", "content": [details("内", true, "深")] }
            ]
        }]
    }));
    app.press("text:深")
        .expect("the inner content takes a press");
    see(&mut app, "Sel 12-12");
    // Closing the outer hides the inner one too: the caret goes to the
    // outer summary line, the nearest place that is drawn.
    app.press("label:外").unwrap();
    app.wait_for_gone("text:深", Duration::from_secs(2))
        .expect("both contents go away");
    see(&mut app, "Sel 3-3");
}
