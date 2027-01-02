//! Fragments: a node's children, immutable and shared.

use std::{fmt, sync::Arc};

use serde_json::Value;

use super::{Node, NodeVisitor, Schema, SchemaError};

/// The part of `child`, which starts at `pos`, between `from` and `to`.
fn cut_child(child: &Node, pos: usize, from: usize, to: usize) -> Node {
    if child.is_text() {
        return child.cut(from.saturating_sub(pos), to - pos);
    }
    child.cut(
        from.saturating_sub(pos + 1),
        child.content().size().min(to.saturating_sub(pos + 1)),
    )
}

/// Adds `first`, if any, and `rest` to `content`, joining the texts that meet.
fn append_joined(content: &mut Vec<Node>, first: Option<Node>, mut rest: &[Node]) {
    if let (Some(last), Some(next)) = (content.last_mut(), first.as_ref().or(rest.first()))
        && last.is_text()
        && last.same_markup(next)
    {
        let (a, b) = (last.text().unwrap_or(""), next.text().unwrap_or(""));
        let text = format!("{a}{b}");
        *last = last.with_text(text);
        if first.is_none() {
            rest = &rest[1..];
        }
    } else {
        content.extend(first);
    }
    content.extend_from_slice(rest);
}

/// A sequence of nodes, a node's content. Cheap to clone. Adjacent texts of
/// the same marks are always joined and empty texts dropped.
#[derive(Clone)]
pub struct Fragment {
    storage: Storage,
    size: usize,
}

/// The number of children from which a fragment keeps an offset index.
/// Below it, a linear scan over the children's sizes is as fast as a binary
/// search and the index would only cost memory; a large document's top
/// level (thousands of blocks) is where positions are resolved by search.
const INDEX_MIN_CHILDREN: usize = 32;

/// How many children [`Fragment::text_between_with`] and [`Fragment::cut`]
/// pass one by one before they search the index: up to about here that costs
/// less than the search.
const SEARCH_FROM: usize = 12;

/// How many of `ends`, ascending, are up to `pos`. The first few are looked
/// at one by one, as in [`Fragment::text_between_with`].
fn count_ending_by(ends: &[usize], pos: usize) -> usize {
    match ends.get(SEARCH_FROM - 1) {
        Some(&end) if end <= pos => ends.partition_point(|&end| end <= pos),
        _ => ends.iter().take_while(|&&end| end <= pos).count(),
    }
}

/// [`IndexedFragment::overlapping`] by a walk from the first child.
fn overlapping_linear(nodes: &[Node], from: usize, to: usize) -> (&[Node], usize, usize) {
    let mut start = 0;
    let mut first = 0;
    let mut end = nodes[0].node_size();
    while end <= from {
        start = end;
        first += 1;
        end += nodes[first].node_size();
    }
    let mut last = first;
    while end < to {
        last += 1;
        end += nodes[last].node_size();
    }
    (&nodes[first..=last], start, end)
}

/// A fragment's children: shared as they are when few, with the end offset
/// of each child when many. The index is built once, when the fragment is
/// made (fragments are immutable), so reading it needs no synchronization
/// and a fragment stays `Send + Sync`.
#[derive(Clone)]
enum Storage {
    Small(Arc<[Node]>),
    Indexed(Arc<IndexedFragment>),
}

struct IndexedFragment {
    nodes: Box<[Node]>,
    /// `ends[i]`: the offset where child `i` ends, the sum of the sizes of
    /// children `0..=i`. Ascending (non-strictly), the last equal to the
    /// fragment's size.
    ends: Box<[usize]>,
}

impl IndexedFragment {
    /// The children that overlap a range that is not empty and ends in the
    /// fragment, and the offsets where the first starts and the last ends,
    /// found by search.
    fn overlapping(&self, from: usize, to: usize) -> (&[Node], usize, usize) {
        let first = count_ending_by(&self.ends, from);
        let last = first + count_ending_by(&self.ends[first..], to - 1);
        let start = first.checked_sub(1).map_or(0, |i| self.ends[i]);
        (&self.nodes[first..=last], start, self.ends[last])
    }

    /// [`Fragment::nodes_between`], the first child found by search.
    fn nodes_between(&self, from: usize, to: usize, f: &mut NodeVisitor<'_>) {
        let first = self.ends.partition_point(|&end| end <= from);
        let mut pos = first.checked_sub(1).map_or(0, |i| self.ends[i]);
        for (i, child) in (first..).zip(&self.nodes[first..]) {
            if pos >= to {
                break;
            }
            // It ends past `from`: the search passed those that do not.
            if f(child, pos, None, i) {
                let start = pos + 1;
                child.content().nodes_between_at(
                    from.saturating_sub(start),
                    child.content().size().min(to.saturating_sub(start)),
                    f,
                    start,
                    Some(child),
                );
            }
            pos += child.node_size();
        }
    }
}

