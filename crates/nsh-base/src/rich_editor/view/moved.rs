//! The blocks a change puts into another container, as a line that goes into
//! a list or comes out of one: they keep their ids, and with them their views
//! (`Rv::shelf`).

use rustc_hash::FxHashMap;

use super::{
    controller::{BlockItem, Tree, child_blocks},
    render::marks_items,
};
use crate::rich_editor::{model::Node, tables::is_table};

/// Which of `old` each of `new` is, in the same container: the same node, or
/// else the node at its index with its type; none at all without `old`. A
/// node that is still there is not taken for another one that came in its
/// place.
pub(super) fn match_blocks(old: &[BlockItem], new: &[(Node, usize)]) -> Vec<Option<usize>> {
    if old.is_empty() {
        return Vec::new();
    }
    let mut used = vec![false; old.len()];
    let mut by_ptr: Option<FxHashMap<usize, Vec<usize>>> = None;
    let mut matched: Vec<Option<usize>> = Vec::with_capacity(new.len());
    for (index, (child, _)) in new.iter().enumerate() {
        let here = old.get(index).is_some_and(|b| b.node.ptr_eq(child)) && !used[index];
        let at = if here {
            Some(index)
        } else {
            let places = by_ptr.get_or_insert_with(|| {
                let mut places: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
                // The first of a node that is there twice is taken first.
                for (i, b) in old.iter().enumerate().rev() {
                    places.entry(b.node.as_ptr()).or_default().push(i);
                }
                places
            });
            places.get_mut(&child.as_ptr()).and_then(|places| {
                while let Some(i) = places.pop() {
                    if !used[i] {
                        return Some(i);
                    }
                }
                None
            })
        };
        if let Some(i) = at {
            used[i] = true;
        }
        matched.push(at);
    }
    for (index, (child, _)) in new.iter().enumerate() {
        if matched[index].is_none()
            && let Some(b) = old.get(index)
            && !used[index]
            && b.node.ty() == child.ty()
        {
            used[index] = true;
            matched[index] = Some(index);
        }
    }
    matched
}

/// Whether `new` has in each container as many blocks as `old`, of the same
/// types, as after typing: each is then taken for the one in its place, and
/// none moves. What did not change is not looked into.
pub(super) fn has_same_shape<'a>(
    tree: &Tree,
    old: &[BlockItem],
    new: impl ExactSizeIterator<Item = &'a Node>,
) -> bool {
    let same = |(b, n): (&BlockItem, &Node)| {
        b.node.ptr_eq(n)
            || b.node.ty() == n.ty()
                && (!is_container(n)
                    || has_same_shape(
                        tree,
                        tree.children.get(&b.id).map_or(&[][..], Vec::as_slice),
                        n.content().children().iter(),
                    ))
    };
    old.len() == new.len() && old.iter().zip(new).all(same)
}

/// A block that is in another container after a change.
pub(super) struct Moved {
    /// The container it was in.
    pub(super) list: u64,
    pub(super) id: u64,
    /// Where it is in the new document.
    pub(super) pos: usize,
}

struct Gone<'a> {
    list: u64,
    block: &'a BlockItem,
    /// Whether its container marks it. Its view is made with the marker's
    /// place or without it, so only one with the same can be it.
    marked: bool,
    /// How many of those after it were in it.
    inner: usize,
}

struct Made {
    node: Node,
    pos: usize,
    marked: bool,
    inner: usize,
}

