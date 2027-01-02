//! The blocks a change puts into another container, as a line that goes into
//! a list or comes out of one: they keep their ids, and with them their views
//! (`Rv::shelf`).

use rustc_hash::FxHashMap;

use super::{
    controller::{BlockItem, Tree, child_blocks},
    render::marks_items,
};
use crate::rich_editor::{model::Node, tables::is_table};

#[cfg(test)]
thread_local! {
    /// The blocks [`match_blocks`] was given to match others with.
    pub(super) static MATCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Where a container had each of its blocks before a change
/// ([`match_blocks`]).
pub(super) enum Places {
    /// The first this many where they are now, and no other.
    Kept(usize),
    Found(Vec<Option<usize>>),
}

impl Places {
    /// Where the block now at `index` was.
    pub(super) fn get(&self, index: usize) -> Option<usize> {
        match self {
            Places::Kept(len) => (index < *len).then_some(index),
            Places::Found(places) => places.get(index).copied().flatten(),
        }
    }

    /// Every block that was there, by where it was.
    fn iter(&self) -> impl Iterator<Item = usize> {
        let (kept, found) = match self {
            Places::Kept(len) => (*len, &[][..]),
            Places::Found(places) => (0, &places[..]),
        };
        (0..kept).chain(found.iter().copied().flatten())
    }
}

/// A block left to match, by its node.
struct Left {
    node: usize,
    at: usize,
    /// On the first of a node: how many of it were looked at.
    passed: usize,
}

/// Which of `old` each of `new` is, in the same container: the same node, or
/// else the node at its index with its type. A node that is still there is not
/// taken for another one that came in its place.
///
/// Most containers a walk passes did not change, so those allocate nothing.
pub(super) fn match_blocks(old: &[BlockItem], new: &[(Node, usize)]) -> Places {
    #[cfg(test)]
    MATCHED.set(MATCHED.get() + old.len());
    let kept = old
        .iter()
        .zip(new)
        .take_while(|(b, (child, _))| b.node.ptr_eq(child))
        .count();
    if kept == old.len() || kept == new.len() {
        return Places::Kept(kept);
    }
    let mut used = vec![false; old.len()];
    used[..kept].fill(true);
    let mut places: Vec<Option<usize>> = Vec::with_capacity(new.len());
    places.extend((0..kept).map(Some));
    let mut left: Option<Vec<Left>> = None;
    for (index, (child, _)) in new.iter().enumerate().skip(kept) {
        let here = old.get(index).is_some_and(|b| b.node.ptr_eq(child)) && !used[index];
        let at = if here {
            Some(index)
        } else {
            let left = left.get_or_insert_with(|| {
                let left = old.iter().enumerate().filter(|(at, _)| !used[*at]);
                let mut left: Vec<Left> = left
                    .map(|(at, b)| Left {
                        node: b.node.as_ptr(),
                        at,
                        passed: 0,
                    })
                    .collect();
                left.sort_unstable_by_key(|l| (l.node, l.at));
                left
            });
            // The first of a node that is there twice is taken first.
            let node = child.as_ptr();
            let first = left.partition_point(|l| l.node < node);
            loop {
                let next = first + left.get(first).map_or(0, |l| l.passed);
                let Some(at) = left.get(next).filter(|l| l.node == node).map(|l| l.at) else {
                    break None;
                };
                left[first].passed += 1;
                if !used[at] {
                    break Some(at);
                }
            }
        };
        if let Some(at) = at {
            used[at] = true;
        }
        places.push(at);
    }
    for (index, (child, _)) in new.iter().enumerate().skip(kept) {
        if places[index].is_none()
            && let Some(b) = old.get(index)
            && !used[index]
            && b.node.ty() == child.ty()
        {
            used[index] = true;
            places[index] = Some(index);
        }
    }
    Places::Found(places)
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

/// The blocks of a container after a change, and which of those before each
/// is ([`match_blocks`]).
pub(super) struct Matched {
    pub(super) blocks: Vec<(Node, usize)>,
    pub(super) places: Places,
}

/// A change's blocks, matched in every container that is still there and
/// changed: what the walk over them goes by, which matches none again.
#[derive(Default)]
pub(super) struct Found {
    /// By container; the top-level blocks are the caller's.
    lists: FxHashMap<u64, Matched>,
    /// Whether any container has fewer of the blocks it had.
    gone: bool,
    /// Whether any container has others.
    made: bool,
}

impl Found {
    /// What was found of container `list`, if it was looked into.
    pub(super) fn take(&mut self, list: u64) -> Option<Matched> {
        if self.lists.is_empty() {
            return None;
        }
        self.lists.remove(&list)
    }

    /// Forgets what the last walk left.
    pub(super) fn clear(&mut self) {
        self.lists.clear();
        (self.gone, self.made) = (false, false);
    }

    /// Matches what is in the blocks that `old` and `new` both have, which
    /// `places` matched.
    pub(super) fn match_inner(
        &mut self,
        tree: &Tree,
        old: &[BlockItem],
        new: &[(Node, usize)],
        places: &Places,
    ) {
        let places = match places {
            // The same nodes, so nothing in them changed.
            Places::Kept(len) => {
                self.gone |= *len < old.len();
                self.made |= *len < new.len();
                return;
            }
            Places::Found(places) => places,
        };
        let stay = places.iter().flatten().count();
        self.gone |= stay < old.len();
        self.made |= stay < new.len();
        for ((node, pos), at) in new.iter().zip(places) {
            let Some(BlockItem { id, node: was, .. }) = at.map(|at| &old[at]) else {
                continue;
            };
            if was.ptr_eq(node) || !is_container(node) {
                continue;
            }
            // (None: a node drawn whole, whose content has no views.)
            let Some(inner) = tree.children.get(id) else {
                continue;
            };
            let blocks = child_blocks(node, pos + 1);
            let places = match_blocks(inner, &blocks);
            self.match_inner(tree, inner, &blocks, &places);
            self.lists.insert(*id, Matched { blocks, places });
        }
    }
}

/// Whether a block could be in another container after a change from `old` to
/// `new`: there is one before or after it.
pub(super) fn have_containers(old: &[BlockItem], new: &[(Node, usize)]) -> bool {
    old.iter().any(|b| is_container(&b.node)) || new.iter().any(|(node, _)| is_container(node))
}

/// A block that is in another container after a change.
pub(super) struct Moved {
    pub(super) id: u64,
    /// Where it is in the new document.
    pub(super) pos: usize,
}

struct Gone<'a> {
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

/// The blocks among `old` and in them that `new` and what is in them have
/// elsewhere: the same nodes, and the lines left when there are as many of
/// them as before, in order (the sign that made a line a list goes with the
/// change, so its node is another). `found` is what [`Found::match_inner`]
/// found with `places`.
pub(super) fn find_moved(
    tree: &Tree,
    found: &Found,
    old: &[BlockItem],
    new: &[(Node, usize)],
    places: &Places,
) -> Vec<Moved> {
    // What only came, as with Enter, or only went is no move.
    if !found.gone || !found.made || has_same_shape(tree, old, new.iter().map(|(node, _)| node)) {
        return Vec::new();
    }
    let (mut gone, mut made) = (Vec::new(), Vec::new());
    let (was, is) = ((old, false), (new, places, false));
    note_changes(tree, found, was, is, &mut gone, &mut made);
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
fn note_changes<'a>(
    tree: &'a Tree,
    found: &Found,
    (old, was_marked): (&'a [BlockItem], bool),
    (new, places, marked): (&[(Node, usize)], &Places, bool),
    gone: &mut Vec<Gone<'a>>,
    made: &mut Vec<Made>,
) {
    let mut stays = vec![false; old.len()];
    for at in places.iter() {
        stays[at] = true;
    }
    for (b, _) in old.iter().zip(&stays).filter(|(_, stays)| !**stays) {
        note_gone(tree, b, was_marked, gone);
    }
    for (index, (node, pos)) in new.iter().enumerate() {
        let Some(at) = places.get(index) else {
            note_made(node, *pos, marked, made);
            continue;
        };
        let BlockItem { id, node: was, .. } = &old[at];
        if let (Some(now), Some(inner)) = (found.lists.get(id), tree.children.get(id)) {
            let was = (&inner[..], marks_items(was));
            let is = (&now.blocks[..], &now.places, marks_items(node));
            note_changes(tree, found, was, is, gone, made);
        }
    }
}

/// Whether the blocks in it are in a list of its own. A table's cells are
/// placed in its grid.
fn is_container(node: &Node) -> bool {
    !node.is_textblock() && !node.is_leaf() && !is_table(node)
}

fn note_gone<'a>(tree: &'a Tree, block: &'a BlockItem, marked: bool, gone: &mut Vec<Gone<'a>>) {
    let at = gone.len();
    gone.push(Gone {
        block,
        marked,
        inner: 0,
    });
    if is_container(&block.node) {
        let marked = marks_items(&block.node);
        for child in tree.children.get(&block.id).into_iter().flatten() {
            note_gone(tree, child, marked, gone);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_editor::tables::test_util::{p, table, td, tr};

    /// What [`match_blocks`] gives, said plainly.
    fn plain(old: &[BlockItem], new: &[(Node, usize)]) -> Vec<Option<usize>> {
        let mut used = vec![false; old.len()];
        let mut places = Vec::new();
        for (index, (child, _)) in new.iter().enumerate() {
            let same = |at: &usize| !used[*at] && old[*at].node.ptr_eq(child);
            let here = Some(index).filter(|at| *at < old.len() && same(at));
            let at = here.or_else(|| (0..old.len()).find(same));
            if let Some(at) = at {
                used[at] = true;
            }
            places.push(at);
        }
        for (index, (child, _)) in new.iter().enumerate() {
            if places[index].is_none()
                && index < old.len()
                && !used[index]
                && old[index].node.ty() == child.ty()
            {
                used[index] = true;
                places[index] = Some(index);
            }
        }
        places
    }

    #[test]
    fn blocks_are_matched_by_node_then_by_place_and_type() {
        // Nodes of two types, some of them in a container more than once.
        let mut pool: Vec<Node> = ["a", "b", "c", "d", "e"].map(p).into();
        pool.extend(["f", "g"].map(|text| table(vec![tr(vec![td(text)])])));
        let mut seed = 1u64;
        let mut next = move |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        for _ in 0..5_000 {
            let mut old: Vec<Node> = Vec::new();
            for _ in 0..next(7) {
                old.push(pool[next(pool.len())].clone());
            }
            let mut new = old.clone();
            for _ in 0..next(4) {
                let at = next(new.len() + 1);
                match next(4) {
                    0 => new.insert(at, pool[next(pool.len())].clone()),
                    1 => new.insert(at, p("new")),
                    2 if at < new.len() => drop(new.remove(at)),
                    _ if at < new.len() => new[at] = p("changed"),
                    _ => {}
                }
            }
            let old: Vec<BlockItem> = (old.into_iter().zip(1..))
                .map(|(node, id)| BlockItem {
                    id,
                    node,
                    parent: 0,
                })
                .collect();
            let new: Vec<(Node, usize)> = new.into_iter().map(|node| (node, 0)).collect();
            let places = match_blocks(&old, &new);
            let found: Vec<_> = (0..new.len()).map(|index| places.get(index)).collect();
            assert_eq!(found, plain(&old, &new), "{old:?} {new:?}");
            let mut stay: Vec<usize> = places.iter().collect();
            stay.sort_unstable();
            let mut all: Vec<usize> = found.into_iter().flatten().collect();
            all.sort_unstable();
            assert_eq!(stay, all);
        }
    }
}
