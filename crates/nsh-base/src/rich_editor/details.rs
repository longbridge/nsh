//! Collapsible details: a titled block whose content hides while it is
//! closed (`<details><summary>`), as NGA's `[collapse]` and Notion's
//! toggles are.
//!
//! One node type, `details`, holds the content and the title as an
//! attribute: the view draws the title line itself, with a triangle, and
//! the content below while `open`. The title is not a block to edit in
//! place — a node with content cannot have a node view yet — so the app
//! sets it with a command.

use serde_json::Value;

use super::model::{AttrParse, AttrSpec, Attrs, DomOutputSpec, NodeSpec, ParseRule};

/// The attribute the title is in.
pub const TITLE: &str = "title";

/// The attribute that says whether the content shows.
pub const OPEN: &str = "open";

// Written by `to_dom` (the title into `<summary>`, `open` as `open`), not
// as an attribute of its own name: `open="true"` is not what `<details>`
// reads.
fn attr(default: Value) -> AttrSpec {
    AttrSpec {
        default: Some(default),
        rendered: false,
        parse_html: Some(AttrParse::Skip),
        ..Default::default()
    }
}

/// `details`: its content is what it hides; its title and its open state
/// are attributes.
pub fn details() -> (String, NodeSpec) {
    let mut extra = Attrs::new();
    extra.insert("render".into(), Value::from("details"));
    (
        "details".into(),
        NodeSpec {
            content: Some("block+".into()),
            group: Some("block".into()),
            defining: true,
            isolating: true,
            attrs: vec![
                (TITLE.into(), attr(Value::from(""))),
                (OPEN.into(), attr(Value::Bool(true))),
            ],
            to_dom: Some(DomOutputSpec::render(move |src| {
                let title = src.attr(TITLE).and_then(Value::as_str).unwrap_or_default();
                let open = src.attr(OPEN).and_then(Value::as_bool).unwrap_or(true);
                let details = DomOutputSpec::tag("details");
                let details = if open {
                    details.attr("open", "")
                } else {
                    details
                };
                details
                    .child(
                        DomOutputSpec::tag("summary").child(DomOutputSpec::Text(title.to_owned())),
                    )
                    .hole()
            })),
            parse_dom: vec![
                // The summary is the title, read as an attribute: its text
                // is not a paragraph of the content.
                ParseRule {
                    tag: Some("summary".into()),
                    ignore: true,
                    priority: Some(60),
                    context: Some("details/".into()),
                    ..Default::default()
                },
                ParseRule::tag("details").with_get_attrs(|input| {
                    let element = input.element()?;
                    let title = element
                        .query_selector("summary")
                        .map(|summary| summary.text_content())
                        .unwrap_or_default();
                    let open = element.attr("open").is_some();
                    let mut attrs = Attrs::new();
                    attrs.insert(TITLE.into(), Value::from(title.trim()));
                    attrs.insert(OPEN.into(), Value::Bool(open));
                    Some(attrs)
                }),
            ],
            extra,
            ..Default::default()
        },
    )
}

/// Whether `open` of the details node at `pos` (its attributes).
pub(crate) fn is_open(attrs: &Attrs) -> bool {
    attrs.get(OPEN).and_then(Value::as_bool).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_editor::model::Schema;

    fn schema() -> Schema {
        Schema::new(crate::rich_editor::model::SchemaSpec {
            nodes: vec![
                (
                    "doc".to_owned(),
                    NodeSpec {
                        content: Some("block+".into()),
                        ..Default::default()
                    },
                ),
                (
                    "paragraph".to_owned(),
                    NodeSpec {
                        content: Some("inline*".into()),
                        group: Some("block".into()),
                        ..Default::default()
                    },
                ),
                (
                    "text".to_owned(),
                    NodeSpec {
                        group: Some("inline".into()),
                        ..Default::default()
                    },
                ),
                details(),
            ],
            ..Default::default()
        })
        .expect("the schema builds")
    }

    #[test]
    fn a_details_node_holds_blocks_and_a_title() {
        let schema = schema();
        let ty = schema
            .node_type("details")
            .expect("details is in the schema");
        assert!(ty.spec().content.is_some());
        let json = serde_json::json!({
            "type": "details",
            "attrs": { "title": "标题", "open": false },
            "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "里" }] }],
        });
        let node = schema
            .node_from_json(&json)
            .expect("the node builds from its JSON");
        assert_eq!(
            node.attrs().get(TITLE).and_then(Value::as_str),
            Some("标题")
        );
        assert!(!is_open(node.attrs()));
    }

    #[test]
    fn html_reads_back_as_it_was_written() {
        use crate::rich_editor::formats::{DomParser, ParseOptions, doc_to_html};

        let schema = schema();
        let node = schema
            .node_from_json(&serde_json::json!({
                "type": "doc",
                "content": [{
                    "type": "details",
                    "attrs": { "title": "标题", "open": false },
                    "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "里" }] }],
                }],
            }))
            .expect("the document builds");
        let html = doc_to_html(&node);
        assert!(html.contains("<summary>标题</summary>"), "{html}");
        assert!(
            !html.contains("title="),
            "the title is not an attribute of <details>: {html}"
        );
        let parsed = DomParser::from_schema(&schema).parse(&html, &ParseOptions::default());
        assert_eq!(parsed.to_string(), node.to_string());
    }

    #[test]
    fn the_attributes_default_to_open_and_no_title() {
        let schema = schema();
        let node = schema
            .node_from_json(&serde_json::json!({
                "type": "details",
                "content": [{ "type": "paragraph" }],
            }))
            .expect("the node builds without its attributes");
        assert_eq!(node.attrs().get(TITLE).and_then(Value::as_str), Some(""));
        assert!(is_open(node.attrs()));
    }
}