impl Storage {
    fn nodes(&self) -> &[Node] {
        match self {
            Self::Small(nodes) => nodes,
            Self::Indexed(indexed) => &indexed.nodes,
        }
    }

    fn ptr_eq(&self, other: &Storage) -> bool {
        match (self, other) {
            (Self::Small(a), Self::Small(b)) => Arc::ptr_eq(a, b),
            (Self::Indexed(a), Self::Indexed(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

// Documents move between the editor's threads; fragments must stay
// shareable, and small, since every node holds one.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Fragment>();
    assert!(std::mem::size_of::<Fragment>() <= 4 * std::mem::size_of::<usize>());
};

impl Default for Fragment {
    fn default() -> Self {
        Self::empty()
    }
}

impl PartialEq for Fragment {
    fn eq(&self, other: &Self) -> bool {
        self.storage.ptr_eq(&other.storage) || self.nodes() == other.nodes()
    }
}

impl Eq for Fragment {}

impl fmt::Display for Fragment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<")?;
        self.fmt_inner(f)?;
        f.write_str(">")
    }
}

impl fmt::Debug for Fragment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl From<Vec<Node>> for Fragment {
    fn from(nodes: Vec<Node>) -> Self {
        let mut joined: Vec<Node> = Vec::with_capacity(nodes.len());
        for node in nodes {
            if node.is_text() && node.node_size() == 0 {
                continue;
            }
            if let Some(last) = joined.last_mut()
                && node.is_text()
                && last.same_markup(&node)
            {
                let text = format!("{}{}", last.text().unwrap_or(""), node.text().unwrap_or(""));
                *last = last.with_text(text);
                continue;
            }
            joined.push(node);
        }
        Self::from_joined(joined)
    }
}

impl From<Node> for Fragment {
    fn from(node: Node) -> Self {
        Self::from(vec![node])
    }
}

impl From<Option<Node>> for Fragment {
    fn from(node: Option<Node>) -> Self {
        node.map_or_else(Self::empty, Self::from)
    }
}

impl<'a> IntoIterator for &'a Fragment {
    type Item = &'a Node;
    type IntoIter = std::slice::Iter<'a, Node>;

    fn into_iter(self) -> Self::IntoIter {
        self.nodes().iter()
    }
}

impl Fragment {
    /// A fragment of nodes known to be joined already.
    ///
    /// Indexes the children's offsets when there are
    /// [`INDEX_MIN_CHILDREN`] or more.
    pub(crate) fn from_joined(nodes: Vec<Node>) -> Self {
        if nodes.len() < INDEX_MIN_CHILDREN {
            let size = nodes.iter().map(Node::node_size).sum();
            return Self {
                storage: Storage::Small(nodes.into()),
                size,
            };
        }
        let mut size = 0;
        let ends: Box<[usize]> = nodes
            .iter()
            .map(|node| {
                size += node.node_size();
                size
            })
            .collect();
        Self {
            storage: Storage::Indexed(Arc::new(IndexedFragment {
                nodes: nodes.into_boxed_slice(),
                ends,
            })),
            size,
        }
    }

    /// The empty fragment.
    pub fn empty() -> Self {
        Self {
            storage: Storage::Small(Arc::from([])),
            size: 0,
        }
    }

    pub(super) fn nodes(&self) -> &[Node] {
        self.storage.nodes()
    }

    /// The offset where the child at `index` starts (`index` up to the
    /// child count, which gives the size).
    pub(crate) fn offset_at(&self, index: usize) -> usize {
        match &self.storage {
            Storage::Indexed(indexed) => index.checked_sub(1).map_or(0, |i| indexed.ends[i]),
            Storage::Small(nodes) => nodes[..index].iter().map(Node::node_size).sum(),
        }
    }

    /// Its size: the sum of its children's sizes.
    pub fn size(&self) -> usize {
        self.size
    }

    /// The number of its children.
    pub fn child_count(&self) -> usize {
        self.nodes().len()
    }

    /// Its children.
    pub fn children(&self) -> &[Node] {
        self.nodes()
    }

    /// Its children, in order.
    pub fn iter(&self) -> std::slice::Iter<'_, Node> {
        self.nodes().iter()
    }

    /// The child at `index`; panics past the end.
    pub fn child(&self, index: usize) -> &Node {
        &self.nodes()[index]
    }

    /// The child at `index`, if any.
    pub fn maybe_child(&self, index: usize) -> Option<&Node> {
        self.nodes().get(index)
    }

    /// Its first child.
    pub fn first_child(&self) -> Option<&Node> {
        self.nodes().first()
    }

    /// Its last child.
    pub fn last_child(&self) -> Option<&Node> {
        self.nodes().last()
    }

    /// Calls `f` for every node overlapping `from..to` (relative to its
    /// start), with its position, parent and index; descends into a node's
    /// content unless `f` returns false.
    pub fn nodes_between(&self, from: usize, to: usize, f: &mut NodeVisitor<'_>) {
        self.nodes_between_at(from, to, f, 0, None)
    }

    /// [`Fragment::nodes_between`] with positions offset by `node_start` and
    /// `parent` passed to `f` for direct children.
    pub fn nodes_between_at(
        &self,
        from: usize,
        to: usize,
        f: &mut NodeVisitor<'_>,
        node_start: usize,
        parent: Option<&Node>,
    ) {
        let mut pos = 0;
        for (i, child) in self.nodes().iter().enumerate() {
            if pos >= to {
                break;
            }
            let end = pos + child.node_size();
            if end > from && f(child, node_start + pos, parent, i) && child.content().size() > 0 {
                let start = pos + 1;
                child.content().nodes_between_at(
                    from.saturating_sub(start),
                    child.content().size().min(to.saturating_sub(start)),
                    f,
                    node_start + start,
                    Some(child),
                );
            }
            pos = end;
        }
    }

    /// Calls `f` for every descendant.
    pub fn descendants(&self, f: &mut NodeVisitor<'_>) {
        self.nodes_between(0, self.size, f)
    }

    /// How many children it shares with `old` at its start, and after those
    /// at its end.
    pub(crate) fn shared_ends<'a>(
        &self,
        old: impl ExactSizeIterator<Item = &'a Node> + DoubleEndedIterator + Clone,
    ) -> (usize, usize) {
        let new = self.nodes();
        let shared = |(a, b): &(&Node, &Node)| a.ptr_eq(b);
        let head = new.iter().zip(old.clone()).take_while(shared).count();
        let most = new.len().min(old.len()) - head;
        let ends = new.iter().rev().zip(old.rev()).take(most);
        (head, ends.take_while(shared).count())
    }

