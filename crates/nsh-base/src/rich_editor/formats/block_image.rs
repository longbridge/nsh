//! Images that are blocks, where a document has them inside a paragraph:
//! Markdown always does, and so does JSON saved while images were inline.

use crate::rich_editor::model::{Fragment, Node, NodeType};

/// Whether nodes of `ty` are images that are blocks.
pub(crate) fn is_block_image_type(ty: &NodeType) -> bool {
    !ty.is_inline() && ty.spec().extra.get("render").and_then(|r| r.as_str()) == Some("image")
}

pub(crate) fn is_block_image(node: &Node) -> bool {
    is_block_image_type(node.ty())
}

/// `content`, a textblock's, in runs: each block alone, the inline nodes
/// between them together, without the white space and `hard_break`s beside a
/// block (a textblock that ends in a break cannot be written as Markdown).
pub(crate) fn runs(content: &[Node], hard_break: &str) -> Vec<Vec<Node>> {
    if content.iter().all(Node::is_inline) {
        return vec![content.to_vec()];
    }
    content
        .chunk_by(|a, b| a.is_inline() && b.is_inline())
        .map(|run| match run {
            [block] if !block.is_inline() => run.to_vec(),
            _ => trimmed(run.to_vec(), hard_break),
        })
        .filter(|run| !run.is_empty())
        .collect()
}

fn trimmed(mut run: Vec<Node>, hard_break: &str) -> Vec<Node> {
    let kept = |node: &Node, trim: fn(&str) -> &str| match node.text() {
        Some(text) => match trim(text) {
            "" => Some(None),
            rest if rest.len() < text.len() => Some(Some(node.with_text(rest))),
            _ => None,
        },
        None => (node.ty().name() == hard_break).then_some(None),
    };
    while let Some(first) = run.first()
        && let Some(kept) = kept(first, str::trim_start)
    {
        run.splice(..1, kept);
    }
    while let Some(last) = run.last()
        && let Some(kept) = kept(last, str::trim_end)
    {
        run.splice(run.len() - 1.., kept);
    }
    run
}

/// `content` with the textblocks that hold block images split at them, at
/// any depth; none when there are none.
pub(crate) fn split_fragment(content: &Fragment) -> Option<Fragment> {
    let mut out: Vec<Node> = Vec::new();
    let mut changed = false;
    for child in content.iter() {
        if child.is_textblock() {
            if !child.content().iter().any(is_block_image) {
                out.push(child.clone());
                continue;
            }
            changed = true;
            let inline: Vec<Node> = child.content().iter().cloned().collect();
            for run in runs(&inline, "hardBreak") {
                if run[0].is_inline() {
                    out.push(child.copy(Fragment::from(run)));
                } else {
                    // A block takes no marks (a linked image's link).
                    out.extend(run.iter().map(|block| block.mark(Vec::new())));
                }
            }
        } else if let Some(node) = split_inside(child) {
            changed = true;
            out.push(node);
        } else {
            out.push(child.clone());
        }
    }
    changed.then(|| Fragment::from(out))
}

/// `node` with its content split ([`split_fragment`]), and what its type
/// requires filled in (a list item's paragraph before an image).
pub(crate) fn split_inside(node: &Node) -> Option<Node> {
    let content = split_fragment(node.content())?;
    Some(
        node.ty()
            .create_and_fill(
                Some(node.attrs().clone()),
                content.clone(),
                node.marks().to_vec(),
            )
            .unwrap_or_else(|| node.copy(content)),
    )
}
