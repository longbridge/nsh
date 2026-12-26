//! Which list item a selectable view's selection starts and ends in
//! (`onSelectionChange`'s `anchor` and `focus`).
//!
//! A platform reports each end as the view node of its text and the UTF-16
//! offset in it ([`crate::selection::SelectionModel::ends`]). The core knows
//! the tree: the list cells around that text, innermost first, and the row
//! each shows. The runtime names rows of its own lists
//! ([`ListItemKey`]): the end goes by the innermost list the runtime names
//! a row of, and where it is in the copy of that row's item, which the core
//! gets by listing the cell's texts as the platforms list an area's
//! ([`list_texts`]). Rows of lists the runtime does not hold (a Rust
//! component's) go by their index.
//!
//! It also has every text of the view, which the platform does not while
//! scroll views cull their content: a copy and the reported text take the
//! rest from here ([`Core::area_texts`]).

use std::sync::Arc;

use super::{Core, Key, Kind, LeafContext, NO_KEY};
use crate::{
    AttributedText, CellSlot, EventPayload, PayloadValue,
    geometry::{Bounds, Point, Points, point},
    ops::NodeId,
    selection::{
        ALL, AreaTexts, END_FIELDS, ITEM_FIELDS, ListItemKey, ListedText, Reach, SelectionModel,
        SelectionTexts, TextPosition, TextTree, copy_offset, list_texts,
    },
    text::TextEngine,
};

/// The core's nodes as the views a backend lists texts from: what the
/// platforms hide, or show elsewhere than in their parent (an overlay, a
/// fixed view), is not among them.
struct Nodes<'a, M: TextEngine>(&'a Core<M>);

impl<M: TextEngine> TextTree for Nodes<'_, M> {
    type View = Key;

    fn hidden(&self, &key: &Key) -> bool {
        let node = &self.0.nodes[key as usize];
        node.layout
            .is_none_or(|layout| self.0.layout.displays_none(layout))
            || node.view_style.hidden
            || node.spare
            || node.hidden_in_text
            || !super::measure::valid(&node.frame)
    }

    fn text(&self, &key: &Key) -> Option<(Arc<AttributedText>, Bounds<Points>)> {
        let node = &self.0.nodes[key as usize];
        if node.kind != Kind::Text {
            return None;
        }
        let Some(LeafContext::Text(cx)) = self.0.layout.get_node_context(node.layout?) else {
            return None;
        };
        Some(match &cx.laid_out {
            Some(laid) => (Arc::clone(&laid.text), laid.content),
            None => (
                Arc::clone(&cx.text),
                Bounds::new(Point::default(), node.frame.size),
            ),
        })
    }

    fn children(&self, &key: &Key, out: &mut Vec<(Key, Bounds<Points>)>) {
        out.extend(
            self.0.nodes[key as usize]
                .children
                .iter()
                .filter(|&&child| {
                    let child = &self.0.nodes[child as usize];
                    !child.is_overlay() && !child.kind.is_root()
                })
                .map(|&child| (child, self.0.nodes[child as usize].frame)),
        );
    }

    fn content_offset(&self, &key: &Key) -> (Point<Points>, f32) {
        // The core's offset is in the zoomed content's points.
        let node = &self.0.nodes[key as usize];
        node.scroll.as_deref().map_or((Point::default(), 1.0), |s| {
            let zoom = if s.zoom > 0.0 { s.zoom } else { 1.0 };
            let (x, y) = self.0.content_offset(node, s);
            (point(Points(x / zoom), Points(y / zoom)), zoom)
        })
    }
}