    /// The text between `from` and `to`, `block_separator` between blocks
    /// and `leaf_text` for leaves that are not text.
    pub fn text_between(
        &self,
        from: usize,
        to: usize,
        block_separator: Option<&str>,
        leaf_text: Option<&str>,
    ) -> String {
        self.text_between_with(from, to, block_separator, &mut |node, text| {
            text.push_str(
                leaf_text
                    .or(node.ty().spec().leaf_text.as_deref())
                    .unwrap_or(""),
            );
        })
        .0
    }

    /// [`Fragment::text_between`] with each leaf's text written by
    /// `leaf_text`, and whether a block that takes a separator (a
    /// textblock, or a leaf with text) starts in the range: the text has
    /// no separator before the first.
    pub(crate) fn text_between_with(
        &self,
        from: usize,
        to: usize,
        block_separator: Option<&str>,
        leaf_text: &mut dyn FnMut(&Node, &mut String),
    ) -> (String, bool) {
        let mut text = String::new();
        let mut first = true;
        // A leaf block takes a separator only when it has text, so its
        // text is known before the separator goes in.
        let mut leaf = String::new();
        let mut visit = |node: &Node, pos: usize, _: Option<&Node>, _: usize| {
            let node_text: &str = if let Some(t) = node.text() {
                super::utf16_slice(t, from.max(pos) - pos, to - pos)
            } else if !node.is_leaf() {
                ""
            } else {
                leaf.clear();
                leaf_text(node, &mut leaf);
                &leaf
            };
            if node.is_block() && (node.is_leaf() && !node_text.is_empty() || node.is_textblock()) {
                if first {
                    first = false;
                } else if let Some(sep) = block_separator {
                    text.push_str(sep);
                }
            }
            text.push_str(node_text);
            true
        };
        // Reading a long document a block at a time (`DocText`) would
        // otherwise walk every block before each one.
        match &self.storage {
            Storage::Indexed(indexed) if from >= indexed.ends[SEARCH_FROM - 1] => {
                indexed.nodes_between(from, to, &mut visit)
            }
            _ => self.nodes_between(from, to, &mut visit),
        }
        (text, !first)
    }

    /// This fragment followed by `other`, joining texts at the seam.
    pub fn append(&self, other: &Fragment) -> Fragment {
        if other.size == 0 {
            return self.clone();
        }
        if self.size == 0 {
            return other.clone();
        }
        let mut content: Vec<Node> = self.nodes().to_vec();
        let mut rest = other.nodes();
        let last = content.last().unwrap();
        let first = &other.nodes()[0];
        if last.is_text() && last.same_markup(first) {
            let text = format!(
                "{}{}",
                last.text().unwrap_or(""),
                first.text().unwrap_or("")
            );
            let joined = last.with_text(text);
            *content.last_mut().unwrap() = joined;
            rest = &rest[1..];
        }
        content.extend(rest.iter().cloned());
        Fragment::from_joined(content)
    }

