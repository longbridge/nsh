//! Markdown syntax trees as deep as their input nests, read and dropped
//! without recursion.
//!
//! `markdown-rs` parses thousands of nested quotes or lists without running
//! the stack out, but its tree is then as deep as the input: dropping it, or
//! `mdast::Node::to_string`, recurses once per level. `TextView` and
//! `RichEditor` read the tree recursively only to a bounded depth and keep
//! deeper content as its text ([`plain_text`]), and hold the tree in an
//! [`Mdast`], which drops it level by level.
//!
//! `markdown-rs` also panics on some texts whose blocks it closes in the
//! wrong order (wooorm/markdown-rs#299 and #301). Both read through [`read`]
//! or [`read_in_parts`], which catch that. The web runtime aborts on a panic,
//! so nothing is caught there.

use std::{
    ops::{Deref, DerefMut},
    panic::{AssertUnwindSafe, catch_unwind},
};

use markdown::{
    ParseOptions,
    mdast::{Node, Paragraph, Root, Text},
};

/// How many times [`read_in_parts`] splits a text at most: each split parses
/// what is left of the text several times.
const MAX_SPLITS: usize = 16;

#[cfg(test)]
thread_local! {
    /// How many texts [`read_in_parts`] split on this thread.
    pub(crate) static SPLIT_TEXTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The syntax tree of `text`, or why there is none: MDX that is not valid, or
/// a panic of the parser.
pub(crate) fn read(text: &str, options: &ParseOptions) -> Result<Node, String> {
    // The parser keeps no state between calls, so a panic leaves none broken.
    match catch_unwind(AssertUnwindSafe(|| markdown::to_mdast(text, options))) {
        Ok(Ok(root)) => Ok(root),
        Ok(Err(message)) => Err(message.to_string()),
        Err(_) => Err("the parser panicked".to_owned()),
    }
}

/// The syntax tree of `text`, which is read in parts where the parser panics
/// on the whole: up to the line it panics at, then from that line on. That
/// line closes blocks the parser cannot close, so it starts a block of its
/// own. A reference finds only the definitions of its own part. A line that
/// cannot be read even alone, and what is left after [`MAX_SPLITS`], is a
/// paragraph of its text.
pub(crate) fn read_in_parts(text: &str, mut options: ParseOptions) -> Node {
    let mut children = Vec::new();
    let mut start = 0;
    for _ in 0..=MAX_SPLITS {
        let rest = &text[start..];
        let error = match read(rest, &options) {
            Ok(root) if start == 0 => return root,
            Ok(root) => {
                append(&mut children, Mdast(root), text, start);
                start = text.len();
                break;
            }
            Err(error) => error,
        };
        log::debug!("Markdown not read from byte {start} on ({error}), read in parts");
        #[cfg(test)]
        if start == 0 {
            SPLIT_TEXTS.set(SPLIT_TEXTS.get() + 1);
        }
        let mut ends: Vec<usize> = rest.match_indices('\n').map(|(i, _)| i + 1).collect();
        if ends.last() != Some(&rest.len()) {
            ends.push(rest.len());
        }
        // `lines` lines are read, `failing` lines are not.
        let (mut lines, mut failing) = (0, ends.len());
        let mut part = None;
        while failing - lines > 1 {
            let middle = lines + (failing - lines) / 2;
            match read(&rest[..ends[middle - 1]], &options) {
                Ok(root) => {
                    part = Some(Mdast(root));
                    lines = middle;
                }
                Err(_) => failing = middle,
            }
        }
        match part {
            Some(root) => append(&mut children, root, text, start),
            None => {
                lines = 1;
                children.push(paragraph(&rest[..ends[0]]));
            }
        }
        start += ends[lines - 1];
        // Front matter is only the text's first lines.
        options.constructs.frontmatter = false;
    }
    if start < text.len() {
        children.push(paragraph(&text[start..]));
    }
    Node::Root(Root {
        children,
        position: None,
    })
}

/// Adds the blocks of `root`, read from `text[start..]`, to `children`, their
/// positions in `text`.
fn append(children: &mut Vec<Node>, mut root: Mdast, text: &str, start: usize) {
    let Some(blocks) = root.children_mut() else {
        return;
    };
    let mut blocks = std::mem::take(blocks);
    let lines = text[..start].matches('\n').count();
    // A stack, not recursion: the tree may be as deep as the input nests.
    let mut stack: Vec<&mut Node> = blocks.iter_mut().collect();
    while let Some(node) = stack.pop() {
        if let Some(position) = node.position_mut() {
            for point in [&mut position.start, &mut position.end] {
                point.line += lines;
                point.offset += start;
            }
        }
        if let Some(inner) = node.children_mut() {
            stack.extend(inner);
        }
    }
    children.append(&mut blocks);
}

/// `text` as it is, as a paragraph.
fn paragraph(text: &str) -> Node {
    Node::Paragraph(Paragraph {
        children: vec![Node::Text(Text {
            value: text.trim_end_matches(['\r', '\n']).to_owned(),
            position: None,
        })],
        position: None,
    })
}

/// A parsed tree, dropped without recursion: a tree of thousands of levels
/// (a degenerate reply) ran the stack out when dropped as a `Node`.
pub(crate) struct Mdast(pub(crate) Node);

impl Deref for Mdast {
    type Target = Node;

    fn deref(&self) -> &Node {
        &self.0
    }
}

impl DerefMut for Mdast {
    fn deref_mut(&mut self) -> &mut Node {
        &mut self.0
    }
}

impl Drop for Mdast {
    fn drop(&mut self) {
        let Some(children) = self.0.children_mut() else {
            return;
        };
        // A node whose children have children of their own has them taken
        // before it is dropped; the others (a paragraph of text, a leaf)
        // are dropped as they are, two levels at most. So no drop recurses
        // deeper than that, and most nodes are not moved.
        let mut stack = std::mem::take(children);
        while let Some(mut node) = stack.pop() {
            if let Some(children) = node.children_mut()
                && children.iter().any(has_children)
            {
                stack.append(children);
            }
        }
    }
}

fn has_children(node: &Node) -> bool {
    node.children().is_some_and(|children| !children.is_empty())
}

/// The text of `nodes`, as `to_string` gives it (literals' values in order,
/// parents' children, nothing for voids), walked with a stack of its own.
pub(crate) fn plain_text(nodes: &[Node]) -> String {
    let mut out = String::new();
    let mut stack = vec![nodes.iter()];
    while let Some(top) = stack.last_mut() {
        let Some(node) = top.next() else {
            stack.pop();
            continue;
        };
        match node {
            Node::MdxjsEsm(x) => out.push_str(&x.value),
            Node::Toml(x) => out.push_str(&x.value),
            Node::Yaml(x) => out.push_str(&x.value),
            Node::InlineCode(x) => out.push_str(&x.value),
            Node::InlineMath(x) => out.push_str(&x.value),
            Node::MdxTextExpression(x) => out.push_str(&x.value),
            Node::Html(x) => out.push_str(&x.value),
            Node::Text(x) => out.push_str(&x.value),
            Node::Code(x) => out.push_str(&x.value),
            Node::Math(x) => out.push_str(&x.value),
            Node::MdxFlowExpression(x) => out.push_str(&x.value),
            _ => {
                if let Some(children) = node.children() {
                    stack.push(children.iter());
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same text as `to_string` for every kind of node it reads.
    #[test]
    fn matches_to_string() {
        let source = "# Head *em* **st** ~~del~~ `code` $m$\n\n> quote [link](u) ![img](i)\n\n- a\n  - b\n\n| x | y |\n|---|---|\n| 1 | 2 |\n\n```rs\nfn x() {}\n```\n\n$$\nmath\n$$\n\n<div>html</div>\n\n[^1]: note\n";
        let mut options = markdown::ParseOptions::gfm();
        options.constructs.math_flow = true;
        options.constructs.math_text = true;
        let root = markdown::to_mdast(source, &options).unwrap();
        let children = root.children().unwrap();
        let expected: String = children.iter().map(Node::to_string).collect();
        assert_eq!(plain_text(children), expected);
        assert!(expected.contains("Head") && expected.contains("math"));
    }

    /// Texts `markdown-rs` panics on are read up to the line it panics at
    /// and from there on, with positions in the whole text.
    #[test]
    fn reads_what_the_parser_panics_on() {
        for (source, second) in [
            ("- <!-- c\n\n1) z", "1) z"),
            ("1. <!-- c\n\n- z", "- z"),
            ("- <?\n1. a", "1. a"),
            ("- ```\n1. a", "1. a"),
        ] {
            assert!(read(source, &ParseOptions::gfm()).is_err(), "{source:?}");
            let before = "# é\n\ntext\n\n";
            let text = format!("{before}{source}\n\nend *here*\n");
            let root = read_in_parts(&text, ParseOptions::gfm());
            let [heading, _, first, list, end] = root.children().unwrap().as_slice() else {
                panic!("{source:?}: {root:?}");
            };
            assert!(matches!(heading, Node::Heading(_)));
            assert!(matches!((first, list), (Node::List(_), Node::List(_))));
            let slice = |node: &Node| {
                let p = node.position().unwrap();
                let lines = text[..p.start.offset].matches('\n').count();
                assert_eq!(p.start.line, lines + 1, "{source:?}");
                text[p.start.offset..p.end.offset].to_owned()
            };
            assert_eq!(slice(first).lines().next(), source.lines().next());
            assert_eq!(slice(list).trim_end(), second);
            assert_eq!(slice(end), "end *here*");
            assert_eq!(slice(&end.children().unwrap()[1]), "*here*");
        }
    }

    /// The parser panics on the table of the first item when the text ends
    /// after the second one.
    #[test]
    fn reads_a_table_in_an_item() {
        let source = "- | a |\n  | --- |\n- <";
        assert!(read(source, &ParseOptions::gfm()).is_err());
        let root = read_in_parts(source, ParseOptions::gfm());
        let children = root.children().unwrap();
        assert!(matches!(
            children[0].children().unwrap()[0].children().unwrap()[0],
            Node::Table(_)
        ));
        assert_eq!(plain_text(children), "a<");
    }

    /// The splits are bounded, and no text is lost after the last one.
    #[test]
    fn splits_are_bounded() {
        let count = MAX_SPLITS * 2;
        let text: String = (0..count)
            .map(|i| format!("- <!-- c{i}\n\n1) z{i}\n\nend\n\n"))
            .collect();
        let root = read_in_parts(&text, ParseOptions::gfm());
        let read = plain_text(root.children().unwrap());
        for i in 0..count {
            assert!(read.contains(&format!("z{i}")), "{i}: {read}");
        }
    }

    /// A tree far deeper than any input is read to (nested lists in
    /// quotes, as a degenerate reply parses) is dropped, and its text
    /// gathered, on a thread of a common stack size. Built by hand: parsing
    /// input this deep takes `markdown-rs` seconds.
    #[test]
    fn deep_trees_drop_without_recursion() {
        use markdown::mdast::{Blockquote, List, ListItem, Text};
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let mut node = Node::Text(Text {
                    value: "deep".into(),
                    position: None,
                });
                for level in 0..100_000 {
                    let children = vec![node];
                    node = match level % 3 {
                        0 => Node::ListItem(ListItem {
                            children,
                            position: None,
                            spread: false,
                            checked: None,
                        }),
                        1 => Node::List(List {
                            children,
                            position: None,
                            ordered: false,
                            start: None,
                            spread: false,
                        }),
                        _ => Node::Blockquote(Blockquote {
                            children,
                            position: None,
                        }),
                    };
                }
                let tree = Mdast(node);
                assert_eq!(plain_text(std::slice::from_ref(&tree)), "deep");
                drop(tree);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