impl<M: TextEngine> Core<M> {
    /// Names the ends of a selectable view's `onSelectionChange` payload:
    /// each end a platform reported as a text node and an offset in it
    /// ([`END_FIELDS`]) becomes the key of the list item it is in and the
    /// offset in the copy of that item ([`ITEM_FIELDS`]), or is left out.
    /// `key_of` is what the runtime calls row `index` of list `list`. The
    /// engine calls it for each `onSelectionChange`.
    #[doc(hidden)]
    pub fn name_selection_ends(
        &self,
        payload: &mut EventPayload,
        mut key_of: impl FnMut(NodeId, u32) -> ListItemKey,
    ) {
        let EventPayload::Map(fields) = payload else {
            return;
        };
        let ends = end_nodes(fields);
        fields.retain(|(k, _)| {
            !END_FIELDS
                .iter()
                .any(|(node, offset)| k == node || k == offset)
        });
        for (end, (key, offset)) in ends.into_iter().zip(ITEM_FIELDS) {
            let Some((name, item_offset)) =
                end.and_then(|(node, at)| self.selection_end_item(node, at, &mut key_of))
            else {
                continue;
            };
            fields.push((key, PayloadValue::Str(name)));
            fields.push((offset, PayloadValue::Number(f64::from(item_offset))));
        }
    }

    /// Texts `listed` under a view, as a selection reads them.
    fn texts_in(&self, listed: Vec<ListedText<Key>>) -> AreaTexts {
        let continues = listed
            .iter()
            .map(|t| {
                self.nodes[t.view as usize]
                    .props
                    .as_ref()
                    .is_some_and(|p| p.continues_text)
            })
            .collect();
        let listed = listed
            .into_iter()
            .map(|t| ListedText {
                view: self.nodes[t.view as usize].id,
                text: t.text,
                origin: t.origin,
                zoom: t.zoom,
                frame: t.frame,
                hit_frame: t.hit_frame,
                marker: t.marker,
            })
            .collect();
        AreaTexts { listed, continues }
    }

    /// Every text of selectable view `area` when its platform lacks some:
    /// texts far from the viewport have no native view (`cull.rs`), and a
    /// copy made of the mounted ones would leave them out. `None` when all
    /// are mounted, or a [document](crate::selection::SelectionDocument)
    /// has the area's lines. The rows of a virtual list that are not
    /// rendered are no texts yet, and are left out.
    #[doc(hidden)]
    pub fn area_texts(&self, area: NodeId) -> Option<AreaTexts> {
        let key = self.key(area).ok()?;
        let props = self.nodes[key as usize].props.as_ref();
        if props.is_some_and(|p| p.selection_document.is_some()) {
            return None;
        }
        let listed = list_texts(&Nodes(self), &key);
        listed
            .iter()
            .any(|t| !self.nodes[t.view as usize].created)
            .then(|| self.texts_in(listed))
    }

    /// Whether some content may have no native view for being far from its
    /// scroll view's viewport: only then may [`Core::area_texts`] know more
    /// than the platform.
    #[doc(hidden)]
    pub fn culls_now(&self) -> bool {
        !self.culling.is_empty()
    }

    /// Asks for the rows of the `<Each>`s in `area` that wait as
    /// placeholders ([`Core::ask_row`]) where a selection of `reach` takes
    /// them, their views staying culled: they have no text until they are
    /// rendered. Whether any still waits.
    #[doc(hidden)]
    pub fn ask_area_rows(&mut self, area: NodeId, reach: Reach) -> bool {
        if self.placeholders.is_empty() {
            return false;
        }
        let Ok(area) = self.key(area) else {
            return false;
        };
        let mut rows = Vec::new();
        // How many of the two ends the walk, in document order, passed.
        let mut passed = 0;
        let mut stack = vec![area];
        while let Some(key) = stack.pop() {
            let node = &self.nodes[key as usize];
            if let Reach::Between(ends) = reach {
                passed += ends.iter().filter(|&&e| e == u64::from(node.id)).count();
                if passed == ends.len() {
                    break;
                }
            }
            if !node.placeholder {
                stack.extend(node.children.iter().rev());
            } else if reach == Reach::All || passed > 0 {
                rows.push(key);
            }
        }
        if matches!(reach, Reach::Between(ends) if passed < ends.len()) {
            return false;
        }
        for &row in &rows {
            self.ask_row(row);
        }
        !rows.is_empty()
    }