    /// The fragment with `from..to` replaced by `other`, joining the texts that
    /// meet: as cutting and appending, in one list instead of one for each
    /// step.
    pub(crate) fn splice(&self, from: usize, to: usize, other: &Fragment) -> Fragment {
        if from == 0 && to >= self.size {
            return other.clone();
        }
        let mut content = Vec::with_capacity(self.child_count() + other.child_count() + 1);
        if from > 0 {
            let (children, _, end) = self.overlapping(0, from);
            let (last, whole) = children.split_last().expect("the range is not empty");
            content.extend_from_slice(whole);
            if end > from {
                let part = cut_child(last, end - last.node_size(), 0, from);
                // Empty: a text cut down to half a surrogate pair.
                if part.node_size() > 0 {
                    content.push(part);
                }
            } else {
                content.push(last.clone());
            }
        }
        append_joined(&mut content, None, other.nodes());
        if to < self.size {
            let (children, start, _) = self.overlapping(to, self.size);
            if start < to {
                let (first, rest) = children.split_first().expect("the range is not empty");
                let part = cut_child(first, start, to, self.size);
                append_joined(&mut content, Some(part), rest);
            } else {
                append_joined(&mut content, None, children);
            }
        }
        Fragment::from_joined(content)
    }

    /// The children that overlap a range that is not empty and ends in the
    /// fragment, and the offsets where the first starts and the last ends.
    fn overlapping(&self, from: usize, to: usize) -> (&[Node], usize, usize) {
        match &self.storage {
            Storage::Indexed(indexed) => indexed.overlapping(from, to),
            Storage::Small(nodes) => overlapping_linear(nodes, from, to),
        }
    }

    /// The part between `from` and `to`, cutting nodes that cross them. A
    /// text cut down to half a surrogate pair is left out.
    pub fn cut(&self, from: usize, to: usize) -> Fragment {
        let to = to.min(self.size);
        if from == 0 && to == self.size {
            return self.clone();
        }
        if from >= to {
            return Self::empty();
        }
        self.cut_part(from, to)
    }

    /// [`Fragment::cut`] of a range that is not empty, ends in the fragment
    /// and leaves some of it out. On its own, so that a whole fragment's cut,
    /// only a clone, does not set up the registers this needs.
    #[inline(never)]
    fn cut_part(&self, from: usize, to: usize) -> Fragment {
        // The children to keep are counted first: neither the document's
        // length nor the range's says how few they are.
        let (mut children, start, mut end) = self.overlapping(from, to);
        // Only the first and the last can cross the range. The last is cut on
        // both sides, for when it is the first too.
        let mut size = end - start;
        let mut cut_last = None;
        if end > to {
            let (last, rest) = children.split_last().expect("the range is not empty");
            let full = last.node_size();
            let part = cut_child(last, end - full, from, to);
            size -= full - part.node_size();
            cut_last = Some(part).filter(|part| part.node_size() > 0);
            if cut_last.is_none() {
                // A text cut down to half a surrogate pair.
                children = rest;
                end -= full;
                if rest.is_empty() {
                    return Self::empty();
                }
            }
        }
        let last = children.len() - 1;
        let mut cut_first = None;
        if start < from && (last > 0 || end <= to) {
            let part = cut_child(&children[0], start, from, to);
            size -= children[0].node_size() - part.node_size();
            cut_first = Some(part);
        }
        // The parts are moved in: a clone to replace would cost two atomic
        // operations each.
        let kept = children.iter().enumerate().map(|(i, child)| {
            let part = if i == 0 && cut_first.is_some() {
                cut_first.take()
            } else if i == last {
                cut_last.take()
            } else {
                None
            };
            part.unwrap_or_else(|| child.clone())
        });
        if children.len() >= INDEX_MIN_CHILDREN {
            return Self::from_joined(kept.collect());
        }
        // Collected where they stay, without a `Vec` in between.
        Self {
            storage: Storage::Small(kept.collect()),
            size,
        }
    }

    /// The children `from..to`.
    pub fn cut_by_index(&self, from: usize, to: usize) -> Fragment {
        if from == to {
            return Fragment::empty();
        }
        if from == 0 && to == self.nodes().len() {
            return self.clone();
        }
        Fragment::from_joined(self.nodes()[from..to].to_vec())
    }