/// The blocks among `old` (of container `list`) and in them that `new` and
/// what is in them have elsewhere: the same nodes, and the lines left when
/// there are as many of them as before, in order (the sign that made a line a
/// list goes with the change, so its node is another).
pub(super) fn find_moved(
    tree: &Tree,
    list: u64,
    old: &[BlockItem],
    new: &[(Node, usize)],
) -> Vec<Moved> {
    let (mut gone, mut made) = (Vec::new(), Vec::new());
    compare(tree, list, (old, false), (new, false), &mut gone, &mut made);
    if gone.is_empty() || made.is_empty() {
        return Vec::new();
    }
    let mut moved = Vec::new();
    let mut left: Vec<bool> = vec![true; gone.len()];
    let mut by_ptr: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    for (i, g) in gone.iter().enumerate().rev() {
        by_ptr.entry(g.block.node.as_ptr()).or_default().push(i);
    }
    let mut lines = Vec::new();
    let mut at = 0;
    while let Some(m) = made.get(at) {
        let same = by_ptr
            .get_mut(&m.node.as_ptr())
            .and_then(|places| places.pop_if(|&mut i| left[i] && gone[i].marked == m.marked));
        let Some(i) = same else {
            if m.node.is_textblock() {
                lines.push(at);
            }
            at += 1;
            continue;
        };
        // What is in it goes along.
        left[i..=i + gone[i].inner].fill(false);
        moved.push(Moved {
            list: gone[i].list,
            id: gone[i].block.id,
            pos: m.pos,
        });
        at += 1 + m.inner;
    }
    let rest: Vec<&Gone> = gone
        .iter()
        .zip(&left)
        .filter(|(g, left)| **left && g.block.node.is_textblock())
        .map(|(g, _)| g)
        .collect();
    if rest.len() == lines.len() {
        for (g, &at) in rest.iter().zip(&lines) {
            if g.block.node.ty() == made[at].node.ty() && g.marked == made[at].marked {
                moved.push(Moved {
                    list: g.list,
                    id: g.block.id,
                    pos: made[at].pos,
                });
            }
        }
    }
    moved
}

/// Notes what of `old` is not in `new`, and the other way round. With each,
/// whether the container marks its blocks.
fn compare<'a>(
    tree: &'a Tree,
    list: u64,
    (old, was_marked): (&'a [BlockItem], bool),
    (new, marked): (&[(Node, usize)], bool),
    gone: &mut Vec<Gone<'a>>,
    made: &mut Vec<Made>,
) {
    let matched = match_blocks(old, new);
    let mut stays = vec![false; old.len()];
    for at in matched.iter().flatten() {
        stays[*at] = true;
    }
    for (b, _) in old.iter().zip(&stays).filter(|(_, stays)| !**stays) {
        note_gone(tree, list, b, was_marked, gone);
    }
    for (index, (node, pos)) in new.iter().enumerate() {
        match matched.get(index).copied().flatten() {
            None => note_made(node, *pos, marked, made),
            Some(at) if old[at].node.ptr_eq(node) || !is_container(node) => {}
            Some(at) => {
                let BlockItem { id, node: was, .. } = &old[at];
                let inner = tree.children.get(id).map_or(&[][..], Vec::as_slice);
                let inner = (inner, marks_items(was));
                let blocks = child_blocks(node, pos + 1);
                compare(tree, *id, inner, (&blocks, marks_items(node)), gone, made);
            }
        }
    }
}

/// Whether the blocks in it are in a list of its own. A table's cells are
/// placed in its grid.
fn is_container(node: &Node) -> bool {
    !node.is_textblock() && !node.is_leaf() && !is_table(node)
}

fn note_gone<'a>(
    tree: &'a Tree,
    list: u64,
    block: &'a BlockItem,
    marked: bool,
    gone: &mut Vec<Gone<'a>>,
) {
    let at = gone.len();
    gone.push(Gone {
        list,
        block,
        marked,
        inner: 0,
    });
    if is_container(&block.node) {
        let marked = marks_items(&block.node);
        for child in tree.children.get(&block.id).into_iter().flatten() {
            note_gone(tree, block.id, child, marked, gone);
        }
    }
    gone[at].inner = gone.len() - at - 1;
}

fn note_made(node: &Node, pos: usize, marked: bool, made: &mut Vec<Made>) {
    let at = made.len();
    made.push(Made {
        node: node.clone(),
        pos,
        marked,
        inner: 0,
    });
    if is_container(node) {
        let marked = marks_items(node);
        for (child, pos) in child_blocks(node, pos + 1) {
            note_made(&child, pos, marked, made);
        }
    }
    made[at].inner = made.len() - at - 1;
}