    /// Completes the `text` and `start` of selectable view `area`'s
    /// `onSelectionChange`, which its platform made of the mounted texts,
    /// when others of the area are selected too ([`Core::area_texts`]).
    /// The engine calls it before [`Core::name_selection_ends`].
    #[doc(hidden)]
    pub fn complete_selection(&self, area: NodeId, payload: &mut EventPayload) {
        let EventPayload::Map(fields) = payload else {
            return;
        };
        let [Some((anchor, from)), Some((focus, to))] = end_nodes(fields) else {
            return;
        };
        let Some(texts) = self.area_texts(area) else {
            return;
        };
        let mut model = SelectionModel::new();
        if to == ALL {
            model.select_all(&texts);
        } else {
            let at = |node| texts.listed.iter().position(|t| t.view == node);
            let (Some(anchor), Some(focus)) = (at(anchor), at(focus)) else {
                return;
            };
            model.select_range(
                &texts,
                TextPosition::new(anchor, from),
                TextPosition::new(focus, to),
            );
        }
        for (key, value) in fields {
            match *key {
                "text" => *value = PayloadValue::Str(model.text(&texts)),
                "start" => {
                    *value = PayloadValue::Number(f64::from(model.start_offset(&texts)));
                }
                _ => {}
            }
        }
    }

    /// The list item around text node `text` that names a selection's end
    /// at its UTF-16 offset `offset`, and where that is in the copy of the
    /// item. From the innermost list cell out, the first row `key_of` names
    /// (a list the runtime holds) gives the key; one it fails to name
    /// leaves the end out; when no list around is the runtime's, the
    /// innermost row goes by its index. `None` outside a list item, or in a
    /// cell that shows no row.
    fn selection_end_item(
        &self,
        text: NodeId,
        offset: u32,
        key_of: &mut impl FnMut(NodeId, u32) -> ListItemKey,
    ) -> Option<(String, u32)> {
        let mut cell = self.key(text).ok()?;
        let mut innermost = None;
        while cell != NO_KEY {
            let node = &self.nodes[cell as usize];
            let parent = node.parent;
            if let Some(CellSlot::Item(slot)) = node.slot
                && parent != NO_KEY
                && let Some(list) = self.nodes[parent as usize].list.as_deref()
            {
                let row = list.slots.get(slot as usize)?.rendered?;
                match key_of(self.nodes[parent as usize].id, row) {
                    ListItemKey::Named(key) => {
                        return Some((key, self.offset_in_item(cell, text, offset)?));
                    }
                    ListItemKey::Failed => return None,
                    ListItemKey::NotMine => {
                        innermost.get_or_insert((cell, row));
                    }
                }
            }
            cell = parent;
        }
        let (cell, row) = innermost?;
        Some((row.to_string(), self.offset_in_item(cell, text, offset)?))
    }

    /// Where UTF-16 offset `offset` of text node `text` is in the copy of
    /// the list item cell `cell` shows: its texts listed as a selectable
    /// view's backend lists them.
    fn offset_in_item(&self, cell: Key, text: NodeId, offset: u32) -> Option<u32> {
        let texts = self.texts_in(list_texts(&Nodes(self), &cell));
        let at = texts.listed.iter().position(|t| t.view == text)?;
        let len = utf16_len(texts.content(at));
        Some(copy_offset(&texts, TextPosition::new(at, offset.min(len))))
    }
}

/// The text node and the offset of each end a platform reported
/// ([`END_FIELDS`]).
fn end_nodes(fields: &[(&'static str, PayloadValue)]) -> [Option<(NodeId, u32)>; 2] {
    let number = |key: &str| {
        fields.iter().find_map(|(k, v)| match v {
            PayloadValue::Number(n) if *k == key && *n >= 0.0 => Some(*n),
            _ => None,
        })
    };
    END_FIELDS.map(|(node, offset)| Some((number(node)? as NodeId, number(offset)? as u32)))
}

fn utf16_len(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}