    /// This fragment with the child at `index` replaced by `node`.
    pub fn replace_child(&self, index: usize, node: Node) -> Fragment {
        let current = &self.nodes()[index];
        if *current == node {
            return self.clone();
        }
        let mut copy = self.nodes().to_vec();
        let Storage::Indexed(indexed) = &self.storage else {
            copy[index] = node;
            return Fragment::from_joined(copy);
        };
        // The others' sizes are known: the ends after it move by what it
        // grew by, and no other node is read.
        let (was, now) = (current.node_size(), node.node_size());
        copy[index] = node;
        let mut ends = indexed.ends.clone();
        for end in &mut ends[index..] {
            *end = *end - was + now;
        }
        Fragment {
            storage: Storage::Indexed(Arc::new(IndexedFragment {
                nodes: copy.into_boxed_slice(),
                ends,
            })),
            size: self.size - was + now,
        }
    }

    /// This fragment with `node` added first.
    pub fn add_to_start(&self, node: Node) -> Fragment {
        Fragment::from(vec![node]).append(self)
    }

    /// This fragment with `node` added last.
    pub fn add_to_end(&self, node: Node) -> Fragment {
        self.append(&Fragment::from(vec![node]))
    }

    /// The index of the child at `pos` and that child's start. A `pos` on a
    /// boundary gives the child after it; inside a child, `round > 0` gives
    /// the one after. Positions past the end are clamped.
    pub fn find_index(&self, pos: usize, round: i32) -> (usize, usize) {
        if pos == 0 {
            return (0, 0);
        }
        if pos >= self.size {
            return (self.nodes().len(), self.size);
        }
        match &self.storage {
            Storage::Indexed(indexed) => {
                // The first child ending at or after `pos`, as the scan
                // below finds it; one exists, since `pos < size`.
                let i = indexed.ends.partition_point(|&end| end < pos);
                let end = indexed.ends[i];
                if end == pos || round > 0 {
                    return (i + 1, end);
                }
                (i, self.offset_at(i))
            }
            Storage::Small(nodes) => find_index_linear(nodes, pos, round, self.size),
        }
    }

    /// The position where this fragment and `other` start to differ.
    pub fn find_diff_start(&self, other: &Fragment, pos: usize) -> Option<usize> {
        let mut pos = pos;
        let mut i = 0;
        loop {
            if i == self.child_count() || i == other.child_count() {
                return (self.child_count() != other.child_count()).then_some(pos);
            }
            let (a, b) = (self.child(i), other.child(i));
            if a == b {
                pos += a.node_size();
                i += 1;
                continue;
            }
            if !a.same_markup(b) {
                return Some(pos);
            }
            if let (Some(ta), Some(tb)) = (a.text(), b.text())
                && ta != tb
            {
                let mut p = pos;
                for (ca, cb) in ta.chars().zip(tb.chars()) {
                    if ca != cb {
                        break;
                    }
                    p += ca.len_utf16();
                }
                return Some(p);
            }
            if (a.content().size() > 0 || b.content().size() > 0)
                && let Some(inner) = a.content().find_diff_start(b.content(), pos + 1)
            {
                return Some(inner);
            }
            pos += a.node_size();
            i += 1;
        }
    }

    /// ProseMirror's JSON: an array of nodes, or null when empty.
    pub fn to_json(&self) -> Value {
        if self.nodes().is_empty() {
            Value::Null
        } else {
            Value::Array(self.nodes().iter().map(Node::to_json).collect())
        }
    }

    /// Reads ProseMirror's JSON (an array of nodes, or null).
    pub fn from_json(schema: &Schema, json: &Value) -> Result<Fragment, SchemaError> {
        match json {
            Value::Null => Ok(Fragment::empty()),
            Value::Array(items) => Ok(Fragment::from(
                items
                    .iter()
                    .map(|v| Node::from_json(schema, v))
                    .collect::<Result<Vec<_>, _>>()?,
            )),
            _ => Err(SchemaError::Json(
                "Invalid input for Fragment.fromJSON".into(),
            )),
        }
    }

    pub(crate) fn fmt_inner(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, node) in self.nodes().iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            fmt::Display::fmt(node, f)?;
        }
        Ok(())
    }
}

