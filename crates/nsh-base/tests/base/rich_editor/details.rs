//! `details`: a titled block that hides its content while closed. The
//! title is not a block to edit in place (a node with content has no node
//! view yet), so a press on it is the whole of its open and close.

use super::*;

fn details_then_paragraph() -> Value {
    json!({
        "type": "doc",
        "content": [
            {
                "type": "details",
                "attrs": { "title": "标题", "open": true },
                "content": [
                    { "type": "paragraph", "content": [{ "type": "text", "text": "里" }] }
                ]
            },
            { "type": "paragraph", "content": [{ "type": "text", "text": "后" }] }
        ]
    })
}

fn details_doc(title: &str, open: bool) -> Value {
    json!({
        "type": "doc",
        "content": [{
            "type": "details",
            "attrs": { "title": title, "open": open },
            "content": [
                { "type": "paragraph", "content": [{ "type": "text", "text": "里" }] }
            ]
        }]
    })
}

#[test]
fn an_open_details_shows_its_title_and_its_content() {
    let mut app = start(details_doc("标题", true));
    see(&mut app, "标题");
    assert!(app.shows("里"), "the content of an open details shows");
}

#[test]
fn a_closed_details_shows_its_title_only() {
    let mut app = start(details_doc("标题", false));
    see(&mut app, "标题");
    assert!(!app.shows("里"), "a closed details hides its content");
}

#[test]
fn a_press_on_the_title_closes_it_and_another_opens_it_again() {
    let mut app = start(details_doc("标题", true));
    assert!(app.shows("里"));
    app.press("text:标题").unwrap();
    app.wait_for_gone("text:里", Duration::from_secs(2))
        .expect("the content goes away when the title is pressed");
    app.press("text:标题").unwrap();
    see(&mut app, "里");
}

#[test]
fn a_press_opens_a_closed_details() {
    let mut app = start(details_doc("标题", false));
    assert!(!app.shows("里"));
    app.press("text:标题").unwrap();
    see(&mut app, "里");
}

#[test]
fn closing_takes_the_caret_out_of_the_hidden_content() {
    let mut app = start(details_then_paragraph());
    app.type_text("id:editor", "").unwrap();
    see(&mut app, "Sel 2-2");
    app.press("标题").unwrap();
    app.wait_for_gone("text:里", Duration::from_secs(2))
        .expect("the content goes away");
    // The caret is in the paragraph after it, not in what is not drawn.
    see(&mut app, "Sel 6-6");
}

#[test]
fn a_press_on_the_content_puts_the_caret_there() {
    let mut app = start(details_doc("标题", true));
    app.press("text:里").expect("the content takes a press");
    // The content's only character: the caret goes before it, not up to
    // the title line.
    see(&mut app, "Sel 3-3");
}
