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

    /// Every text of selectable view `area` when its platform lacks some of
    /// those a selection of `reach` takes: texts far from the viewport have
    /// no native view (`cull.rs`), and a copy made of the mounted ones would
    /// leave them out. `None` when it has them all, or a
    /// [document](crate::selection::SelectionDocument) has the area's
    /// lines. The rows of a virtual list that are not rendered are no texts
    /// yet, and are left out.
    #[doc(hidden)]
    pub fn area_texts(&self, area: NodeId, reach: Reach) -> Option<AreaTexts> {
        if !self.culls_now() {
            return None;
        }
        let key = self.key(area).ok()?;
        let props = self.nodes[key as usize].props.as_ref();
        if props.is_some_and(|p| p.selection_document.is_some()) {
            return None;
        }
        let mut lacks = false;
        self.walk_reach(key, reach, &mut |key| {
            let node = &self.nodes[key as usize];
            lacks = node.kind == Kind::Text && !node.created;
            lacks
        });
        lacks.then(|| self.texts_in(list_texts(&Nodes(self), &key)))
    }

    /// Hands `visit` the shown nodes of `area` a selection of `reach` takes,
    /// and rows still waiting as placeholders, until it returns true. Of a
    /// range only what lies between its ends is looked at, not the page
    /// around it; nothing when an end is not in the area.
    fn walk_reach(&self, area: Key, reach: Reach, visit: &mut impl FnMut(Key) -> bool) {
        let Reach::Between(ends) = reach else {
            self.walk_shown(area, visit);
            return;
        };
        let [Some(anchor), Some(focus)] = ends.map(|end| self.path_in(area, end)) else {
            return;
        };
        let shared = anchor.iter().zip(&focus).take_while(|(a, b)| a == b);
        let shared = shared.count();
        let around = anchor[shared - 1];
        let (Some(&a), Some(&f)) = (anchor.get(shared), focus.get(shared)) else {
            // One text, or one inside the other (an attachment's).
            self.walk_shown(around, visit);
            return;
        };
        let children = &self.nodes[around as usize].children;
        let place = |key| children.iter().position(|&c| c == key);
        let (Some(at_a), Some(at_f)) = (place(a), place(f)) else {
            return;
        };
        let (low, high) = (at_a.min(at_f), at_a.max(at_f));
        let order = self.child_order(around);
        let between = match order {
            ChildOrder::Unknown => &children[..],
            _ => &children[low + 1..high],
        };
        for &child in between {
            if child != a && child != f && self.walk_shown(child, visit) {
                return;
            }
        }
        // Beside each end, what comes after the first and before the last.
        let anchor_first = (at_a < at_f) != (order == ChildOrder::Reversed);
        for (path, after) in [(&anchor, anchor_first), (&focus, !anchor_first)] {
            for level in shared..path.len() {
                let Some(&inner) = path.get(level + 1) else {
                    if self.walk_shown(path[level], visit) {
                        return;
                    }
                    break;
                };
                let node = &self.nodes[path[level] as usize];
                let Some(at) = node.children.iter().position(|&c| c == inner) else {
                    return;
                };
                let inside = match order {
                    ChildOrder::Unknown => ChildOrder::Unknown,
                    _ => self.child_order(path[level]),
                };
                let beside = match inside {
                    ChildOrder::Unknown => &node.children[..],
                    _ if after != (inside == ChildOrder::Reversed) => &node.children[at + 1..],
                    _ => &node.children[..at],
                };
                for &child in beside {
                    if child != inner && self.walk_shown(child, visit) {
                        return;
                    }
                }
            }
        }
    }

    /// Hands `visit` `root` and what it shows ([`Nodes`]) until it returns
    /// true; whether it did.
    fn walk_shown(&self, root: Key, visit: &mut impl FnMut(Key) -> bool) -> bool {
        let tree = Nodes(self);
        let mut stack = vec![root];
        while let Some(key) = stack.pop() {
            let node = &self.nodes[key as usize];
            if !node.placeholder && tree.hidden(&key) {
                continue;
            }
            if visit(key) {
                return true;
            }
            stack.extend(node.children.iter().rev().filter(|&&child| {
                let child = &self.nodes[child as usize];
                !child.is_overlay() && !child.kind.is_root()
            }));
        }
        false
    }

    /// The nodes from `area` down to text `end`; `None` when it is not in it.
    fn path_in(&self, area: Key, end: u64) -> Option<Vec<Key>> {
        let mut key = self.key(end.try_into().ok()?).ok()?;
        let mut path = vec![key];
        while key != area {
            key = self.nodes[key as usize].parent;
            if key == NO_KEY {
                return None;
            }
            path.push(key);
        }
        path.reverse();
        Some(path)
    }

    /// How the texts in the children of `key` are listed
    /// ([`crate::selection::reading_order`]), as far as their frames tell
    /// without looking for the texts in them.
    fn child_order(&self, key: Key) -> ChildOrder {
        let node = &self.nodes[key as usize];
        // Cells are among a list's children in no order.
        if node.list.is_some() {
            return ChildOrder::Unknown;
        }
        // A long column culling looked at.
        if let Some(super::cull::Column::Stacked {
            horizontal: false, ..
        }) = self.columns.get(&key)
        {
            return ChildOrder::Mount;
        }
        let tree = Nodes(self);
        let shown = node.children.iter().filter(|&&key| {
            let child = &self.nodes[key as usize];
            // What is placed behind the others (a background) says nothing
            // unless it has a text.
            let placed = |layout| self.layout.style(layout).position == taffy::Position::Absolute;
            !child.is_overlay()
                && !child.kind.is_root()
                && !tree.hidden(&key)
                && (!child.layout.is_some_and(placed)
                    || self.walk_shown(key, &mut |key| {
                        let node = &self.nodes[key as usize];
                        node.kind == Kind::Text || node.placeholder
                    }))
        });
        let mut previous: Option<(Points, Points)> = None;
        let (mut down, mut up) = (true, true);
        // What all of them share of a row.
        let (mut top, mut bottom) = (f32::NEG_INFINITY, f32::INFINITY);
        for &child in shown {
            let frame = self.nodes[child as usize].frame;
            let at = (frame.top(), frame.bottom());
            if let Some(previous) = previous {
                // Two that overlap are listed as mounted, and so are two
                // with the same top.
                down &= previous.0 <= at.0 && previous.1 <= at.1;
                up &= at.1 <= previous.0 && at.0 < previous.0;
            }
            (top, bottom) = (top.max(at.0.0), bottom.min(at.1.0));
            previous = Some(at);
        }
        if down || top < bottom {
            ChildOrder::Mount
        } else if up {
            ChildOrder::Reversed
        } else {
            ChildOrder::Unknown
        }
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
        self.walk_reach(area, reach, &mut |key| {
            if self.nodes[key as usize].placeholder {
                rows.push(key);
            }
            false
        });
        for &row in &rows {
            self.ask_row(row);
        }
        !rows.is_empty()
    }

    /// Completes the `text` and `start` of selectable view `area`'s
    /// `onSelectionChange`, which its platform made of the mounted texts,
    /// when others are selected too ([`Core::area_texts`]). The engine calls
    /// it before [`Core::name_selection_ends`].
    #[doc(hidden)]
    pub fn complete_selection(&mut self, area: NodeId, payload: &mut EventPayload) {
        let whole = self.whole_selection.take().filter(|w| w.area == area);
        let EventPayload::Map(fields) = payload else {
            return;
        };
        let [Some((anchor, from)), Some((focus, to))] = end_nodes(fields) else {
            return;
        };
        let mut model = SelectionModel::new();
        let (text, start) = if to == ALL {
            let Some(whole) = self.whole_selection(area, whole) else {
                return;
            };
            // The ends are the page's, not those of what is mounted.
            for (key, value) in &mut *fields {
                let end = END_FIELDS.iter().position(|(node, _)| node == key);
                if let Some(id) = end.and_then(|end| whole.ends.get(end)) {
                    *value = PayloadValue::Number(f64::from(*id));
                }
            }
            let text = whole.text.clone();
            self.whole_selection = Some(whole);
            (text, 0)
        } else {
            let reach = Reach::Between([u64::from(anchor), u64::from(focus)]);
            let Some(texts) = self.area_texts(area, reach) else {
                return;
            };
            let at = |node| texts.listed.iter().position(|t| t.view == node);
            let (Some(anchor), Some(focus)) = (at(anchor), at(focus)) else {
                return;
            };
            model.select_range(
                &texts,
                TextPosition::new(anchor, from),
                TextPosition::new(focus, to),
            );
            (model.text(&texts), model.start_offset(&texts))
        };
        let mut text = Some(text);
        for (key, value) in fields {
            match *key {
                "text" => *value = PayloadValue::Str(text.take().unwrap_or_default()),
                "start" => *value = PayloadValue::Number(f64::from(start)),
                _ => {}
            }
        }
    }

    /// All of `area`'s texts, everything being selected, when its platform
    /// lacks some: `before`, what was made for the last report, while none
    /// changed ([`Core::selected_texts_changed`]). Each scroll step reports,
    /// for the views it makes, and changes no text.
    fn whole_selection(
        &self,
        area: NodeId,
        before: Option<WholeSelection>,
    ) -> Option<WholeSelection> {
        if let Some(whole) = before.as_ref().filter(|w| !w.stale) {
            debug_assert_eq!(whole.area, area);
            return before;
        }
        let texts = self.area_texts(area, Reach::All)?;
        let mut model = SelectionModel::new();
        model.select_all(&texts);
        let text = model.text(&texts);
        Some(WholeSelection {
            area,
            stale: false,
            ends: [texts.listed.first()?.view, texts.listed.last()?.view],
            told: before.filter(|w| w.text == text).and_then(|w| w.told),
            text,
        })
    }

    /// The listener of `area` comes or goes: one that comes later heard
    /// nothing.
    pub(super) fn forget_whole_selection(&mut self, area: NodeId) {
        self.whole_selection.take_if(|w| w.area == area);
    }

    /// Something of `key` or in it changed that a copy of it may show: its
    /// characters, whether it shows, its children, or how high it is.
    #[inline]
    pub(super) fn selected_texts_changed(&mut self, key: Key) {
        if let Some(whole) = self.whole_selection.as_ref().filter(|w| !w.stale)
            && self
                .key(whole.area)
                .is_ok_and(|area| self.is_within(key, area) || self.is_within(area, key))
            && let Some(whole) = &mut self.whole_selection
        {
            whole.stale = true;
        }
    }

    /// Whether `area`'s listener heard `payload`, completed and named, as it
    /// is: everything stays selected, and only the views that show it came
    /// and went.
    #[doc(hidden)]
    pub fn told_selection(&mut self, area: NodeId, payload: &EventPayload) -> bool {
        let Some(whole) = self.whole_selection.as_mut().filter(|w| w.area == area) else {
            return false;
        };
        let EventPayload::Map(fields) = payload else {
            return false;
        };
        let rest = fields.iter().filter(|(key, _)| *key != "text");
        if whole
            .told
            .as_ref()
            .is_some_and(|t| t.iter().eq(rest.clone()))
        {
            return true;
        }
        whole.told = Some(rest.cloned().collect());
        false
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

/// The order a view's children are listed in ([`Core::child_order`]).
#[derive(Clone, Copy, PartialEq)]
enum ChildOrder {
    /// As they are mounted.
    Mount,
    /// The last first (`flex-direction: column-reverse`).
    Reversed,
    /// Any, as with children placed absolutely or in lines that wrap.
    Unknown,
}

/// What a view whose texts are all selected last reported, some of them
/// with no native view ([`Core::complete_selection`]).
#[derive(Debug)]
pub(super) struct WholeSelection {
    area: NodeId,
    /// A text of it may have changed since.
    stale: bool,
    /// The copy of them.
    text: String,
    /// The first and the last of them.
    ends: [NodeId; 2],
    /// The other fields its listener heard.
    told: Option<Vec<(&'static str, PayloadValue)>>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        EventKind, StyleValue, TextLayout,
        geometry::{Size, px},
        ops::{Op, Tag},
        selection::end_fields,
        style::{Style, StylePatch},
    };

    const ROOT: NodeId = 1;
    const HEADER: NodeId = 2;
    const SCROLL: NodeId = 3;
    const SECTIONS: u32 = 60;
    const NONE: &[(&str, StyleValue<'_>)] = &[("display", StyleValue::Str("none"))];

    struct Fixed;

    impl TextEngine for Fixed {
        type Prepared = ();

        fn prepare(&self, _: &AttributedText) {}

        fn measure(&self, _: &(), _: Option<Points>) -> Size<Points> {
            Size::new(px(48.0), px(16.0))
        }

        fn layout(&self, _: &(), _: Size<Points>) -> TextLayout {
            TextLayout(Arc::new(()))
        }
    }

    /// The `n`th text of section `section`, and of the page in its order.
    fn text_id(section: u32, n: u32) -> NodeId {
        1000 + section * 10 + n
    }

    fn create(c: &mut Core<Fixed>, parent: NodeId, id: NodeId, style: &[(&str, StyleValue<'_>)]) {
        let tag = match id {
            SCROLL => Tag::Scroll,
            900.. => Tag::Text,
            _ => Tag::View,
        };
        c.apply(Op::Create { id, tag }).unwrap();
        let mut own = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for &(k, v) in style {
            patch.set(&mut own, k, v).unwrap();
        }
        let style = own;
        c.apply(Op::SetStyle { id, style, patch }).unwrap();
        insert(c, parent, id);
    }

    fn insert(c: &mut Core<Fixed>, parent: NodeId, child: NodeId) {
        let before = None;
        c.apply(Op::Insert {
            parent,
            child,
            before,
        })
        .unwrap();
    }

    /// The characters of text `id`.
    fn characters(id: NodeId) -> NodeId {
        10_000 + id
    }

    fn create_text(c: &mut Core<Fixed>, parent: NodeId, id: NodeId) {
        create(c, parent, id, &[]);
        let text = format!("text {id}").into();
        let own = characters(id);
        c.apply(Op::CreateText { id: own, text }).unwrap();
        insert(c, id, own);
    }

    /// A header, and a scroll view of sections of three texts each, stacked
    /// down, up or in a row, among children that are hidden. With `mixed`,
    /// some sections wrap up or have a child with no height, and the last
    /// child shows above all others.
    fn page(direction: &str, mixed: bool) -> Core<Fixed> {
        let mut c = Core::new(Fixed, Size::new(px(400.0), px(300.0)));
        create(&mut c, ROOT, HEADER, &[]);
        create_text(&mut c, HEADER, 900);
        create(
            &mut c,
            ROOT,
            SCROLL,
            &[("height", StyleValue::Number(200.0))],
        );
        create(
            &mut c,
            SCROLL,
            4,
            &[
                ("flexDirection", StyleValue::Str(direction)),
                ("paddingTop", StyleValue::Number(16.0)),
            ],
        );
        for section in 0..SECTIONS {
            let direction = ["column", "column-reverse", "row"][section as usize % 3];
            let wrap = ["nowrap", "wrap-reverse"][section as usize / 3 % 2 * usize::from(mixed)];
            create(
                &mut c,
                4,
                100 + section,
                &[
                    ("flexDirection", StyleValue::Str(direction)),
                    ("flexWrap", StyleValue::Str(wrap)),
                    ("width", StyleValue::Number(100.0)),
                    ("paddingTop", StyleValue::Number(8.0)),
                ],
            );
            let extra = 300 + section * 2;
            if section % 4 == 1 {
                create(&mut c, 100 + section, extra, NONE);
            }
            for n in 0..3 {
                create_text(&mut c, 100 + section, text_id(section, n));
                // A line with no height that has a label.
                if mixed && n == 1 && section % 4 == 3 {
                    let line = [("height", StyleValue::Number(0.0))];
                    create(&mut c, 100 + section, extra, &line);
                    create_text(&mut c, extra, text_id(section, 3));
                }
            }
            if section % 4 == 2 {
                create(&mut c, 100 + section, extra + 1, NONE);
            }
        }
        // Mounted last, a header above everything, and a view that is hidden.
        if mixed {
            let top = [
                ("position", StyleValue::Str("absolute")),
                ("top", StyleValue::Number(0.0)),
            ];
            create(&mut c, 4, 200, &top);
            create_text(&mut c, 200, text_id(SECTIONS, 0));
        }
        create(&mut c, 4, 201, NONE);
        let _ = c.commit();
        c
    }

    fn scroll_to(c: &mut Core<Fixed>, y: f32) {
        c.set_scroll_offset(SCROLL, point(px(0.0), px(y)), 0);
        let _ = c.commit();
    }

    /// A range lacks texts exactly when one listed between its ends has no
    /// view, whatever way the page stacks; and only what is there is looked
    /// at.
    #[test]
    fn a_selection_lacks_only_texts_between_its_ends() {
        for (direction, mixed) in [
            ("column", false),
            ("column", true),
            ("column-reverse", false),
            ("column-reverse", true),
        ] {
            let mut c = page(direction, mixed);
            for y in [0.0, 700.0, 1500.0] {
                scroll_to(&mut c, y);
                let area = c.key(SCROLL).unwrap();
                let listed = list_texts(&Nodes(&c), &area);
                let more = usize::from(mixed) * (1 + SECTIONS as usize / 4);
                assert_eq!(listed.len(), 3 * SECTIONS as usize + more);
                let made = |i: usize| c.nodes[listed[i].view as usize].created;
                assert!((0..listed.len()).any(made));
                assert!(!(0..listed.len()).all(made));
                for i in (0..listed.len()).step_by(11) {
                    for j in (i..listed.len()).step_by(4) {
                        let [first, last] =
                            [i, j].map(|i| u64::from(c.nodes[listed[i].view as usize].id));
                        let mut looked = Vec::new();
                        for ends in [[first, last], [last, first]] {
                            looked.clear();
                            c.walk_reach(area, Reach::Between(ends), &mut |key| {
                                looked.extend(listed.iter().position(|t| t.view == key));
                                false
                            });
                            // More only where the frames of children do
                            // not tell their order.
                            looked.sort_unstable();
                            assert!(
                                if mixed {
                                    (i..=j).all(|i| looked.contains(&i))
                                } else {
                                    looked.iter().copied().eq(i..=j)
                                },
                                "{i}..={j}: {looked:?}"
                            );
                            let lacks = c.area_texts(SCROLL, Reach::Between(ends)).is_some();
                            assert_eq!(lacks, !looked.iter().copied().all(made));
                        }
                    }
                }
                assert!(c.area_texts(SCROLL, Reach::All).is_some());
                // An end in no text of the area.
                let out = Reach::Between([900, u64::from(text_id(0, 0))]);
                assert!(c.area_texts(SCROLL, out).is_none());
            }
        }
    }

    /// What a platform reports with everything selected: the ends of what is
    /// mounted now.
    fn report(c: &mut Core<Fixed>, ends: [NodeId; 2]) -> (EventPayload, bool) {
        let mut fields = vec![
            ("text", PayloadValue::Str("mounted".into())),
            ("start", PayloadValue::Number(7.0)),
        ];
        fields.extend(end_fields([(ends[0].into(), 0), (ends[1].into(), ALL)]));
        let mut payload = EventPayload::Map(fields);
        c.complete_selection(SCROLL, &mut payload);
        c.name_selection_ends(&mut payload, |_, _| ListItemKey::NotMine);
        let told = c.told_selection(SCROLL, &payload);
        (payload, told)
    }

    fn listen(enabled: bool) -> Op {
        Op::Listen {
            id: SCROLL,
            event: EventKind::SelectionChange,
            enabled,
        }
    }

    fn text(payload: &EventPayload) -> String {
        match payload {
            EventPayload::Map(fields) => match &fields[0].1 {
                PayloadValue::Str(text) => text.clone(),
                _ => panic!("no text"),
            },
            _ => panic!("no fields"),
        }
    }

    /// The text a scroll view's listener is told is the page's as it is laid
    /// out: texts far from the viewport are estimated (`cull.rs`), and wrap
    /// anew once measured.
    #[test]
    fn a_scroll_that_lays_texts_out_anew_tells_the_new_text() {
        let mut c = page("column", true);
        c.apply(listen(true)).unwrap();
        let _ = c.commit();
        let ends = [text_id(0, 0), text_id(4, 0)];
        let mut before = String::new();
        let mut changes = 0;
        for step in 0..12 {
            scroll_to(&mut c, step as f32 * 100.0);
            let (payload, told) = report(&mut c, ends);
            let mut model = SelectionModel::new();
            let texts = c.area_texts(SCROLL, Reach::All).unwrap();
            model.select_all(&texts);
            assert_eq!(text(&payload), model.text(&texts), "step {step}");
            assert_eq!(told, text(&payload) == before, "step {step}");
            changes += usize::from(!told);
            before = text(&payload);
        }
        assert!(changes > 1, "some step measured a text");
    }

    /// Everything selected, a scroll step reports other mounted ends: its
    /// listener heard that text already, which is not made again. A text
    /// that changes, comes or goes is told.
    #[test]
    fn scrolling_does_not_make_the_whole_text_again() {
        let mut c = page("column", false);
        c.apply(listen(true)).unwrap();
        let _ = c.commit();
        let (payload, told) = report(&mut c, [text_id(0, 0), text_id(4, 0)]);
        assert!(!told);
        let whole = text(&payload);
        assert_eq!(whole.matches("text").count(), 3 * SECTIONS as usize);
        let made = |c: &Core<Fixed>| {
            let whole = c.whole_selection.as_ref().unwrap();
            (whole.stale, whole.text.as_ptr())
        };
        let before = made(&c);
        for step in 1..8 {
            scroll_to(&mut c, step as f32 * 100.0);
            let (payload, told) = report(&mut c, [text_id(step, 0), text_id(step + 4, 0)]);
            assert_eq!(text(&payload), whole);
            assert_eq!(made(&c), before, "it is the text made first");
            assert!(told, "step {step}: {payload:?}");
        }
        // Another view's text.
        c.apply(Op::SetText {
            id: characters(900),
            text: "header".into(),
        })
        .unwrap();
        let _ = c.commit();
        let (_, told) = report(&mut c, [text_id(2, 0), text_id(4, 0)]);
        assert!(told);
        assert_eq!(made(&c), before);
        // One far from the viewport.
        c.apply(Op::SetText {
            id: characters(text_id(50, 1)),
            text: "changed".into(),
        })
        .unwrap();
        let _ = c.commit();
        let (payload, told) = report(&mut c, [text_id(2, 0), text_id(4, 0)]);
        assert!(!told);
        assert!(text(&payload).contains("changed"));
        c.apply(Op::Remove {
            parent: 4,
            child: 100 + SECTIONS - 1,
        })
        .unwrap();
        let _ = c.commit();
        let (payload, told) = report(&mut c, [text_id(2, 0), text_id(4, 0)]);
        assert!(!told);
        assert!(!text(&payload).contains(&text_id(SECTIONS - 1, 0).to_string()));
        // A listener that comes later heard nothing.
        let ends = [text_id(2, 0), text_id(4, 0)];
        assert!(report(&mut c, ends).1);
        c.apply(listen(false)).unwrap();
        let _ = c.commit();
        c.apply(listen(true)).unwrap();
        let _ = c.commit();
        assert!(!report(&mut c, ends).1);
        // A range ends it.
        let mut range = EventPayload::Map(end_fields([(1000, 0), (1000, 2)]).to_vec());
        c.complete_selection(SCROLL, &mut range);
        assert!(c.whole_selection.is_none());
    }
}