/// [`Fragment::find_index`] by scanning `nodes` (of total size `size`),
/// for `0 < pos < size`.
fn find_index_linear(nodes: &[Node], pos: usize, round: i32, size: usize) -> (usize, usize) {
    let mut cur = 0;
    for (i, child) in nodes.iter().enumerate() {
        let end = cur + child.node_size();
        if end >= pos {
            if end == pos || round > 0 {
                return (i + 1, end);
            }
            return (i, cur);
        }
        cur = end;
    }
    (nodes.len(), size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_editor::model::test_schema::*;

    #[test]
    fn joins_texts_and_drops_empty() {
        let s = schema();
        let f = Fragment::from(vec![
            t(&s, "a"),
            t(&s, ""),
            t(&s, "b"),
            tm(&s, "c", &["em"]),
        ]);
        assert_eq!(f.child_count(), 2);
        assert_eq!(f.size(), 3);
        assert_eq!(f.child(0).text(), Some("ab"));
        let g = f.append(&Fragment::from(tm(&s, "d", &["em"])));
        assert_eq!(g.child_count(), 2);
        assert_eq!(g.child(1).text(), Some("cd"));
    }

    #[test]
    fn a_splice_is_a_cut_and_two_appends() {
        let s = schema();
        let f = Fragment::from(vec![
            t(&s, "a😀"),
            tm(&s, "bc", &["em"]),
            t(&s, "d"),
            tm(&s, "e", &["strong"]),
        ]);
        let others = [
            Fragment::empty(),
            Fragment::from(t(&s, "x")),
            Fragment::from(tm(&s, "x", &["em"])),
            Fragment::from(vec![tm(&s, "x", &["em"]), t(&s, "y"), tm(&s, "z", &["em"])]),
        ];
        for from in 0..=f.size() {
            for to in from..=f.size() {
                for other in &others {
                    let appended = f.cut(0, from).append(other).append(&f.cut(to, f.size()));
                    let spliced = f.splice(from, to, other);
                    assert_eq!(spliced, appended, "{from}..{to} with {other:?}");
                    assert_eq!(spliced.size(), appended.size());
                    if (from, to) == (0, f.size()) {
                        assert_eq!(spliced.nodes().as_ptr(), other.nodes().as_ptr());
                    }
                }
            }
        }
    }

    #[test]
    fn cut_and_find_index() {
        let s = schema();
        let f = Fragment::from(vec![
            p(&s, vec![t(&s, "hello")]),
            p(&s, vec![t(&s, "world")]),
        ]);
        assert_eq!(f.size(), 14);
        assert_eq!(f.find_index(0, -1), (0, 0));
        assert_eq!(f.find_index(3, -1), (0, 0));
        assert_eq!(f.find_index(3, 1), (1, 7));
        assert_eq!(f.find_index(7, -1), (1, 7));
        assert_eq!(f.find_index(14, -1), (2, 14));
        let c = f.cut(3, 10);
        assert_eq!(c.to_string(), "<paragraph(\"llo\"), paragraph(\"wo\")>");
        assert_eq!(c.size(), 9);
        assert_eq!(f.cut(0, 14), f);
        assert_eq!(f.text_between(0, 14, Some("\n"), None), "hello\nworld");
        assert_eq!(f.text_between(3, 10, Some("|"), None), "llo|wo");
    }

    #[test]
    fn a_cut_inside_a_surrogate_pair_leaves_no_empty_text() {
        let s = schema();
        let d = p(&s, vec![t(&s, "😀")]);
        // The half that ends the cut goes, the one that starts it stays whole.
        for (from, to, text) in [(0, 1, ""), (1, 2, "😀")] {
            let cut = d.cut(from, to);
            assert_eq!(cut.child_count(), usize::from(!text.is_empty()));
            assert_eq!(cut.text_content(), text);
            assert!(cut.check().is_ok(), "{from}..{to}");
        }
        assert_eq!(p(&s, vec![t(&s, "a😀b")]).cut(0, 2).text_content(), "a");
    }

    #[test]
    fn a_cut_drops_half_a_surrogate_pair() {
        let s = schema();
        let em = s.mark("em", None).unwrap();
        // One text, a few, enough for the index, and around as many kept.
        for (count, first) in [(1, 0), (5, 1), (40, 36), (40, 9), (40, 8), (40, 1)] {
            let texts = (0..count).map(|i| {
                let marks = if i % 2 == 0 { vec![] } else { vec![em.clone()] };
                s.text("a😀", marks)
            });
            let f = Fragment::from(texts.collect::<Vec<_>>());
            // Up to the middle of the last text's pair, then that half alone.
            let cut = f.cut(first * 3, f.size() - 1);
            assert_eq!(cut.child_count(), count - first);
            assert_eq!(cut.last_child().unwrap().text(), Some("a"));
            let cut = f.cut(f.size() - 2, f.size() - 1);
            assert_eq!((cut.child_count(), cut.size()), (0, 0));
            // The first is cut as well.
            let cut = f.cut(first * 3 + 1, f.size() - 1);
            assert_eq!(cut.size(), (count - first) * 3 - 3);
            let halves = (0..count).map(|i| {
                let marks = if i % 2 == 0 { vec![] } else { vec![em.clone()] };
                s.text("😀", marks)
            });
            let f = Fragment::from(halves.collect::<Vec<_>>());
            let cut = f.cut(first * 2, f.size() - 1);
            assert_eq!(cut.child_count(), count - first - 1);
            assert_eq!(cut.size(), (count - first - 1) * 2);
        }
        // The last left out and the first cut.
        let f = Fragment::from(vec![s.text("ab", vec![]), s.text("😀", vec![em])]);
        let cut = f.cut(1, 3);
        assert_eq!((cut.to_string().as_str(), cut.size()), ("<\"b\">", 1));
    }

    #[test]
    fn a_cut_finds_the_children_it_overlaps() {
        let s = schema();
        // With the offset index and without, more children than are looked at
        // one by one, a leaf and an empty block among them.
        for count in [
            1,
            2,
            11,
            12,
            13,
            INDEX_MIN_CHILDREN - 1,
            INDEX_MIN_CHILDREN,
            50,
        ] {
            let blocks = (0..count).map(|i| match i % 4 {
                0 => p(&s, vec![]),
                1 => n(&s, "horizontal_rule", vec![]),
                _ => p(&s, vec![t(&s, &"abc"[..i % 4 - 1])]),
            });
            let f = Fragment::from(blocks.collect::<Vec<_>>());
            for from in 0..=f.size() + 1 {
                for to in 0..=f.size() + 1 {
                    let cut = f.cut(from, to);
                    let mut pos = 0;
                    let mut overlap = Vec::new();
                    for child in &f {
                        let end = pos + child.node_size();
                        if from < to && end > from && pos < to {
                            overlap.push((child, pos >= from && end <= to));
                        }
                        pos = end;
                    }
                    assert_eq!(cut.child_count(), overlap.len(), "{count}: {from}..{to}");
                    let size: usize = cut.iter().map(Node::node_size).sum();
                    assert_eq!(cut.size(), size, "{count}: {from}..{to}");
                    for (got, (child, whole)) in cut.iter().zip(overlap) {
                        assert!(got.same_markup(child));
                        assert!(!whole || got == child, "{count}: {from}..{to}");
                    }
                    let text = f.text_between(from.min(f.size()), to.min(f.size()), None, None);
                    if from <= to {
                        assert_eq!(cut.text_between(0, cut.size(), None, None), text);
                    }
                }
            }
        }
    }

    /// The original linear `find_index`, the reference for the indexed one.
    fn find_index_reference(f: &Fragment, pos: usize, round: i32) -> (usize, usize) {
        if pos == 0 {
            return (0, 0);
        }
        if pos >= f.size() {
            return (f.child_count(), f.size());
        }
        find_index_linear(f.children(), pos, round, f.size())
    }

    /// A visited node's position and index, and its parent's size.
    type Visited = Vec<(usize, usize, Option<usize>)>;

    /// Whether the visitor of the test below goes into `node`.
    fn goes_into(node: &Node) -> bool {
        !node.content().size().is_multiple_of(3)
    }

    /// What [`Fragment::nodes_between`] visits, by scanning all children.
    fn visited_reference(
        f: &Fragment,
        parent: Option<&Node>,
        from: usize,
        to: usize,
        start: usize,
        visited: &mut Visited,
    ) {
        let mut pos = 0;
        for (i, child) in f.iter().enumerate() {
            let end = pos + child.node_size();
            if pos < to && end > from {
                visited.push((start + pos, i, parent.map(Node::node_size)));
                let inner = pos + 1;
                if goes_into(child) {
                    visited_reference(
                        child.content(),
                        Some(child),
                        from.saturating_sub(inner),
                        child.content().size().min(to.saturating_sub(inner)),
                        start + inner,
                        visited,
                    );
                }
            }
            pos = end;
        }
    }

    #[test]
    fn indexed_nodes_between_visits_what_a_linear_scan_does() {
        let s = schema();
        let blocks: Vec<Node> = (0..40)
            .map(|i| match i % 3 {
                0 => n(&s, "horizontal_rule", vec![]),
                1 => p(&s, vec![]),
                _ => p(&s, vec![t(&s, &"x".repeat(i % 7 + 1))]),
            })
            .collect();
        let f = Fragment::from(blocks);
        let Storage::Indexed(indexed) = &f.storage else {
            panic!("40 children have an index");
        };
        for from in 0..=f.size() + 2 {
            for to in 0..=f.size() + 2 {
                let mut visited = Visited::new();
                indexed.nodes_between(from, to, &mut |node, pos, parent, i| {
                    visited.push((pos, i, parent.map(Node::node_size)));
                    goes_into(node)
                });
                let mut expected = Visited::new();
                visited_reference(&f, None, from, to, 0, &mut expected);
                assert_eq!(visited, expected, "{from}..{to}");
                if from <= to {
                    let text =
                        f.text_between_with(from, to, Some("\n"), &mut |_, text| text.push('-'));
                    assert_eq!(text, text_reference(&f, from, to), "{from}..{to}");
                }
            }
        }
    }

    /// [`Fragment::text_between_with`] of the test above, walking all
    /// children.
    fn text_reference(f: &Fragment, from: usize, to: usize) -> (String, bool) {
        let mut lines = Vec::new();
        f.nodes_between(from, to, &mut |node, pos, _, _| {
            if let Some(t) = node.text() {
                let inside = from.max(pos) - pos..t.len().min(to - pos);
                let line: &mut String = lines.last_mut().expect("in a paragraph");
                line.push_str(&t[inside]);
            } else if node.is_leaf() {
                lines.push("-".to_owned());
            } else {
                lines.push(String::new());
            }
            true
        });
        (lines.join("\n"), !lines.is_empty())
    }

    #[test]
    fn indexed_find_index_matches_linear_scan() {
        let s = schema();
        // Blocks of varied sizes (a leaf of 1 among paragraphs of 2 and
        // more), and inline content of texts that do not join.
        let blocks: Vec<Node> = (0..40)
            .map(|i| match i % 3 {
                0 => n(&s, "horizontal_rule", vec![]),
                1 => p(&s, vec![]),
                _ => p(&s, vec![t(&s, &"x".repeat(i))]),
            })
            .collect();
        let inline: Vec<Node> = (0..40)
            .map(|i| {
                let text = "y".repeat(i % 5 + 1);
                if i % 2 == 0 {
                    t(&s, &text)
                } else {
                    tm(&s, &text, &["em"])
                }
            })
            .collect();
        for nodes in [blocks, inline] {
            let indexed = Fragment::from(nodes.clone());
            assert!(matches!(indexed.storage, Storage::Indexed(_)));
            assert_eq!(indexed.child_count(), 40);
            let small = Fragment::from(nodes[..INDEX_MIN_CHILDREN - 1].to_vec());
            assert!(matches!(small.storage, Storage::Small(_)));
            for f in [&indexed, &small] {
                for pos in 0..=f.size() + 2 {
                    for round in [-1, 0, 1] {
                        assert_eq!(
                            f.find_index(pos, round),
                            find_index_reference(f, pos, round),
                            "pos {pos}, round {round}"
                        );
                    }
                }
                let mut offset = 0;
                for (i, child) in f.iter().enumerate() {
                    assert_eq!(f.offset_at(i), offset);
                    offset += child.node_size();
                }
                assert_eq!(f.offset_at(f.child_count()), f.size());
            }
            // Derived fragments keep (or drop) the index by their length.
            assert!(matches!(
                indexed.cut(1, indexed.size()).storage,
                Storage::Indexed(_)
            ));
            assert!(matches!(
                indexed.cut_by_index(0, 2).storage,
                Storage::Small(_)
            ));
            assert_eq!(indexed.append(&small).size(), indexed.size() + small.size());
            assert_eq!(indexed, Fragment::from(nodes));
        }
    }

    #[test]
    fn utf16_cut() {
        let s = schema();
        let f = Fragment::from(t(&s, "a😀中"));
        assert_eq!(f.size(), 4);
        assert_eq!(f.cut(1, 3).child(0).text(), Some("😀"));
        assert_eq!(f.cut(3, 4).child(0).text(), Some("中"));
        assert_eq!(f.text_between(1, 4, None, None), "😀中");
    }

    #[test]
    fn diff_start() {
        let s = schema();
        let a = Fragment::from(vec![p(&s, vec![t(&s, "abc")]), p(&s, vec![t(&s, "x")])]);
        let b = Fragment::from(vec![p(&s, vec![t(&s, "abd")]), p(&s, vec![t(&s, "x")])]);
        assert_eq!(a.find_diff_start(&b, 0), Some(3));
        assert_eq!(a.find_diff_start(&a.clone(), 0), None);
    }

    #[test]
    fn nodes_between_positions() {
        let s = schema();
        let d = doc(&s, vec![p(&s, vec![t(&s, "ab")]), p(&s, vec![t(&s, "cd")])]);
        let mut seen = Vec::new();
        d.nodes_between(2, 6, &mut |node, pos, parent, index| {
            seen.push((
                node.ty().name().to_owned(),
                pos,
                parent.map(|p| p.ty().name().to_owned()),
                index,
            ));
            true
        });
        assert_eq!(
            seen,
            vec![
                ("paragraph".into(), 0, Some("doc".into()), 0),
                ("text".into(), 1, Some("paragraph".into()), 0),
                ("paragraph".into(), 4, Some("doc".into()), 1),
                ("text".into(), 5, Some("paragraph".into()), 0),
            ]
        );
    }
}
