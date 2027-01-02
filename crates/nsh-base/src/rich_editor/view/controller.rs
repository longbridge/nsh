//! The view's controller: the session it shows, the tree of rendered
//! blocks and their ids, the geometry, the revisions bindings subscribe to,
//! and what typing, keys, presses, drags, the clipboard and input methods
//! do: each becomes a transaction on the session, after the plugins' hooks
//! had their turn.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ops::Range,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use nsh_core::{
    EventPayload, PayloadValue,
    element::KeyBindingHandle,
    keymap::{Modifiers, When},
    platform::Os,
    prelude::*,
    time::Instant,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

use super::{
    RichEditorChange, RichEditorEvent, RichEditorFile, RichEditorPastedFiles, RichEditorProps,
    RichEditorScrollOptions, RichEditorSelection, RichEditorUnreadFile,
    geometry::{
        ComposedAt, ComposedOver, DOC, Geometry, Hit, SelectionKey, Shifts, VisualStart,
        VisualStep, slot_id,
    },
    geometry_handle::{LocalGeometry, attach_geometry},
    keys::{self, Move, Unit},
    node_view::{NodeView, NodeViewEvent},
    render::{
        WINDOWED_BLOCKS, block_index, estimate_block_rect, render_kind, unmounted_block_index,
    },
    session::{
        ComposedEdit, EditorSession, NodeViews, Replaced, SubscriptionId, ViewRequest, parse_paste,
        paste_transaction,
    },
    table::{TableGesture, TableMemo, TablePreview},
};
use crate::{
    autoscroll::{self, AutoScroll},
    rich_editor::{
        commands::base_keymap,
        extensions::{
            HistoryOptions, Keymap, KeymapOptions, clear_document::replace_document, history, link,
            starter, suggestion::SuggestionState,
        },
        formats::{DomSerializer, slice_to_text},
        js::{RichClipboardContent, SliceJson, paste_hooks, take_key_answer},
        model::{Fragment, Mark, Node, SchemaSpec, Slice, utf16_len, utf16_position, utf16_slice},
        state::{
            Affinity, AllSelection, ClickEvent, Decoration, DecorationSet, EditorState,
            EditorStateConfig, GapCursor, KeyEvent, NodeSelection, Plugin, Selection,
            TextSelection, Transaction, TransactionOrigin,
        },
        tables::{CellSelection, cell_around, is_table, table_role},
        transform::{Mapping, Transform, drop_point},
    },
    sink_place::Scrolling,
    sink_text::{
        COMPOSITION_END_WAIT, HeldPress, SinkEdit, backspace_len, common_prefix, common_suffix,
        deleted_text, exact_deletion, is_replacement, replayed_backspaces, sink_edit,
        utf16_to_byte,
    },
};

/// The sink is emptied once it holds this many bytes (and no composition
/// is in progress).
const SINK_LIMIT: usize = 256;

/// How much of the text before the caret the sink holds on iOS, at most
/// (bytes, [`Rv::sink_context`]).
const SINK_CONTEXT: usize = 128;

/// Maximum number of superseded sink texts retained until the platform's
/// next report (`Sink::emptied`).
const SINK_STALE_LIMIT: usize = 16;

/// How long after the end of a composition the app's change ended the
/// platform may still report its text (`Sink::dropped`). What is typed later
/// is the user's.
const DROPPED_TEXT_WAIT: Duration = Duration::from_millis(100);

/// How long a forward move of the sink's own caret waits for the text it
/// may belong to (`sink_selection`).
const SINK_TEXT_WAIT: Duration = Duration::from_millis(50);

/// The meta prosemirror-view sets on a selection the pointer made (a
/// press, a drag, a touch), which plugins tell it from the keyboard's by.
const POINTER_META: &str = "pointer";

/// How much nearer a drop place that takes a block as it is counts than
/// one that takes it wrapped, between blocks.
const DIRECT_SLACK: f32 = 6.0;
/// How many half-line steps a caret moving up or down probes past a gap
/// between blocks before it takes the document's edge.
const GAP_PROBES: usize = 64;
/// Native scroll offsets can be rounded to a device pixel.
const SCROLL_TOLERANCE: Points = Points(1.0);

/// A rendered block: its id (kept while the block is the same block across
/// changes), its node and the box its frame is measured in.
#[derive(Clone, Debug)]
pub(crate) struct BlockItem {
    pub(crate) id: u64,
    pub(crate) node: Node,
    /// The id of the box its frame is measured in.
    pub(crate) parent: u64,
}

impl PartialEq for BlockItem {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.parent == other.parent && self.node.ptr_eq(&other.node)
    }
}

/// The blocks' ids, positions and tables.
#[derive(Default)]
pub(crate) struct Tree {
    pub(crate) children: FxHashMap<u64, Vec<BlockItem>>,
    /// Each block's position and the [`Shifts::epoch`] it was written at:
    /// read through [`Tree::pos`].
    pub(crate) positions: rustc_hash::FxHashMap<u64, (usize, u32)>,
    /// The shifts edits made to the positions after them (as
    /// [`Geometry::shifts`], kept in step).
    pub(crate) shifts: Shifts,
    /// The blocks by position, in document order.
    pub(crate) by_pos: Vec<(usize, u64)>,
    pub(crate) tables: Vec<(u64, Node)>,
    /// The tables in each block or node-view slot around a table: what a
    /// move of the box moves. The document's own list is `tables` already.
    pub(crate) table_holders: rustc_hash::FxHashMap<u64, Vec<u64>>,
    /// The boxes the walk is in, outermost first.
    path: Vec<u64>,
    next: u64,
    /// The blocks the walks have visited: what an edit costs.
    pub(crate) walked: usize,
    /// The size of the document's content the tree is of.
    doc_size: usize,
}

impl Tree {
    pub(crate) fn pos(&self, id: u64) -> Option<usize> {
        self.positions
            .get(&id)
            .map(|&(pos, epoch)| self.shifts.at(pos, epoch))
    }

    /// Applies the pending shifts to every position.
    pub(crate) fn flush_shifts(&mut self) {
        if self.shifts.len() == 0 {
            return;
        }
        let shifts = std::mem::take(&mut self.shifts);
        for (pos, epoch) in self.positions.values_mut() {
            *pos = shifts.at(*pos, *epoch);
            *epoch = 0;
        }
    }

    pub(crate) fn id_at(&self, pos: usize) -> Option<u64> {
        self.by_pos
            .binary_search_by_key(&pos, |&(at, _)| at)
            .ok()
            .map(|i| self.by_pos[i].1)
    }
}

type BlockActive = (bool, bool);
type BlockRects = Vec<Bounds<Points>>;

#[derive(Default)]
pub(crate) struct ActiveBlocks {
    signals: rustc_hash::FxHashMap<u64, Signal<BlockActive>>,
    selected: Option<u64>,
    focused: rustc_hash::FxHashSet<u64>,
}

#[derive(Default)]
pub(crate) struct SelRects {
    signals: rustc_hash::FxHashMap<u64, Signal<BlockRects>>,
    active: rustc_hash::FxHashSet<u64>,
    /// The part of the selection each active block's boxes were found for
    /// ([`Geometry::selection_key`]): a block whose part did not change,
    /// as one wholly inside a dragged selection, keeps its boxes. A new
    /// layout of a block drops its key.
    keys: rustc_hash::FxHashMap<u64, SelectionKey>,
}

/// The content's offset from the page (content less page) and the scroll
/// offset it was noted at.
pub(super) type PageOffset = (Point<Points>, Points);

/// A drag keeps the whole word or textblock it started on, even in reverse.
#[derive(Debug, Clone, Copy)]
enum DragOrigin {
    Anchor(usize),
    Unit { clicks: u32, range: (usize, usize) },
}

/// A press being dragged.
#[derive(Debug, Clone)]
struct Drag {
    origin: DragOrigin,
    /// The press in the content less the press in the root.
    shift: Point<Points>,
    /// The scroll offset at the press.
    scroll: Points,
    /// Set when the press started inside the selection (or on a draggable
    /// node): the drag moves what is selected rather than selecting.
    moving: Option<Moving>,
    /// The node the press selected, by its position: it stays selected
    /// until the pointer gets past it ([`at_pressed_node`]).
    node: Option<usize>,
    /// Pressed with Mod: a selection the drag makes across blocks covers
    /// them whole on release (Tiptap's NodeRange).
    blocks: bool,
}

/// Whether a drag at `pos` has not got past the node at `node` its press
/// selected: `pos` is the node's own, or for an inline node the one right
/// after it (a point on its box is nearest one or the other by halves).
/// prosemirror-view likewise selects nothing new while the pointer is at
/// the position it pressed.
fn at_pressed_node(doc: &Node, pos: usize, node: usize) -> bool {
    // An edit made during the drag may have taken the node away.
    doc.node_at(node)
        .filter(NodeSelection::is_selectable)
        .is_some_and(|n| pos == node || (n.is_inline() && pos == node + n.node_size()))
}

/// What a drag that started inside the selection carries
/// (prosemirror-view's `Dragging`).
#[derive(Debug, Clone)]
struct Moving {
    /// The selection's content.
    slice: Slice,
    /// Whether the source is deleted (a move, not a copy).
    moved: bool,
    /// What a release without a drag selects: a caret at the press.
    click: Option<Selection>,
    /// The dragged range, deleted on a move rather than the selection
    /// (prosemirror-view's `dragging.node`: a plugin may turn a selected
    /// table into its cells while it is dragged).
    source: Option<(usize, usize)>,
}

/// How long the viewport keeps its size before a resize is over
/// ([`Rv::window_resizing`]).
const RESIZE_SETTLE: Duration = Duration::from_millis(150);

/// The viewport size `doc_window` last saw, and whether it is changing.
#[derive(Default)]
struct WindowResize {
    viewport: Size<Points>,
    resizing: bool,
    settle: Option<Spawned<()>>,
}

/// The first visible block kept at its viewport position across above-viewport
/// layout changes.
#[derive(Clone, Copy)]
struct ReadingAnchor {
    id: u64,
    screen_y: Points,
}

/// Bookkeeping for above-viewport reading stability on the editor's scroll view.
#[derive(Clone, Copy, Default)]
struct AnchorState {
    anchor: Option<ReadingAnchor>,
    pending: bool,
    skip: bool,
    resizing_until: Option<Instant>,
    last_metrics: (Size<Points>, Size<Points>),
}

/// What the native input that takes typed text holds.
#[derive(Debug, Default)]
struct Sink {
    text: String,
    /// Where the editor's caret stands in `text` (bytes), when not at its
    /// end: the platform moved the sink's own caret (an input method that
    /// types a pair of brackets and puts its caret between them).
    caret: Option<usize>,
    /// The sink's own caret as the platform last reported it (UTF-16), to
    /// be read against the text it belongs to (`follow_sink_caret`).
    reported: Option<u32>,
    /// Texts the sink may still hold on the platform after `empty_sink`
    /// changed it since the platform's last report: index 0 is the text the
    /// platform last reported, followed by any intermediate context values
    /// committed before a later `empty_sink` replaced them. Kept until the
    /// platform shows which text it holds: with the text it reports next, or
    /// a caret the editor follows, read in the value set
    /// (`follow_sink_caret`). Meanwhile a move of the sink's caret waits for
    /// an edit's text (`sink_selection`).
    emptied: Vec<String>,
    composing: bool,
    /// The composition in progress, kept until its commit is applied. While
    /// it lasts, `text` is what the document took of the sink with the
    /// composed text in it, on every platform.
    composition: Option<Composition>,
    /// A composition the app's change ended (`composition_moved`), until
    /// the sink's next text: a platform that commits it as an edit (an input
    /// method that commits on reset) reports it there, where it is not typed.
    dropped: Option<Dropped>,
    /// The document and the caret once the app commits what was typed last,
    /// where it does that later (`dispatchTransaction`): the next composition
    /// goes on then.
    typed_later: Option<(Node, usize)>,
    /// The sink's edit is being applied on iOS: the keys it makes leave the
    /// sink as the platform holds it, checked once they ran.
    editing: bool,
    /// The range of its text (UTF-16) the platform said it is about to
    /// delete, read with the text it reports next (`sink_edited`): iOS
    /// says where each deletion is, which the text after it cannot (a
    /// deletion in "hello" reads "helo" whichever "l" went). The caret
    /// it reports at the range's start before that text is the
    /// deletion's own, not a move to follow (`sink_selection`). Kept until
    /// that text, the next key (`sink_key`) or a caret the editor follows
    /// (`follow_sink_caret`).
    deletion: Option<(usize, usize)>,
    /// The lengths (UTF-16) of the values the pointer's selections set the
    /// sink to, while the platform may still report where its caret landed
    /// after them (Android does after each value): a report at the end of
    /// one the sink no longer holds is that value's, come late, not a move
    /// (`sink_selection`). Cleared once a report reads at the end of the
    /// text the sink holds, or the sink's text is reported.
    pointer_ends: Vec<usize>,
    /// Where the last edit left the caret (UTF-16), while the platform has
    /// yet to report it: some report it after the edit's text (Android,
    /// GPUI). The app may answer the edit meanwhile (a listener that puts a
    /// space before an "@") and the sink be set to another text: read in
    /// that one, the edit's caret would be a move (`sink_selection`). `None`
    /// once the platform reports a caret, whichever it is, or the user moves
    /// the editor's, and for an edit whose caret came before its text
    /// (UIKit, AppKit: [`Sink::caret_seen`]): one at the same place after
    /// that is a move the user made.
    edited_caret: Option<usize>,
    /// The caret (UTF-16) the platform reported since the sink's text was
    /// last reported, other than that edit's own. Where the platform reports
    /// the caret after the text, a caret the user put before the edit at the
    /// place the edit leaves it (a correction of the same length before the
    /// caret) reads as the edit's own reported first, and the edit's late
    /// caret is read as a move.
    caret_seen: Option<usize>,
    /// The range of its text (UTF-16) the platform said it is about to
    /// replace with text, and that text, read with the text it reports next
    /// (`sink_edited`): iOS says so for a correction (autocorrect, a picked
    /// suggestion), which can share nothing with the text it replaces ("i"
    /// to "I"). Borne out, it was made in the text the sink was set to; read
    /// from the texts alone, a correction at that text's start would be
    /// typed after the word, as into the text the platform last reported
    /// before the sink was set (`emptied`): "iI". The caret it reports after
    /// the new text before that text is the replacement's own, not a move
    /// to follow (`sink_selection`). Kept as `deletion` is.
    replacement: Option<((usize, usize), String)>,
    /// It was told that the app's list for a suggestion shows
    /// (`sync_suggesting`).
    suggesting: bool,
}

/// A composition the app's change ended, which the platform may commit after.
#[derive(Debug)]
struct Dropped {
    /// The composed text the document has.
    composed: String,
    /// What AppKit last composed, which it commits as it is told to end the
    /// composition. Elsewhere `composed`.
    last: String,
    /// The text of the sink with `last` in it.
    held: String,
    /// The platform reports the composed text apart from the input's
    /// ([`Composition::apart`], and AppKit) and has yet to report the
    /// composition's end: a text before that is the commit, whatever it reads
    /// (Microsoft Pinyin shows "ni'hao" and commits "nihao").
    open: bool,
    /// The sink's text around the composed text, as the platform last
    /// reported it.
    before: String,
    after: String,
    /// The platform reported a longer composed text since: keys the user
    /// typed before it heard of the end. The commit has them after
    /// `composed`, and the document does not.
    went_on: bool,
}

impl Dropped {
    /// What the platform's commit, in its whole `text`, has of keys typed
    /// after the document took the composed text. `emptied` and `value`: the
    /// texts it may have composed in instead ([`Sink::emptied`]), and the
    /// value set since, which AppKit applies before it commits.
    fn since<'a>(&self, text: &'a str, emptied: &[String], value: &str) -> &'a str {
        if !self.went_on {
            return "";
        }
        let text = text.strip_suffix(&*self.after).unwrap_or(text);
        let after = |before: &str| typed_after(&self.composed, text.strip_prefix(before)?);
        after(&self.before)
            .or_else(|| emptied.iter().rev().find_map(|old| after(old)))
            .or_else(|| after(value))
            .unwrap_or_else(|| text.strip_prefix(&*self.before).unwrap_or(text))
    }
}

/// What `text`, which an input method composes or commits, has after
/// `composed`, the text the document already has of the composition. The
/// marks an input method shows between syllables ("ni'hao", "ni hao") do not
/// count, as its commit leaves them out. `None` when it is another text ("你"
/// for "ni").
fn typed_after<'a>(composed: &str, text: &'a str) -> Option<&'a str> {
    let mark = |c: &char| matches!(c, '\'' | ' ');
    let mut rest = text.chars();
    for c in composed.chars().filter(|c| !mark(c)) {
        match rest.find(|t| !mark(t)) {
            Some(t) if t == c => {}
            Some(_) => return None,
            // Some of it was deleted.
            None => return Some(""),
        }
    }
    Some(rest.as_str().trim_start_matches(|c| mark(&c)))
}

/// An input method's composition in the sink. Its text goes into the
/// document as it changes, as ProseMirror's does.
#[derive(Debug)]
struct Composition {
    /// Groups its transactions in the history (the `composition` meta).
    id: i64,
    /// The composed text as the platform last reported it.
    composed: String,
    /// The platform's text as last reported or set. It holds the composed
    /// text or not (`apart`).
    platform: String,
    /// The value the sink was set to, where the platform composes in a text
    /// it held before (`start_composition`): it takes the value once the
    /// composition ends without a commit.
    set: Option<String>,
    /// The text of the sink after the composition.
    after: String,
    /// The platform reports the composed text apart from the input's text,
    /// which changes only with a commit (GTK, RichEdit, GPUI).
    apart: bool,
    /// `apart`: a commit came while composing and the composition has not
    /// been reported since. Its next report says whether it goes on after
    /// it.
    waiting: bool,
    /// The composed text was reported and the text holding it was not yet
    /// (UIKit, Android and browsers report them in that order).
    ahead: bool,
    /// Where the composed text starts in `platform` (UTF-16), and where the
    /// platform last said it does (AppKit). They differ once it committed
    /// part of the composition, until it reports its text.
    start: Option<usize>,
    marked_at: Option<usize>,
    /// Where in the sink's text (bytes) the composition's edits start: the
    /// text from there to the caret is what it typed. `None` before its
    /// first edit: a keyboard can compose text the document holds already.
    typed_at: Option<usize>,
    /// How much of that text, at its end, none of them changed (bytes): a
    /// correction can be further back than the caret.
    kept: usize,
    /// The selection its text went in for, until the composition ends: with
    /// all of the text gone, it comes back.
    replaced: Option<Replaced>,
    /// The last text was not applied (the editor cannot be edited, a line
    /// break in it): it is, as an edit, when the composition ends.
    held: bool,
    /// The document and the caret the composition goes on in.
    expects: (Node, usize),
    /// What of the composition the document does not have yet: it is drawn
    /// over the document, which takes it when something reads or changes
    /// the document, or when the composition ends.
    pending: Option<Pending>,
}

impl Composition {
    /// The sink's text with the composed text in it, when the platform's
    /// own does not tell: it reports the two apart, or (AppKit) says where
    /// in its text the composed text is without reporting that text.
    fn text(&self) -> Option<String> {
        let (before, after) = if self.apart {
            match self.platform.strip_suffix(self.after.as_str()) {
                Some(before) => (before, self.after.as_str()),
                None => (self.platform.as_str(), ""),
            }
        } else {
            // Moved on, the platform committed part of the composition: the
            // text it reports next says what.
            let start = self.start.filter(|_| self.start == self.marked_at)?;
            let start = utf16_to_byte(&self.platform, start)?;
            (&self.platform[..start], self.after.as_str())
        };
        Some([before, &self.composed, after].concat())
    }
}

/// Where a textblock draws what an input method composes, underlined.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ComposedRange {
    /// The block's id.
    pub(crate) block: u64,
    /// The range in its content as drawn.
    pub(crate) from: usize,
    pub(crate) to: usize,
    /// What of it the document does not have yet, and the text drawn there
    /// (none: a deletion).
    pub(crate) over: Option<(ComposedOver, Option<Node>)>,
}

/// A view's composition as it draws it. Behind one pointer: every block's
/// closures hold clones of the view.
struct ComposedText {
    /// The composed text, drawn underlined in the line.
    at: Signal<Option<ComposedRange>>,
    /// Where it starts: its block and the offset in it.
    from: Signal<Option<(u64, usize)>>,
    /// Its block. The other blocks watch only this, so a key of a
    /// composition runs nothing of theirs.
    block: Signal<Option<u64>>,
    /// The next composition's id.
    next: Cell<i64>,
    /// The wait for what follows a commit made while composing.
    commit_wait: RefCell<Option<Spawned<()>>>,
    /// The wait for what the platform still reports of a composition the
    /// app's change ended (`Sink::dropped`).
    dropped_wait: RefCell<Option<Spawned<()>>>,
    /// The view's subscription to the session.
    subscription: Cell<SubscriptionId>,
}

/// A composition's text the document does not have yet
/// ([`EditorSession::compose`]).
#[derive(Debug)]
struct Pending {
    /// What the sink's text is with it, where the composed edit starts in
    /// it, and the caret after it (bytes).
    text: String,
    start: usize,
    caret: usize,
    /// What of the edit is drawn, and its length (UTF-16 units).
    node: Option<Node>,
    len: usize,
    place: ComposedPlace,
}

impl Pending {
    /// What the edit puts before the caret.
    fn inserted(&self) -> &str {
        &self.text[self.start..self.caret]
    }

    fn at(&self) -> Option<ComposedAt> {
        let (mut at, _) = self.place.at?;
        at.over.len = self.len;
        Some(at)
    }
}

/// Where a composition's text goes, the same for each of its keys.
#[derive(Debug)]
struct ComposedPlace {
    /// The state it is a place in.
    state: EditorState,
    /// The text around the caret it replaces, and how much of that goes
    /// ([`replacement`]).
    before: String,
    after: String,
    gone: usize,
    /// Where it is drawn, and the size of the textblock's content. None: a
    /// selected block, say, has no text to draw it in.
    at: Option<(ComposedAt, usize)>,
    marks: Vec<Mark>,
}

impl ComposedPlace {
    /// The selection the text goes in for, if any.
    fn replaces(&self) -> Option<Replaced> {
        replaced(&self.state, &self.before, &self.after)
    }
}

impl Sink {
    /// The part of `text` before the editor's caret.
    fn before_caret(&self) -> &str {
        &self.text[..self.caret.unwrap_or(self.text.len())]
    }

    /// The document has the composition's `text`, its edit from `start` to
    /// `end` and the caret at `caret` (bytes), at `place`: the document and
    /// the caret in it. It went in for the selection of `replaced`, or that
    /// came back (`restored`).
    fn composed(
        &mut self,
        text: &str,
        (start, end, caret): (usize, usize, usize),
        place: (Node, usize),
        replaced: Option<Replaced>,
        restored: bool,
    ) {
        let Some(composition) = &mut self.composition else {
            return;
        };
        if restored {
            composition.typed_at = None;
            composition.replaced = None;
        } else {
            let kept = caret - end;
            (composition.typed_at, composition.kept) = match composition.typed_at {
                Some(at) => (Some(at.min(start)), composition.kept.min(kept)),
                None => (Some(start), kept),
            };
            composition.replaced = replaced.or(composition.replaced.take());
        }
        composition.expects = place;
        text.clone_into(&mut self.text);
        self.caret = (caret < text.len()).then_some(caret);
        self.reported = None;
        self.expect_caret(utf16_len(&text[..caret]));
    }

    /// The selection that comes back where the composition's edit leaves
    /// `text` in place of `before` and `after`: none of what it typed.
    fn restores(&self, before: &str, after: &str, text: &str) -> Option<Replaced> {
        let composition = self.composition.as_ref()?;
        let replaced = composition.replaced.as_ref()?;
        let typed = self.before_caret().get(composition.typed_at?..)?;
        (text.is_empty() && after.is_empty() && before == typed).then(|| replaced.clone())
    }

    /// Reads the composition in the text the platform still held when it
    /// started, if `text`, which it reports, shows that it never took the
    /// value set (`emptied`).
    fn rebase_composition(&mut self, text: &str) {
        let Some(composition) = &mut self.composition else {
            return;
        };
        let caret = self.caret.unwrap_or(self.text.len());
        let at = composition.typed_at.unwrap_or(caret).min(caret);
        let set = &self.text[..at];
        let shared = common_prefix(set, text);
        let typed = &self.text[at..caret];
        let kept = self
            .emptied
            .iter()
            .filter(|old| {
                text != old.as_str()
                    && text.starts_with(old.as_str())
                    && (old.len() > shared || (shared == 0 && old.is_empty()))
                    // A commit alone can begin as the text committed before
                    // it ("你", then "你好" in the next paragraph).
                    && (!composition.apart || text[old.len()..] == *typed)
            })
            .max_by_key(|old| old.len());
        let Some(kept) = kept.filter(|kept| *kept != set) else {
            return;
        };
        composition.typed_at = composition.typed_at.map(|_| kept.len());
        self.text = format!("{kept}{}", &self.text[at..caret]);
        self.caret = None;
    }

    /// Whether the text before the place the editor's caret stands for ends
    /// with `context`, and is empty when that is, or is a shorter end of
    /// `context` that is not empty: a held Delete that took a character from
    /// a sink of [`SINK_CONTEXT`] bytes leaves it one short of the context,
    /// which still reaches further back in the document, and setting it
    /// again would stop the repeat.
    fn holds(&self, context: &str) -> bool {
        let before = self.before_caret();
        (before.ends_with(context) && (before.is_empty() || !context.is_empty()))
            || (!before.is_empty() && context.ends_with(before))
    }

    /// The platform's edit left the caret at `at` (UTF-16): its report is
    /// still to come, unless it came before the edit's text.
    fn expect_caret(&mut self, at: usize) {
        let seen = self.caret_seen.take() == Some(at);
        self.edited_caret = (!seen).then_some(at);
    }

    /// Records a prior sink text that may still be live on the platform until
    /// the next change report arrives, keeping index 0 (the text the platform
    /// last reported) and the most recent intermediate values.
    fn record_emptied(&mut self, held: String) {
        if self.emptied.last().is_some_and(|last| last == &held) {
            return;
        }
        if self.emptied.len() >= SINK_STALE_LIMIT {
            self.emptied.remove(1);
        }
        self.emptied.push(held);
    }
}

/// The keyboard's trackpad moving the caret ([`Rv::floating_cursor`]).
#[derive(Debug, Clone, Copy)]
struct Floating {
    /// The middle of the caret as the trackpad started, in the content box.
    from: Point<Points>,
    /// The trackpad's point that stands for `from`: where it started,
    /// moved on by as far as it went past the content's edges.
    origin: Point<Points>,
    /// The innermost table holding the caret the trackpad last moved, and
    /// how far it was scrolled sideways then. Scrolled since, to show the
    /// caret, it took what the point was over along with it.
    table: Option<(u64, Points)>,
}

/// Whether `a` and `b` select the same, as the view draws and reports it.
fn same_selection(a: &EditorState, b: &EditorState) -> bool {
    let (a, b) = (a.selection(), b.selection());
    a.json_id() == b.json_id()
        && a.anchor() == b.anchor()
        && a.head() == b.head()
        && a.affinity() == b.affinity()
}

/// Whether two document trees share at least one unchanged block by pointer
/// identity, distinguishing incremental edits from a whole-document
/// replacement.
fn shares_any_block(a: &Node, b: &Node) -> bool {
    shares_any_block_depth(a, b, 0)
}

fn shares_any_block_depth(a: &Node, b: &Node, depth: usize) -> bool {
    let a_len = a.child_count();
    let b_len = b.child_count();
    if a_len == 0 || b_len == 0 {
        return false;
    }
    // Fast path for edits that leave either end of the block list unchanged.
    if a.child(0).ptr_eq(b.child(0)) || a.child(a_len - 1).ptr_eq(b.child(b_len - 1)) {
        return true;
    }
    if a_len == 1 && b_len == 1 {
        let (ac, bc) = (a.child(0), b.child(0));
        return depth < 4 && ac.ty() == bc.ty() && shares_any_block_depth(ac, bc, depth + 1);
    }
    let old_ptrs: FxHashSet<usize> = (0..a_len).map(|i| a.child(i).as_ptr()).collect();
    (0..b_len).any(|i| old_ptrs.contains(&b.child(i).as_ptr()))
}

/// Whether the sink holds the text before the caret ([`Rv::sink_context`])
/// rather than nothing: UIKit's keyboard repeats a held Delete (and speeds
/// up to words) only over text it sees before the input's caret; in an
/// empty input it deletes once. On macOS, input methods that put a space
/// between Chinese and Latin text read the character before the caret
/// from it. On Android, Gboard's space-bar cursor control moves the caret
/// only through text the input reports around it; in an empty input it
/// does nothing.
fn sink_holds_context() -> bool {
    matches!(os(), Os::Ios | Os::MacOs | Os::Android)
}

/// How much of the text before the caret the sink holds ([`SINK_CONTEXT`]):
/// on macOS a character or two, what an input method reads, and no more:
/// the sink is a point wide, so each character it holds is a line of it,
/// and the candidates open where its text ends.
fn sink_context_limit() -> usize {
    if os() == Os::MacOs { 8 } else { SINK_CONTEXT }
}

/// What Left or Right does in right-to-left text ([`Rv::visual_move`]).
enum VisualMove {
    /// Out of the textblock: one step in the stored order from the caret
    /// `from`, at the end the move leaves it by.
    Step { from: Selection, dir: i32 },
    /// To this position of the textblock.
    To(usize),
    /// Onto a chip, which selects it.
    Select(Selection),
}

#[derive(Clone, Copy)]
enum ScrollTarget {
    Selection,
    Offset(Points),
    Position(usize, RichEditorScrollOptions),
}

/// How many times one request jumps to where its target is estimated to be.
/// A jump lays out what is around it, which corrects the next estimate.
const ESTIMATED_JUMPS: u8 = 4;

/// How many times a position request aligns again once its scroll landed
/// beside the target: the last stretch lays little out, but text whose
/// height never settles must not keep the view moving.
const LANDINGS: u8 = 4;

/// How long a request follows a layout it is waiting for. Past it, what is
/// laid out is what the user scrolled to, and must not move the view.
const LAYOUT_WAIT: Duration = Duration::from_secs(1);

/// A pending scroll shares the layout and slot measurements of the view.
#[derive(Clone, Copy)]
struct ScrollWait {
    target: Option<ScrollTarget>,
    /// Generation of the active scroll request (non-zero).
    epoch: u64,
    /// `epoch` for which an `after_answer` callback is currently queued (0 if none).
    queued_epoch: u64,
    /// `epoch` for which a bounded `next_frame` fallback is already armed (0 if none).
    measure_fallback_epoch: u64,
    /// Jumps to an estimated place issued for the active request.
    estimated_jumps: u8,
    /// Times the active request aligned again from where its scroll landed.
    landings: u8,
    /// Since when the active request waits for its target to be laid out
    /// ([`Rv::unlaid_rect`]): its last jump toward it.
    unlaid_since: Option<Instant>,
    /// The last scroll a position request sent to the scroll view.
    position_scroll: Option<PositionScroll>,
    /// Editable node-view slots whose async origin measurement is in flight.
    measuring_slots: u32,
}

#[derive(Clone, Copy)]
struct PositionScroll {
    /// The offset the request started from.
    from: Points,
    /// The offset sent to the scroll view.
    to: Points,
    /// The content's height `to` was worked out in.
    content_height: Points,
    /// When it was sent.
    at: Instant,
    /// Whether it came to rest where it was sent, or where the layout on
    /// the way moved that to.
    landed: bool,
}

impl Default for ScrollWait {
    fn default() -> Self {
        Self {
            target: None,
            epoch: 1,
            queued_epoch: 0,
            measure_fallback_epoch: 0,
            estimated_jumps: 0,
            landings: 0,
            unlaid_since: None,
            position_scroll: None,
            measuring_slots: 0,
        }
    }
}

/// RAII guard keeping `ScrollWait::measuring_slots` elevated until an editable
/// node-view slot finishes its async `measure()` round-trip or unmounts.
pub(super) struct SlotMeasure(Rv);

impl Drop for SlotMeasure {
    fn drop(&mut self) {
        let mut wait = self.0.scroll_wait.get();
        wait.measuring_slots = wait.measuring_slots.saturating_sub(1);
        self.0.scroll_wait.set(wait);
        if wait.measuring_slots == 0 && wait.target.is_some() {
            self.0.schedule_scroll(false);
        }
    }
}

/// A key the editor binds that fires once while held, and its binding.
type OnceKey = (Rc<KeyEvent>, KeyBindingHandle);

#[derive(Clone)]
pub(crate) struct Rv {
    pub(crate) session: EditorSession,
    pub(crate) props: RichEditorProps,
    pub(crate) cx: Scope<RichEditorEvent>,
    /// The state rendered last.
    pub(crate) st: Rc<RefCell<EditorState>>,
    pub(crate) node_views: Rc<RefCell<NodeViews>>,
    pub(crate) tree: Rc<RefCell<Tree>>,
    pub(crate) geo: Rc<RefCell<Geometry>>,
    /// The plugins' decoration sets, in the plugins' order, without
    /// empty ones.
    pub(crate) decorations: Rc<RefCell<Vec<DecorationSet>>>,
    /// The document changed: the blocks.
    pub(crate) doc_rev: Signal<u64>,
    /// The selection changed.
    pub(crate) sel_rev: Signal<u64>,
    /// The decorations changed.
    pub(crate) deco_rev: Signal<u64>,
    /// A block's frame or a text's lines changed.
    pub(crate) layout_rev: Signal<u64>,
    /// A top-level block's frame changed: the only layout a long
    /// document's window reads (`render::doc_window`). The blocks inside
    /// them (a table's cells) and texts' lines change far more often and
    /// leave it standing.
    pub(crate) doc_frames_rev: Signal<u64>,
    doc_frames_pending: Rc<Cell<bool>>,
    /// The session has a state the view has not taken yet.
    notified: Signal<u64>,
    /// True while [`Self::sync_state`] is applying session states, preventing
    /// re-entrant `take_state` calls from `on_change` / `on_selection_change`.
    taking_state: Rc<Cell<bool>>,
    /// True while [`Self::sink_edited`] is replaying an input edit into the
    /// session, deferring [`Self::sync_state`] until sink bookkeeping finishes.
    in_sink_edit: Rc<Cell<bool>>,
    pub(crate) focused: Signal<bool>,
    pub(crate) blink: Signal<bool>,
    /// What an input method composes, as it is drawn.
    composed: Rc<ComposedText>,
    /// Whether an input method takes the keys: it composes text of its own.
    pub(crate) composing_text: Signal<bool>,
    pub(crate) sink_value: Signal<String>,
    sink: Rc<RefCell<Sink>>,
    /// The press that waits for a composition to end.
    pub(super) held_press: HeldPress<Rv>,
    /// The state the view's own last transaction left the session in, until
    /// the view takes it (`take_state`): any other state came from outside
    /// the view (the app's `dispatch`), which none of the sink's own
    /// handlers see.
    own_state: Rc<RefCell<Option<EditorState>>>,
    /// The session's notifications, counted by its subscriber: one while the
    /// view dispatches is its own transaction's; more are those made in
    /// answer to it (an app's listener), which the view did not make.
    notices: Arc<AtomicUsize>,
    drag: Rc<RefCell<Option<Drag>>>,
    /// Pastes waiting for the app's JS paste hooks, in order (text, HTML).
    pastes: Rc<RefCell<VecDeque<(String, String)>>>,
    /// A task is pasting the waiting pastes.
    pasting: Rc<Cell<bool>>,
    /// The content point less the page point of the last pointer over the
    /// content, and the scroll offset then: how a drag the app starts
    /// from a page point (a drag handle's) maps into the content.
    pointer: Rc<Cell<Option<PageOffset>>>,
    /// A [`Rv::place`] measurement is in flight.
    placing: Rc<Cell<bool>>,
    /// Where a drag that moves the selection would drop it (the drop
    /// cursor).
    pub(crate) drop_at: Signal<Option<usize>>,
    /// The x Up and Down keep to.
    goal_x: Rc<Cell<Option<Points>>>,
    /// The keyboard's trackpad is moving the caret.
    floating: Rc<Cell<Option<Floating>>>,
    /// The node a node selection holds, as last told to its view.
    selected: Rc<RefCell<Option<(usize, Node)>>>,
    pub(crate) input: ElementRef,
    pub(crate) scroll: ElementRef,
    pub(crate) content: ElementRef,
    /// The box the selection reveal brings into view, in the content box:
    /// what the core reveals in the editor's scroll view and the scroll
    /// views around it (`Rv::scroll_into_view`).
    pub(crate) reveal_target: ElementRef,
    /// Where `reveal_target` stands: the rect the last selection reveal
    /// brought into view. Set by the reveal itself, not derived from the
    /// layout: an edit renders the changed block anew before its text is
    /// measured, and a box read from the geometry then would stand at the
    /// content's origin when the core reveals it.
    pub(crate) reveal_rect: Signal<Bounds<Points>>,
    pub(crate) scroll_y: Signal<Points>,
    /// Whether it scrolls: the sink waits for it to end.
    pub(crate) scrolling: Scrolling,
    /// `scroll_y` outside the reactive graph, for the page queries JS
    /// asks (`pageCoordsAtPos`, `posAtPageCoords`).
    pub(crate) scrolled: Rc<Cell<Points>>,
    pub(crate) viewport: Signal<Size<Points>>,
    /// The content box's height, how far the scroll view scrolls.
    pub(crate) content_height: Signal<Points>,
    /// Intrinsic flow extent, without the content box's minimum viewport height.
    pub(crate) document_size: Signal<Size<Points>>,
    /// A drag scrolling on its own past the viewport's edge.
    autoscroll: Rc<RefCell<AutoScroll>>,
    /// Pending scrolling state and in-flight slot measurement count.
    scroll_wait: Rc<Cell<ScrollWait>>,
    /// Component owner used to schedule post-layout `after_answer` scrolls.
    scroll_owner: Owner,
    /// The top-level block index range currently mounted by `doc_window`.
    pub(super) mounted_window: Rc<Cell<(usize, usize)>>,
    /// A resize `doc_window` is in (see [`Rv::window_resizing`]).
    window_resize: Rc<RefCell<WindowResize>>,
    /// A resize ended: `doc_window` takes the new viewport's window.
    pub(super) window_settled: Signal<u64>,
    blink_task: Rc<RefCell<Option<Spawned<()>>>>,
    base_keymap: Rc<Keymap>,
    /// The bindings of the keys that fire once, while they are bound, to pass
    /// on those the editor has no use for. A held key's repeats would fire
    /// the app's binding again.
    once_keys: Rc<RefCell<Vec<OnceKey>>>,
    /// A press on a table's handle or grip being dragged.
    pub(crate) table_gesture: Rc<RefCell<Option<TableGesture>>>,
    /// What that drag shows: a column's or row's new size, a drop line.
    pub(crate) table_preview: Signal<Option<TablePreview>>,
    pub(crate) hovered_table_cell: Signal<Option<u64>>,
    /// The selection a touch made, its handles and edit menu.
    pub(crate) touch: super::touch::Touch,
    /// Per-block `(selected, focused)` state, notified only for changed blocks.
    active_blocks: Rc<RefCell<ActiveBlocks>>,
    /// Per-textblock range selection rectangles, notified only for overlapped blocks.
    sel_rects: Rc<RefCell<SelRects>>,
    /// Per-table layout revisions, of the tables whose controls are drawn
    /// (`Rv::watch_table`), moved only for the tables a layout changes.
    pub(crate) table_revs: Rc<RefCell<rustc_hash::FxHashMap<u64, Signal<u64>>>>,
    /// Memoized per-table data (map, widths, cell rects, placements) keyed
    /// by the table's block id (`Rv::track_table`).
    pub(crate) table_views: Rc<RefCell<FxHashMap<u64, TableMemo>>>,
    /// Block ids of cells currently covered by a `CellSelection` (empty
    /// otherwise); `PartialEq` skips cell updates when none is active.
    pub(crate) selected_cells: Memo<Rc<FxHashSet<u64>>>,
    /// Position of the current `NodeSelection`, `None` for any other selection.
    pub(crate) node_sel_pos: Signal<Option<usize>>,
    /// The fold of each `details` block, by block id: its spec's `open` is
    /// the state it is first drawn in, and the view's from then on.
    details: Rc<RefCell<rustc_hash::FxHashMap<u64, Signal<bool>>>>,
    /// Keeps the first visible block in place when layout above the viewport changes.
    reading_anchor: Rc<Cell<AnchorState>>,
}

impl Rv {
    pub(crate) fn new(props: RichEditorProps, cx: Scope<RichEditorEvent>) -> Rv {
        let session = props
            .editor
            .get_untracked()
            .unwrap_or_else(|| own_session(&props));
        let state = session.state();
        let mac = apple_keys();
        let base_keymap = Keymap::new(base_keymap_for(mac), &KeymapOptions { mac: Some(mac) })
            .unwrap_or_default();
        let st: Rc<RefCell<EditorState>> = Rc::new(RefCell::new(state.clone()));
        let tree: Rc<RefCell<Tree>> = Rc::default();
        let doc_rev = signal(0);
        let sel_rev = signal(0);
        let selected_cells = {
            let st = st.clone();
            let tree = tree.clone();
            computed(move || {
                sel_rev.get();
                let state = st.borrow();
                let Some(cells) = state.selection().as_custom::<CellSelection>() else {
                    return Rc::new(FxHashSet::default());
                };
                doc_rev.get();
                let tree = tree.borrow();
                let set: FxHashSet<u64> = cells
                    .positions()
                    .iter()
                    .filter_map(|&pos| tree.id_at(pos))
                    .collect();
                Rc::new(set)
            })
        };
        let rv = Rv {
            node_views: Rc::new(RefCell::new(session.node_views())),
            session,
            props,
            cx,
            st,
            tree,
            geo: Rc::default(),
            decorations: Rc::default(),
            doc_rev,
            sel_rev,
            deco_rev: signal(0),
            layout_rev: signal(0),
            doc_frames_rev: signal(0),
            doc_frames_pending: Rc::default(),
            notified: signal(0),
            taking_state: Rc::default(),
            in_sink_edit: Rc::default(),
            focused: signal(false),
            blink: signal(true),
            composed: Rc::new(ComposedText {
                at: signal(None),
                from: signal(None),
                block: signal(None),
                next: Cell::new(1),
                commit_wait: RefCell::default(),
                dropped_wait: RefCell::default(),
                subscription: Cell::default(),
            }),
            composing_text: signal(false),
            sink_value: signal(String::new()),
            sink: Rc::default(),
            held_press: HeldPress::default(),
            own_state: Rc::default(),
            notices: Arc::default(),
            drag: Rc::default(),
            pastes: Rc::default(),
            pasting: Rc::default(),
            pointer: Rc::default(),
            placing: Rc::default(),
            drop_at: signal(None),
            goal_x: Rc::default(),
            floating: Rc::default(),
            selected: Rc::default(),
            input: element_ref(),
            scroll: element_ref(),
            content: element_ref(),
            reveal_target: element_ref(),
            reveal_rect: signal(Bounds::default()),
            scroll_y: signal(px(0.0)),
            scrolling: Scrolling::new(Owner::current()),
            scrolled: Rc::default(),
            viewport: signal(Size::default()),
            content_height: signal(px(0.0)),
            document_size: signal(Size::default()),
            autoscroll: Rc::default(),
            scroll_wait: Rc::default(),
            scroll_owner: Owner::current(),
            mounted_window: Rc::default(),
            window_resize: Rc::default(),
            window_settled: signal(0),
            blink_task: Rc::default(),
            once_keys: Rc::default(),
            base_keymap: Rc::new(base_keymap),
            table_gesture: Rc::default(),
            table_preview: signal(None),
            hovered_table_cell: signal(None),
            touch: super::touch::Touch::new(),
            active_blocks: Rc::default(),
            sel_rects: Rc::default(),
            table_revs: Rc::default(),
            table_views: Rc::default(),
            selected_cells,
            node_sel_pos: signal(None),
            details: Rc::default(),
            reading_anchor: Rc::default(),
        };
        rv.sync_tree(&state);
        rv.sync_decorations(&state);
        rv.sync_active_blocks();
        // An `autoFocus` view opens the keyboard before any move of the caret
        // sets the sink: empty, it would read as the start of a sentence.
        let context = rv.sink_context();
        rv.sink.borrow_mut().text.clone_from(&context);
        rv.sink_value.set(context);
        rv.connect();
        rv
    }

    /// Subscribes to the session and binds the keys while focused.
    fn connect(&self) {
        // Sessions change inside JS's calls (`run`), on other threads and
        // in the view's own handlers, where the components' graph may not
        // be entered: subscribers only mark the change and wake a task,
        // which writes the view's signals on the engine thread.
        let wake = Wake::default();
        let changed = wake.clone();
        let notices = self.notices.clone();
        let id = self.session.subscribe(Arc::new(move |_| {
            notices.fetch_add(1, Ordering::Relaxed);
            changed.wake();
        }));
        self.composed.subscription.set(id);
        let pending: Arc<std::sync::Mutex<Vec<ViewRequest>>> = Arc::default();
        let queue = pending.clone();
        let requested = wake.clone();
        let hook = self.session.attach_view(Arc::new(move |request| {
            queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(request);
            requested.wake();
        }));
        let notified = self.notified;
        spawn(async move {
            loop {
                wake.wait().await;
                notified.update(|n| *n += 1);
            }
        });
        let geometry = attach_geometry(
            &self.session,
            LocalGeometry {
                geo: self.geo.clone(),
                state: self.st.clone(),
                tree: self.tree.clone(),
                pointer: self.pointer.clone(),
                scrolled: self.scrolled.clone(),
            },
        );
        let session = self.session.clone();
        cleanup(move || {
            // The document keeps it. The session's listeners hear of it; the
            // view's own are gone.
            session.settle();
            session.unsubscribe(id);
            session.unsubscribe(hook);
            drop(geometry);
            session.set_focused(false);
        });
        let rv = self.clone();
        effect(move || {
            rv.notified.get();
            let requests: Vec<ViewRequest> =
                std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner()));
            untracked(|| {
                rv.sync_state();
                for request in requests {
                    match request {
                        ViewRequest::Focus => rv.focus(),
                        ViewRequest::Blur => rv.blur(),
                        ViewRequest::DragBlock { pos, page } => {
                            rv.drag_block(pos, page);
                        }
                        ViewRequest::DragTo(page) => rv.drag_to(page),
                        ViewRequest::EndDrag => rv.release(),
                        ViewRequest::Place => rv.place(),
                    }
                }
            });
        });
        let rv = self.clone();
        effect(move || {
            if !rv.focused.get() || rv.composing_text.get() {
                return;
            }
            let once_keys = rv.once_keys.clone();
            cleanup(move || once_keys.borrow_mut().clear());
            for spec in keys::key_table().iter().filter(|spec| !spec.copy) {
                let rv = rv.clone();
                let event = spec.event.clone();
                let once = (!spec.repeat).then(|| (rv.once_keys.clone(), event.clone()));
                let handle = nsh_core::element::on_key_with_handle(
                    &spec.keystroke,
                    KeyOptions {
                        when: When::Always,
                        repeat: spec.repeat,
                        for_focus: true,
                        ..Default::default()
                    },
                    move |_| rv.key(&event),
                );
                if let Some((once_keys, event)) = once {
                    once_keys.borrow_mut().push((event, handle));
                }
            }
        });
        // Copy, bound again as the selection empties or fills: with nothing
        // selected in the editor the key also goes on to the platform, whose
        // Copy takes what is selected around it (a chat's messages above its
        // composer, which keeps the focus while they are selected), as an
        // `Input`'s does. Plugins still hear it.
        let rv = self.clone();
        let copy_keys: Vec<keys::KeySpec> = keys::key_table()
            .iter()
            .filter(|spec| spec.copy)
            .cloned()
            .collect();
        // Only whether the selection is empty decides the binding: moving
        // the caret must not bind again, which sends the whole key table to
        // the platform on every key typed (#5520).
        let empty = {
            let rv = rv.clone();
            computed(move || {
                rv.sel_rev.get();
                untracked(|| rv.session.settled_state().selection().empty())
            })
        };
        effect(move || {
            if !rv.focused.get() || rv.composing_text.get() {
                return;
            }
            let initial_empty = untracked(|| empty.get());
            let handles: Vec<_> = copy_keys
                .iter()
                .map(|spec| {
                    let rv = rv.clone();
                    let event = spec.event.clone();
                    nsh_core::element::on_key_with_handle(
                        &spec.keystroke,
                        KeyOptions {
                            when: When::Always,
                            for_focus: true,
                            pass_through: initial_empty,
                            ..Default::default()
                        },
                        move |_| rv.key(&event),
                    )
                })
                .collect();
            effect(move || {
                let pass_through = empty.get();
                for handle in &handles {
                    handle.set_pass_through(pass_through);
                }
            });
        });
        // Retries a pending scroll once initial viewport sizing or a newly
        // windowed block's layout lands.
        let rv = self.clone();
        effect(move || {
            rv.layout_rev.get();
            rv.viewport.get();
            let wait = rv.scroll_wait.get();
            if wait.target.is_some() && wait.measuring_slots == 0 {
                rv.schedule_scroll(false);
            }
        });
        // The viewport getting shorter (the software keyboard lifted over
        // the page, a window resized) can leave the caret below what shows:
        // bring it back into view, as a multiline `Input` does when its box
        // shrinks. Only when the caret was in view before the shrink —
        // someone reading elsewhere is not pulled back to the caret.
        let rv = self.clone();
        let last_viewport_height = Rc::new(Cell::new(Points::ZERO));
        effect(move || {
            let height = rv.viewport.get().height;
            let before = last_viewport_height.replace(height);
            if height <= Points::ZERO || height >= before || before <= Points::ZERO {
                return;
            }
            if !rv.focused.get_untracked() {
                return;
            }
            let state = rv.st.borrow().clone();
            let top = rv.scroll_y.get_untracked();
            let margin = rv.props.scroll_margin.get_untracked();
            let Some(caret) = rv.scroll_target_rect(&state) else {
                return;
            };
            if reveal_offset(
                top,
                before,
                caret.origin.y,
                caret.size.height,
                margin.top,
                margin.bottom,
            )
            .is_some()
            {
                return;
            }
            rv.request_scroll(ScrollTarget::Selection);
        });
        let rv = self.clone();
        effect(move || {
            rv.focused.get();
            rv.props.editable.get();
            rv.props.focus_mode.get();
            untracked(|| rv.sync_active_blocks());
        });
        // Native layout reports many block/text frames in one commit. Apps
        // need a settled size, not an event per paragraph: the change is
        // reported once a frame, and only when the size differs from the
        // last one reported. The owner cancels the pending frame on unmount.
        let rv = self.clone();
        let pending = Rc::new(Cell::new(false));
        let reported = Rc::new(Cell::new(Size::<Points>::default()));
        let owner = Owner::current();
        effect(move || {
            rv.document_size.get();
            if pending.replace(true) {
                return;
            }
            let (rv, pending, reported) = (rv.clone(), pending.clone(), reported.clone());
            owner.run(|| {
                spawn(async move {
                    next_frame().await;
                    pending.set(false);
                    let size = rv.document_size.get_untracked();
                    if size.width.0 <= 0.0 || size.height.0 <= 0.0 || reported.replace(size) == size
                    {
                        return;
                    }
                    rv.cx
                        .emit(RichEditorEvent::ContentSizeChange { content_size: size });
                })
            });
        });
    }

    /// Synchronizes the view with any session state not yet applied by
    /// [`Self::take_state`]. Runs in a bounded loop so transactions dispatched
    /// by `on_change` / `on_selection_change` listeners are also reflected
    /// before the next event in the same turn.
    pub(crate) fn sync_state(&self) {
        if self.in_sink_edit.get() || self.taking_state.replace(true) {
            return;
        }
        struct Reset<'a>(&'a Cell<bool>);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _reset = Reset(&self.taking_state);
        batch(|| {
            for _ in 0..16 {
                let state = self.session.settled_state();
                if self.st.borrow().ptr_eq(&state) {
                    break;
                }
                self.take_state(state);
            }
        });
    }

    /// Renders `state`: the blocks when the document changed, the
    /// decorations, the selection; reports the changes.
    pub(crate) fn take_state(&self, state: EditorState) {
        self.settle_composition();
        let old = std::mem::replace(&mut *self.st.borrow_mut(), state.clone());
        let doc_changed = !old.doc().ptr_eq(state.doc());
        if doc_changed {
            let replaced_whole =
                old.doc().content().child_count() > 0 && !shares_any_block(old.doc(), state.doc());
            self.sync_tree(&state);
            let mut anchor_state = self.reading_anchor.get();
            if replaced_whole {
                anchor_state.anchor = None;
                anchor_state.skip = true;
                self.reading_anchor.set(anchor_state);
            } else if anchor_state
                .anchor
                .is_some_and(|a| self.mounted_origin_y(a.id).is_none())
            {
                anchor_state.anchor = self.pick_reading_anchor(self.scrolled.get());
                self.reading_anchor.set(anchor_state);
            }
            self.doc_rev.update(|r| *r += 1);
        }
        if self.sync_decorations(&state) {
            self.deco_rev.update(|r| *r += 1);
        }
        self.sync_suggesting(&state);
        let selection_changed = doc_changed || !same_selection(&old, &state);
        let own = self
            .own_state
            .borrow_mut()
            .take()
            .is_some_and(|own| own.doc().ptr_eq(state.doc()) && same_selection(&own, &state));
        let ended = selection_changed && self.composition_moved(&state);
        if selection_changed {
            if doc_changed {
                // Boxes found for the old content are not reused.
                self.sel_rects.borrow_mut().keys.clear();
            }
            self.sel_rev.update(|r| *r += 1);
            self.sync_active_blocks();
            self.sync_selection_rects();
            self.sync_node_selection(&state);
            self.touch_follow();
            if !own {
                self.resync_sink();
            }
        }
        // The press that ends a composition shows the caret where it lands, not
        // where the commit leaves it.
        if state.scroll_to_selection() != old.scroll_to_selection() && !self.held_press.is_held() {
            self.request_scroll(ScrollTarget::Selection);
        }
        if doc_changed {
            self.cx.emit(RichEditorEvent::Change(RichEditorChange {
                revision: state.revision(),
            }));
        }
        if selection_changed {
            self.cx
                .emit(RichEditorEvent::SelectionChange(RichEditorSelection::of(
                    &state,
                )));
        }
        // The timer is not made again for every key of a composition.
        if self.sink.borrow().composing {
            self.blink.set(true);
        } else {
            self.restart_blink();
        }
        // Last, as `composition_changed` reports it: an observer can unmount
        // the editor.
        if ended {
            self.cx.emit(RichEditorEvent::CompositionChange(false));
        }
    }

    // The tree of blocks.

    /// Gives the blocks of `state`'s document their ids: a block keeps its
    /// id while it is the same node, or the node at its index with its
    /// type, so a changed block patches its views rather than making them
    /// again.
    fn sync_tree(&self, state: &EditorState) {
        let mut tree = self.tree.borrow_mut();
        let mut geo = self.geo.borrow_mut();
        let views = self.node_views.borrow();
        sync_blocks(&mut tree, &mut geo, &views, state.doc());
    }

    pub(crate) fn block_pos(&self, id: u64) -> Option<usize> {
        self.tree.borrow().pos(id)
    }

    /// The fold of the `details` block `id`: whether its content shows,
    /// starting as `initial` says. The view keeps it, so folding is not an
    /// edit; a block that goes away and comes back (a long document's
    /// window) comes back as it was.
    pub(crate) fn details_open(&self, id: u64, initial: impl FnOnce() -> bool) -> Signal<bool> {
        let mut folds = self.details.borrow_mut();
        if let Some(open) = folds.get(&id) {
            return *open;
        }
        // The fold outlives the block that made it: a folded block's
        // content, a block inside one, unmounts while the fold stays.
        let open = self.scroll_owner.run(|| signal(initial()));
        folds.insert(id, open);
        open
    }

    /// The content of the closed `details` blocks: the ranges of the
    /// document that are not drawn.
    fn hidden_ranges(&self) -> Vec<Hidden> {
        let folds = self.details.borrow();
        if folds.is_empty() {
            return Vec::new();
        }
        let tree = self.tree.borrow();
        let mut hidden = Vec::new();
        for (id, open) in folds.iter() {
            if open.get_untracked() {
                continue;
            }
            if let Some(range) = details_span(&tree, *id) {
                hidden.push(range);
            }
        }
        hidden
    }

    /// `from`..`to` of `doc` moved out of content that is not drawn, when
    /// either end is in it: to the end of the outermost closed block's
    /// summary line, which is drawn. `mapping` carries the ranges into
    /// `doc` when it is a transaction's document.
    pub(crate) fn visible_selection(
        &self,
        doc: &Node,
        from: usize,
        to: usize,
        mapping: Option<&Mapping>,
    ) -> Option<Selection> {
        let mut hidden = self.hidden_ranges();
        if hidden.is_empty() {
            return None;
        }
        if let Some(mapping) = mapping {
            hidden = hidden.iter().map(|range| range.mapped(mapping)).collect();
        }
        escape(doc, &hidden, from, to)
    }

    /// Whether block `id` is selected (a node selection holds it) and
    /// focused, kept up to date by `sync_active_blocks`. One signal per
    /// block, watched once, by the block's view: whatever else in it needs
    /// the state shares the block's.
    pub(crate) fn watch_block(&self, id: u64) -> ReadSignal<(bool, bool)> {
        let sig = {
            let mut ab = self.active_blocks.borrow_mut();
            let init = (ab.selected == Some(id), ab.focused.contains(&id));
            let sig = signal(init);
            let old = ab.signals.insert(id, sig);
            // A second watch would take the first one's place, and its
            // watchers would no longer follow the block.
            debug_assert!(old.is_none(), "block {id} is watched twice");
            sig
        };
        let active = self.active_blocks.clone();
        cleanup(move || {
            active.borrow_mut().signals.remove(&id);
        });
        sig.read_only()
    }

    pub(crate) fn sync_active_blocks(&self) {
        let (new_selected, new_focused, sel_pos) = {
            let state = self.st.borrow();
            let tree = self.tree.borrow();
            let sel = state.selection();
            let sel_pos = sel.as_node().map(|_| sel.from());
            let new_selected = sel_pos.and_then(|pos| tree.id_at(pos));
            let mut new_focused = rustc_hash::FxHashSet::default();
            if self.focused.get_untracked() && self.props.editable.get_untracked() {
                let (from, to) = (sel.from(), sel.to());
                let doc = state.doc();
                let mode = self.props.focus_mode.get_untracked();
                focused_blocks_in(doc, &tree, from, to, mode.as_deref(), &mut new_focused);
            }
            (new_selected, new_focused, sel_pos)
        };
        self.node_sel_pos.set(sel_pos);
        let updates: Vec<(Signal<BlockActive>, BlockActive)> = {
            let mut ab = self.active_blocks.borrow_mut();
            if ab.selected == new_selected && ab.focused == new_focused {
                return;
            }
            let mut dirty = rustc_hash::FxHashSet::default();
            if ab.selected != new_selected {
                dirty.extend(ab.selected);
                dirty.extend(new_selected);
            }
            for &id in ab.focused.symmetric_difference(&new_focused) {
                dirty.insert(id);
            }
            ab.selected = new_selected;
            ab.focused = new_focused;
            dirty
                .into_iter()
                .filter_map(|id| {
                    let sig = *ab.signals.get(&id)?;
                    Some((sig, (ab.selected == Some(id), ab.focused.contains(&id))))
                })
                .collect()
        };
        for (sig, state) in updates {
            sig.set(state);
        }
    }

    pub(crate) fn text_selection_range(&self) -> Option<(usize, usize)> {
        let state = self.st.borrow();
        let s = state.selection();
        let (from, to) = (s.from(), s.to());
        (from < to && s.as_node().is_none() && s.as_custom::<CellSelection>().is_none())
            .then_some((from, to))
    }

    pub(crate) fn watch_selection_rects(&self, id: u64) -> ReadSignal<Vec<Bounds<Points>>> {
        let init = self
            .text_selection_range()
            .map(|(from, to)| self.geo.borrow().text_range_rects(id, from, to))
            .unwrap_or_default();
        let sig = signal(init.clone());
        {
            let mut sr = self.sel_rects.borrow_mut();
            if !init.is_empty() {
                sr.active.insert(id);
            }
            sr.signals.insert(id, sig);
        }
        let rects = self.sel_rects.clone();
        cleanup(move || {
            let mut sr = rects.borrow_mut();
            sr.signals.remove(&id);
            sr.active.remove(&id);
            sr.keys.remove(&id);
        });
        sig.read_only()
    }

    pub(crate) fn sync_selection_rects(&self) {
        let Some((from, to)) = self.text_selection_range() else {
            let cleared: Vec<Signal<Vec<Bounds<Points>>>> = {
                let mut sr = self.sel_rects.borrow_mut();
                if sr.active.is_empty() {
                    return;
                }
                sr.keys.clear();
                let active = std::mem::take(&mut sr.active);
                active
                    .into_iter()
                    .filter_map(|id| sr.signals.get(&id).copied())
                    .collect()
            };
            for sig in cleared {
                sig.set(Vec::new());
            }
            return;
        };
        let updates: Vec<(Signal<BlockRects>, BlockRects)> = {
            let geo = self.geo.borrow();
            let mut sr = self.sel_rects.borrow_mut();
            let SelRects {
                signals,
                active,
                keys,
            } = &mut *sr;
            selection_rect_updates(&geo, from, to, active, keys, |id| signals.contains_key(&id))
                .into_iter()
                .filter_map(|(id, rects)| Some((*signals.get(&id)?, rects)))
                .collect()
        };
        for (sig, rects) in updates {
            sig.set(rects);
        }
    }

    pub(crate) fn refresh_block_selection_rects(&self, id: u64) {
        let Some((from, to)) = self.text_selection_range() else {
            return;
        };
        let rects = self.geo.borrow().text_range_rects(id, from, to);
        let sig = {
            let mut sr = self.sel_rects.borrow_mut();
            sr.keys.remove(&id);
            let was_active = sr.active.contains(&id);
            if rects.is_empty() && !was_active {
                return;
            }
            if rects.is_empty() {
                sr.active.remove(&id);
            } else {
                sr.active.insert(id);
            }
            sr.signals.get(&id).copied()
        };
        if let Some(sig) = sig {
            sig.set(rects);
        }
    }

    /// The plugins' decorations of `state`: whether they changed. A
    /// plugin that hands out the set it keeps gives the same one while
    /// it is unchanged, which compares by identity; sets are cheap to
    /// clone, so nothing is copied per decoration.
    fn sync_decorations(&self, state: &EditorState) -> bool {
        let all: Vec<DecorationSet> = state
            .plugins()
            .iter()
            .filter_map(|plugin| plugin.decorations(state))
            .filter(|set| !set.is_empty())
            .collect();
        let mut current = self.decorations.borrow_mut();
        if *current == all {
            return false;
        }
        *current = all;
        true
    }

    /// Tells the sink when the app's list for a suggestion opens or closes.
    /// On iOS a touch has the last word corrected, and while the list shows
    /// the touch may choose from it: the corrected word is another query,
    /// and the row under the finger may be gone.
    fn sync_suggesting(&self, state: &EditorState) {
        if os() != Os::Ios {
            return;
        }
        let shows = state.any_plugin_state(|suggestion: &SuggestionState| suggestion.open);
        if std::mem::replace(&mut self.sink.borrow_mut().suggesting, shows) != shows {
            self.input.__correct_on_press(!shows);
        }
    }

    /// Tells node views a node selection took or left their node.
    fn sync_node_selection(&self, state: &EditorState) {
        let now = state
            .selection()
            .as_node()
            .map(|n| (state.selection().from(), n.node().clone()));
        let mut selected = self.selected.borrow_mut();
        let same = match (&*selected, &now) {
            (Some((a, x)), Some((b, y))) => a == b && x.ptr_eq(y),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if let Some((_, node)) = selected.take()
            && let Some(view) = self.node_view(node.ty().name())
        {
            view.deselect();
        }
        if let Some((_, node)) = &now
            && let Some(view) = self.node_view(node.ty().name())
        {
            view.select();
        }
        *selected = now;
    }

    /// The node view of type `name`: the session's, else a plugin's.
    pub(crate) fn node_view(&self, name: &str) -> Option<Arc<dyn NodeView>> {
        if let Some(view) = self.node_views.borrow().get(name) {
            return Some(view.clone());
        }
        let state = self.st.borrow();
        for plugin in state.plugins() {
            for (n, factory) in plugin.node_views() {
                if n == name
                    && let Some(view) = factory.downcast_ref::<Arc<dyn NodeView>>()
                {
                    return Some(view.clone());
                }
            }
        }
        None
    }

    /// The decorations over `from..to`.
    pub(crate) fn decorations_in(&self, from: usize, to: usize) -> Vec<Decoration> {
        self.decorations
            .borrow()
            .iter()
            .flat_map(|set| set.find(Some(from), Some(to)))
            .cloned()
            .collect()
    }

    // Committing.

    pub(crate) fn dispatch(&self, tr: Transaction) {
        let tr = self.keep_selection_in_view(tr);
        self.dispatch_own(tr);
    }

    /// Dispatches the view's own `tr` as it is, noting the state it leaves
    /// (`own_state`) when that is its alone: not when a listener dispatched
    /// in answer to it, nor when the app commits it later (its own
    /// `dispatchTransaction`). Whether the session took it.
    pub(crate) fn dispatch_own(&self, tr: Transaction) -> bool {
        self.dispatch_let_through(tr).is_some()
    }

    /// [`Self::dispatch_own`], and whether a plugin's filter let `tr`
    /// through. `None` when the session did not take it.
    fn dispatch_let_through(&self, tr: Transaction) -> Option<bool> {
        self.notices.store(0, Ordering::Relaxed);
        let through = match self.session.try_dispatch(tr) {
            Ok(through) => through,
            Err(e) => {
                log::warn!("RichEditor: a transaction was refused: {e}");
                return None;
            }
        };
        let own = self.notices.load(Ordering::Relaxed) == 1;
        *self.own_state.borrow_mut() = own.then(|| self.session.settled_state());
        Some(through)
    }

    /// `tr` with its selection moved out of content that is not drawn (a
    /// closed `details`), when any end of it lands there.
    fn keep_selection_in_view(&self, mut tr: Transaction) -> Transaction {
        let selection = tr.selection();
        let doc = tr.doc().clone();
        let Some(fixed) =
            self.visible_selection(&doc, selection.from(), selection.to(), Some(&tr.mapping))
        else {
            return tr;
        };
        tr.set_selection(fixed);
        tr
    }

    /// Subscribes the caller to session state notifications without exposing
    /// the raw signal.
    pub(super) fn track_notified(&self) {
        self.notified.get();
    }

    /// Whether the app lets the user edit, whatever the plugins say.
    fn lets_edit(&self) -> bool {
        self.props.editable.get_untracked() && self.session.is_editable()
    }

    /// Whether the document can be edited: the prop and every plugin.
    pub(crate) fn editable(&self) -> bool {
        if !self.lets_edit() {
            return false;
        }
        let state = self.session.settled_state();
        state
            .plugins()
            .iter()
            .all(|p| p.editable(&state) != Some(false))
    }

    /// Asks each plugin's hook in turn until one handles the event,
    /// dispatching what it does.
    fn some_hook(
        &self,
        state: &EditorState,
        hook: impl Fn(&Plugin, &mut dyn FnMut(Transaction)) -> bool,
    ) -> bool {
        let mut trs = Vec::new();
        let handled = state
            .plugins()
            .iter()
            .any(|p| hook(p, &mut |tr| trs.push(tr)));
        for tr in trs {
            self.dispatch(tr);
        }
        handled
    }

    // Text.

    /// Text typed at the selection: the plugins' `handle_text_input`
    /// first (input rules), then inserted with the stored marks.
    pub(crate) fn text_input(&self, text: &str, composed: bool) {
        if text.is_empty() || !self.editable() {
            return;
        }
        let state = self.session.state();
        // At a gap cursor, the default textblock comes first (as
        // prosemirror-gapcursor's `beforeinput`), then the text.
        if state.selection().is_gap_cursor() {
            if let Some(mut tr) = fill_gap(&state) {
                tr.insert_text(text, None, None);
                tr.set_origin(TransactionOrigin::Input);
                tr.scroll_into_view();
                self.dispatch(tr);
            }
            return;
        }
        let (from, to) = (state.selection().from(), state.selection().to());
        if self.some_hook(&state, |p, d| {
            p.handle_text_input(&state, from, to, text, d)
        }) {
            return;
        }
        let mut tr = state.tr();
        tr.insert_text(text, None, None);
        tr.set_origin(TransactionOrigin::Input);
        tr.scroll_into_view();
        if composed && let Some(composition) = &self.sink.borrow().composition {
            tr.set_meta("composition", Value::from(composition.id));
        }
        self.note_typed_later(&tr);
        self.dispatch(tr);
    }

    /// The sink's text changed: what was deleted and typed since.
    pub(crate) fn sink_changed(&self, text: &str) {
        let ended = {
            let mut sink = self.sink.borrow_mut();
            sink.pointer_ends.clear();
            // A composition the app's change ended, committed by the platform
            // after all: in the text it held, or in the value set since.
            sink.dropped
                .take()
                .filter(|dropped| {
                    dropped.open
                        || text == dropped.held
                        || text.strip_suffix(dropped.last.as_str()) == Some(sink.text.as_str())
                })
                .map(|dropped| {
                    let since = dropped.since(text, &sink.emptied, &sink.text);
                    // Between brackets the input method typed, the sink's
                    // caret stands before what follows it.
                    let caret = text
                        .strip_suffix(&*dropped.after)
                        .filter(|_| !dropped.after.is_empty())
                        .map(str::len);
                    (since, dropped.open.then_some(caret))
                })
        };
        if let Some((since, kept)) = ended {
            // Its text is not typed: the document had it as the app changed
            // it. Only what the user typed since is.
            let mut sink = self.sink.borrow_mut();
            text.clone_into(&mut sink.text);
            sink.caret = kept.flatten();
            sink.emptied.clear();
            drop(sink);
            self.sink_value.set(text.to_owned());
            // The commit made the value set as the composition was dropped
            // stale: the platform holds `text`. Emptied now, the next
            // composition can start before the platform hears of it, and its
            // commit would bring `text` along.
            if kept.is_none() {
                self.empty_sink();
            }
            return self.text_input(since, false);
        }
        if !self.sink.borrow().composing {
            return self.sink_edited(text);
        }
        let waiting = {
            let mut sink = self.sink.borrow_mut();
            sink.rebase_composition(text);
            sink.emptied.clear();
            sink.deletion = None;
            sink.replacement = None;
            sink.composition.as_mut().and_then(|composition| {
                composition.platform = text.to_owned();
                composition.set = None;
                composition.start = composition.marked_at;
                composition.ahead = false;
                composition.waiting = composition.apart;
                composition.apart.then_some(composition.id)
            })
        };
        self.sink_value.set(text.to_owned());
        let Some(id) = waiting else {
            return self.compose(text);
        };
        // A commit where the composed text is reported apart: it takes the
        // composed text's place, or goes before what is composed next. The
        // composition's end or change says which and follows at once;
        // without one, the same text is composed again after it. On Windows
        // one always comes, and a wait that ran out first, on a busy machine,
        // would show the commit beside what it replaces.
        if os() == Os::Windows {
            return;
        }
        let rv = self.clone();
        let wait = self.scroll_owner.run(|| {
            set_timeout(SINK_TEXT_WAIT, move || {
                let text = {
                    let sink = rv.sink.borrow();
                    let composition = sink.composition.as_ref();
                    composition
                        .filter(|c| sink.composing && c.waiting && c.id == id)
                        .and_then(Composition::text)
                };
                if let Some(text) = text {
                    rv.compose(&text);
                }
            })
        });
        if let Some(old) = self.composed.commit_wait.borrow_mut().replace(wait) {
            old.cancel();
        }
    }

    /// The sink reads `text` while an input method composes: what changed is
    /// the document's as anyone reads it, in the composition's undo step.
    /// Input rules wait for the end ([`Self::composed_rules`]).
    ///
    /// The document itself does not change with every key: an edit costs
    /// more than drawing the text. It takes the text when the app changes
    /// it and when the composition ends. Until then the app hears only that
    /// an empty editor is not empty any more, or is again (a Send button's
    /// state).
    fn compose(&self, text: &str) {
        if self.settle_composition() {
            // The change that took it in may have ended the composition.
            self.sync_state();
        }
        if !self.compose_over(text) {
            self.compose_now(text);
        }
    }

    /// What `text` changes in the sink's: the text before the caret and
    /// after it that goes, and what comes in its place.
    fn composed_change(&self, text: &str) -> (String, String, SinkEdit) {
        let sink = self.sink.borrow();
        let caret = sink.caret.unwrap_or(sink.text.len());
        let edit = sink_edit(&sink.text, caret, text);
        let (before, after) = deleted_text(&sink.text, caret, text, &edit);
        (before.to_owned(), after.to_owned(), edit)
    }

    /// [`Self::compose`], drawing the change over the document. False where
    /// it has to be an edit.
    fn compose_over(&self, text: &str) -> bool {
        let (before, after, edit) = self.composed_change(text);
        if (before.is_empty() && after.is_empty() && edit.inserted.is_empty())
            || edit.inserted.contains('\n')
        {
            return false;
        }
        let state = self.session.settled_state();
        // What stays between the change and the caret is drawn as it is.
        let (gone, drawn) = replacement(&before, &after, &edit.inserted);
        // The next key of a composition changes the same place.
        let known = {
            let mut sink = self.sink.borrow_mut();
            sink.composition.as_mut().and_then(|c| {
                c.pending.take_if(|p| {
                    let at = &p.place;
                    (at.before == before && at.after == after && at.gone == gone)
                        && at.state.ptr_eq(&state)
                        && self.lets_edit()
                        && !edit.inserted.is_empty()
                })
            })
        };
        let first = known.is_none() && !self.session.has_composed();
        let (place, known) = match known {
            Some(Pending {
                text,
                start,
                caret,
                len,
                node,
                place,
            }) => (place, Some((text, start, caret, len, node))),
            None => match self.composed_place(state, before, after, gone) {
                Some(place) => (place, None),
                None => return false,
            },
        };
        // Its last text deleted, an empty block is drawn as one.
        if drawn.is_empty()
            && let Some((at, size)) = &place.at
            && at.over.to - at.over.from == *size
        {
            return false;
        }
        let blank = first && place.state.doc().is_blank();
        let node = (!drawn.is_empty()).then(|| {
            let schema = place.state.schema();
            schema.text(drawn, place.marks.clone())
        });
        let len = utf16_len(drawn);
        let mut sink = self.sink.borrow_mut();
        let restores = sink.restores(&place.before, &place.after, &edit.inserted);
        let Some(composition) = &mut sink.composition else {
            return false;
        };
        let composed = ComposedEdit {
            before: place.before.clone(),
            after: place.after.clone(),
            text: edit.inserted,
            composition: composition.id,
            restores,
        };
        let start = edit.caret - composed.text.len();
        if !self.session.compose(&place.state, composed) {
            // Another thread changed the state meanwhile, and may have taken
            // in the text composed before.
            if let Some((text, start, caret, len, node)) = known {
                composition.pending = Some(Pending {
                    text,
                    start,
                    caret,
                    len,
                    node,
                    place,
                });
            }
            return false;
        }
        composition.held = false;
        composition.pending = Some(Pending {
            text: text.to_owned(),
            start,
            caret: edit.caret,
            len,
            node,
            place,
        });
        drop(sink);
        if !self.blink.get_untracked() {
            self.blink.set(true);
        }
        self.show_composition();
        if blank {
            self.tell_composed();
        }
        true
    }

    /// Where in `state` a composed text goes in place of the text `before`
    /// the caret and `after` it, of which it replaces the first `gone` units.
    /// `None` where only an edit can put it.
    fn composed_place(
        &self,
        state: EditorState,
        before: String,
        after: String,
        gone: usize,
    ) -> Option<ComposedPlace> {
        if !self.editable() {
            return None;
        }
        let typed = before.is_empty() && after.is_empty();
        let selection = typed.then(|| selected_text(&state));
        let (from, to) = match &selection {
            Some(selection) => (selection.from(), selection.to()),
            None => {
                let (from, _) = caret_text_range(&state, &before, &after)?;
                (from, from + gone)
            }
        };
        let start = state.doc().resolve(from).ok()?;
        // As `Transaction::insert_text` picks them.
        let marks = match state.stored_marks() {
            Some(marks) => marks.to_vec(),
            None if from == to => start.marks(),
            None => start
                .marks_across(&state.doc().resolve(to).ok()?)
                .unwrap_or_default(),
        };
        // Over a selection, which stays until the commit: at its head. Drawn
        // in place of the selected text, that text would be laid out again.
        let at = match &selection {
            Some(selection) => self
                .composed_at(selection.resolved_head(), 0)
                .map(|(at, size)| (ComposedAt { from, to, ..at }, size)),
            None => self.composed_at(&start, to - from),
        };
        Some(ComposedPlace {
            at,
            marks,
            before,
            after,
            gone,
            state,
        })
    }

    /// Where a composed text is drawn over `len` of the text at `start`, and
    /// the size of its textblock's content.
    fn composed_at(
        &self,
        start: &crate::rich_editor::model::ResolvedPos,
        len: usize,
    ) -> Option<(ComposedAt, usize)> {
        let block = start.parent();
        if start.depth == 0 || !block.inline_content() {
            return None;
        }
        let at = ComposedAt {
            block: self.tree.borrow().id_at(start.before(start.depth))?,
            over: ComposedOver {
                from: start.parent_offset,
                to: start.parent_offset + len,
                len: 0,
            },
            from: start.pos,
            to: start.pos + len,
        };
        Some((at, block.content().size()))
    }

    /// The document changed beside what an input method composes, which goes
    /// on in it.
    fn follow_composition(&self) {
        let pending = {
            let mut sink = self.sink.borrow_mut();
            let composition = sink.composition.as_mut();
            composition.and_then(|c| c.pending.take())
        };
        let Some(mut pending) = pending else {
            return;
        };
        let state = self.session.settled_state();
        let ComposedPlace {
            before,
            after,
            gone,
            ..
        } = pending.place;
        let place = self.composed_place(state, before, after, gone);
        let mut sink = self.sink.borrow_mut();
        let Some(composition) = &mut sink.composition else {
            return;
        };
        let Some(place) = place else {
            // Made as an edit when the composition ends.
            composition.held = true;
            drop(sink);
            self.session.drop_composed();
            return;
        };
        if let Some(text) = pending.node.as_ref().and_then(Node::text) {
            let schema = place.state.schema();
            pending.node = Some(schema.text(text, place.marks.clone()));
        }
        composition.pending = Some(Pending { place, ..pending });
    }

    /// The document as the app reads it is not empty any more, or is again,
    /// and no transaction says so.
    fn tell_composed(&self) {
        let revision = self.session.tell_composed(self.composed.subscription.get());
        self.cx
            .emit(RichEditorEvent::Change(RichEditorChange { revision }));
    }

    /// The document took in what was drawn over it: a change of the app's
    /// did, or a plugin's filter refused it. Whether there was any.
    fn settle_composition(&self) -> bool {
        let mut sink = self.sink.borrow_mut();
        let sink = &mut *sink;
        let Some(composition) = &mut sink.composition else {
            return false;
        };
        if composition.pending.is_none() || self.session.has_composed() {
            return false;
        }
        let Some(pending) = composition.pending.take() else {
            return false;
        };
        match self.session.take_settled() {
            Some(settled) => {
                let place = &pending.place;
                let restores = sink.restores(&place.before, &place.after, pending.inserted());
                let drawn = pending.node.as_ref().and_then(Node::text);
                let end = pending.start + drawn.map_or(0, str::len);
                sink.composed(
                    &pending.text,
                    (pending.start, end, pending.caret),
                    settled,
                    place.replaces(),
                    restores.is_some(),
                );
            }
            None => composition.held = true,
        }
        true
    }

    /// The document takes in what is drawn over it, for what works on it
    /// with the positions of what is drawn (a drag, a drop).
    pub(super) fn settle_drawn(&self) {
        if self.session.has_composed() {
            self.session.settle();
            self.settle_composition();
            self.sync_state();
        }
    }

    /// [`Self::compose`], as an edit of the document. At the composition's
    /// end the plugins' `handle_text_input` (input rules) is asked first when
    /// the document has nothing of it yet, as for typed text: whether they
    /// were.
    fn compose_now(&self, text: &str) -> bool {
        if !self.editable() {
            // Composed while it could be edited: it stays.
            self.settle_drawn();
        }
        if self.settle_composition() {
            self.sync_state();
        }
        let mut emptied = false;
        if self.session.drop_composed()
            && let Some(composition) = &mut self.sink.borrow_mut().composition
        {
            composition.pending = None;
            emptied = self.st.borrow().doc().is_blank();
        }
        let (before, after, edit) = self.composed_change(text);
        let changes = !(before.is_empty() && after.is_empty() && edit.inserted.is_empty());
        let state = self.session.state();
        let typed = changes && !edit.inserted.is_empty() && !edit.inserted.contains('\n');
        let ends = {
            let sink = self.sink.borrow();
            let composition = sink.composition.as_ref();
            !sink.composing && composition.is_some_and(|c| c.typed_at.is_none())
        };
        let mut asked = false;
        if ends && typed && !state.selection().is_gap_cursor() && self.editable() {
            let selection = state.selection();
            let change = match before.is_empty() && after.is_empty() {
                true => Some((selection.from(), selection.to(), &*edit.inserted)),
                false => caret_text_range(&state, &before, &after).map(|(from, _)| {
                    let (before, text) = changed_text(&before, &after, &edit.inserted);
                    (from, from + utf16_len(before) + utf16_len(&after), text)
                }),
            };
            if let Some((from, to, new)) = change {
                asked = true;
                if !new.is_empty()
                    && self.some_hook(&state, |p, d| p.handle_text_input(&state, from, to, new, d))
                {
                    // Theirs: none of it goes in.
                    let mut sink = self.sink.borrow_mut();
                    text.clone_into(&mut sink.text);
                    sink.caret = (edit.caret < text.len()).then_some(edit.caret);
                    sink.reported = None;
                    sink.expect_caret(utf16_len(&text[..edit.caret]));
                    if let Some(composition) = &mut sink.composition {
                        composition.held = false;
                    }
                    drop(sink);
                    self.sync_state();
                    self.show_composition();
                    if emptied && self.st.borrow().doc().is_blank() {
                        self.tell_composed();
                    }
                    return true;
                }
            }
        }
        // A line break is the Enter key's, once the composition has ended.
        let id = self.sink.borrow().composition.as_ref().map(|c| c.id);
        let restores = self.sink.borrow().restores(&before, &after, &edit.inserted);
        let restored = restores.is_some();
        let over = replaced(&state, &before, &after);
        let start = edit.caret - edit.inserted.len();
        let end = start + replacement(&before, &after, &edit.inserted).1.len();
        let mut composed = id
            .filter(|_| changes && !edit.inserted.contains('\n') && self.editable())
            .map(|composition| ComposedEdit {
                before,
                after,
                text: edit.inserted.clone(),
                composition,
                restores,
            });
        let tr = composed
            .as_ref()
            .and_then(|edit| composed_transaction(&state, edit));
        {
            let mut sink = self.sink.borrow_mut();
            let Some(composition) = &mut sink.composition else {
                return asked;
            };
            composition.held = changes && tr.is_none();
        }
        if let Some(tr) = tr {
            self.note_typed_later(&tr);
            let mut place = (tr.doc().clone(), tr.selection().head());
            let mut through = self.dispatch_let_through(self.keep_selection_in_view(tr));
            // No room for what it replaced: its own text goes all the same.
            if through == Some(false)
                && let Some(edit) = &mut composed
                && edit.restores.take().is_some()
                && let Some(tr) = composed_transaction(&state, edit)
            {
                place = (tr.doc().clone(), tr.selection().head());
                through = self.dispatch_let_through(self.keep_selection_in_view(tr));
            }
            // Refused (a character limit), the sink stays what the document
            // has of it, and the next text brings the whole.
            if through == Some(true) {
                // With what plugins appended. Else the app commits it later,
                // or a listener changed the document since.
                let place = match &*self.own_state.borrow() {
                    Some(own) if !own.doc().ptr_eq(state.doc()) => {
                        (own.doc().clone(), own.selection().head())
                    }
                    _ => place,
                };
                self.sink.borrow_mut().composed(
                    text,
                    (start, end, edit.caret),
                    place,
                    over,
                    restored,
                );
            }
            self.sync_state();
        }
        self.show_composition();
        if emptied && self.st.borrow().doc().is_blank() {
            self.tell_composed();
        }
        asked
    }

    /// Notes what `tr`, typed text, makes of the document where the app
    /// commits it, maybe later ([`Sink::typed_later`]).
    fn note_typed_later(&self, tr: &Transaction) {
        if self.session.has_dispatch_transaction() {
            let place = (tr.doc().clone(), tr.selection().head());
            self.sink.borrow_mut().typed_later = Some(place);
        }
    }

    /// The composition ended with its text in the document already, as the app
    /// changed something meanwhile: the plugins' `handle_text_input` (input
    /// rules) hears what it typed, as ProseMirror's rules run at
    /// `compositionend`.
    fn composed_rules(&self) {
        let (read, kept) = {
            let sink = self.sink.borrow();
            let composition = sink.composition.as_ref();
            let read = composition.and_then(|c| sink.before_caret().get(c.typed_at?..));
            let kept = composition.map_or(0, |c| c.kept);
            (read.unwrap_or_default().to_owned(), kept)
        };
        let (typed, kept) = read.split_at(read.len().saturating_sub(kept));
        if typed.is_empty() || !self.editable() {
            return;
        }
        let state = self.session.state();
        let Some((from, to)) = caret_text_range(&state, &read, "") else {
            return;
        };
        let to = to - utf16_len(kept);
        let mut trs = Vec::new();
        let handled = state
            .plugins()
            .iter()
            .any(|p| p.handle_text_input(&state, from, to, typed, &mut |tr| trs.push(tr)));
        // Taken, and nothing put in: it goes out again.
        if handled && trs.is_empty() {
            let mut tr = state.tr();
            let replaced = self.sink.borrow().restores(&read, "", "");
            let restored = replaced.and_then(|was| restore(&mut tr, from, to, &was.0));
            if restored.is_some() || tr.delete(from, to).is_ok() {
                tr.set_origin(TransactionOrigin::Input);
                if let Some(composition) = &self.sink.borrow().composition {
                    tr.set_meta("composition", Value::from(composition.id));
                }
                trs.push(tr);
            }
        }
        // A rule inserts the typed text as a step of its own, to undo apart
        // from what it makes of it. The composition's own steps are that.
        if trs.len() > 1 && trs[0].doc() == state.doc() {
            trs.remove(0);
        }
        for tr in trs {
            self.dispatch(tr);
        }
        self.sync_state();
    }

    /// Applies the sink's `text`: what was deleted and typed since, at the
    /// place in it the editor's caret stands for.
    fn sink_edited(&self, text: &str) {
        let holds_context = sink_holds_context();
        let (edit, replaced, composed, astray) = {
            let mut sink = self.sink.borrow_mut();
            // What the sink was set to when emptied: nothing, or on iOS the
            // text before the caret.
            let set = std::mem::take(&mut sink.text);
            // Where the editor's caret stands in what was set: the end,
            // unless the platform moved the sink's own caret since
            // (`follow_sink_caret`, the keyboard's trackpad).
            let set_caret = sink.caret.take().unwrap_or(set.len());
            let emptied = std::mem::take(&mut sink.emptied);
            // A deletion the platform said it makes, where it makes it: read
            // against the text it held, the value set or, when it dropped
            // that, one of the texts it may still hold.
            let exact = sink.deletion.take().and_then(|range| {
                // What each Backspace replayed is judged in: the sink can
                // start inside a cluster of it.
                let document = self.text_before_caret();
                let document = document.as_deref();
                exact_deletion(&set, set_caret, range, text, document).or_else(|| {
                    emptied
                        .iter()
                        .rev()
                        .find_map(|old| exact_deletion(old, old.len(), range, text, document))
                })
            });
            // A replacement the platform said it makes (a correction), which
            // the text bears out: made in the value set, which it held.
            let set_replaced = sink
                .replacement
                .take()
                .is_some_and(|(range, with)| is_replacement(&set, range, &with, text));
            if let Some((edit, aligned)) = exact {
                sink.reported = None;
                sink.text = text.to_owned();
                sink.expect_caret(utf16_len(&text[..edit.caret]));
                sink.caret = (edit.caret < text.len()).then_some(edit.caret);
                sink.editing = holds_context;
                (edit, None, sink.composition.is_some(), !aligned)
            } else {
                let set_prefix = common_prefix(&set, text);
                // The platform dropped the latest value set: the text still
                // extends a prior text it held (either what it last reported or
                // an intermediate context value it already applied before a
                // subsequent `empty_sink`), at least as far as it extends the
                // latest value set. A text equal to what it held was typed
                // again into the emptied sink: platforms report each edit, so
                // an edit to the text the platform kept would show. Linux
                // reports the edits made before it is idle as one: there, the
                // text deleted and typed again before the empty value arrives
                // reads the same, and is inserted a second time. Not a
                // replacement the platform said it made in the value set: a
                // correction at its start ("i" to "I") extends an empty text
                // too.
                let matched = emptied
                    .into_iter()
                    .filter(|old| {
                        !set_replaced
                            && text != old
                            && text.starts_with(old.as_str())
                            && (old.len() > set_prefix || (set_prefix == 0 && old.is_empty()))
                    })
                    .max_by_key(String::len);
                let (base, caret) = match matched {
                    Some(old) => {
                        let len = old.len();
                        (old, len)
                    }
                    None => (set, set_caret),
                };
                let mut edit = sink_edit(&base, caret, text);
                // As the editor's Backspace deletes, so the keys replayed
                // take what the platform took: of a Tamil letter with its
                // vowel sign, the sign or both. Counted in the text before
                // the caret, which the sink can start inside a cluster of.
                if edit.backspaces > 0 {
                    let document = self.text_before_caret();
                    edit.backspaces = replayed_backspaces(&base, caret, &edit, document.as_deref());
                }
                // What a replacement replaces (autocorrect, a picked
                // suggestion), to find in the document.
                let replaced = (edit.backspaces + edit.deletes > 0 && !edit.inserted.is_empty())
                    .then(|| {
                        let (before, after) = deleted_text(&base, caret, text, &edit);
                        (before.to_owned(), after.to_owned())
                    });
                sink.reported = None;
                sink.text = text.to_owned();
                sink.expect_caret(utf16_len(&text[..edit.caret]));
                sink.caret = (edit.caret < text.len()).then_some(edit.caret);
                sink.editing = holds_context;
                (edit, replaced, sink.composition.is_some(), false)
            }
        };
        self.sink_value.set(text.to_owned());
        // Reported here, not in `text_input`: a soft keyboard's text reaches
        // the editor only through the sink, and `text_input` also takes the
        // app's own `insertText`, which is not the user typing.
        if !edit.inserted.is_empty() && !self.editable() {
            self.cx.emit(RichEditorEvent::ReadonlyInput);
        }
        let was_in_sink_edit = self.in_sink_edit.replace(true);
        struct ResetSinkEdit<'a>(&'a Cell<bool>, bool);
        impl Drop for ResetSinkEdit<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let sink_edit_guard = ResetSinkEdit(&self.in_sink_edit, was_in_sink_edit);
        let edit = match replaced {
            Some((before, after))
                if self.sink_replace(&before, &after, &edit.inserted, composed) =>
            {
                // Replaced as one: nothing is left to replay.
                SinkEdit {
                    backspaces: 0,
                    deletes: 0,
                    inserted: String::new(),
                    ..edit
                }
            }
            _ => edit,
        };
        for _ in 0..edit.backspaces {
            self.key(&KeyEvent::new("Backspace"));
        }
        for _ in 0..edit.deletes {
            self.key(&KeyEvent::new("Delete"));
        }
        let mut parts = edit.inserted.split('\n').peekable();
        while let Some(part) = parts.next() {
            for piece in typed_pieces(part, composed) {
                self.text_input(piece, composed);
            }
            if parts.peek().is_some() {
                self.key(&KeyEvent::new("Enter"));
            }
        }
        {
            let mut sink = self.sink.borrow_mut();
            sink.editing = false;
            if !sink.composing {
                sink.composition = None;
            }
        }
        self.refill_sink(astray);
        drop(sink_edit_guard);
        self.sync_state();
    }

    /// An edit of the sink is applied: the sink is set again when it no
    /// longer holds the text before the caret, or grew long.
    fn refill_sink(&self, astray: bool) {
        let context = self.sink_context();
        let refill = {
            let sink = self.sink.borrow();
            // On iOS the platform's text stays while it still ends with the
            // caret's (setting it again would stop a held Delete), unless the
            // edit went elsewhere (an input rule, a new block).
            // A deletion the platform made away from the editor's caret
            // (the two had parted) was made at the caret, where it shows:
            // the sink no longer holds what is before it.
            astray || sink.text.len() > SINK_LIMIT || sink_holds_context() && !sink.holds(&context)
        };
        if refill {
            self.empty_sink();
        }
    }

    /// A change of the sink that replaces its text `before` the caret and
    /// `after` it with `text` (autocorrect, a picked suggestion, an input
    /// method that rewrites the text it reads) goes in as one replacement of
    /// that text in the document, as ProseMirror applies a DOM text change
    /// (`readDOMChange`): the plugins' `handle_text_input` with its range
    /// (input rules), else `insert_text` over it, which keeps the marks of
    /// the text it replaces (`marks_across`). Replayed as Backspaces and
    /// typing, a bold word replaced whole would take the marks of the text
    /// before it. What both texts end with before the caret is not replaced
    /// ([`changed_text`]). False when the caret's textblock does not read the
    /// text the sink replaced there, or the new text breaks the line: the
    /// change is replayed then.
    fn sink_replace(&self, before: &str, after: &str, text: &str, composed: bool) -> bool {
        if text.contains('\n') || !self.editable() {
            return false;
        }
        let state = self.session.state();
        let Some((from, _)) = caret_text_range(&state, before, after) else {
            return false;
        };
        let (before, text) = changed_text(before, after, text);
        let to = from + utf16_len(before) + utf16_len(after);
        if !text.is_empty()
            && self.some_hook(&state, |p, d| {
                p.handle_text_input(&state, from, to, text, d)
            })
        {
            return true;
        }
        let mut tr = state.tr();
        insert_over(&mut tr, text, from, before, after);
        tr.set_origin(TransactionOrigin::Input);
        tr.scroll_into_view();
        if composed && let Some(composition) = &self.sink.borrow().composition {
            tr.set_meta("composition", Value::from(composition.id));
        }
        self.dispatch(tr);
        true
    }

    /// The sink's own caret moved to `selection` (UTF-16 offsets in its
    /// text): one the platform placed itself, without a key the editor
    /// hears (an input method that types "（）" and puts its caret between
    /// them). The editor's caret moves by as much, so what is typed next
    /// goes in where the caret is drawn. While an input method composes
    /// its caret is the composition's; a selection in the sink, a move past
    /// what the sink is known to hold (its text is reported after it) or
    /// across text the document does not show the same way is left alone,
    /// and so are the caret at the start of a deletion the platform
    /// announced ([`Sink::deletion`]) and the caret after a replacement it
    /// announced ([`Sink::replacement`]): the deletion's or replacement's
    /// text, which may come a turn later, puts it there.
    pub(crate) fn sink_selection(&self, selection: &nsh_core::element::Selection) {
        let wait = {
            let mut sink = self.sink.borrow_mut();
            sink.reported = None;
            let late = sink.edited_caret.take() == Some(selection.end as usize);
            sink.caret_seen = (!late).then_some(selection.end as usize);
            if sink.composing || selection.start != selection.end {
                return;
            }
            // The caret a deletion leaves, at the start of the range the
            // platform announced (`sink_key`): UIKit reports it before the
            // deletion's text, which the engine may take a turn later.
            // Followed, the editor's caret would step back over the text
            // about to go, and the deletion, made at the editor's caret
            // (`sink_edited`), would take the text before it ("abcd|" to
            // "ab|d").
            if sink
                .deletion
                .is_some_and(|(start, _)| start == selection.end as usize)
            {
                return;
            }
            // The caret a replacement leaves, after its text, comes before
            // that text in the same way. For a correction that shortens the
            // word it falls inside the old word: followed, the editor's caret
            // would step back into it, and the change, read at the editor's
            // caret, would leave it there ("helllo|" to "hell|o").
            if let Some(((start, _), text)) = &sink.replacement
                && start + utf16_len(text) == selection.end as usize
            {
                return;
            }
            // Where the editor's caret already stands for (typing at it), or
            // past what the sink holds: nothing to follow.
            let Some(to) = utf16_to_byte(&sink.text, selection.end as usize) else {
                return;
            };
            let end = selection.end as usize;
            let held = sink.text.encode_utf16().count();
            if end == held {
                sink.pointer_ends.clear();
            } else if sink.pointer_ends.contains(&end) {
                // Where the caret landed after a value a pointer's selection
                // set and a newer one replaced (a dragged insertion handle
                // sets one per step): read against the newer text it would
                // be a move back, and the editor's caret would step back.
                return;
            }
            let from = sink.caret.unwrap_or(sink.text.len());
            if to == from {
                return;
            }
            // The caret of the edit last reported, come after the sink was
            // set to another text: not a move.
            if late && !sink.emptied.is_empty() {
                return;
            }
            sink.reported = Some(selection.end);
            to > from || !sink.emptied.is_empty()
        };
        // AppKit reports the caret an insertion leaves before the insertion's
        // text, which may come a turn later: a change of the text drops the
        // report (it puts the caret there itself), and a move forward, as an
        // insertion's report reads, waits for one. So does any move while the
        // platform may still hold a text it held before the value set
        // (`Sink::emptied`): an edit made there drops the value, and its caret,
        // read in the value set, can read as a move either way. Followed at
        // once, it would drop the texts kept, and the edit's text, read
        // against the value set, would delete the text before the caret.
        // Otherwise a move back (an input method stepping into the pair it
        // typed) is read next turn.
        let delay = if wait { SINK_TEXT_WAIT } else { Duration::ZERO };
        let rv = self.clone();
        drop(set_timeout(delay, move || rv.follow_sink_caret()));
    }

    /// Moves the editor's caret to where the sink's own caret was last
    /// reported, read against the text the sink holds now.
    fn follow_sink_caret(&self) {
        let (from, to) = {
            let mut sink = self.sink.borrow_mut();
            let Some(reported) = sink.reported.take() else {
                return;
            };
            if sink.composing {
                return;
            }
            let Some(to) = utf16_to_byte(&sink.text, reported as usize) else {
                return;
            };
            (sink.caret.unwrap_or(sink.text.len()), to)
        };
        if from == to {
            return;
        }
        let moved = {
            let sink = self.sink.borrow();
            let (a, b) = (from.min(to), from.max(to));
            sink.text[a..b].to_owned()
        };
        if moved.contains('\n') {
            return;
        }
        let state = self.session.state();
        if state.selection().as_text().is_none() || !state.selection().empty() {
            return;
        }
        let head = state.selection().head();
        let units = utf16_len(&moved);
        let Ok(at) = state.doc().resolve(head) else {
            return;
        };
        if !at.parent().inline_content() {
            return;
        }
        let start = at.start(at.depth);
        let off = head - start;
        let line = inline_text(at.parent());
        let (target, shown) = if to < from {
            if units > off {
                return;
            }
            (head - units, utf16_slice(&line, off - units, off))
        } else {
            if off + units > utf16_len(&line) {
                return;
            }
            (head + units, utf16_slice(&line, off, off + units))
        };
        if shown != moved {
            return;
        }
        let Ok(target) = state.doc().resolve(target) else {
            return;
        };
        let mut tr = state.tr();
        tr.set_selection(TextSelection::new(target.clone(), target).into());
        tr.set_origin(TransactionOrigin::Input);
        self.dispatch(tr);
        let mut sink = self.sink.borrow_mut();
        sink.caret = (to < sink.text.len()).then_some(to);
        // The caret was read in the value set and no edit came with it
        // (`sink_selection` waited for one): the platform holds that value,
        // and what it reports next is read against it. Read against the text
        // it held before, a letter typed at the value's start would type all
        // of the value again: UIKit's floating cursor (the keyboard's
        // trackpad) starts by putting the sink's caret there.
        sink.emptied.clear();
        // The platform's caret moved on from any edit it announced
        // (`sink_key`) whose text has not come: kept, a later report of the
        // caret that edit leaves would not be followed (`sink_selection`).
        sink.deletion = None;
        sink.replacement = None;
        drop(sink);
        self.sync_state();
    }

    /// Empties the sink, unless an input method is composing there or its
    /// edit is being applied; on iOS, sets it to the text before the caret
    /// ([`Self::sink_context`]).
    pub(crate) fn empty_sink(&self) {
        // The sink keeps the text the keyboard's trackpad started on until
        // it lets go (`floating_cursor`): UIKit's gesture selects in that
        // text as it goes, and the caret passes many places on the way.
        if self.floating.get().is_some() {
            return;
        }
        let context = self.sink_context();
        let mut sink = self.sink.borrow_mut();
        // The editor's caret moved otherwise (`select` keeps them for the
        // pointer's moves).
        sink.pointer_ends.clear();
        if sink.composing || sink.editing || sink.text == context {
            return;
        }
        sink.caret = None;
        sink.reported = None;
        let held = std::mem::replace(&mut sink.text, context.clone());
        // Kept until the platform shows which text it holds (`Sink::emptied`):
        // both the text it last reported and any intermediate context value it
        // may already have applied before this replacement arrives.
        sink.record_emptied(held);
        drop(sink);
        self.sink_value.set(context);
    }

    /// A state from outside the view (the app's `dispatch`: a toolbar
    /// button, a command, a remote edit) moved the caret or changed the
    /// text before it: where the sink holds that text
    /// ([`sink_holds_context`]) and no longer does, it is set again, as the
    /// view's own edits and moves set it. Else UIKit's next Delete deletes
    /// in the text the sink still holds, and that deletion is read against
    /// the editor's caret (#4854). Left alone while an input method
    /// composes there, its edit is applied, or the keyboard's trackpad
    /// moves the caret (`empty_sink`).
    fn resync_sink(&self) {
        if !sink_holds_context() {
            return;
        }
        let context = self.sink_context();
        let stale = {
            let sink = self.sink.borrow();
            !sink.composing && !sink.editing && !sink.holds(&context)
        };
        if stale {
            self.empty_sink();
        }
    }

    /// The session has a new `state` while an input method composes. One that
    /// is not the composition's own edit and changed the text the composition
    /// goes into (the text around the caret in its
    /// textblock, [`same_caret_text`]: a composer's Send clearing it,
    /// `setContent`) or took the caret elsewhere ends the composition, as
    /// ProseMirror's ends when a transaction redraws the text under it. What
    /// the document holds of it is the app's by then, and nothing more is
    /// typed: left to the input method's own commit, it would land in the
    /// next message. The platform is told to end the composition (the sink's
    /// `commit_composition`) and the sink is emptied; a commit the platform
    /// reports as an edit after that types nothing (`Sink::dropped`). A
    /// change elsewhere (a remote edit before the line's text or in another
    /// block) leaves the composition alone. Whether it ended one; the caller
    /// reports the end once the state is taken.
    fn composition_moved(&self, state: &EditorState) -> bool {
        {
            let mut sink = self.sink.borrow_mut();
            let sink = &mut *sink;
            let typed_later = sink.typed_later.take();
            if !sink.composing {
                return false;
            }
            let Some(composition) = &mut sink.composition else {
                return false;
            };
            let now = (state.doc().clone(), state.selection().head());
            // A selection it goes in for stays until its text is in.
            let goes_on = (state.selection().empty() || composition.typed_at.is_none())
                && (now.1 == composition.expects.1 && now.0.ptr_eq(&composition.expects.0)
                    || same_caret_text(&composition.expects, &now)
                    // The app committed what was typed before it.
                    || typed_later.is_some_and(|typed| same_caret_text(&typed, &now)));
            if goes_on {
                composition.expects = now;
            } else {
                sink.composing = false;
                // The platform may still report the composition's end as a
                // change of its text.
                sink.dropped = (!composition.composed.is_empty()).then(|| Dropped {
                    last: composition.composed.clone(),
                    composed: std::mem::take(&mut composition.composed),
                    // Not in the document yet, where the change was made
                    // before it was composed.
                    held: match &composition.pending {
                        Some(pending) => pending.text.clone(),
                        None => sink.text.clone(),
                    },
                    open: composition.apart || composition.start.is_some(),
                    before: composition
                        .platform
                        .strip_suffix(&*composition.after)
                        .unwrap_or(&composition.platform)
                        .to_owned(),
                    after: composition.after.clone(),
                    went_on: false,
                });
                // What the platform holds: the text it last reported, or that
                // with the composed text in it. `empty_sink` replaces it and
                // keeps it as one the platform may still report.
                let platform = std::mem::take(&mut composition.platform);
                if platform != sink.text {
                    sink.record_emptied(platform);
                }
                sink.caret = None;
                sink.composition = None;
            }
        }
        if self.sink.borrow().composing {
            if self.session.has_composed() {
                self.follow_composition();
            }
            self.show_composition();
            return false;
        }
        self.session.drop_composed();
        self.session.set_composing(false);
        self.input.commit_composition();
        self.empty_sink();
        self.show_composition();
        true
    }

    /// The text the sink holds for the caret on iOS ([`sink_holds_context`]):
    /// its textblock's before it, the last [`SINK_CONTEXT`] bytes. Empty for
    /// a range, a node selection or a gap cursor, and on other platforms.
    fn sink_context(&self) -> String {
        if !sink_holds_context() {
            return String::new();
        }
        let Some(before) = self.text_before_caret() else {
            return String::new();
        };
        let mut cut = before.len().saturating_sub(sink_context_limit());
        while !before.is_char_boundary(cut) {
            cut += 1;
        }
        before[cut..].to_owned()
    }

    /// The caret's textblock's text before it. `None` for a range, a node
    /// selection or a gap cursor.
    fn text_before_caret(&self) -> Option<String> {
        let state = self.session.settled_state();
        let selection = state.selection();
        if selection.as_text().is_none() || !selection.empty() {
            return None;
        }
        let head = selection.head();
        let at = state.doc().resolve(head).ok()?;
        if !at.parent().inline_content() {
            return None;
        }
        let line = inline_text(at.parent());
        Some(utf16_slice(&line, 0, head - at.start(at.depth)).to_owned())
    }

    /// An input method's composition started, changed or ended. Its text
    /// goes into the document as it changes ([`Self::compose`]); an end
    /// without a commit takes it out again.
    pub(crate) fn composition_changed(
        &self,
        composing: bool,
        text: &str,
        start: Option<usize>,
        at: Option<usize>,
    ) {
        if let Some(wait) = self.composed.commit_wait.borrow_mut().take() {
            wait.cancel();
        }
        if self.settle_composition() {
            // The change that took it in may have ended the composition.
            self.sync_state();
        }
        let was = self.sink.borrow().composing;
        if composing && !was {
            // Reported before the platform heard that the app's change ended
            // it: no new composition. Its commit says what was typed.
            if let Some(dropped) = &mut self.sink.borrow_mut().dropped
                && dropped.open
                && let Some(since) = typed_after(&dropped.composed, text)
            {
                dropped.went_on |= !since.is_empty();
                if start.is_some() {
                    text.clone_into(&mut dropped.last);
                    dropped.held = [&dropped.before, text, &dropped.after].concat();
                }
                return;
            }
        }
        if composing {
            if !was {
                self.start_composition(text, start, at);
            }
            if let Some(composition) = &mut self.sink.borrow_mut().composition {
                text.clone_into(&mut composition.composed);
                composition.waiting = false;
                composition.ahead = !composition.apart && start.is_none();
                composition.marked_at = start;
            }
            self.session.set_composing(true);
            if !was {
                self.cx.emit(RichEditorEvent::CompositionChange(true));
                // The observer can have ended it.
                if !self.sink.borrow().composing {
                    return;
                }
            }
            let text = {
                let sink = self.sink.borrow();
                sink.composition.as_ref().and_then(Composition::text)
            };
            match text {
                Some(text) => self.compose(&text),
                None => self.show_composition(),
            }
        } else if was {
            self.finish_composition();
            // Observers can unmount the editor, so publish the transition only
            // after its sink and composition state have reached their final values.
            self.cx.emit(RichEditorEvent::CompositionChange(false));
        } else if let Some(dropped) = &mut self.sink.borrow_mut().dropped {
            dropped.open = false;
            // Its text comes with the end, if at all: the same letter typed
            // later is another one.
            let sink = self.sink.clone();
            let wait = self.scroll_owner.run(|| {
                set_timeout(DROPPED_TEXT_WAIT, move || {
                    sink.borrow_mut().dropped = None;
                })
            });
            if let Some(old) = self.composed.dropped_wait.borrow_mut().replace(wait) {
                old.cancel();
            }
        }
        if !composing && let Some(turn) = self.held_press.turn() {
            // Where the press lands is read in the text's layout: the one
            // with the commit in it.
            let rv = self.clone();
            let content = self.content;
            self.scroll_owner.run(|| {
                spawn(async move {
                    content.measure().await;
                    rv.held_press.make(&rv, &turn);
                });
            });
        }
    }

    /// A composition starts in the sink, at `start` (UTF-16) of its text
    /// where the platform says so (AppKit), or `at` this place of the text
    /// it reports apart ([`composed_at`](crate::sink_text::composed_at)).
    fn start_composition(&self, composed: &str, start: Option<usize>, at: Option<usize>) {
        let state = self.session.state();
        let id = self.composed.next.get();
        self.composed.next.set(id + 1);
        let mut sink = self.sink.borrow_mut();
        // What an ended composition composed is no longer the platform's to
        // report.
        sink.dropped = None;
        if let Some(wait) = self.composed.dropped_wait.borrow_mut().take() {
            wait.cancel();
        }
        if let Some(start) = start {
            // Assumes the sink caret sits at the end of any retained
            // emptied text (macOS does not place it mid-text).
            sink.emptied.retain(|old| utf16_len(old) == start);
            // The platform composes in a text it held before the value set,
            // unless it composes the end of that value again.
            let before = sink.before_caret();
            let again = utf16_to_byte(before, start).is_some_and(|at| &before[at..] == composed);
            if utf16_len(before) != start
                && !again
                && let Some(old) = sink.emptied.last().cloned()
            {
                sink.text = old;
                sink.caret = None;
            }
        }
        // The platform composes in a text it held before the value set (the
        // app was busy as the caret moved): what it commits comes with that
        // text.
        let mut set = None;
        if let Some(at) = at
            && utf16_len(sink.before_caret()) != at
            && let Some(old) = sink.emptied.iter().rfind(|old| utf16_len(old) == at)
        {
            let old = old.clone();
            set = Some(std::mem::replace(&mut sink.text, old));
            sink.caret = None;
            sink.emptied.clear();
        }
        let after = sink.text[sink.before_caret().len()..].to_owned();
        sink.composition = Some(Composition {
            id,
            composed: String::new(),
            platform: sink.text.clone(),
            set,
            after,
            apart: start.is_none() && !matches!(os(), Os::Ios | Os::Android | Os::Web),
            waiting: false,
            ahead: false,
            start,
            marked_at: start,
            typed_at: None,
            kept: 0,
            replaced: None,
            held: false,
            expects: (state.doc().clone(), state.selection().head()),
            pending: None,
        });
        sink.composing = true;
    }

    /// The composition ended: the document reads what the platform committed
    /// in its place, if anything, and input rules hear it. An end that no
    /// one asked the input method for, the focus leaving or a press
    /// elsewhere, leaves the composed text where GTK drops it uncommitted,
    /// as the other platforms commit it.
    fn finish_composition(&self) {
        let left = !self.focused.get_untracked() || self.held_press.is_held();
        let (text, dropped) = {
            let mut sink = self.sink.borrow_mut();
            sink.composing = false;
            let Some(composition) = &sink.composition else {
                return;
            };
            let platform = composition.platform.clone();
            let keeps = left
                && composition.apart
                && !composition.waiting
                && !composition.held
                && !composition.composed.is_empty();
            match composition.text().filter(|_| keeps) {
                Some(text) => (text, Some(platform)),
                None => (platform, None),
            }
        };
        self.session.set_composing(false);
        let asked = self.compose_now(&text);
        let held = self
            .sink
            .borrow()
            .composition
            .as_ref()
            .is_some_and(|c| c.held);
        if held {
            // Not in the document (a line break, a read-only editor): made
            // as any other edit of the platform's.
            self.sink_edited(&text);
        } else {
            if !asked {
                self.composed_rules();
            }
            let mut sink = self.sink.borrow_mut();
            let astray = dropped.is_some();
            let platform = dropped.unwrap_or(text);
            if sink.text != platform {
                // The document refused some of it, or keeps what the
                // platform dropped.
                sink.text = platform;
                sink.caret = None;
            }
            let set = sink.composition.as_mut().and_then(|c| c.set.take());
            if let Some(set) = set {
                let held = std::mem::replace(&mut sink.text, set);
                sink.caret = None;
                sink.reported = None;
                sink.record_emptied(held);
            }
            drop(sink);
            self.refill_sink(astray);
        }
        self.sink.borrow_mut().composition = None;
        self.show_composition();
    }

    /// Makes `press` once what an input method composes, if anything, has
    /// ended where it was typed ([`HeldPress`]).
    pub(super) fn after_composition(&self, press: impl FnOnce(&Self) + 'static) {
        if !(self.sink.borrow().composing || self.held_press.is_held()) {
            return press(self);
        }
        let turn = self.held_press.hold(press);
        let rv = self.clone();
        self.scroll_owner.run(|| {
            drop(set_timeout(COMPOSITION_END_WAIT, move || {
                rv.held_press.make(&rv, &turn);
            }));
        });
        // Now, not with the press: a browser's touch closes the keyboard
        // unless the press that starts it focuses the field.
        self.focus();
        self.input.commit_composition();
    }

    /// Finds the composed text, before the caret, for its block to
    /// underline: in the document, or drawn over it.
    fn show_composition(&self) {
        let pending = {
            let sink = self.sink.borrow();
            let composition = sink.composition.as_ref().filter(|_| sink.composing);
            composition.and_then(|c| {
                let pending = c.pending.as_ref()?;
                let reads = pending.text[..pending.caret].ends_with(&c.composed);
                if c.ahead && !reads {
                    // The text holding it is about to come: drawn as it was.
                    return Some((self.geo.borrow().composed, self.composed.at.get_untracked()));
                }
                let Some(at) = pending.at() else {
                    return Some((None, None));
                };
                let to = at.over.from + utf16_len(pending.inserted());
                let units = if reads { utf16_len(&c.composed) } else { 0 };
                let range = ComposedRange {
                    block: at.block,
                    from: to.checked_sub(units).unwrap_or(to),
                    to,
                    over: Some((at.over, pending.node.clone())),
                };
                Some((Some(at), Some(range)))
            })
        };
        let at = pending.as_ref().and_then(|(at, _)| *at);
        self.geo.borrow_mut().composed = at;
        if let Some((_, range)) = pending {
            self.set_composing_text(true);
            self.set_composition(range);
            return;
        }
        let (units, takes_keys, ahead) = {
            let sink = self.sink.borrow();
            match sink.composition.as_ref().filter(|_| sink.composing) {
                None => (None, false, false),
                Some(c) => {
                    let reads = !c.composed.is_empty()
                        && !c.held
                        && self.st.borrow().selection().head() == c.expects.1
                        && sink.before_caret().ends_with(&c.composed);
                    let units = reads.then(|| utf16_len(&c.composed));
                    // The text holding it is about to come.
                    let ahead = c.ahead && !reads;
                    (units, ahead || c.typed_at.is_some() || c.held, ahead)
                }
            }
        };
        self.set_composing_text(takes_keys);
        if ahead {
            return;
        }
        let range = units.and_then(|units| {
            let state = self.st.borrow();
            let at = state.doc().resolve(state.selection().head()).ok()?;
            if !at.parent().inline_content() || at.depth == 0 {
                return None;
            }
            let from = at.parent_offset.checked_sub(units)?;
            let block = self.tree.borrow().id_at(at.before(at.depth))?;
            Some(ComposedRange {
                block,
                from,
                to: at.parent_offset,
                over: None,
            })
        });
        self.set_composition(range);
    }

    fn set_composing_text(&self, on: bool) {
        if self.composing_text.get_untracked() == on {
            return;
        }
        self.composing_text.set(on);
        if on {
            self.touch_composes();
        }
    }

    fn set_composition(&self, at: Option<ComposedRange>) {
        if self.composed.at.with_untracked(|now| *now == at) {
            return;
        }
        let block = at.as_ref().map(|at| at.block);
        let from = at.as_ref().map(|at| (at.block, at.from));
        batch(|| {
            if self.composed.block.get_untracked() != block {
                self.composed.block.set(block);
            }
            if self.composed.from.get_untracked() != from {
                self.composed.from.set(from);
            }
            self.composed.at.set(at);
        });
    }

    /// What textblock `id` draws of a composition.
    pub(crate) fn composition_in(&self, id: u64) -> Option<ComposedRange> {
        (self.composed.block.get() == Some(id))
            .then(|| self.composed.at.get())
            .flatten()
    }

    /// Where the composed text starts in the document as the app reads it,
    /// and its end.
    fn composed_range(&self) -> Option<(usize, usize)> {
        self.composed.at.with_untracked(|at| {
            let at = at.as_ref()?;
            if let Some(composed) = self.geo.borrow().composed {
                // What the document has of the text comes before its place.
                let read = |offset: usize| composed.from + offset - composed.over.from;
                return Some((read(at.from), read(at.to)));
            }
            let start = self.block_pos(at.block)? + 1;
            Some((start + at.from, start + at.to))
        })
    }

    /// A key the sink reports itself (soft keyboards: Backspace in an
    /// empty sink), and on iOS the range of its text (UTF-16) the edit it
    /// is about to make replaces (`range`): a deletion's, or a
    /// correction's, whose key is the text it puts there.
    pub(crate) fn sink_key(&self, key: &str, range: Option<(usize, usize)>) {
        if key == "Backspace" && self.sink.borrow().text.is_empty() {
            self.key(&KeyEvent::new("Backspace"));
            return;
        }
        let mut sink = self.sink.borrow_mut();
        // Where the platform is about to delete (iOS says): read with the
        // text it reports next. Composing, the text is the composition's.
        sink.deletion = match (key, range) {
            ("Backspace", Some((start, end))) if start < end && !sink.composing => {
                Some((start, end))
            }
            _ => None,
        };
        // What it is about to replace, and with what (a correction).
        sink.replacement = match range {
            Some((start, end)) if key != "Backspace" && start < end && !sink.composing => {
                Some(((start, end), key.to_owned()))
            }
            _ => None,
        };
    }

    /// The sink's key press: its key, and where the platform says the edit
    /// goes (`start`, `end`, UTF-16, on iOS).
    pub(crate) fn sink_key_event(&self, payload: &EventPayload) {
        let EventPayload::Map(fields) = payload else {
            return;
        };
        let field = |name: &str| {
            fields
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value)
        };
        let Some(PayloadValue::Str(key)) = field("key") else {
            return;
        };
        let range = match (field("start"), field("end")) {
            (Some(PayloadValue::Number(start)), Some(PayloadValue::Number(end)))
                if *start >= 0.0 && *end >= *start =>
            {
                Some((*start as usize, *end as usize))
            }
            _ => None,
        };
        self.sink_key(key, range);
    }

    // Keys.

    /// A key: the selected node's view, the plugins' `handle_key_down`
    /// (keymaps), then what the view does with it ([`Self::key_default`]).
    pub(crate) fn key(&self, event: &KeyEvent) {
        if self.sink.borrow().composing {
            return;
        }
        // An answer no press of this view took is not this press's.
        for plugin in self.session.state().plugins() {
            take_key_answer(plugin);
        }
        self.sync_state();
        self.key_inner(event);
        self.sync_state();
    }

    /// Join and lift commands need the caret at the textblock's edge.
    /// Hidden delimiters between it and the edge take no space on screen.
    fn state_for_key(&self, event: &KeyEvent) -> EditorState {
        let state = self.session.state();
        let dir = match event.key.as_str() {
            "Backspace" => -1,
            "Delete" => 1,
            _ => return state,
        };
        let Some(at) = state.selection().cursor() else {
            return state;
        };
        let edge = if dir < 0 {
            at.start(at.depth)
        } else {
            at.end(at.depth)
        };
        if at.pos == edge || self.past_concealed(at.pos, dir) != edge {
            return state;
        }
        state.with_selection(TextSelection::create(state.doc(), edge, None))
    }

    fn key_inner(&self, event: &KeyEvent) {
        let state = self.state_for_key(event);
        if let Some(node) = state.selection().as_node()
            && let Some(view) = self.node_view(node.node().ty().name())
            && view.handle_event(&NodeViewEvent::Key(event.clone()))
        {
            return;
        }
        let editable = self.editable();
        let plain = !(event.mod_key || event.ctrl || event.alt || event.meta || event.shift);
        if editable && plain {
            // Enter at a gap cursor opens a textblock there.
            if event.key == "Enter"
                && state.selection().is_gap_cursor()
                && let Some(mut tr) = fill_gap(&state)
            {
                tr.scroll_into_view();
                self.dispatch(tr);
                self.after_key(event);
                return;
            }
            // Tiptap's exitable marks: ArrowRight at the end of one at its
            // textblock's end leaves the mark, not the place.
            if event.key == "ArrowRight" && self.exit_mark(&state) {
                self.after_key(event);
                return;
            }
            // Up and Down from a cell's first or last line: the cell above
            // or below, at the x the caret keeps (the table keys only know
            // positions, not lines).
            let dir = match event.key.as_str() {
                "ArrowUp" => -1,
                "ArrowDown" => 1,
                _ => 0,
            };
            if dir != 0
                && let Some(next) = self.cell_vertical(state.selection(), dir)
            {
                self.set_selection(next, true);
                self.after_key(event);
                return;
            }
        }
        if editable && self.some_hook(&state, |p, d| p.handle_key_down(&state, event, d)) {
            self.after_key(event);
            self.hand_back_later(event);
            return;
        }
        self.key_default(event);
    }

    /// A key a JS plugin's `captureKeys` took: its handler answers in a JS
    /// turn, and one that returns `false` hands the key back
    /// (ProseMirror's `handleKeyDown` returning `false`), so the view does
    /// with it what it does with a key no plugin takes. The press itself
    /// never waits for JS: a document or selection changed by then (a
    /// key typed after it) drops the hand-back, which would act on a
    /// place the user has left.
    fn hand_back_later(&self, event: &KeyEvent) {
        let state = self.session.state();
        let answers: Vec<_> = state.plugins().iter().filter_map(take_key_answer).collect();
        if answers.is_empty() {
            return;
        }
        let rv = self.clone();
        let event = event.clone();
        spawn(async move {
            let mut handed_back = false;
            for answer in answers {
                match answer.await {
                    Ok(serde_json::Value::Bool(false)) => handed_back = true,
                    Ok(_) => {}
                    Err(e) => log::warn!("RichEditor: captureKeys' handler threw: {e}"),
                }
            }
            let now = rv.session.state();
            if !handed_back
                || !now.doc().ptr_eq(state.doc())
                || !now.selection().eq(state.selection())
                || !rv.focused.get()
                || rv.sink.borrow().composing
                || !rv.editable()
            {
                return;
            }
            rv.sync_state();
            rv.key_default(&event);
            rv.sync_state();
        });
    }

    /// What the view does with a key no node view or plugin handled: the
    /// base keymap, the clipboard keys, deleting, Escape, then the caret
    /// movement; what is left goes on to the app's bindings. A key a JS plugin captured and handed back comes here
    /// ([`Self::hand_back_later`]).
    fn key_default(&self, event: &KeyEvent) {
        let state = self.state_for_key(event);
        let editable = self.editable();
        let plain = !(event.mod_key || event.ctrl || event.alt || event.meta || event.shift);
        if editable {
            let mut trs = Vec::new();
            if self
                .base_keymap
                .handle(&state, event, &mut |tr| trs.push(tr))
            {
                for mut tr in trs {
                    tr.scroll_into_view();
                    self.dispatch(tr);
                }
                self.after_key(event);
                return;
            }
        }
        if event.mod_key && !event.alt && !event.shift {
            match event.key.as_str() {
                "c" => return self.copy(),
                "x" => {
                    self.copy();
                    if editable {
                        self.delete_selection();
                    }
                    return;
                }
                "a" => return self.select_all(),
                _ => {}
            }
        }
        if editable && self.delete_by_key(event) {
            self.after_key(event);
            return;
        }
        // Escape no plugin, node view or keymap took collapses a selection
        // to its head. With nothing to collapse, a terminal's focus leaves
        // the editor, so it is no trap there (Tab then goes on after it);
        // elsewhere the key goes on to the app's bindings. It is bound at all
        // for the plugins' own Escape (a suggestion's).
        if plain && event.key == "Escape" {
            let sel = state.selection();
            if sel.empty() {
                if crate::terminal::is_terminal() {
                    self.blur();
                } else {
                    self.pass_on(event);
                }
            } else if let Ok(p) = state.doc().resolve(sel.head()) {
                let cursor = if GapCursor::valid(&p) {
                    GapCursor::create(p)
                } else {
                    Selection::near(&p, 1)
                };
                self.set_selection(cursor, false);
            }
            return;
        }
        // Plain Tab / Shift-Tab that no node view, plugin, or keymap handled
        // moves focus to the next or previous stop in the window, as in
        // ProseMirror.
        if event.key == "Tab" && !(event.mod_key || event.ctrl || event.alt || event.meta) {
            self.input.focus_past(None, !event.shift);
            return;
        }
        if let Some(m) = keys::movement(event) {
            self.move_caret(m);
        } else {
            self.pass_on(event);
        }
    }

    /// A key the editor has no use for goes on to the app's bindings (its
    /// Command+S): the editor binds every key a plugin may take.
    fn pass_on(&self, event: &KeyEvent) {
        let keys = self.once_keys.borrow();
        if let Some((_, binding)) = keys.iter().find(|(key, _)| **key == *event) {
            binding.pass_on();
        }
    }

    /// Step from the far edge of any hidden text at the caret. For a
    /// deletion this leaves the hidden text out of the deleted range.
    fn past_concealed(&self, pos: usize, dir: i32) -> usize {
        if self.decorations.borrow().is_empty() {
            return pos;
        }
        self.geo.borrow().past_concealed(pos, dir)
    }

    fn visible_start(&self, sel: &Selection, dir: i32) -> Option<Selection> {
        sel.as_text()?;
        let pos = self.past_concealed(sel.head(), dir);
        (pos != sel.head()).then(|| TextSelection::create(sel.resolved_head().doc(), pos, None))
    }

    /// Backspace and Delete in a textblock's text, which the keymaps leave
    /// to the platform's editing (ProseMirror leaves them to the
    /// browser's): the grapheme before or after the caret, the word with
    /// Control (Option on Apple's), the rest of the line with Command.
    /// Backspace takes the code point before the caret alone from a cluster
    /// of a script whose keyboards build it key by key
    /// ([`backspace_code_point`]).
    fn delete_by_key(&self, event: &KeyEvent) -> bool {
        let dir = match event.key.as_str() {
            "Backspace" => -1,
            "Delete" => 1,
            _ => return false,
        };
        let state = self.session.state();
        let sel = state.selection();
        if !sel.empty() || sel.as_node().is_some() {
            return false;
        }
        let visible = self.visible_start(sel, dir);
        let sel = visible.as_ref().unwrap_or(sel);
        let doc = state.doc().clone();
        let head = sel.head();
        let Ok(at) = doc.resolve(head) else {
            return false;
        };
        if !at.parent().inline_content() {
            return false;
        }
        let apple = apple_keys();
        let (start, end) = (at.start(at.depth), at.end(at.depth));
        let target = if apple && event.meta {
            let geo = self.geo.borrow();
            geo.line_edge(head, sel.affinity(), dir > 0)
                .map(|(pos, _)| pos)
        } else if (apple && event.alt) || (!apple && event.ctrl) {
            self.word_step(&doc, head, dir)
        } else if dir < 0
            && let Some(len) = backspace_code_point(&inline_text(at.parent()), head - start)
        {
            Some(head - len)
        } else {
            self.char_step(&doc, sel, dir).map(|s| s.head())
        };
        // Within the textblock: what lies past its edges is the keymaps'.
        let Some(target) = target.map(|t| t.clamp(start, end)) else {
            return false;
        };
        if target == head {
            return false;
        }
        let (from, to) = (head.min(target), head.max(target));
        let mut tr = state.tr();
        if tr.delete(from, to).is_err() {
            return false;
        }
        tr.scroll_into_view();
        self.dispatch(tr);
        true
    }

    /// Leaves an exitable mark the caret is at the end of, at the end of
    /// its textblock (Tiptap's `Mark.handleExit`): the mark is removed
    /// from the stored marks, so what is typed next is outside it.
    fn exit_mark(&self, state: &EditorState) -> bool {
        let Some(cursor) = state.selection().cursor() else {
            return false;
        };
        if cursor.pos != cursor.end(cursor.depth) || !cursor.parent().inline_content() {
            return false;
        }
        let marks = state
            .stored_marks()
            .map(<[Mark]>::to_vec)
            .unwrap_or_else(|| cursor.marks());
        let Some(mark) = marks.iter().find(|m| mark_exitable(m)) else {
            return false;
        };
        let mut tr = state.tr();
        tr.remove_stored_mark(mark);
        self.dispatch(tr);
        true
    }

    fn after_key(&self, event: &KeyEvent) {
        if !matches!(event.key.as_str(), "ArrowUp" | "ArrowDown") {
            self.goal_x.set(None);
        }
        self.empty_sink();
    }

    pub(crate) fn delete_selection(&self) {
        let state = self.session.state();
        if state.selection().empty() {
            return;
        }
        let mut tr = state.tr();
        tr.delete_selection();
        tr.scroll_into_view();
        self.dispatch(tr);
        self.sync_state();
    }

    pub(crate) fn select_all(&self) {
        let state = self.session.state();
        let mut tr = state.tr();
        tr.set_selection(AllSelection::new(state.doc()).into());
        self.dispatch(tr);
        self.sync_state();
    }

    /// Moves (or extends) the selection.
    fn move_caret(&self, m: Move) {
        let state = self.session.state();
        let doc = state.doc().clone();
        let sel = state.selection().clone();
        let anchor = sel.anchor();
        let vertical = matches!(m.unit, Unit::Line | Unit::Page);
        if !vertical {
            self.goal_x.set(None);
        }
        let (mut sel, m) = match self.visual_move(&doc, &sel, m) {
            None => (sel, m),
            Some(VisualMove::Step { from, dir }) => (from, Move { dir, ..m }),
            Some(VisualMove::Select(next)) => return self.set_selection(next, true),
            Some(VisualMove::To(pos)) => {
                let (Ok(a), Ok(p)) = (doc.resolve(anchor), doc.resolve(pos)) else {
                    return;
                };
                let next = if m.extend {
                    TextSelection::between(&a, &p, Some(m.dir))
                } else {
                    TextSelection::new(p.clone(), p).into()
                };
                return self.set_selection(next, true);
            }
        };
        if matches!(m.unit, Unit::Char | Unit::Word)
            && (sel.empty() || m.extend)
            && let Some(visible) = self.visible_start(&sel, m.dir)
        {
            sel = visible;
        }
        if !m.extend
            && matches!(m.unit, Unit::Char | Unit::Line)
            && let Some(gap) = self.gap_step(&doc, &sel, m)
        {
            return self.set_selection(gap, true);
        }
        // Without Shift a range collapses to its side first.
        if !m.extend && !sel.empty() && m.unit == Unit::Char {
            let pos = if m.dir < 0 { sel.from() } else { sel.to() };
            let next = match doc.resolve(pos) {
                Ok(p) => Selection::near(&p, m.dir),
                Err(_) => return,
            };
            return self.set_selection(next, true);
        }
        // Up and down from a selected node leave it on that side, as
        // ProseMirror moves out of a node selection.
        if vertical && !m.extend && sel.as_node().is_some() {
            let pos = if m.dir > 0 { sel.to() } else { sel.from() };
            if let Ok(p) = doc.resolve(pos) {
                self.set_selection(Selection::near(&p, m.dir), true);
            }
            return;
        }
        // Left or Right onto a selectable inline atom drawn by a node view
        // (a chip) selects it as a node, as ProseMirror does; the next one
        // leaves it on the far side. Only a node view shows it is selected
        // (its `selected`): an atom drawn otherwise (a built-in image) is
        // stepped over, as the caret, hidden under a node selection, would
        // leave nothing to see.
        if !m.extend
            && m.unit == Unit::Char
            && let Some(node) = inline_node_beside(&doc, &sel, m.dir, |node| {
                self.node_view(node.ty().name()).is_some()
            })
        {
            return self.set_selection(node, true);
        }
        let head = sel.head();
        let affinity = sel.affinity();
        let target: Option<(usize, Affinity, Option<Selection>)> = match m.unit {
            Unit::Char => self
                .char_step(&doc, &sel, m.dir)
                .map(|s| (s.head(), Affinity::Downstream, Some(s))),
            Unit::Word => self
                .word_step(&doc, head, m.dir)
                .map(|p| (p, Affinity::Downstream, None)),
            Unit::LineEdge => {
                let head = if sel.as_text().is_none() {
                    match non_text_head(&doc, &sel, m) {
                        Some(head) => head,
                        None => return,
                    }
                } else {
                    head
                };
                self.geo
                    .borrow()
                    .line_edge(head, affinity, m.dir > 0)
                    .map(|(p, side)| (p, side, None))
            }
            Unit::Doc => {
                let s = if m.dir < 0 {
                    Selection::at_start(&doc)
                } else {
                    Selection::at_end(&doc)
                };
                Some((s.head(), Affinity::Downstream, Some(s)))
            }
            Unit::Line | Unit::Page => {
                let collapse = !m.extend && !sel.empty();
                let head = if collapse {
                    self.goal_x.set(None);
                    if sel.as_text().is_none() {
                        match non_text_head(&doc, &sel, m) {
                            Some(head) => head,
                            None => return,
                        }
                    } else if m.dir < 0 {
                        sel.from()
                    } else {
                        sel.to()
                    }
                } else {
                    head
                };
                let affinity = if head == sel.head() {
                    affinity
                } else {
                    Affinity::Downstream
                };
                self.vertical(head, affinity, m, collapse)
            }
        };
        let Some((pos, side, whole)) = target else {
            return;
        };
        let next = if m.extend {
            match (doc.resolve(anchor), doc.resolve(pos)) {
                (Ok(a), Ok(h)) => TextSelection::between(&a, &h, Some(m.dir)),
                _ => return,
            }
        } else if let Some(whole) = whole {
            whole
        } else {
            match doc.resolve(pos) {
                Ok(p) if p.parent().inline_content() => {
                    TextSelection::with_affinity(p.clone(), p, side).into()
                }
                Ok(p) => Selection::near(&p, m.dir),
                Err(_) => return,
            }
        };
        self.set_selection(next, true);
    }

    /// Left or Right on Linux in a textblock with right-to-left text: the
    /// caret goes the way the key points on screen, as in `GtkTextView`.
    /// The text views of the other platforms go through the text in its
    /// stored order there, as every platform's do in other text (`None`).
    fn visual_move(&self, doc: &Node, sel: &Selection, m: Move) -> Option<VisualMove> {
        if m.unit != Unit::Char || os() != Os::Linux {
            return None;
        }
        let head = sel.resolved_head();
        let geo = self.geo.borrow();
        if !head.parent().inline_content() || !geo.moves_on_screen(head.pos) {
            return None;
        }
        let right = m.dir > 0;
        let caret = |pos: usize| -> Option<Selection> {
            let p = doc.resolve(pos).ok()?;
            Some(TextSelection::new(p.clone(), p).into())
        };
        let visual = if sel.as_node().is_some() && !m.extend {
            VisualStart::Chip(sel.from())
        } else if sel.as_text().is_some() && (m.extend || sel.empty()) {
            VisualStart::Caret(self.past_concealed(head.pos, 1), sel.affinity())
        } else {
            // Without Shift a range collapses to its start or end, as in
            // `GtkTextView`.
            return None;
        };
        let start = head.start(head.depth);
        let mut stops: Vec<usize> = boundaries(&inline_text(head.parent()))
            .into_iter()
            .map(|b| start + b)
            .collect();
        if !self.decorations.borrow().is_empty() {
            // As in InlineMap::to_doc, keep just the last position at a
            // concealed run. Equal x coordinates can also be a ligature.
            let mut hidden = geo.concealed(head.pos).peekable();
            stops.retain(|pos| {
                while hidden.peek().is_some_and(|r| r.end <= *pos) {
                    hidden.next();
                }
                !hidden.peek().is_some_and(|r| r.contains(pos))
            });
        }
        // What Left and Right select on their way, as `inline_node_beside`
        // does in the stored order.
        let mut chips = Vec::new();
        if !m.extend {
            let mut at = start;
            for node in head.parent().content().iter() {
                if !node.is_text()
                    && node.is_atom()
                    && NodeSelection::is_selectable(node)
                    && self.node_view(node.ty().name()).is_some()
                {
                    chips.push(at);
                }
                at += node.node_size();
            }
        }
        let step_from = |pos: usize, dir| {
            let from = caret(pos)?;
            Some(VisualMove::Step { from, dir })
        };
        match geo.visual_step(visual, right, &stops, &chips)? {
            VisualStep::Out { forward: true } => step_from(head.end(head.depth), 1),
            VisualStep::Out { forward: false } => step_from(start, -1),
            VisualStep::Chip(at) => Some(VisualMove::Select(NodeSelection::create(doc, at))),
            VisualStep::To(pos) => Some(VisualMove::To(pos)),
        }
    }

    /// prosemirror-gapcursor's arrow handler: from the edge of a textblock
    /// (its last or first line, for Up and Down), a selected node or a gap
    /// cursor, the next place a gap cursor can stand, if it comes before
    /// any other selection.
    fn gap_step(&self, doc: &Node, sel: &Selection, m: Move) -> Option<Selection> {
        let dir = m.dir;
        let mut start = if dir > 0 {
            sel.resolved_to().clone()
        } else {
            sel.resolved_from().clone()
        };
        let mut must_move = sel.empty();
        if sel.as_text().is_some() {
            if start.depth == 0 || !self.end_of_textblock(sel, m) {
                return None;
            }
            must_move = false;
            let edge = if dir > 0 {
                start.after(start.depth)
            } else {
                start.before(start.depth)
            };
            start = doc.resolve(edge).ok()?;
        } else if sel.is_all() {
            return None;
        }
        GapCursor::find_from(&start, dir, must_move).map(GapCursor::create)
    }

    /// Whether the head is at its textblock's edge toward the move: its
    /// end or start (graphemes), its last or first line (lines).
    fn end_of_textblock(&self, sel: &Selection, m: Move) -> bool {
        let head = sel.resolved_head();
        if !head.parent().inline_content() {
            return false;
        }
        match m.unit {
            Unit::Char => {
                if m.dir > 0 {
                    head.pos == head.end(head.depth)
                } else {
                    head.pos == head.start(head.depth)
                }
            }
            _ => match self.geo.borrow().line_index(head.pos, sel.affinity()) {
                Some((index, count)) => {
                    if m.dir > 0 {
                        index + 1 == count
                    } else {
                        index == 0
                    }
                }
                None => true,
            },
        }
    }

    /// Up or Down (`dir`) from a caret on its cell's first or last line:
    /// the cell above or below ([`Rv::table_vertical`]).
    fn cell_vertical(&self, sel: &Selection, dir: i32) -> Option<Selection> {
        if sel.as_text().is_none() || !sel.empty() {
            return None;
        }
        let m = Move {
            unit: Unit::Line,
            dir,
            extend: false,
        };
        if !self.end_of_textblock(sel, m) {
            return None;
        }
        let caret = self.geo.borrow().caret_rect(sel.head(), sel.affinity())?;
        let x = self.goal_x.get().unwrap_or(caret.origin.x);
        let next = self.table_vertical(sel.resolved_head(), x, dir)?;
        self.goal_x.set(Some(x));
        Some(next)
    }

    /// One grapheme toward `dir` from the head, out of the textblock at
    /// its ends (to the next cursor or selectable node).
    fn char_step(&self, doc: &Node, sel: &Selection, dir: i32) -> Option<Selection> {
        if let Some(node) = sel.as_node() {
            let _ = node;
            let pos = if dir > 0 { sel.to() } else { sel.from() };
            return Selection::find_from(&doc.resolve(pos).ok()?, dir, false);
        }
        let head = sel.head();
        let p = doc.resolve(head).ok()?;
        if p.parent().inline_content() {
            let start = p.start(p.depth);
            // A grapheme can cross a mark boundary. Borrow a lone text
            // child, but keep runs and inline atoms in one coordinate space.
            let block = p.parent();
            let joined;
            let text = if block.child_count() == 1
                && let Some(text) = block.child(0).text()
            {
                text
            } else {
                joined = inline_text(block);
                &joined
            };
            let off = head - start;
            let next = if dir > 0 {
                next_boundary(text, off)
            } else {
                prev_boundary(text, off)
            };
            if let Some(next) = next {
                let at = doc.resolve(self.past_concealed(start + next, -dir)).ok()?;
                return Some(TextSelection::new(at.clone(), at).into());
            }
            if p.depth == 0 {
                return None;
            }
            let edge = if dir > 0 {
                p.after(p.depth)
            } else {
                p.before(p.depth)
            };
            return Selection::find_from(&doc.resolve(edge).ok()?, dir, false);
        }
        Selection::find_from(&p, dir, false)
    }

    /// The next word's edge toward `dir`, within the head's textblock
    /// (its edge, then the next block's).
    fn word_step(&self, doc: &Node, head: usize, dir: i32) -> Option<usize> {
        let p = doc.resolve(head).ok()?;
        if !p.parent().inline_content() {
            return None;
        }
        let start = p.start(p.depth);
        let text = inline_text(p.parent());
        let off = head - start;
        match word_edge(&text, off, dir) {
            Some(o) => Some(self.past_concealed(start + o, -dir)),
            None => self
                .char_step(doc, &TextSelection::new(p.clone(), p).into(), dir)
                .map(|s| s.head()),
        }
    }

    /// The position a line (or a page) up or down, at the goal x. When
    /// `collapse` is set, staying on the current line collapses to `head`
    /// instead of moving to the document's edge.
    #[allow(clippy::cast_precision_loss)]
    fn vertical(
        &self,
        head: usize,
        affinity: Affinity,
        m: Move,
        collapse: bool,
    ) -> Option<(usize, Affinity, Option<Selection>)> {
        let geo = self.geo.borrow();
        let Some(caret) = geo.caret_rect(head, affinity) else {
            return collapse.then_some((head, affinity, None));
        };
        let x = self.goal_x.get().unwrap_or(caret.origin.x);
        self.goal_x.set(Some(x));
        let distance = match m.unit {
            Unit::Page => self.viewport.get_untracked().height.max(caret.size.height),
            _ => caret.size.height * 0.5 + px(1.0),
        };
        // A gap between blocks (margins, a divider) can be taller than a
        // line: a probe landing in it hits the caret's own block again, so
        // the probe steps on by half a line until it reaches another
        // position or runs out of document.
        let step = caret.size.height * 0.5;
        let mut hit = None;
        let mut moved = false;
        for i in 0..GAP_PROBES {
            let reach = distance + step * i as f32;
            let y = if m.dir < 0 {
                caret.origin.y - reach - px(1.0)
            } else {
                caret.origin.y + caret.size.height + reach - caret.size.height * 0.5
            };
            let Some(found) = geo.hit(Point::new(x, y)) else {
                break;
            };
            // Only a position past the caret, the way it goes, is a move:
            // a probe in a block's padding hits its own line again.
            moved = match found {
                Hit::Text(pos, _) => {
                    if m.dir < 0 {
                        pos < head
                    } else {
                        pos > head
                    }
                }
                Hit::Node(_) => true,
            };
            hit = Some(found);
            if moved || m.unit == Unit::Page {
                break;
            }
        }
        let (pos, side) = match hit {
            // Nothing past the caret: the first or last line.
            Some(Hit::Text(..)) if !moved => (head, affinity),
            Some(Hit::Text(pos, side)) => (pos, side),
            Some(Hit::Node(pos)) => {
                drop(geo);
                let doc = self.session.state().doc().clone();
                return Some((
                    pos,
                    Affinity::Downstream,
                    Some(NodeSelection::create(&doc, pos)),
                ));
            }
            None if collapse => return Some((head, affinity, None)),
            None => return None,
        };
        if pos == head {
            if collapse {
                // Already on the first or last line: collapse to the edge.
                return Some((head, affinity, None));
            }
            // Past the first or last line: to the document's edge.
            let doc = self.session.state().doc().clone();
            let s = if m.dir < 0 {
                Selection::at_start(&doc)
            } else {
                Selection::at_end(&doc)
            };
            return Some((s.head(), Affinity::Downstream, None));
        }
        Some((pos, side, None))
    }

    /// Selects `selection` (a move: it scrolls into view).
    pub(crate) fn set_selection(&self, selection: Selection, scroll: bool) {
        self.select(selection, scroll, false);
    }

    /// Selects `selection`, which the pointer made: with the `pointer`
    /// meta. A caret it places where the caret is keeps the stored marks.
    pub(crate) fn set_pointer_selection(&self, selection: Selection, scroll: bool) {
        self.select(selection, scroll, true);
    }

    fn select(&self, selection: Selection, scroll: bool, pointer: bool) {
        let state = self.session.state();
        // A press or tap on the caret leaves its position as it is, and the
        // marks set for the text typed there (a toolbar's italic) stay:
        // prosemirror-view dispatches no pointer selection equal to the
        // current one (`updateSelection`), and a selection set clears them.
        // The press may still change the caret's affinity (past a line's end
        // after End), which ProseMirror's positions do not have.
        let current = state.selection();
        let kept = (pointer
            && current.cursor().is_some()
            && selection.cursor().is_some()
            && current.head() == selection.head())
        .then(|| state.stored_marks().map(<[Mark]>::to_vec))
        .flatten();
        let mut tr = state.tr();
        tr.set_selection(selection);
        if kept.is_some() {
            tr.set_stored_marks(kept);
        }
        if scroll {
            tr.scroll_into_view();
        }
        if pointer {
            tr.set_meta(POINTER_META, Value::Bool(true));
        }
        let mut ends = {
            let mut sink = self.sink.borrow_mut();
            sink.edited_caret = None;
            std::mem::take(&mut sink.pointer_ends)
        };
        self.dispatch(tr);
        self.empty_sink();
        if pointer {
            let mut sink = self.sink.borrow_mut();
            let end = sink.text.encode_utf16().count();
            if ends.last() != Some(&end) {
                if ends.len() >= SINK_STALE_LIMIT {
                    ends.remove(0);
                }
                ends.push(end);
            }
            sink.pointer_ends = ends;
        }
    }

    /// Selects `anchor..head` (the ref's `setSelection`).
    pub(crate) fn select_range(&self, anchor: usize, head: usize) {
        let state = self.session.state();
        let doc = state.doc();
        let size = doc.content().size();
        // A ref's command runs at the commit and cannot throw: positions
        // outside the document leave the selection as it is, logged.
        if anchor > size || head > size {
            log::warn!(
                "RichEditor.setSelection: {anchor}..{head} out of range (the document's positions are 0 to {size})"
            );
            return;
        }
        let (Ok(a), Ok(h)) = (doc.resolve(anchor), doc.resolve(head)) else {
            return;
        };
        let selection = if anchor == head
            && let Some(node) = h.node_after()
            && !node.is_inline()
            && NodeSelection::is_selectable(&node)
        {
            NodeSelection::create(doc, head)
        } else {
            TextSelection::between(&a, &h, None)
        };
        self.set_selection(selection, true);
    }

    /// Replaces the document (the ref's `setDocJson`): why not, when it
    /// cannot.
    pub(crate) fn set_doc_json(&self, json: &Value) -> Result<(), String> {
        let state = self.session.state();
        let doc = state
            .schema()
            .node_from_json(json)
            .map_err(|e| format!("setDocJson: not a document of the editor's schema: {e}"))?;
        let mut tr = state.tr();
        replace_document(&mut tr, &doc)
            .map_err(|e| format!("setDocJson: the document does not fit: {e}"))?;
        tr.set_origin(TransactionOrigin::Api);
        self.session
            .dispatch(tr)
            .map_err(|e| format!("setDocJson: {e}"))?;
        // The sink held what was typed into the document this replaced:
        // an input method must not read it as text still there.
        self.empty_sink();
        Ok(())
    }

    // The clipboard.

    /// A copy of the selection (ProseMirror's), also what a cut and the
    /// touch edit menu's Copy and Cut put on the clipboard: through the
    /// plugins' `transform_copied`, as plain text (the
    /// `clipboard_text_serializer`'s, else the slice's text) and, in the
    /// same write, as HTML (the schema's `to_dom`), marked with the
    /// slice's open depths so a paste into an editor gets the same nodes
    /// back.
    pub(crate) fn copy(&self) {
        let state = self.session.state();
        if state.selection().empty() {
            return;
        }
        let mut slice = state.selection().content();
        for plugin in state.plugins() {
            slice = plugin.transform_copied(&state, slice);
        }
        let text = state
            .some_prop(|p| p.clipboard_text_serializer(&state, &slice))
            .unwrap_or_else(|| slice_to_text(&slice));
        let mut item = ClipboardItem::default();
        item.text = text;
        item.html =
            Some(DomSerializer::from_schema(state.schema()).serialize_for_clipboard(&slice));
        drop(set_clipboard_item(item));
    }

    /// A paste of `text` and, when the clipboard had it, the same content as
    /// `html` (ProseMirror's order): HTML goes through the plugins'
    /// `transform_pasted_html` and the clipboard parser (the schema's parse
    /// rules), plain text through `transform_pasted_text` and
    /// `clipboard_text_parser`; then `transform_pasted`, and `handle_paste`
    /// or a replace of the selection. Into code, the plain text is pasted
    /// as it is; HTML that parses to nothing falls back to the text. With
    /// nothing to paste, `handle_paste` is asked with an empty slice (a
    /// terminal pastes that when the clipboard has only an image).
    /// A paste: files go to the app (`onPasteFiles`) with any text and HTML
    /// copied along with them, which the app inserts if it wants; otherwise
    /// text and HTML go into the document.
    pub(crate) fn paste_event(&self, p: &nsh_core::PasteEvent) -> Option<RichEditorEvent> {
        if self.editable() && (!p.files.is_empty() || !p.too_large.is_empty() || !p.uris.is_empty())
        {
            let files = p
                .files
                .iter()
                .map(|f| RichEditorFile {
                    name: f.name.clone(),
                    mime: f.mime.clone(),
                    data: f.data.clone(),
                })
                .collect();
            return Some(RichEditorEvent::PasteFiles(RichEditorPastedFiles {
                files,
                too_large: p
                    .too_large
                    .iter()
                    .map(|file| RichEditorUnreadFile {
                        name: file.name.clone(),
                        mime: file.mime.clone(),
                        size: file.len,
                    })
                    .collect(),
                uris: p.uris.clone(),
                text: p.text.clone(),
                html: p.html.clone(),
            }));
        }
        self.paste(&p.text, &p.html);
        None
    }

    pub(crate) fn paste(&self, text: &str, html: &str) {
        if !self.editable() {
            return;
        }
        let state = self.session.state();
        // The app's JS hooks answer in a JS turn: the pastes wait in order
        // and go in one after another once they did.
        if state.plugins().iter().any(|p| paste_hooks(p).is_some()) {
            self.pastes
                .borrow_mut()
                .push_back((text.to_owned(), html.to_owned()));
            if !self.pasting.replace(true) {
                let rv = self.clone();
                spawn(async move { rv.drain_pastes().await });
            }
            return;
        }
        let mut pasted = parse_paste(&state, text, html, false);
        if let Some(slice) = &mut pasted {
            for plugin in state.plugins() {
                *slice = plugin.transform_pasted(&state, std::mem::take(slice));
            }
        }
        let empty = Slice::empty();
        let slice = pasted.as_ref().unwrap_or(&empty);
        if self.some_hook(&state, |p, d| p.handle_paste(&state, slice, d)) {
            self.sync_state();
            return;
        }
        if let Some(slice) = pasted {
            self.insert_paste(&state, slice);
        }
    }

    /// Text dropped on the editor at `page` (the root view's coordinates):
    /// the caret goes where it was let go, then the text goes in as a paste
    /// of it would (the paste hooks see it), one undo step, as editors such
    /// as ProseMirror insert dropped text.
    pub(crate) fn drop_text(&self, text: &str, html: &str, page: Point<Points>) {
        self.text_drag_left();
        self.settle_drawn();
        if !self.editable() || (text.is_empty() && html.is_empty()) {
            return;
        }
        let state = self.session.state();
        if let Some(pos) = self.session.pos_at_page_coords(page)
            && let Ok(at) = state.doc().resolve(pos)
        {
            self.set_selection(Selection::near(&at, 1), false);
        }
        self.focus();
        self.paste(text, html);
    }

    /// Text dragged from another app is over `page` (the root view's
    /// coordinates): the drop cursor shows where [`Rv::drop_text`] would put
    /// it.
    pub(crate) fn text_drag_over(&self, page: Point<Points>) {
        let state = self.session.state();
        let at = self
            .editable()
            .then(|| self.session.pos_at_page_coords(page))
            .flatten()
            .and_then(|pos| state.doc().resolve(pos).ok())
            .map(|at| Selection::near(&at, 1).head());
        if self.drop_at.get_untracked() != at {
            self.drop_at.set(at);
        }
    }

    /// The text drag left the editor, or ended.
    pub(crate) fn text_drag_left(&self) {
        if self.drop_at.get_untracked().is_some() {
            self.drop_at.set(None);
        }
    }

    /// Replaces the selection of `state` (the current one) with `slice`.
    fn insert_paste(&self, state: &EditorState, slice: Slice) {
        self.dispatch(paste_transaction(state, slice));
        self.empty_sink();
        self.sync_state();
    }

    /// Pastes the waiting pastes in order, each once its JS hooks answered.
    async fn drain_pastes(&self) {
        loop {
            let next = self.pastes.borrow_mut().pop_front();
            let Some((text, html)) = next else { break };
            self.paste_through_js(&text, &html).await;
        }
        self.pasting.set(false);
    }

    /// [`Rv::paste`] through plugins some of whose hooks are the app's JS
    /// functions (`transformPasted`, `handlePaste`): the same steps in the
    /// same order, each JS hook awaited (what it throws or answers wrong is
    /// logged, and the step goes on as without it). A JS turn passes while
    /// a hook answers: when the document or the selection changed
    /// meanwhile (typing, another change of the app's), the content was
    /// made for a place that is not the paste's any more, and the paste
    /// starts over from the current state; one that keeps changing is
    /// dropped after a few tries.
    async fn paste_through_js(&self, text: &str, html: &str) {
        const TRIES: usize = 3;
        'paste: for _ in 0..TRIES {
            let state = self.session.state();
            if !self.editable() {
                return;
            }
            let changed = |rv: &Rv| {
                let now = rv.session.state();
                !now.doc().ptr_eq(state.doc()) || !now.selection().eq(state.selection())
            };
            let schema = state.schema().clone();
            let slice_of = |json: &Value| match Slice::from_json(&schema, json) {
                Ok(slice) => Some(slice),
                Err(e) => {
                    log::warn!(
                        "RichEditor: transformPasted's slice is not one of the schema's: {e}"
                    );
                    None
                }
            };
            let parsed = parse_paste(&state, text, html, false);
            let nothing = parsed.is_none();
            let mut slice = parsed.unwrap_or_else(Slice::empty);
            let plugins: Vec<Plugin> = state.plugins().to_vec();
            for plugin in plugins.iter().filter(|_| !nothing) {
                slice = match paste_hooks(plugin).and_then(|h| h.transform) {
                    Some(hook) => {
                        let answered = hook.call_async(SliceJson::of(&slice)).await;
                        if changed(self) {
                            continue 'paste;
                        }
                        answer(answered, "transformPasted")
                            .and_then(|json| slice_of(&json.0))
                            .unwrap_or(slice)
                    }
                    None => plugin.transform_pasted(&state, slice),
                };
            }
            let clipboard = RichClipboardContent {
                text: text.to_owned(),
                html: html.to_owned(),
            };
            for plugin in &plugins {
                let handled = match paste_hooks(plugin).and_then(|h| h.handle) {
                    Some(hook) => {
                        let answered = hook
                            .call_async((SliceJson::of(&slice), clipboard.clone()))
                            .await;
                        let handled = answer(answered, "handlePaste").unwrap_or(false);
                        // What a hook that handled the paste changed is its
                        // own; one that did not leaves the paste to the
                        // state now.
                        if !handled && changed(self) {
                            continue 'paste;
                        }
                        handled
                    }
                    // The state is the current one: every await above
                    // checked it.
                    None => {
                        let mut trs = Vec::new();
                        let handled = plugin.handle_paste(&state, &slice, &mut |tr| trs.push(tr));
                        for tr in trs {
                            self.dispatch(tr);
                        }
                        handled
                    }
                };
                if handled {
                    self.sync_state();
                    return;
                }
            }
            if !nothing {
                self.insert_paste(&state, slice);
            }
            return;
        }
        log::warn!(
            "RichEditor: a paste was dropped: the document kept changing while its hooks ran"
        );
    }

    // Presses.

    /// A press at `at` in the content box, made once what an input method
    /// composes has ended ([`Self::after_composition`]).
    pub(crate) fn press(
        &self,
        at: Point<Points>,
        page: Point<Points>,
        modifiers: Modifiers,
        clicks: u32,
    ) {
        self.after_composition(move |rv| rv.press_now(at, page, modifiers, clicks));
    }

    pub(super) fn press_now(
        &self,
        at: Point<Points>,
        page: Point<Points>,
        modifiers: Modifiers,
        clicks: u32,
    ) {
        let table = self.editable().then(|| self.table_target(at)).flatten();
        // A table's handle only resizes, whatever the click count: the focus
        // and the selection stay where they are, as prosemirror-tables'
        // `columnResizing` leaves them.
        if let Some(handle) = table.filter(|drag| drag.resizes()) {
            self.start_table_drag(handle, at, page);
            return;
        }
        self.focus();
        self.goal_x.set(None);
        // A table's grip: selecting and moving a row or column.
        if clicks == 1
            && let Some(grip) = table
        {
            self.start_table_drag(grip, at, page);
            return;
        }
        let Some(hit) = self.hit(at) else { return };
        let mod_key = if apple_keys() {
            modifiers.cmd
        } else {
            modifiers.ctrl
        };
        // A press on an inline node view's own area selects its node, as one
        // on a block's does (prosemirror-view's `selectClickedLeaf`); Shift
        // and Mod keep their meaning (extend the selection, drag blocks).
        let hit = match hit {
            Hit::Text(..) if !modifiers.shift && !mod_key => {
                self.inline_view_at(at).map_or(hit, Hit::Node)
            }
            hit => hit,
        };
        let state = self.session.state();
        let doc = state.doc().clone();
        let click = ClickEvent {
            button: 0,
            mod_key,
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            meta: modifiers.cmd,
            read_only: !self.editable(),
        };
        let pos = match hit {
            Hit::Text(pos, _) | Hit::Node(pos) => pos,
        };
        let pressed_node = matches!(hit, Hit::Node(_)).then_some(pos);
        if let Hit::Node(node_pos) = hit
            && let Some(node) = doc.node_at(node_pos)
            && let Some(view) = self.node_view(node.ty().name())
        {
            let origin = self.node_origin(node_pos);
            let local = Point::new(at.x - origin.x, at.y - origin.y);
            if view.handle_event(&NodeViewEvent::Press {
                at: local,
                click: click.clone(),
            }) {
                return;
            }
        }
        if self.click_hooks(&state, pos, at, &click, clicks) {
            return;
        }
        self.note_pointer(at, page);
        let shift = Point::new(at.x - page.x, at.y - page.y);
        let scroll = self.scroll_y.get_untracked();
        // A press inside the selection (or on a draggable node) may drag
        // it somewhere else, as prosemirror-view's: it selects only when
        // released without a drag.
        if clicks == 1
            && !modifiers.shift
            && self.editable()
            && let Some((selection, click_sel)) = self.drag_source(&state, hit)
        {
            if !selection.eq(state.selection()) {
                self.set_pointer_selection(selection.clone(), false);
            }
            let copy = if apple_keys() {
                modifiers.alt
            } else {
                modifiers.ctrl
            };
            *self.drag.borrow_mut() = Some(Drag {
                origin: DragOrigin::Anchor(selection.anchor()),
                shift,
                scroll,
                moving: Some(Moving {
                    slice: selection.content(),
                    moved: !copy,
                    click: click_sel,
                    source: None,
                }),
                node: pressed_node,
                blocks: false,
            });
            return;
        }
        // A press on a container's own area (its padding, a list item's
        // marker), off its children's text, selects the container.
        if clicks == 1
            && !modifiers.shift
            && let Some(p) = self.container_at(at)
            && let Some(node) = doc.node_at(p)
            && NodeSelection::is_selectable(&node)
            && table_role(node.ty()).is_none()
        {
            self.set_pointer_selection(NodeSelection::create(&doc, p), false);
            return;
        }
        let selection = match (hit, clicks) {
            (Hit::Node(p), _) => {
                let Some(node) = doc.node_at(p) else { return };
                if !NodeSelection::is_selectable(&node) {
                    return;
                }
                NodeSelection::create(&doc, p)
            }
            (Hit::Text(p, side), 1) => {
                let Ok(head) = doc.resolve(p) else { return };
                if modifiers.shift {
                    let Ok(anchor) = doc.resolve(state.selection().anchor()) else {
                        return;
                    };
                    self.between(&state, &anchor, &head)
                } else {
                    TextSelection::with_affinity(head.clone(), head, side).into()
                }
            }
            (Hit::Text(p, _), _) => {
                let Some((from, to)) = press_unit(&doc, p, clicks) else {
                    return;
                };
                TextSelection::create(&doc, from, Some(to))
            }
        };
        let origin = if clicks > 1 && pressed_node.is_none() {
            DragOrigin::Unit {
                clicks,
                range: (selection.from(), selection.to()),
            }
        } else {
            DragOrigin::Anchor(selection.anchor())
        };
        self.set_pointer_selection(selection, false);
        *self.drag.borrow_mut() = Some(Drag {
            origin,
            shift,
            scroll,
            moving: None,
            node: pressed_node,
            blocks: mod_key,
        });
    }

    /// What a press at `hit` drags, if it starts a drag of the selection:
    /// the selection to drag (the pressed draggable node's, else the
    /// current one) and what a release without a drag selects.
    fn drag_source(&self, state: &EditorState, hit: Hit) -> Option<(Selection, Option<Selection>)> {
        let sel = state.selection();
        let doc = state.doc();
        match hit {
            Hit::Node(p) => {
                if sel.as_node().is_some() && sel.from() == p {
                    return Some((sel.clone(), None));
                }
                let node = doc.node_at(p)?;
                (node.ty().spec().draggable && NodeSelection::is_selectable(&node))
                    .then(|| (NodeSelection::create(doc, p), None))
            }
            Hit::Text(p, side) => {
                if sel.empty()
                    || sel.is_all()
                    || sel.is_gap_cursor()
                    || sel.as_custom::<CellSelection>().is_some()
                    || p <= sel.from()
                    || p >= sel.to()
                {
                    return None;
                }
                let at = doc.resolve(p).ok()?;
                Some((
                    sel.clone(),
                    Some(TextSelection::with_affinity(at.clone(), at, side).into()),
                ))
            }
        }
    }

    /// The container block whose own area (not its children's) `at` is
    /// on: where it starts. A point in a container's indent beside one of
    /// its children (a list item's marker) is that child's.
    fn container_at(&self, at: Point<Points>) -> Option<usize> {
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let inside = |id: u64| -> Option<Bounds<Points>> {
            let origin = geo.origin(id)?;
            let (_, frame) = geo.frames.get(&id)?;
            Some(Bounds::new(origin, frame.size))
        };
        let contains = |b: &Bounds<Points>| {
            at.x >= b.origin.x
                && at.x < b.origin.x + b.size.width
                && at.y >= b.origin.y
                && at.y < b.origin.y + b.size.height
        };
        let mut parent = DOC;
        let mut found: Option<usize> = None;
        loop {
            let children = tree.children.get(&parent)?;
            let mut next = None;
            for item in children {
                if let Some(b) = inside(item.id)
                    && contains(&b)
                {
                    next = Some(item);
                    break;
                }
            }
            let Some(item) = next else {
                // Beside a child, in the indent before it.
                if found.is_some() {
                    for item in children {
                        if let Some(b) = inside(item.id)
                            && at.y >= b.origin.y
                            && at.y < b.origin.y + b.size.height
                            && at.x < b.origin.x
                        {
                            return tree.pos(item.id);
                        }
                    }
                }
                return found;
            };
            let container = !item.node.is_textblock()
                && !geo.atoms.contains_key(&item.id)
                && tree.children.contains_key(&item.id);
            if !container {
                return None;
            }
            found = tree.pos(item.id);
            parent = item.id;
        }
    }

    /// The plugins' click hooks of a `clicks`-fold press at `pos`: each
    /// node around it, innermost first, then the position.
    fn click_hooks(
        &self,
        state: &EditorState,
        pos: usize,
        at: Point<Points>,
        click: &ClickEvent,
        clicks: u32,
    ) -> bool {
        let Ok(r) = state.doc().resolve(pos) else {
            return false;
        };
        let direct_node = state.doc().node_at(pos).filter(|n| !n.is_text());
        let mut nodes: Vec<(Node, usize, bool)> = Vec::new();
        if let Some(n) = &direct_node
            && !n.is_inline()
        {
            nodes.push((n.clone(), pos, true));
        }
        for depth in (1..=r.depth).rev() {
            nodes.push((r.node(depth).clone(), r.before(depth), false));
        }
        for (node, node_pos, direct) in &nodes {
            let handled = self.some_hook(state, |p, d| match clicks {
                1 => p.handle_click_on(state, pos, node, *node_pos, click, *direct, d),
                2 => p.handle_double_click_on(state, pos, node, *node_pos, click, *direct, d),
                _ => p.handle_triple_click_on(state, pos, node, *node_pos, click, *direct, d),
            });
            if handled {
                return true;
            }
        }
        self.some_hook(state, |p, d| match clicks {
            1 if link::is_click_plugin(p) => link::click_pos(state, pos, |from, to| {
                self.geo.borrow().range_contains_point(from, to, at)
            })
            .is_some_and(|link_pos| p.handle_click(state, link_pos, click, d)),
            1 => p.handle_click(state, pos, click, d),
            2 => p.handle_double_click(state, pos, click, d),
            _ => p.handle_triple_click(state, pos, click, d),
        })
    }

    /// The selection a pointer makes from `anchor` to `head`: a plugin's,
    /// else a text selection.
    pub(crate) fn between(
        &self,
        state: &EditorState,
        anchor: &crate::rich_editor::model::ResolvedPos,
        head: &crate::rich_editor::model::ResolvedPos,
    ) -> Selection {
        state
            .some_prop(|p| p.create_selection_between(state, anchor, head))
            .unwrap_or_else(|| TextSelection::between(anchor, head, None))
    }

    /// Whether the content point `at` is on a task item's checkbox: its
    /// press is the checkbox's, and neither moves the caret nor starts a
    /// selection.
    pub(crate) fn on_checkbox(&self, at: Point<Points>) -> bool {
        self.geo.borrow().before_holder(at)
    }

    /// The pointer is over the content at `at` and the page at `page`: the
    /// offset a drag the app starts from the page (a handle's) maps by.
    pub(crate) fn note_pointer(&self, at: Point<Points>, page: Point<Points>) {
        self.pointer.set(Some((
            Point::new(at.x - page.x, at.y - page.y),
            self.scroll_y.get_untracked(),
        )));
    }

    /// The content point less the root view's point now: the offset the
    /// pointer (or the last layout) showed, moved by the scroll since.
    pub(crate) fn page_shift(&self) -> Option<Point<Points>> {
        let (shift, scroll) = self.pointer.get()?;
        Some(Point::new(
            shift.x,
            shift.y + (self.scroll_y.get_untracked() - scroll),
        ))
    }

    /// Measures where the content is on the page (after a layout of the
    /// editor or its content, after a page query, and as a handle drag
    /// starts): the offset page queries and handle drags map by, before
    /// any pointer has been over the content. What is around the editor
    /// can move it (an outer scroll view, a sibling's layout) with no
    /// layout of its own, so each page query measures again; one
    /// measurement is in flight at a time.
    pub(crate) fn place(&self) {
        if self.placing.replace(true) {
            return;
        }
        let content = self.content;
        let pointer = self.pointer.clone();
        let scroll = self.scroll_y;
        let drag = self.drag.clone();
        let placing = self.placing.clone();
        spawn(async move {
            let measured = content.measure().await;
            placing.set(false);
            if let Some(m) = measured {
                let at = scroll.get_untracked();
                let shift = Point::new(-m.page.x, -m.page.y);
                pointer.set(Some((shift, at)));
                // A drag begun on an older offset (the content moved on the
                // page without a layout of its own) maps by the new one.
                if let Some(drag) = drag.borrow_mut().as_mut() {
                    drag.shift = Point::new(shift.x, shift.y - (at - drag.scroll));
                }
            }
        });
    }

    /// Starts moving the block at `pos` from the page point `page`
    /// (prosemirror-view's `dragging` as Tiptap's drag handle sets it): the
    /// block is selected and carried; a release that never moves it keeps
    /// it selected.
    pub(crate) fn drag_block(&self, pos: usize, page: Point<Points>) -> bool {
        self.settle_drawn();
        if !self.editable() {
            return false;
        }
        let Some((shift, scroll)) = self.pointer.get() else {
            return false;
        };
        let state = self.session.state();
        let doc = state.doc().clone();
        let Some(node) = doc.node_at(pos) else {
            return false;
        };
        // A handle carries any block, a table too: what a press may
        // select (`selectable`) does not limit what the handle moves.
        if node.is_inline() {
            return false;
        }
        // Pressed inside a selection over several of its siblings, the
        // handle carries them all (Tiptap's drag handle with a range
        // selected); else the block alone, closed (a selection's content
        // would carry a list item inside its open list).
        let (from, to) = self
            .sibling_range(state.selection(), pos)
            .unwrap_or((pos, pos + node.node_size()));
        let selection: Selection = if to - from == node.node_size() {
            NodeSelection::create(&doc, pos)
        } else {
            state.selection().clone()
        };
        let Ok(carried) = doc.slice(from, to, false) else {
            return false;
        };
        // The handle owns the pointer: a table's grip under it (a row's,
        // on the table's left border) does not drag along.
        self.table_gesture.borrow_mut().take();
        self.set_pointer_selection(selection.clone(), false);
        // The press is where the pointer is now; the scroll since the
        // offset was noted moves the content under it.
        let scrolled = self.scroll_y.get_untracked() - scroll;
        *self.drag.borrow_mut() = Some(Drag {
            origin: DragOrigin::Anchor(pos),
            shift: Point::new(shift.x, shift.y - scrolled),
            scroll: self.scroll_y.get_untracked(),
            moving: Some(Moving {
                slice: Slice::new(carried.content, 0, 0),
                moved: true,
                click: None,
                source: Some((from, to)),
            }),
            node: None,
            blocks: false,
        });
        // The content may have moved on the page since its last layout.
        self.place();
        // The press is the handle's, off the content; it starts no
        // move of its own, so the drop cursor waits for the first `page`.
        self.drag_at(page);
        true
    }

    /// The blocks a non-empty `selection` spans beside the block at `pos`,
    /// when it covers that block and at least one sibling: `from..to`.
    fn sibling_range(&self, selection: &Selection, pos: usize) -> Option<(usize, usize)> {
        if selection.empty() {
            return None;
        }
        let doc = self.session.state().doc().clone();
        let (from, to) = (
            doc.resolve(selection.from()).ok()?,
            doc.resolve(selection.to()).ok()?,
        );
        let depth = doc.resolve(pos).ok()?.depth;
        let range = from.block_range(&to, None)?;
        (range.depth == depth
            && range.end_index() - range.start_index() > 1
            && range.start() <= pos
            && pos < range.end())
        .then(|| (range.start(), range.end()))
    }

    /// A press at `page` (root) on a backend that reports the mouse as a
    /// finger (Mac Catalyst): as the desktop's press, once its drag was
    /// claimed, so the drag selects from there.
    pub(crate) fn pointer_press(&self, page: Point<Points>, modifiers: Modifiers) {
        let Some(shift) = self.page_shift() else {
            return;
        };
        let at = Point::new(page.x + shift.x, page.y + shift.y);
        self.press(at, page, modifiers, 1);
    }

    /// The pointer dragged to `page` (root): the selection extends there.
    pub(crate) fn drag_to(&self, page: Point<Points>) {
        if self.held_press.is_held() {
            return;
        }
        if self.table_dragging() {
            return self.table_drag_to(page);
        }
        self.follow_drag_edge(page);
        self.drag_at(page);
    }

    /// Extends the selection (or moves the drop cursor) to `page`.
    fn drag_at(&self, page: Point<Points>) {
        let Some(drag) = self.drag.borrow().clone() else {
            return;
        };
        let scrolled = self.scroll_y.get_untracked() - drag.scroll;
        let at = Point::new(page.x + drag.shift.x, page.y + drag.shift.y + scrolled);
        if let Some(moving) = &drag.moving {
            let state = self.session.state();
            // On the node it carries, or moving it right beside itself, the
            // drag changes nothing: a press that wobbles stays a press. A
            // copy may go beside its source.
            if let Some(node) = drag.node
                && (self.on_node(at, node)
                    || (moving.moved
                        && self
                            .hit_clamped(at)
                            .is_some_and(|pos| at_pressed_node(state.doc(), pos, node))))
            {
                if self.drop_at.get_untracked().is_some() {
                    self.drop_at.set(None);
                }
                return;
            }
            // A whole block goes between blocks, by the half of the block
            // the pointer is over (ProseMirror's drop point, as Tiptap's
            // drag handle sees it), wherever the pointer is across: a
            // handle sits in the gutter, off the text; other content
            // where it is dropped.
            let slice = &moving.slice;
            // Blocks carried together share a parent: the first stands for
            // them all in where they fit.
            let block =
                (slice.open_start == 0 && slice.open_end == 0 && slice.content.child_count() > 0)
                    .then(|| slice.content.child(0))
                    .filter(|n| n.is_block());
            // ProseMirror's drop point looks for a place the slice fits as
            // it is: a place that takes the block wrapped (an item out of
            // its list) stays where the pointer chose.
            let target = block
                .and_then(|node| {
                    let p = self.block_drop(at, node)?;
                    let rp = state.doc().resolve(p).ok()?;
                    let index = rp.index(rp.depth);
                    if rp.parent().can_replace_with(index, index, node.ty(), None) {
                        return drop_point(state.doc(), p, slice);
                    }
                    // Next to a list that takes the item, it joins that list
                    // (at its start or end) rather than making another.
                    let takes = |n: &Node, i: usize| n.can_replace_with(i, i, node.ty(), None);
                    if let Some(after) = rp.node_after()
                        && takes(&after, 0)
                    {
                        return Some(p + 1);
                    }
                    if let Some(before) = rp.node_before()
                        && takes(&before, before.child_count())
                    {
                        return Some(p - 1);
                    }
                    Some(p)
                })
                .or_else(|| {
                    self.hit_clamped(at)
                        .and_then(|p| drop_point(state.doc(), p, slice))
                });
            if let Some(target) = target
                && self.drop_at.get_untracked() != Some(target)
            {
                self.drop_at.set(Some(target));
            }
            return;
        }
        let Some(pos) = self.hit_clamped(at) else {
            return;
        };
        let state = self.session.state();
        let doc = state.doc();
        let (anchor, head) = match drag.origin {
            DragOrigin::Anchor(anchor) => (anchor, pos),
            DragOrigin::Unit { clicks, range } => {
                let under = press_unit(doc, pos, clicks).unwrap_or((pos, pos));
                super::touch::sweep_selection(range, under)
            }
        };
        let (Ok(a), Ok(h)) = (doc.resolve(anchor), doc.resolve(head)) else {
            return;
        };
        let current = state.selection();
        let selection = match drag.node {
            // Not past the pressed node yet, or back on it.
            Some(node) if at_pressed_node(doc, pos, node) => {
                if current.as_node().is_some() && current.from() == node {
                    return;
                }
                NodeSelection::create(doc, node)
            }
            _ => {
                let selection = self.between(&state, &a, &h);
                if selection.anchor() == current.anchor() && selection.head() == current.head() {
                    return;
                }
                selection
            }
        };
        let mut tr = state.tr();
        tr.set_selection(selection);
        tr.set_meta(POINTER_META, Value::Bool(true));
        self.dispatch(tr);
    }

    /// Whether the content point `at` is on the node at `node` itself: an
    /// atom block, or an inline node view's box.
    fn on_node(&self, at: Point<Points>, node: usize) -> bool {
        match self.hit(at) {
            Some(Hit::Node(p)) => p == node,
            _ => self.inline_view_at(at) == Some(node),
        }
    }

    /// The position at content point `at`; above or below the content, on
    /// the first or last line (a block dropped past the end goes last).
    fn hit_clamped(&self, at: Point<Points>) -> Option<usize> {
        let bottom = (self.content_height.get_untracked() - px(1.0)).max(px(0.0));
        match self
            .hit(at)
            .or_else(|| self.hit(Point::new(at.x, at.y.min(bottom).max(px(0.0)))))?
        {
            Hit::Text(p, _) | Hit::Node(p) => Some(p),
        }
    }

    /// Where block `node` dropped at content point `at` goes: before or
    /// after the innermost block at that height whose parent takes the
    /// node, by the half the pointer is over; else beside the nearest
    /// block whose parent takes it.
    fn block_drop(&self, at: Point<Points>, node: &Node) -> Option<usize> {
        let state = self.session.state();
        let doc = state.doc();
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let mut inside: Option<(usize, usize)> = None;
        let mut nearest: Option<(Points, usize)> = None;
        for b in tree.children.values().flatten() {
            let Some(b_pos) = tree.pos(b.id) else {
                continue;
            };
            let (Some(origin), Some((_, frame))) = (geo.origin(b.id), geo.frames.get(&b.id)) else {
                continue;
            };
            let Ok(rp) = doc.resolve(b_pos) else {
                continue;
            };
            let index = rp.index(rp.depth);
            // A node the parent takes wrapped goes there too (a list item
            // dropped between paragraphs lands in a list of its own).
            let direct = rp.parent().can_replace_with(index, index, node.ty(), None);
            let fits = direct
                || rp
                    .parent()
                    .content_match_at(index)
                    .and_then(|m| m.find_wrapping(node.ty()))
                    .is_some();
            if !fits {
                continue;
            }
            let (top, bottom) = (origin.y, origin.y + frame.size.height);
            let boundary = if at.y < top + frame.size.height * 0.5 {
                b_pos
            } else {
                b_pos + b.node.node_size()
            };
            if at.y >= top && at.y < bottom {
                if inside.is_none_or(|(depth, _)| rp.depth > depth) {
                    inside = Some((rp.depth, boundary));
                }
            } else {
                // Past a list's last item, the item still goes in the list.
                let distance = if at.y < top {
                    top - at.y
                } else {
                    at.y - bottom
                };
                // Between blocks, places that take the node as it is win
                // a near tie: an item just past its list's end stays in it,
                // one dragged into the gap above a paragraph leaves it.
                let rank = if direct {
                    distance - px(DIRECT_SLACK)
                } else {
                    distance
                };
                if nearest.is_none_or(|(r, _)| rank < r) {
                    nearest = Some((rank, boundary));
                }
            }
        }
        inside.map(|(_, pos)| pos).or(nearest.map(|(_, pos)| pos))
    }

    /// The press ended: a drag that moves the selection drops it where
    /// the drop cursor is, or selects as a press when it never moved.
    pub(crate) fn release(&self) {
        if self.held_press.let_go(Self::release) {
            return;
        }
        if self.table_dragging() {
            return self.table_release();
        }
        self.autoscroll.borrow_mut().stop();
        let drag = self.drag.borrow_mut().take();
        let target = self.drop_at.get_untracked();
        if target.is_some() {
            self.drop_at.set(None);
        }
        let Some(Drag {
            moving: Some(moving),
            ..
        }) = drag
        else {
            if drag.is_some_and(|d| d.blocks) {
                self.snap_to_blocks();
            }
            return;
        };
        match target {
            Some(target) => self.drop(&moving.slice, target, moving.moved, moving.source),
            None => {
                if let Some(click) = moving.click {
                    self.set_pointer_selection(click, false);
                }
            }
        }
    }

    /// Widens a selection across sibling blocks to cover them whole.
    fn snap_to_blocks(&self) {
        let state = self.session.state();
        if let Some(selection) = blocks_selection(state.doc(), state.selection()) {
            let mut tr = state.tr();
            tr.set_selection(selection);
            tr.set_meta(POINTER_META, Value::Bool(true));
            self.dispatch(tr);
        }
    }

    /// Starts, changes or stops scrolling on its own as a drag at `page`
    /// (in the root view) nears or leaves the viewport's top or bottom, as
    /// the code `Editor` does, so a selection grows past what shows.
    fn follow_drag_edge(&self, page: Point<Points>) {
        let Some(drag) = self.drag.borrow().clone() else {
            self.autoscroll.borrow_mut().stop();
            return;
        };
        let scroll_y = self.scroll_y.get_untracked();
        let y = page.y + drag.shift.y + (scroll_y - drag.scroll) - scroll_y;
        let viewport = self.viewport.get_untracked();
        let dy = autoscroll::edge_speed(y, viewport.height, autoscroll::AUTOSCROLL_INNER_ZONE);
        let mut auto = self.autoscroll.borrow_mut();
        auto.page = page;
        if dy.0 == 0.0 {
            auto.stop();
            return;
        }
        auto.speed = Point::new(px(0.0), dy);
        if auto.task.is_none() {
            let rv = self.clone();
            let period = Duration::from_millis(autoscroll::AUTOSCROLL_PERIOD_MS);
            auto.task = Some(set_interval(period, move || rv.autoscroll_tick()));
        }
    }

    /// A period of scrolling while dragging: the scroll view moves by the
    /// speed (within its content) and the selection follows the pointer.
    fn autoscroll_tick(&self) {
        if self.drag.borrow().is_none() {
            self.autoscroll.borrow_mut().stop();
            return;
        }
        let (page, speed) = {
            let auto = self.autoscroll.borrow();
            (auto.page, auto.speed)
        };
        let max = (self.content_height.get_untracked() - self.viewport.get_untracked().height)
            .max(px(0.0));
        let from = self.scroll_y.get_untracked();
        let to = (from + speed.y).min(max).max(px(0.0));
        if to != from {
            // Else a position request takes this scroll's end for its own.
            self.position_scroll_taken();
            self.scroll_y.set(to);
            self.scrolled.set(to);
            self.scroll.scroll_to(Point::new(px(0.0), to), false);
            self.drag_at(page);
        }
    }

    /// Drops `slice` at `pos` (prosemirror-view's drop): the plugins'
    /// `handle_drop` first, else the source deleted when `moved` and the
    /// slice inserted, selected (origin `Drop`, meta `uiEvent: "drop"`).
    pub(crate) fn drop(
        &self,
        slice: &Slice,
        pos: usize,
        moved: bool,
        source: Option<(usize, usize)>,
    ) {
        self.settle_drawn();
        if !self.editable() {
            return;
        }
        let state = self.session.state();
        if self.some_hook(&state, |p, d| p.handle_drop(&state, slice, pos, moved, d)) {
            return;
        }
        if let Some(tr) = drop_transaction(&state, slice, pos, moved, source) {
            self.dispatch(tr);
        }
        self.focus();
    }

    /// A horizontal line at block position `pos` (a gap cursor, a drop
    /// between blocks): along the top of the block starting there, else
    /// the bottom of the block ending there; as wide as that block.
    pub(crate) fn block_edge_rect(&self, pos: usize) -> Option<Bounds<Points>> {
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let place = |id: u64| -> Option<Bounds<Points>> {
            let origin = geo.origin(id)?;
            let (_, frame) = geo.frames.get(&id)?;
            Some(Bounds::new(origin, frame.size))
        };
        if let Some(id) = tree.id_at(pos)
            && let Some(b) = place(id)
        {
            return Some(Bounds::new(b.origin, Size::new(b.size.width, px(0.0))));
        }
        let b = tree
            .children
            .values()
            .flatten()
            .filter(|b| {
                tree.pos(b.id)
                    .is_some_and(|p| p + b.node.node_size() == pos)
            })
            .find_map(|b| place(b.id))?;
        Some(Bounds::new(
            Point::new(b.origin.x, b.origin.y + b.size.height),
            Size::new(b.size.width, px(0.0)),
        ))
    }

    /// Block `pos`'s top left in the content box.
    fn node_origin(&self, pos: usize) -> Point<Points> {
        let tree = self.tree.borrow();
        let id = tree.id_at(pos);
        let geo = self.geo.borrow();
        // An inline node's box is where its one position is drawn.
        id.and_then(|id| geo.origin(id))
            .or_else(|| geo.range_rects(pos, pos + 1).first().map(|b| b.origin))
            .unwrap_or_default()
    }

    /// The inline node view whose box holds the content point `at`: its
    /// node's position.
    pub(crate) fn inline_view_at(&self, at: Point<Points>) -> Option<usize> {
        let Some(Hit::Text(p, _)) = self.hit(at) else {
            return None;
        };
        let state = self.session.settled_state();
        let doc = state.doc();
        [p.checked_sub(1), Some(p)]
            .into_iter()
            .flatten()
            .find(|&q| {
                let viewed = doc.node_at(q).is_some_and(|n| {
                    n.is_inline()
                        && !n.is_text()
                        && NodeSelection::is_selectable(&n)
                        && self.node_view(n.ty().name()).is_some()
                });
                viewed
                    && self.geo.borrow().range_rects(q, q + 1).iter().any(|b| {
                        at.x >= b.origin.x
                            && at.x < b.origin.x + b.size.width
                            && at.y >= b.origin.y
                            && at.y < b.origin.y + b.size.height
                    })
            })
    }

    // Focus and the caret.

    pub(crate) fn focus(&self) {
        self.input.focus();
    }

    pub(crate) fn blur(&self) {
        self.input.blur();
    }

    pub(crate) fn focus_changed(&self, focused: bool) {
        if self.focused.get_untracked() == focused {
            return;
        }
        self.focused.set(focused);
        self.session.set_focused(focused);
        self.cx.emit(if focused {
            RichEditorEvent::Focus
        } else {
            RichEditorEvent::Blur
        });
        if focused {
            // The list may show already in an editor that is mounted again.
            self.sync_suggesting(&self.st.borrow());
        } else {
            self.held_press.forget();
            self.drag.borrow_mut().take();
            self.drop_at.set(None);
            self.close_edit_menu();
            // UIKit reports the trackpad's end to the input that has the
            // focus then, not to the sink.
            self.end_floating_cursor();
        }
        self.restart_blink();
    }

    /// Whether the viewport is being resized: it changed size less than
    /// [`RESIZE_SETTLE`] ago. A long document's window does not grow while
    /// it is (`render::doc_window`), so each step of a live resize or a
    /// zoom re-wraps the blocks already mounted and mounts none; once the
    /// size stays put, [`Rv::window_settled`] has it take the new size's.
    pub(super) fn window_resizing(&self, viewport: Size<Points>) -> bool {
        let mut resize = self.window_resize.borrow_mut();
        if resize.viewport != viewport {
            // The first size the viewport has is no resize.
            let first = resize.viewport == Size::default();
            resize.viewport = viewport;
            if !first {
                resize.resizing = true;
                if let Some(old) = resize.settle.take() {
                    old.cancel();
                }
                let rv = self.clone();
                resize.settle = Some(self.scroll_owner.run(|| {
                    set_timeout(RESIZE_SETTLE, move || {
                        rv.window_resize.borrow_mut().resizing = false;
                        rv.window_settled.update(|n| *n += 1);
                    })
                }));
            }
        }
        resize.resizing
    }

    fn restart_blink(&self) {
        if let Some(task) = self.blink_task.borrow_mut().take() {
            task.cancel();
        }
        self.blink.set(true);
        // Steady while the keyboard's trackpad moves it, as UIKit's.
        if !self.focused.get_untracked() || self.floating.get().is_some() {
            return;
        }
        let blink = self.blink;
        let task = set_interval(Duration::from_millis(530), move || {
            blink.update(|b| *b = !*b);
        });
        *self.blink_task.borrow_mut() = Some(task);
    }

    /// The keyboard's trackpad (iOS: the space bar held, two fingers on an
    /// iPad's keyboard) started, moved or ended on the sink
    /// (`onFloatingCursor`: `phase`, and `position`, its point in the
    /// sink): the caret moves as the finger does, to the text nearest the
    /// point it comes to anywhere in the document, as in a text view, not
    /// only through the text the sink holds. It is drawn steady meanwhile,
    /// and the sink holds the text before it once the trackpad lets go.
    pub(crate) fn floating_cursor(&self, payload: &EventPayload) {
        let EventPayload::Map(fields) = payload else {
            return;
        };
        let field = |name: &str| {
            fields
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value)
        };
        let Some(PayloadValue::Str(phase)) = field("phase") else {
            return;
        };
        let position = match field("position") {
            Some(PayloadValue::Point(at)) => Some(*at),
            _ => None,
        };
        match (phase.as_str(), position) {
            ("start", Some(at)) => self.start_floating_cursor(at),
            ("move", Some(at)) => self.move_floating_cursor(at),
            ("end", _) => self.end_floating_cursor(),
            _ => {}
        }
    }

    /// The trackpad started at `at` (in the sink), from the caret.
    fn start_floating_cursor(&self, at: Point<Points>) {
        // An input method's caret is its composition's.
        if self.sink.borrow().composing {
            return;
        }
        let Some(caret) = self.caret_rect().or_else(|| self.selection_box()) else {
            return;
        };
        let head = self.st.borrow().selection().head();
        self.floating.set(Some(Floating {
            from: caret.center(),
            origin: at,
            table: self.scrolled_table_at(head),
        }));
        self.goal_x.set(None);
        self.close_edit_menu();
        self.restart_blink();
    }

    /// The trackpad moved to `at`: the caret goes to the text nearest the
    /// place it started from moved by as much, scrolled into view.
    fn move_floating_cursor(&self, at: Point<Points>) {
        let Some(mut floating) = self.floating.get() else {
            return;
        };
        // The point moves with what it is over when the caret's table
        // scrolls to show it, or it would run on a column ahead at each
        // move.
        if let Some((table, was)) = floating.table
            && let Some(now) = self.geo.borrow().table_scroll.get(&table).map(|s| s.0)
        {
            floating.from.x -= now - was;
            floating.table = Some((table, now));
        }
        // Within the content: the content box, and along a table's rows
        // its columns past the box's edges, which the table scrolls to
        // show. A move past an edge moves the origin on, so the caret
        // comes back as soon as the finger turns, as UIKit's floating
        // cursor does at a text view's edges.
        let wanted = floating.from + (at - floating.origin);
        let width = self.viewport.get_untracked().width.max(px(0.0));
        let y = wanted
            .y
            .clamp(px(0.0), self.content_height.get_untracked().max(px(0.0)));
        let (left, right) = self
            .table_reach(y)
            .map_or((px(0.0), width), |(left, right)| {
                (left.min(px(0.0)), right.max(width))
            });
        let to = Point::new(wanted.x.clamp(left, right), y);
        floating.origin += wanted - to;
        let hit = self.hit(to);
        if let Some(Hit::Text(pos, _)) = hit {
            floating.table = self.scrolled_table_at(pos);
        }
        self.floating.set(Some(floating));
        let Some(Hit::Text(pos, side)) = hit else {
            return;
        };
        let pos = self.geo.borrow().read_pos(pos);
        let state = self.session.state();
        let s = state.selection();
        if s.empty() && s.head() == pos && s.affinity() == side {
            return;
        }
        let Ok(head) = state.doc().resolve(pos) else {
            return;
        };
        self.set_selection(
            TextSelection::with_affinity(head.clone(), head, side).into(),
            true,
        );
    }

    /// The innermost table holding `pos`, and how far it is scrolled
    /// sideways: [`Self::scroll_selected_cell`] scrolls it to show a caret
    /// there.
    fn scrolled_table_at(&self, pos: usize) -> Option<(u64, Points)> {
        let cell = {
            let state = self.st.borrow();
            cell_around(&state.doc().resolve(pos).ok()?)?
        };
        let table = self.tree.borrow().id_at(cell.before(cell.depth - 1))?;
        let offset = self.geo.borrow().table_scroll.get(&table)?.0;
        Some((table, offset))
    }

    /// The trackpad let go, or the editor lost the focus: the caret blinks
    /// again, and the sink holds the text before it.
    fn end_floating_cursor(&self) {
        if self.floating.take().is_none() {
            return;
        }
        self.restart_blink();
        self.empty_sink();
    }

    /// The caret's box in the content box (the selection's head).
    pub(crate) fn caret_rect(&self) -> Option<Bounds<Points>> {
        let state = self.st.borrow();
        let sel = state.selection();
        self.geo.borrow().caret_rect(sel.head(), sel.affinity())
    }

    /// Where the sink stands for: the caret's box, or while an input method
    /// composes, the start of its text, under which its candidates open.
    pub(crate) fn sink_caret_rect(&self) -> Option<Bounds<Points>> {
        self.composed.from.get();
        match self.composed_range() {
            Some((start, _)) => {
                let geo = self.geo.borrow();
                geo.read_caret_rect(start, Affinity::Downstream)
            }
            None => self.caret_rect(),
        }
    }

    /// Where the selection is drawn, for accessibility clients, in the
    /// content box: the caret's box for an empty text selection, the
    /// lines' rects of a text selection, else the selected node's or
    /// cells' box (none without a layout).
    pub(crate) fn accessible_selection_rects(&self) -> Vec<Bounds<Points>> {
        if let Some(cells) = self.cells_box() {
            return vec![cells];
        }
        if let Some(node) = self.node_selection_box() {
            return vec![node];
        }
        let (from, to) = {
            let state = self.st.borrow();
            let sel = state.selection();
            (sel.from(), sel.to())
        };
        if from == to {
            return self.caret_rect().into_iter().collect();
        }
        self.geo.borrow().range_rects(from, to)
    }

    /// The caret as drawn: the glyphs' height of its line.
    pub(crate) fn caret_glyph_rect(&self) -> Option<Bounds<Points>> {
        let state = self.st.borrow();
        let sel = state.selection();
        // After the composed text and on its line, as a native text view
        // draws it: where the next character wraps, not at that one.
        let affinity = match self.composed_range() {
            Some((_, end)) if end == self.geo.borrow().read_pos(sel.head()) => Affinity::Upstream,
            _ => sel.affinity(),
        };
        self.geo.borrow().caret_glyph_rect(sel.head(), affinity)
    }

    /// The box around the selection in the content box: its cells' (a
    /// cell selection), its node's (a node selection), its text's lines,
    /// else the caret's box.
    pub(crate) fn selection_box(&self) -> Option<Bounds<Points>> {
        if let Some(cells) = self.cells_box() {
            return Some(cells);
        }
        if let Some(node) = self.node_selection_box() {
            return Some(node);
        }
        let state = self.st.borrow();
        let sel = state.selection();
        let geo = self.geo.borrow();
        geo.range_rects(sel.from(), sel.to())
            .into_iter()
            .reduce(|a, b| a.union(&b))
            .or_else(|| geo.caret_rect(sel.head(), sel.affinity()))
    }

    /// The box of the node at `pos` in the content box: a block's, else an
    /// inline leaf's (image, node view, mention) on its line.
    pub(crate) fn node_box(&self, pos: usize) -> Option<Bounds<Points>> {
        node_box(
            &self.tree.borrow(),
            &self.geo.borrow(),
            &self.st.borrow(),
            pos,
        )
    }

    /// The selected node's box in the content box, for a node selection:
    /// a block atom has no text and no caret to place things by.
    pub(crate) fn node_selection_box(&self) -> Option<Bounds<Points>> {
        let pos = {
            let state = self.st.borrow();
            let sel = state.selection();
            sel.as_node()?;
            sel.from()
        };
        self.node_box(pos)
    }

    fn scroll_selected_cell(&self, state: &EditorState, caret: Bounds<Points>) {
        let Some(cell) = cell_around(state.selection().resolved_head()) else {
            return;
        };
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let Some(table_id) = tree.id_at(cell.before(cell.depth - 1)) else {
            return;
        };
        let (Some(viewport), Some((offset, _)), Some(handle)) = (
            geo.table_viewport(table_id),
            geo.table_scroll.get(&table_id),
            geo.table_scroll_handles.get(&table_id),
        ) else {
            return;
        };
        let selection = state.selection();
        let mut visible = caret;
        if !selection.empty()
            && selection
                .resolved_anchor()
                .same_parent(selection.resolved_head())
            && let Some(anchor) = geo.caret_rect(selection.anchor(), Affinity::Downstream)
        {
            let both = anchor.union(&caret);
            if both.size.width <= viewport.size.width {
                visible = both;
            }
        }
        if visible.origin.x >= viewport.origin.x
            && visible.origin.x + visible.size.width <= viewport.origin.x + viewport.size.width
        {
            return;
        }
        let target = node_box(&tree, &geo, state, cell.pos)
            .filter(|cell| cell.size.width <= viewport.size.width)
            .unwrap_or(visible);
        let left = target.origin.x - viewport.origin.x;
        let right = left + target.size.width - viewport.size.width;
        let delta = if left < px(0.) {
            left
        } else if right > px(0.) {
            right
        } else {
            return;
        };
        handle.scroll_to(Point::new((*offset + delta).max(px(0.)), px(0.)), false);
    }

    /// Recompute the virtual window after the layout has delivered all of
    /// its frames. A gap between one new frame and one from the preceding
    /// layout can make the window and its spacers chase each other.
    pub(super) fn document_frames_changed(&self) {
        if self.doc_frames_pending.get()
            || self
                .tree
                .borrow()
                .children
                .get(&DOC)
                .is_none_or(|blocks| blocks.len() <= WINDOWED_BLOCKS)
        {
            return;
        }
        self.doc_frames_pending.set(true);
        let pending = self.doc_frames_pending.clone();
        let revision = self.doc_frames_rev;
        let geo = self.geo.clone();
        self.scroll_owner.run(|| {
            after_answer(move || {
                pending.set(false);
                geo.borrow().lead_laid_out.set(true);
                revision.update(|r| *r += 1);
            });
        });
    }

    /// Takes the scroll view's actual metrics, including geometry-only changes.
    pub(super) fn scroll_reported(&self, event: &ScrollEvent) {
        let prev_top = self.scrolled.get();
        let top = event.offset.y;
        let mut anchor_state = self.reading_anchor.get();
        let (last_vp, last_content) = anchor_state.last_metrics;
        let vp_changed =
            last_vp != Size::default() && event.size != Size::default() && event.size != last_vp;
        if vp_changed {
            anchor_state.resizing_until = Some(Instant::now() + RESIZE_SETTLE);
        }
        let in_resize = vp_changed
            || anchor_state
                .resizing_until
                .is_some_and(|until| Instant::now() < until)
            || self.window_resize.borrow().resizing;
        let core_resize_moved = in_resize
            && (vp_changed
                || (last_content != Size::default() && event.content_size != last_content));
        let vp_h = if event.size.height > Points::ZERO {
            event.size.height
        } else {
            self.viewport.get_untracked().height
        };
        let mut check_after_layout = false;
        if core_resize_moved {
            check_after_layout = anchor_state.anchor.is_some();
        } else if (top - prev_top).abs() > px(0.01) {
            anchor_state.resizing_until = None;
            anchor_state.anchor = if self.has_active_programmatic_scroll() {
                None
            } else {
                self.pick_reading_anchor_in(top, vp_h)
            };
        } else if anchor_state.anchor.is_none()
            && top > SCROLL_TOLERANCE
            && !anchor_state.skip
            && !self.has_active_programmatic_scroll()
        {
            anchor_state.anchor = self.pick_reading_anchor_in(top, vp_h);
        }
        if event.size != Size::default() {
            anchor_state.last_metrics = (event.size, event.content_size);
        }
        self.reading_anchor.set(anchor_state);
        if check_after_layout {
            self.schedule_anchor_check();
        }
        self.scrolled.set(top);
        // A report can come without a move (the content's size changed).
        if self.scroll_y.get_untracked() != top {
            self.scrolling.moved();
        }
        self.scroll_y.set(top);
        if let Some(sent) = self.scroll_wait.get().position_scroll {
            let max = (event.content_size.height - event.size.height).max(Points::ZERO);
            if (top - sent.to.clamp(Points::ZERO, max)).abs() <= SCROLL_TOLERANCE {
                self.schedule_scroll(false);
            }
        }
        if event.size != Size::default() {
            self.cx.emit(RichEditorEvent::Scroll(
                Point::new(Points::ZERO, top),
                event.content_size,
                event.size,
            ));
        }
    }

    fn has_active_programmatic_scroll(&self) -> bool {
        let wait = self.scroll_wait.get();
        wait.target.is_some()
            || wait.position_scroll.is_some()
            || self.autoscroll.borrow().task.is_some()
    }

    /// Block `target_id`'s vertical origin in the content box, only while it
    /// is currently mounted and shown (neither outside `mounted_window` nor
    /// inside a closed `details` block's content).
    fn mounted_origin_y(&self, target_id: u64) -> Option<Points> {
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let details = self.details.borrow();
        let (_, frame) = geo.frames.get(&target_id)?;
        if frame.size.height <= Points::ZERO {
            return None;
        }
        let mut current = target_id;
        for _ in 0..256 {
            let &(parent, _) = geo.frames.get(&current)?;
            let Some(p) = parent else {
                break;
            };
            if p == DOC {
                let top = tree.children.get(&DOC)?;
                if top.len() > WINDOWED_BLOCKS {
                    let (start, end) = self.mounted_window.get();
                    let slice = &top[start.min(top.len())..end.min(top.len())];
                    if !slice.iter().any(|b| b.id == current) {
                        return None;
                    }
                } else if !top.iter().any(|b| b.id == current) {
                    return None;
                }
                break;
            }
            if details.get(&p).is_some_and(|open| !open.get_untracked()) {
                let is_summary = tree.children.get(&p).is_some_and(|children| {
                    children.iter().any(|b| {
                        b.id == current
                            && b.node.ty().name() == crate::rich_editor::details::SUMMARY
                    })
                });
                if !is_summary {
                    return None;
                }
            }
            current = p;
        }
        geo.origin(target_id).map(|p| p.y)
    }

    fn pick_reading_anchor(&self, top: Points) -> Option<ReadingAnchor> {
        self.pick_reading_anchor_in(top, self.viewport.get_untracked().height)
    }

    /// Picks the first mounted, visible block at vertical scroll offset `top`,
    /// descending into vertical containers cut by `top` just as
    /// `Core::first_shown` does.
    fn pick_reading_anchor_in(&self, top: Points, viewport_h: Points) -> Option<ReadingAnchor> {
        if top <= SCROLL_TOLERANCE || viewport_h <= Points::ZERO {
            return None;
        }
        let bottom = top + viewport_h;
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let details = self.details.borrow();
        let (start, end) = self.mounted_window.get();
        let mut parent = DOC;
        let mut found = None;
        for _ in 0..64 {
            let Some(children) = tree.children.get(&parent) else {
                return found;
            };
            let slice = if parent == DOC && children.len() > WINDOWED_BLOCKS {
                &children[start.min(children.len())..end.min(children.len())]
            } else {
                children.as_slice()
            };
            let closed_details = parent != DOC
                && details
                    .get(&parent)
                    .is_some_and(|open| !open.get_untracked());
            let next = slice.iter().find_map(|item| {
                if closed_details && item.node.ty().name() != crate::rich_editor::details::SUMMARY {
                    return None;
                }
                let (_, frame) = geo.frames.get(&item.id)?;
                if frame.size.height <= Points::ZERO {
                    return None;
                }
                let origin = geo.origin(item.id)?;
                (origin.y + frame.size.height > top && origin.y < bottom)
                    .then_some((item, origin.y))
            });
            let Some((item, origin_y)) = next else {
                return found;
            };
            found = Some(ReadingAnchor {
                id: item.id,
                screen_y: origin_y - top,
            });
            if origin_y >= top || is_table(&item.node) || !tree.children.contains_key(&item.id) {
                return found;
            }
            parent = item.id;
        }
        found
    }

    /// Schedules a post-layout check to keep the anchored visible block in
    /// place when blocks or virtual spacers above the viewport change height.
    pub(super) fn schedule_anchor_check(&self) {
        let mut st = self.reading_anchor.get();
        if st.pending {
            return;
        }
        st.pending = true;
        self.reading_anchor.set(st);
        let rv = self.clone();
        self.scroll_owner.run(|| {
            after_answer(move || rv.check_reading_anchor());
        });
    }

    fn check_reading_anchor(&self) {
        let mut st = self.reading_anchor.get();
        st.pending = false;
        let current = self.scrolled.get();
        if st.skip {
            st.skip = false;
            st.anchor = if self.has_active_programmatic_scroll() {
                None
            } else {
                self.pick_reading_anchor(current)
            };
            self.reading_anchor.set(st);
            return;
        }
        if self.has_active_programmatic_scroll() || current <= SCROLL_TOLERANCE {
            st.anchor = None;
            self.reading_anchor.set(st);
            return;
        }
        let Some(anchor) = st.anchor else {
            st.anchor = self.pick_reading_anchor(current);
            self.reading_anchor.set(st);
            return;
        };
        let Some(origin_y) = self.mounted_origin_y(anchor.id) else {
            st.anchor = self.pick_reading_anchor(current);
            self.reading_anchor.set(st);
            return;
        };
        let moved = (origin_y - current) - anchor.screen_y;
        // Ignore single-pixel device rounding so long documents come to rest.
        let threshold = (1.5 / nsh_core::element::pixel_ratio().max(1.0)).max(0.5);
        if moved.0.abs() <= threshold {
            self.reading_anchor.set(st);
            return;
        }
        let max = (self.content_height.get_untracked() - self.viewport.get_untracked().height)
            .max(Points::ZERO);
        let to = (current + moved).clamp(Points::ZERO, max);
        let delta = to - current;
        if delta.0.abs() > threshold {
            self.scrolled.set(to);
            self.scroll_y.set(to);
            self.scroll.scroll_by(Point::new(Points::ZERO, delta));
            let new_screen_y = origin_y - to;
            let viewport_h = self.viewport.get_untracked().height;
            st.anchor = if new_screen_y < viewport_h {
                Some(ReadingAnchor {
                    id: anchor.id,
                    screen_y: new_screen_y,
                })
            } else {
                self.pick_reading_anchor(to)
            };
        } else {
            st.anchor = self.pick_reading_anchor(current);
        }
        self.reading_anchor.set(st);
    }

    /// The scroll view came to rest at `top`. What was laid out after the
    /// last alignment moved the end of a position request's scroll, so it
    /// may have landed beside its target: it aligns again from there. A
    /// request whose scroll the user took elsewhere is over.
    pub(super) fn scroll_rested(&self, top: Points) {
        self.scrolling.ended();
        let mut wait = self.scroll_wait.get();
        let Some(mut sent) = wait.position_scroll else {
            return;
        };
        match nsh_core::element::scroll_landed() {
            Some(true) => {
                self.scrolled.set(top);
                sent.landed = true;
                wait.position_scroll = Some(sent);
                // What a jump on the way waited for came or comes here.
                wait.unlaid_since = None;
                self.scroll_wait.set(wait);
                self.schedule_scroll(false);
            }
            Some(false) => self.position_scroll_taken(),
            None => {}
        }
    }

    /// The user took over the scroll of a position request, which must not
    /// pull the view back from them.
    pub(super) fn position_scroll_taken(&self) {
        if self.scroll_wait.get().position_scroll.is_some() {
            self.clear_scroll_pending();
        }
    }

    pub(super) fn set_scroll_offset(&self, y: Points) {
        if !y.0.is_finite() {
            log::warn!("RichEditor.setScrollOffset: expected a finite vertical offset, got {y:?}");
            return;
        }
        self.request_scroll(ScrollTarget::Offset(y.max(Points::ZERO)));
    }

    pub(super) fn scroll_to_position(&self, pos: usize, options: RichEditorScrollOptions) {
        let size = self.session.state().doc().content().size();
        if pos > size {
            log::warn!(
                "RichEditor.scrollToPosition: {pos} out of range (the document's positions are 0 to {size})"
            );
            return;
        }
        self.request_scroll(ScrollTarget::Position(pos, options));
    }

    fn request_scroll(&self, target: ScrollTarget) {
        let mut st = self.reading_anchor.get();
        st.anchor = None;
        self.reading_anchor.set(st);
        let mut wait = self.scroll_wait.get();
        wait.target = Some(target);
        wait.estimated_jumps = 0;
        wait.landings = 0;
        wait.unlaid_since = None;
        wait.position_scroll = None;
        self.scroll_wait.set(wait);
        self.schedule_scroll(true);
    }

    /// Schedules a post-layout scroll inside the current commit's merged
    /// `after_answer` round, after this round's `on_layout` and `on_text_layout`
    /// events have been delivered.
    ///
    /// `fresh_request` advances `epoch` so a newer scroll request waits for its
    /// own commit boundary; retries for the same request coalesce when an
    /// `after_answer` callback is already queued for the current epoch.
    fn schedule_scroll(&self, fresh_request: bool) {
        let mut wait = self.scroll_wait.get();
        let target = if fresh_request {
            wait.epoch = wait.epoch.wrapping_add(1).max(1);
            wait.epoch
        } else {
            if wait.queued_epoch == wait.epoch {
                return;
            }
            wait.epoch
        };
        wait.queued_epoch = target;
        self.scroll_wait.set(wait);
        let rv = self.clone();
        self.scroll_owner.run(|| {
            after_answer(move || {
                let mut wait = rv.scroll_wait.get();
                if wait.queued_epoch == target {
                    wait.queued_epoch = 0;
                    rv.scroll_wait.set(wait);
                }
                if wait.epoch == target {
                    rv.apply_scroll(false);
                }
            });
        });
    }

    /// Marks an editable node-view slot origin measurement as in flight until
    /// the returned guard drops (on measurement completion or unmount).
    pub(super) fn begin_slot_measure(&self) -> SlotMeasure {
        let mut wait = self.scroll_wait.get();
        wait.measuring_slots = wait.measuring_slots.saturating_add(1);
        self.scroll_wait.set(wait);
        SlotMeasure(self.clone())
    }

    fn clear_scroll_pending(&self) {
        let mut wait = self.scroll_wait.get();
        wait.target = None;
        wait.position_scroll = None;
        self.scroll_wait.set(wait);
    }

    fn apply_scroll(&self, allow_measuring: bool) {
        let wait = self.scroll_wait.get();
        if wait
            .unlaid_since
            .is_some_and(|since| since.elapsed() > LAYOUT_WAIT)
        {
            self.clear_scroll_pending();
            return;
        }
        match wait.target {
            Some(ScrollTarget::Selection) => self.scroll_into_view(allow_measuring),
            Some(ScrollTarget::Offset(y)) => {
                self.clear_scroll_pending();
                self.scroll.scroll_to(Point::new(Points::ZERO, y), false);
            }
            Some(ScrollTarget::Position(pos, options)) => {
                self.scroll_position_into_view(pos, options, allow_measuring);
            }
            None => {}
        }
    }

    /// Lets editable slots finish measuring before using geometry inside
    /// them. A slot can still be in flight on the next frame, when the
    /// request uses the geometry that is available.
    fn wait_for_scroll_geometry(&self, allow_measuring: bool) -> bool {
        let mut wait = self.scroll_wait.get();
        if allow_measuring || wait.measuring_slots == 0 {
            return false;
        }
        if wait.measure_fallback_epoch != wait.epoch {
            let target = wait.epoch;
            wait.measure_fallback_epoch = target;
            self.scroll_wait.set(wait);
            let rv = self.clone();
            self.scroll_owner.run(|| {
                spawn(async move {
                    next_frame().await;
                    if rv.scroll_wait.get().epoch == target {
                        rv.apply_scroll(true);
                    }
                });
            });
        }
        true
    }

    /// Resolve a position first against the block or text at that position.
    /// An opaque node view can enclose positions it does not lay out. Use
    /// its own box for those positions.
    fn position_rect(&self, pos: usize) -> Option<Bounds<Points>> {
        self.node_box(pos)
            .or_else(|| self.geo.borrow().caret_rect(pos, Affinity::Downstream))
            .or_else(|| self.block_edge_rect(pos))
            .or_else(|| {
                let at = self.st.borrow().doc().resolve(pos).ok()?;
                (1..=at.depth)
                    .rev()
                    .find_map(|depth| self.node_box(at.before(depth)))
            })
    }

    fn scroll_position_into_view(
        &self,
        pos: usize,
        options: RichEditorScrollOptions,
        allow_measuring: bool,
    ) {
        let height = self.viewport.get_untracked().height;
        if height <= Points::ZERO {
            return;
        }
        if pos > self.st.borrow().doc().content().size() {
            self.clear_scroll_pending();
            return;
        }
        let top = self.scrolled.get();
        let content_height = self.content_height.get_untracked();
        let max = (content_height - height).max(Points::ZERO);
        let alignment = options.block.unwrap_or(ScrollAlignment::Nearest);
        let animated = options.animated.unwrap_or(true);
        let mut wait = self.scroll_wait.get();
        let from = if let Some(sent) = wait.position_scroll {
            // Blocks mounted along the way can shift the target through their
            // effect on the spacers. Realign once the scroll and layout land,
            // or at once when what is laid out on the way changed the
            // content's height: the scroll view then keeps what it shows in
            // place, so the offset sent is not where the target is, nor where
            // the scroll lands.
            if sent.landed {
                if wait.landings >= LANDINGS {
                    self.clear_scroll_pending();
                    return;
                }
                wait.landings += 1;
                // Only once a landing: while the request waits for a layout
                // here, the user may scroll on.
                wait.position_scroll = Some(PositionScroll {
                    to: top,
                    content_height,
                    at: Instant::now(),
                    landed: false,
                    ..sent
                });
                self.scroll_wait.set(wait);
            } else if (top - sent.to.clamp(Points::ZERO, max)).abs() > SCROLL_TOLERANCE {
                if content_height == sent.content_height
                    || sent.at.elapsed() > LAYOUT_WAIT
                    || wait.estimated_jumps >= ESTIMATED_JUMPS
                {
                    return;
                }
                wait.estimated_jumps += 1;
            }
            sent.from
        } else {
            top
        };
        let mut unlaid = false;
        let rect = match unmounted_block_index(self, pos, Affinity::Downstream) {
            Some(index) => Some(estimate_block_rect(self, index)),
            None if self.wait_for_scroll_geometry(allow_measuring) => return,
            None => match self.unlaid_rect(pos, Affinity::Downstream) {
                Some(rect) => {
                    unlaid = true;
                    Some(rect)
                }
                None => self.position_rect(pos),
            },
        };
        if let Some(rect) = rect {
            // Nearest aligns against the viewport the request started from.
            let to = aligned_scroll_y(rect, height, from, alignment).clamp(Points::ZERO, max);
            if (to - top).abs() > SCROLL_TOLERANCE {
                wait.position_scroll = Some(PositionScroll {
                    from,
                    to,
                    content_height,
                    at: Instant::now(),
                    landed: false,
                });
                if unlaid {
                    wait.unlaid_since = Some(Instant::now());
                }
                self.scroll_wait.set(wait);
                self.scroll
                    .scroll_to(Point::new(Points::ZERO, to), animated);
                return;
            }
        }
        if unlaid {
            // Near the viewport now, it is laid out next: aligned again then.
            wait.unlaid_since = wait.unlaid_since.or_else(|| Some(Instant::now()));
            self.scroll_wait.set(wait);
        } else {
            self.clear_scroll_pending();
        }
    }

    pub(crate) fn scroll_target_rect(&self, state: &EditorState) -> Option<Bounds<Points>> {
        use crate::rich_editor::state::SelectionKind;
        let sel = state.selection();
        match sel.kind() {
            SelectionKind::Node(_) => self.node_selection_box(),
            SelectionKind::Text(_) => self.caret_rect(),
            SelectionKind::All(_) => self.block_edge_rect(sel.head()),
            SelectionKind::Custom(_) => {
                if let Some(cells) = sel.as_custom::<CellSelection>() {
                    self.node_box(cells.head_cell().pos)
                } else {
                    self.caret_rect()
                        .or_else(|| self.block_edge_rect(sel.head()))
                }
            }
        }
    }

    /// Where position `pos` is by an estimate, in the content box, when its
    /// block is mounted but not laid out: the core renders and lays out what
    /// a scroll view holds as it comes near the viewport (`cull.rs`,
    /// `each`'s placeholders). `None` when its place is known, or nothing
    /// that will be laid out draws it (a node view without its content).
    fn unlaid_rect(&self, pos: usize, affinity: Affinity) -> Option<Bounds<Points>> {
        let tree = self.tree.borrow();
        let geo = self.geo.borrow();
        let text = geo.text_at(pos).and_then(|id| geo.texts.get(&id));
        if text.is_some_and(|t| t.geometry.is_some()) {
            return None;
        }
        let index = block_index(self, pos, affinity)?;
        if !geo.frames.contains_key(&tree.children.get(&DOC)?[index].id) {
            return Some(estimate_block_rect(self, index));
        }
        // The innermost block around `pos` with a frame, and the one in it
        // toward `pos` when that has none. A table lays all of its cells
        // out, and its rows have no ids.
        let state = self.st.borrow();
        let at = state.doc().resolve(pos).ok()?;
        let (mut around, mut missing) = (None, None);
        for depth in 1..=at.depth {
            let id = tree.id_at(at.before(depth))?;
            if !geo.frames.contains_key(&id) {
                missing = Some(id);
                break;
            }
            around = Some((id, depth));
        }
        let (id, depth) = around?;
        let node = at.node(depth);
        let laid_out_later = if missing.is_some() {
            // Unless what draws the block left its content out.
            self.node_view(node.ty().name()).is_none() && render_kind(node) != Some("details")
        } else {
            // Its text has a frame, an estimate, and no lines yet.
            text.is_some_and(|t| t.owner.is_some())
        };
        if !laid_out_later {
            return None;
        }
        let (origin, frame) = (geo.origin(id)?, geo.frames.get(&id)?.1);
        let y = missing
            .and_then(|child| estimate_child_y(&geo, tree.children.get(&id)?, child))
            .unwrap_or_else(|| {
                let part = (pos - at.before(depth)) as f32 / node.node_size() as f32;
                origin.y + frame.size.height * part
            });
        Some(Bounds::new(
            Point::new(origin.x, y),
            Size::new(frame.size.width, px(1.0)),
        ))
    }

    /// Scrolls the estimated `rect` of a target not laid out into view, to
    /// lay it out; false when it is there already or the active request
    /// jumped [`ESTIMATED_JUMPS`] times.
    fn jump_near(&self, rect: Bounds<Points>, height: Points) -> bool {
        let top = self.scroll_y.get_untracked();
        let margin = self.props.scroll_margin.get_untracked();
        let target = reveal_offset(
            top,
            height,
            rect.origin.y,
            rect.size.height,
            margin.top,
            margin.bottom,
        )
        .map(|y| y.max(px(0.0)));
        let mut wait = self.scroll_wait.get();
        let Some(target) =
            target.filter(|&y| (y - top).0.abs() > 0.5 && wait.estimated_jumps < ESTIMATED_JUMPS)
        else {
            return false;
        };
        wait.estimated_jumps += 1;
        self.scroll_wait.set(wait);
        self.scroll.scroll_to(Point::new(px(0.0), target), false);
        true
    }

    /// Scrolls the head into view, once it is laid out: a selected node
    /// whole, as ProseMirror scrolls its DOM node, else the caret.
    fn scroll_into_view(&self, allow_measuring: bool) {
        let state = self.st.borrow().clone();
        if state
            .plugins()
            .iter()
            .any(|p| p.handle_scroll_to_selection(&state))
        {
            self.clear_scroll_pending();
            return;
        }
        let height = self.viewport.get_untracked().height;
        if height <= px(0.0) {
            return;
        }
        // A node selection's head is at the end of the selected node.
        let head = state.selection().head();
        if let Some(index) = unmounted_block_index(self, head, Affinity::Upstream) {
            if !self.jump_near(estimate_block_rect(self, index), height) {
                self.clear_scroll_pending();
            }
            return;
        }
        if self.wait_for_scroll_geometry(allow_measuring) {
            return;
        }
        if let Some(rect) = self.unlaid_rect(head, Affinity::Upstream) {
            let top = self.scroll_y.get_untracked();
            let near = rect.bottom() >= top && rect.top() <= top + height;
            let jumped = !near && self.jump_near(rect, height);
            if !near && !jumped {
                self.clear_scroll_pending();
                return;
            }
            // Near the viewport it is laid out next, and revealed exactly
            // then: `layout_rev` asks again. The scroll views around the
            // editor lay it out only near theirs.
            let mut wait = self.scroll_wait.get();
            let first = wait.unlaid_since.is_none();
            if first || jumped {
                wait.unlaid_since = Some(Instant::now());
                self.scroll_wait.set(wait);
            }
            if first {
                let content_height = self.content_height.get_untracked();
                if content_height <= height + SCROLL_TOLERANCE {
                    self.reveal_around(rect);
                } else {
                    // Its own scroll is on the way to `rect`, which moves as
                    // the texts around it are laid out.
                    self.scroll.reveal(nearest_reveal());
                }
            }
            return;
        }
        let Some(caret) = self.scroll_target_rect(&state) else {
            self.clear_scroll_pending();
            return;
        };
        self.clear_scroll_pending();
        self.scroll_selected_cell(&state, caret);
        let top = self.scroll_y.get_untracked();
        let margin = self.props.scroll_margin.get_untracked();
        if let Some(y) = reveal_offset(
            top,
            height,
            caret.origin.y,
            caret.size.height,
            margin.top,
            margin.bottom,
        ) {
            self.scroll
                .scroll_to(Point::new(px(0.0), y.max(px(0.0))), false);
        }
        self.reveal_around(caret);
    }

    /// Reveals `rect`, in the content box, in the scroll views around the
    /// editor.
    fn reveal_around(&self, rect: Bounds<Points>) {
        // An editor without a height scrolls nothing of its own, and the
        // scroll views around it can clip the caret too. Reveal the same
        // box in them as well, nearest edge first and without animation,
        // as the editor's own scroll. The box moves there in this commit,
        // before the core turns the reveal into scrolls.
        self.reveal_rect.set(rect);
        self.reveal_target.reveal(nearest_reveal());
    }
}

fn nearest_reveal() -> RevealOptions {
    RevealOptions::default()
        .vertical(ScrollAlignment::Nearest)
        .horizontal(ScrollAlignment::Nearest)
        .animated(false)
}

/// Where `child` starts in the content box, by its siblings with frames:
/// the average height past the nearest one before it. The core gives the
/// blocks it has not rendered the same average.
fn estimate_child_y(geo: &Geometry, siblings: &[BlockItem], child: u64) -> Option<Points> {
    let index = siblings.iter().position(|b| b.id == child)?;
    let height = |b: &BlockItem| geo.frames.get(&b.id).map(|(_, frame)| frame.size.height);
    let (sum, count) = siblings
        .iter()
        .filter_map(height)
        .fold((Points::ZERO, 0), |(sum, n), h| (sum + h, n + 1));
    let before = siblings[..index]
        .iter()
        .rposition(|b| height(b).is_some())?;
    let bottom = geo.origin(siblings[before].id)?.y + height(&siblings[before])?;
    Some(bottom + sum * ((index - before - 1) as f32 / count as f32))
}

/// The text position a non-text selection moves from toward `m.dir`.
///
/// A whole-document selection's edges lie outside the text, so it searches
/// inward; other selections search outward from their travel edge. When
/// extending, the starting point stays the head.
fn non_text_head(doc: &Node, sel: &Selection, m: Move) -> Option<usize> {
    let (edge, bias) = if m.extend {
        (sel.head(), -m.dir)
    } else if sel.is_all() {
        if m.dir < 0 {
            (sel.from(), 1)
        } else {
            (sel.to(), -1)
        }
    } else if m.dir < 0 {
        (sel.from(), -1)
    } else {
        (sel.to(), 1)
    };
    let pos = doc.resolve(edge).ok()?;
    Selection::find_from(&pos, bias, true)
        .or_else(|| Selection::find_from(&pos, -bias, true))
        .map(|text_sel| text_sel.head())
}

/// Where to scroll a view `height` tall, now at `top`, to show the span at
/// `y` of `h` clear of `margin_top` and `margin_bottom` (ProseMirror's
/// `scrollMargin`), or `None` when it already is. A span taller than the
/// room left shows its top. Margins that leave no room are shrunk.
fn reveal_offset(
    top: Points,
    height: Points,
    y: Points,
    h: Points,
    margin_top: Points,
    margin_bottom: Points,
) -> Option<Points> {
    let (mut mt, mut mb) = (margin_top.max(px(0.0)), margin_bottom.max(px(0.0)));
    let room = height - h;
    if mt + mb > room {
        let room = room.max(px(0.0));
        let total = mt + mb;
        if total > px(0.0) {
            mt = Points(mt.0 * room.0 / total.0);
            mb = Points(mb.0 * room.0 / total.0);
        }
    }
    if y - mt < top {
        Some(y - mt)
    } else if y + h + mb > top + height {
        Some(y + h + mb - height)
    } else {
        None
    }
}

/// Places a range of the document in the viewport, with the same nearest-edge
/// behavior as `ViewRef.reveal` for targets taller than the viewport.
fn aligned_scroll_y(
    rect: Bounds<Points>,
    height: Points,
    top: Points,
    alignment: ScrollAlignment,
) -> Points {
    let start = rect.origin.y;
    let end = start + rect.size.height - height;
    match alignment {
        ScrollAlignment::Start => start,
        ScrollAlignment::Center => (start + end) / 2.0,
        ScrollAlignment::End => end,
        _ => top.clamp(start.min(end), start.max(end)),
    }
}

/// Gives the blocks of `doc` their ids ([`Rv::sync_tree`]): walks only the
/// top-level blocks between the unchanged ones at its start and end, and
/// moves those after them by the size the edit added; the whole document
/// when that cannot be done (the first document, or inconsistent positions).
fn sync_blocks(tree: &mut Tree, geo: &mut Geometry, views: &NodeViews, doc: &Node) {
    if !sync_changed_blocks(tree, geo, views, doc) {
        sync_all_blocks(tree, geo, views, doc);
    }
}

/// [`sync_blocks`] over the whole document.
fn sync_all_blocks(tree: &mut Tree, geo: &mut Geometry, views: &NodeViews, doc: &Node) {
    let prev_blocks = tree.positions.len();
    let prev_texts = geo.texts.len();
    tree.positions.clear();
    tree.shifts.clear();
    geo.shifts.clear();
    tree.by_pos.clear();
    tree.tables.clear();
    tree.table_holders.clear();
    tree.path.clear();
    tree.path.push(DOC);
    geo.text_order.clear();
    let mut alive = FxHashSet::with_capacity_and_hasher(prev_blocks, Default::default());
    let mut texts = FxHashMap::with_capacity_and_hasher(prev_texts, Default::default());
    let mut atoms = FxHashMap::default();
    walk(
        tree,
        views,
        DOC,
        DOC,
        doc,
        0,
        &mut alive,
        &mut texts,
        &mut geo.text_order,
        &mut atoms,
    );
    tree.path.clear();
    tree.children
        .retain(|id, _| *id == DOC || alive.contains(id));
    geo.frames
        .retain(|id, _| alive.contains(&(id & !(1 << 62))));
    geo.block_rooms.get_mut().retain(|id, _| alive.contains(id));
    geo.insets.retain(|id, _| *id == DOC || alive.contains(id));
    geo.holders.retain(|id, _| alive.contains(id));
    geo.texts.retain(|id, _| texts.contains_key(id));
    for (id, start) in texts {
        let g = geo.texts.entry(id).or_default();
        g.start = start;
        g.epoch = 0;
    }
    geo.atoms = atoms.into_iter().map(|(id, pos)| (id, (pos, 0))).collect();
    tree.doc_size = doc.content().size();
}

/// [`sync_blocks`] over the changed top-level blocks; false when it cannot
/// be done that way.
fn sync_changed_blocks(tree: &mut Tree, geo: &mut Geometry, views: &NodeViews, doc: &Node) -> bool {
    // A table document's rows are not blocks: the walk flattens it to its
    // cells, which only the whole-document walk can do from the root.
    if is_table(doc) {
        return false;
    }
    let Some(old) = tree.children.get(&DOC) else {
        return false;
    };
    let content = doc.content();
    let (old_len, new_len) = (old.len(), content.child_count());
    let (head, tail) = content.shared_ends(old.iter().map(|item| &item.node));
    if head == 0 && tail == 0 {
        return false;
    }
    let (old_end, new_end) = (old_len - tail, new_len - tail);
    // Where the changed blocks start (the same before and after), and where
    // the unchanged ones after them start, before and after: the edit added
    // what the document grew by.
    let delta = content.size() as isize - tree.doc_size as isize;
    let block_end = |item: &BlockItem| tree.pos(item.id).map(|pos| pos + item.node.node_size());
    let mid_start = match head {
        0 => Some(0),
        _ => block_end(&old[head - 1]),
    };
    let old_tail_start = match old.get(old_end) {
        Some(item) => tree.pos(item.id),
        None => Some(usize::MAX),
    };
    let (Some(mid_start), Some(old_tail_start)) = (mid_start, old_tail_start) else {
        return false;
    };
    let mut new = Vec::with_capacity(new_end - head);
    let mut pos = mid_start;
    for i in head..new_end {
        let child = content.child(i);
        new.push((child.clone(), pos));
        pos += child.node_size();
    }
    // The blocks the change had, however deep.
    let mut old_mid = Vec::new();
    for item in &old[head..old_end] {
        subtree_ids(tree, item.id, &mut old_mid);
    }
    let Some(table_start) = table_boundary(tree, mid_start) else {
        return false;
    };
    let Some(table_end) = table_boundary(tree, old_tail_start) else {
        return false;
    };
    if table_end < table_start {
        return false;
    }
    let one_in_place = old_end - head == 1 && new_end - head == 1;
    let new_has_table = new.iter().any(|(node, _)| node_has_table(node));
    if one_in_place && (table_start < table_end || new_has_table) {
        let kept = old[..head].iter().chain(&old[old_len - tail..]);
        let shares = |node: &Node| kept.clone().any(|kept| kept.node.ptr_eq(node));
        if old[head..old_end].iter().any(|item| shares(&item.node))
            || new.iter().any(|(node, _)| shares(node))
        {
            return false;
        }
    }
    if !one_in_place && (table_start < table_end || new_has_table) {
        return false;
    }
    // The document-order table list is spliced rather than rebuilt. A
    // holder in the change holds tables only from inside it (the blocks are
    // top-level here), so the walk rebuilds those holders; `tree.tables`
    // keeps its unchanged entries around the splice. The positions are read
    // before the shift below is recorded.
    let table_range = table_start..table_end;
    for id in &old_mid {
        tree.table_holders.remove(id);
        tree.table_holders.remove(&slot_id(*id));
    }
    let tables_len = tree.tables.len();
    // The blocks after the change, however deep: the end of the list by
    // position. The walk adds the change's between those before and them.
    let mut by_pos = std::mem::take(&mut tree.by_pos);
    let first_moved = by_pos.partition_point(|&(pos, _)| pos < old_tail_start);
    // Recorded before the walk, so the positions it writes are past it.
    if delta != 0 && first_moved < by_pos.len() {
        tree.shifts.push(old_tail_start, delta);
        geo.shifts.push(old_tail_start, delta);
    }
    let first_mid = by_pos.partition_point(|&(pos, _)| pos < mid_start);

    let mut items = tree.children.remove(&DOC).unwrap_or_default();
    let mut alive = FxHashSet::default();
    let mut texts = FxHashMap::default();
    let mut text_order = Vec::new();
    let mut atoms = FxHashMap::default();
    tree.path.clear();
    tree.path.push(DOC);
    let mid = walk_items(
        tree,
        views,
        DOC,
        &items[head..old_end],
        &new,
        &mut alive,
        &mut texts,
        &mut text_order,
        &mut atoms,
    );
    tree.path.clear();
    let new_tables_len = tree.tables.len() - tables_len;
    if table_range.start < table_range.end || new_tables_len != 0 {
        let new_tables = tree.tables.split_off(tables_len);
        replace_range(&mut tree.tables, table_range, new_tables);
    }
    items.splice(head..old_end, mid);
    tree.children.insert(DOC, items);

    for id in old_mid {
        if alive.contains(&id) {
            continue;
        }
        tree.children.remove(&id);
        tree.positions.remove(&id);
        geo.frames.remove(&id);
        geo.block_rooms.get_mut().remove(&id);
        geo.frames.remove(&slot_id(id));
        geo.insets.remove(&id);
        geo.holders.remove(&id);
        geo.texts.remove(&id);
        geo.atoms.remove(&id);
    }
    // The blocks after the change keep their recorded positions: the shift
    // applies when one is read (the change's own, written after it, skip it).
    let mid_by_pos = std::mem::take(&mut tree.by_pos);
    replace_moving(&mut by_pos, first_mid..first_moved, mid_by_pos, delta);
    tree.by_pos = by_pos;
    let epoch = geo.shifts.epoch();
    for (id, start) in texts {
        let g = geo.texts.entry(id).or_default();
        g.start = start;
        g.epoch = epoch;
    }
    geo.atoms
        .extend(atoms.into_iter().map(|(id, pos)| (id, (pos, epoch))));
    // The textblocks in order: those before the change, the change's, those
    // after it moved.
    let order = &mut geo.text_order;
    let before = order.partition_point(|&(start, _)| start <= mid_start);
    let after = order.partition_point(|&(start, _)| start <= old_tail_start);
    replace_moving(order, before..after, text_order, delta);
    tree.doc_size = content.size();
    // Reads pay for each pending shift: past a few, apply them all.
    if tree.shifts.len() >= MAX_SHIFTS {
        tree.flush_shifts();
        geo.flush_shifts();
    }
    true
}

/// How many shifts [`sync_changed_blocks`] leaves pending before applying
/// them to every position: each costs every later read a comparison, the
/// flush costs one pass over the blocks.
const MAX_SHIFTS: usize = 32;

/// Whether `node` is or contains a table. Textblocks and leaves cannot
/// hold one; other containers are scanned only for multi-block changes.
fn node_has_table(node: &Node) -> bool {
    if is_table(node) {
        return true;
    }
    if node.is_textblock() || node.is_leaf() {
        return false;
    }
    (0..node.content().child_count()).any(|i| node_has_table(node.content().child(i)))
}

/// A range of the document that is not drawn (the content of a closed
/// `details`), and where a caret in it goes instead.
#[derive(Clone, Copy)]
struct Hidden {
    start: usize,
    end: usize,
    /// The end of the block's summary line, which is always drawn.
    escape: usize,
}

impl Hidden {
    /// It in `mapping`'s document: inserted content is inside it, deleted
    /// content leaves it.
    fn mapped(&self, mapping: &Mapping) -> Hidden {
        Hidden {
            start: mapping.map(self.start, 1),
            end: mapping.map(self.end, -1),
            escape: mapping.map(self.escape, -1),
        }
    }
}

/// What a `details` block `id` hides and where a caret in it goes, from the
/// tree's positions.
fn details_span(tree: &Tree, id: u64) -> Option<Hidden> {
    let children = tree.children.get(&id)?;
    let content = children
        .iter()
        .find(|b| b.node.ty().name() == crate::rich_editor::details::CONTENT)?;
    let start = tree.pos(content.id)?;
    let escape = match children
        .iter()
        .find(|b| b.node.ty().name() == crate::rich_editor::details::SUMMARY)
    {
        Some(summary) => tree.pos(summary.id)? + summary.node.node_size() - 1,
        None => tree.pos(id)?,
    };
    Some(Hidden {
        start,
        end: start + content.node.node_size(),
        escape,
    })
}

/// `from`..`to` moved to the summary line of the outermost closed block
/// around either end, when one is in content that is not drawn.
fn escape(doc: &Node, hidden: &[Hidden], from: usize, to: usize) -> Option<Selection> {
    let around = |pos: usize| {
        hidden
            .iter()
            .filter(|range| range.start < pos && pos < range.end)
            .min_by_key(|range| range.start)
    };
    let out = around(from).or_else(|| around(to))?;
    let there = doc.resolve(out.escape).ok()?;
    Some(Selection::near(&there, -1))
}

/// Block `id` and the blocks in it, however deep.
fn subtree_ids(tree: &Tree, id: u64, out: &mut Vec<u64>) {
    out.push(id);
    if let Some(children) = tree.children.get(&id) {
        for child in children {
            subtree_ids(tree, child.id, out);
        }
    }
}

/// How many of the document-order tables start before `pos`; `None` when
/// the tree's positions are inconsistent, which has the edit walk all.
fn table_boundary(tree: &Tree, pos: usize) -> Option<usize> {
    let (mut lo, mut hi) = (0, tree.tables.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let at = tree.pos(tree.tables[mid].0)?;
        if at < pos {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    Some(lo)
}

/// Replaces `range` with `replacement`, in place when their lengths match:
/// typing in a table does not move every table after it in the vector.
fn replace_range<T>(items: &mut Vec<T>, range: Range<usize>, replacement: Vec<T>) {
    if range.len() == replacement.len() {
        for (place, item) in items[range].iter_mut().zip(replacement) {
            *place = item;
        }
    } else {
        items.splice(range, replacement);
    }
}

/// [`replace_range`] in a list by position, the entries after the range moved
/// by `delta`.
fn replace_moving(
    entries: &mut Vec<(usize, u64)>,
    range: Range<usize>,
    replacement: Vec<(usize, u64)>,
    delta: isize,
) {
    let after = range.start + replacement.len();
    replace_range(entries, range, replacement);
    if delta != 0 {
        for (pos, _) in &mut entries[after..] {
            *pos = pos.wrapping_add_signed(delta);
        }
    }
}

/// The walk of [`Rv::sync_tree`] over `node`'s children (content starting
/// at `start`), rendered in box `parent`.
#[allow(clippy::too_many_arguments, reason = "the walk's accumulators")]
fn walk(
    tree: &mut Tree,
    views: &NodeViews,
    id: u64,
    parent: u64,
    node: &Node,
    start: usize,
    alive: &mut FxHashSet<u64>,
    texts: &mut FxHashMap<u64, usize>,
    text_order: &mut Vec<(usize, u64)>,
    atoms: &mut FxHashMap<u64, usize>,
) {
    let old = tree.children.remove(&id).unwrap_or_default();
    let children = child_blocks(node, start);
    let items = walk_items(
        tree, views, parent, &old, &children, alive, texts, text_order, atoms,
    );
    tree.children.insert(id, items);
}

/// The blocks among `node`'s children (content starting at `start`), with
/// their positions.
fn child_blocks(node: &Node, start: usize) -> Vec<(Node, usize)> {
    // A table's children are its cells, row after row: rows have no view,
    // the table is the grid its cells are placed in.
    if is_table(node) {
        let mut cells = Vec::new();
        let mut row_pos = start;
        for row in node.content().iter() {
            let mut cell_pos = row_pos + 1;
            for cell in row.content().iter() {
                cells.push((cell.clone(), cell_pos));
                cell_pos += cell.node_size();
            }
            row_pos += row.node_size();
        }
        cells
    } else {
        let mut pos = start;
        node.content()
            .iter()
            .map(|child| {
                let at = pos;
                pos += child.node_size();
                (child.clone(), at)
            })
            .collect()
    }
}

/// The blocks `children` are, in box `parent`, reusing the ids of `old`
/// (the blocks they were).
#[allow(clippy::too_many_arguments, reason = "the walk's accumulators")]
fn walk_items(
    tree: &mut Tree,
    views: &NodeViews,
    parent: u64,
    old: &[BlockItem],
    children: &[(Node, usize)],
    alive: &mut FxHashSet<u64>,
    texts: &mut FxHashMap<u64, usize>,
    text_order: &mut Vec<(usize, u64)>,
    atoms: &mut FxHashMap<u64, usize>,
) -> Vec<BlockItem> {
    let mut used = vec![false; old.len()];
    let mut by_ptr: Option<rustc_hash::FxHashMap<usize, VecDeque<usize>>> = None;
    let mut items = Vec::with_capacity(children.len());
    for (index, (child, pos)) in children.iter().enumerate() {
        let (child, pos) = (child, *pos);
        tree.walked += 1;
        // The same node first (at the same index in O(1), else indexed by
        // pointer), then the node at its index with its type.
        let same_ptr = if old
            .get(index)
            .is_some_and(|b| !used[index] && b.node.ptr_eq(child))
        {
            Some(index)
        } else {
            let map = by_ptr.get_or_insert_with(|| {
                let mut m: rustc_hash::FxHashMap<usize, VecDeque<usize>> =
                    rustc_hash::FxHashMap::default();
                for (i, b) in old.iter().enumerate() {
                    if !used[i] {
                        m.entry(b.node.as_ptr()).or_default().push_back(i);
                    }
                }
                m
            });
            map.get_mut(&child.as_ptr()).and_then(|q| {
                while let Some(i) = q.pop_front() {
                    if !used[i] {
                        return Some(i);
                    }
                }
                None
            })
        };
        let matched = same_ptr.or_else(|| {
            old.get(index)
                .filter(|b| !used[index] && b.node.ty() == child.ty())
                .map(|_| index)
        });
        let child_id = match matched {
            Some(i) => {
                used[i] = true;
                old[i].id
            }
            None => {
                tree.next += 1;
                tree.next
            }
        };
        alive.insert(child_id);
        let epoch = tree.shifts.epoch();
        tree.positions.insert(child_id, (pos, epoch));
        tree.by_pos.push((pos, child_id));
        items.push(BlockItem {
            id: child_id,
            node: child.clone(),
            parent,
        });
        let view = views.get(child.ty().name());
        if is_table(child) && view.is_none() {
            tree.tables.push((child_id, child.clone()));
            let Tree {
                path,
                table_holders,
                ..
            } = &mut *tree;
            for holder in path.iter().filter(|holder| **holder != DOC) {
                table_holders.entry(*holder).or_default().push(child_id);
            }
        }
        let atom = match view {
            Some(v) => !v.editable_content_slot(),
            None => child.is_leaf() || child.is_atom() && !child.is_textblock(),
        };
        if atom {
            atoms.insert(child_id, pos);
        } else if child.is_textblock() {
            texts.insert(child_id, pos + 1);
            text_order.push((pos + 1, child_id));
        } else {
            let box_id = if view.is_some() {
                slot_id(child_id)
            } else {
                child_id
            };
            let depth = tree.path.len();
            tree.path.push(child_id);
            if box_id != child_id {
                tree.path.push(box_id);
            }
            walk(
                tree,
                views,
                child_id,
                box_id,
                child,
                pos + 1,
                alive,
                texts,
                text_order,
                atoms,
            );
            tree.path.truncate(depth);
        }
    }
    items
}

/// The session of a view without one: from the `schema`, `content` and
/// `plugins` props.
fn own_session(props: &RichEditorProps) -> EditorSession {
    let schema = props
        .schema
        .get_untracked()
        .and_then(|json| match SchemaSpec::from_json(&json) {
            Ok(schema) => Some(schema),
            Err(e) => {
                log::warn!("RichEditor: the schema cannot be read ({e}); the starter's is used");
                None
            }
        })
        .unwrap_or_else(starter::schema);
    let names: Vec<String> = props
        .plugins
        .get_untracked()
        .map(|list| list.iter().map(|s| s.to_string()).collect())
        .unwrap_or_else(|| vec!["starter".into()]);
    let starter_on = names.iter().any(|n| n == "starter");
    let mut plugins: Vec<Plugin> = Vec::new();
    for name in &names {
        match name.as_str() {
            "starter" => plugins.extend(starter::plugins(&schema)),
            "history" if !starter_on => plugins.push(history(HistoryOptions::default())),
            "baseKeymap" if !starter_on => {
                plugins.push(crate::rich_editor::extensions::keymap(base_keymap()))
            }
            "markdown" => plugins.extend(crate::rich_editor::extensions::markdown::markdown(
                Default::default(),
            )),
            "history" | "baseKeymap" => {}
            other => log::warn!("RichEditor: no built-in plugins named {other:?}"),
        }
    }
    let mut config = EditorStateConfig::new(schema.clone()).plugins(plugins.clone());
    if let Some(json) = props.content.get_untracked() {
        match schema.node_from_json(&json) {
            Ok(doc) => config = config.doc(doc),
            Err(e) => log::warn!("RichEditor: the content cannot be read: {e}"),
        }
    }
    let state = EditorState::create(config).unwrap_or_else(|e| {
        log::warn!("RichEditor: the state cannot be made ({e}); an empty one is used");
        EditorState::create(EditorStateConfig::new(schema))
            .expect("an empty state of a valid schema")
    });
    EditorSession::new(state, NodeViews::new())
}

/// The base keymap of the platform the view runs on.
fn base_keymap_for(mac: bool) -> Vec<(String, crate::rich_editor::commands::BoxCommand)> {
    if mac {
        crate::rich_editor::commands::mac_base_keymap()
    } else {
        crate::rich_editor::commands::pc_base_keymap()
    }
}

/// Whether a mark leaves at the end of its textblock with ArrowRight
/// (Tiptap's `exitable`).
pub(crate) fn mark_exitable(mark: &Mark) -> bool {
    mark.ty().spec().exitable
}

/// The transaction inserting the default textblock at a gap cursor (the
/// types the parent's content needs around text there), with the caret in
/// it.
pub(crate) fn fill_gap(state: &EditorState) -> Option<Transaction> {
    let from = state.selection().resolved_from().clone();
    let wrapping = from
        .parent()
        .content_match_at(from.index(from.depth))?
        .find_wrapping(&state.schema().text_type())?;
    let mut fragment = Fragment::empty();
    for ty in wrapping.iter().rev() {
        fragment = Fragment::from(ty.create_and_fill(None, fragment, Vec::new())?);
    }
    let mut tr = state.tr();
    tr.replace(from.pos, from.pos, Slice::new(fragment, 0, 0))
        .ok()?;
    let inside = tr.doc().resolve(from.pos + 1).ok()?;
    tr.set_selection(Selection::near(&inside, 1));
    Some(tr)
}

/// prosemirror-view's drop of `slice` at `insert`: the selection deleted
/// first when `moved`, the slice inserted where `insert` maps to (a single
/// closed node as that node), then selected; `None` when nothing changes.
/// `node` as it goes at `pos` in `doc`: as it is where it fits, else in
/// a copy of `home` (the parent it left) when that fits, else in the
/// schema's first wrapping; none where nothing does.
fn wrapped(doc: &Node, pos: usize, node: Node, home: Option<&Node>) -> Option<Node> {
    let rp = doc.resolve(pos).ok()?;
    let (parent, index) = (rp.parent(), rp.index(rp.depth));
    if parent.can_replace_with(index, index, node.ty(), None) {
        return Some(node);
    }
    if let Some(home) = home
        && home.ty().content_match().match_type(node.ty()).is_some()
        && parent.can_replace_with(index, index, home.ty(), None)
    {
        return home
            .ty()
            .create(Some(home.attrs().clone()), Fragment::from(node), vec![])
            .ok();
    }
    let wrappers = parent.content_match_at(index)?.find_wrapping(node.ty())?;
    wrappers.iter().rev().try_fold(node, |inner, ty| {
        ty.create(None, Fragment::from(inner), vec![]).ok()
    })
}

pub(crate) fn drop_transaction(
    state: &EditorState,
    slice: &Slice,
    insert: usize,
    moved: bool,
    source: Option<(usize, usize)>,
) -> Option<Transaction> {
    let mut tr = state.tr();
    // The parent the moved block leaves, which wraps it again where the
    // drop's place takes it only wrapped (an item dropped out of its list).
    let home = source
        .and_then(|(from, _)| state.doc().resolve(from).ok())
        .filter(|rp| rp.depth > 0)
        .map(|rp| rp.parent().clone());
    match (moved, source) {
        (true, Some((from, to))) => {
            // A parent left empty goes with its last child (a list whose
            // only item moves away).
            let (mut from, mut to) = (from, to);
            while let Ok(rp) = state.doc().resolve(from) {
                if rp.depth == 0 || rp.start(rp.depth) != from || rp.end(rp.depth) != to {
                    break;
                }
                (from, to) = (rp.before(rp.depth), rp.after(rp.depth));
            }
            tr.delete(from, to).ok()?;
        }
        (true, None) => {
            tr.delete_selection();
        }
        (false, _) => {}
    }
    let pos = tr.mapping.map(insert, 1);
    let single = (slice.open_start == 0 && slice.open_end == 0 && slice.content.child_count() == 1)
        .then(|| slice.content.first_child().cloned())
        .flatten();
    let single = single.and_then(|node| wrapped(tr.doc(), pos, node, home.as_ref()));
    let before = tr.doc().clone();
    match &single {
        Some(node) => {
            tr.replace_range_with(pos, pos, node.clone()).ok()?;
        }
        None => {
            tr.replace_range(pos, pos, slice.clone()).ok()?;
        }
    }
    if *tr.doc() == before {
        return None;
    }
    let at = tr.doc().resolve(pos).ok()?;
    let selection = match &single {
        Some(node)
            if NodeSelection::is_selectable(node)
                && at.node_after().is_some_and(|n| n.same_markup(node)) =>
        {
            NodeSelection::new(at).into()
        }
        _ => {
            let mut end = tr.mapping.map(insert, 1);
            if let Some(last) = tr.mapping.maps.last() {
                last.for_each(|_, _, _, new_to| end = new_to);
            }
            let end = tr.doc().resolve(end).ok()?;
            TextSelection::between(&at, &end, None)
        }
    };
    tr.set_selection(selection);
    tr.set_origin(TransactionOrigin::Drop);
    tr.set_meta("uiEvent", Value::from("drop"));
    tr.scroll_into_view();
    Some(tr)
}

/// The node selection of the inline atom right beside a caret toward
/// `dir`, when its type can be selected and `shown` says its selection
/// shows (prosemirror-view's `selectHorizontally`). Atoms whose spec turns
/// `selectable` off (a mention, a hard break) are left to the caret, which
/// steps over them.
fn inline_node_beside(
    doc: &Node,
    sel: &Selection,
    dir: i32,
    shown: impl Fn(&Node) -> bool,
) -> Option<Selection> {
    if !sel.empty() || sel.as_text().is_none() {
        return None;
    }
    let head = sel.resolved_head();
    // An atom is a child of the textblock, so it is beside the caret only
    // between children; inside a text, `node_after` and `node_before`
    // would cut a copy of it on every press.
    if head.text_offset() != 0 || !head.parent().inline_content() {
        return None;
    }
    let node = if dir > 0 {
        head.node_after()
    } else {
        head.node_before()
    }?;
    if node.is_text() || !node.is_atom() || !NodeSelection::is_selectable(&node) || !shown(&node) {
        return None;
    }
    let from = if dir > 0 {
        head.pos
    } else {
        head.pos - node.node_size()
    };
    Some(NodeSelection::create(doc, from))
}

/// A textblock's content as text: its texts, and U+FFFC for each inline
/// leaf, so offsets are the content's.
pub(crate) fn inline_text(block: &Node) -> String {
    let mut out = String::new();
    for child in block.content().iter() {
        match child.text() {
            Some(t) => out.push_str(t),
            None => {
                for _ in 0..child.node_size() {
                    out.push('\u{FFFC}');
                }
            }
        }
    }
    out
}

/// The grapheme boundaries of `text` as UTF-16 offsets.
fn boundaries(text: &str) -> Vec<usize> {
    let mut out = vec![0];
    let mut at = 0;
    for g in text.graphemes(true) {
        at += g.encode_utf16().count();
        out.push(at);
    }
    out
}

// A single step needs just one stop. Give the cursor the entire text
// for context, including when the caret is already inside a grapheme.
fn next_boundary(text: &str, off: usize) -> Option<usize> {
    let (from, units) = utf16_position(text, off);
    let mut cursor = GraphemeCursor::new(from, text.len(), true);
    let next = cursor.next_boundary(text, 0).ok()??;
    Some(units + utf16_len(&text[from..next]))
}

fn prev_boundary(text: &str, off: usize) -> Option<usize> {
    // Start after the scalar containing the preceding UTF-16 unit. This
    // also rounds up a position between the halves of a surrogate pair.
    let (from, units) = utf16_position(text, off.checked_sub(1)?);
    let Some(ch) = text[from..].chars().next() else {
        return Some(units);
    };
    let mut cursor = GraphemeCursor::new(from + ch.len_utf8(), text.len(), true);
    let prev = cursor.prev_boundary(text, 0).ok()??;
    Some(units - utf16_len(&text[prev..from]))
}

/// The UTF-16 length of what Backspace takes before `off` (UTF-16) in
/// `text` when that is a code point of a cluster rather than the cluster
/// ([`backspace_len`]). `None` for a cluster that goes whole, which
/// [`Rv::char_step`] finds.
fn backspace_code_point(text: &str, off: usize) -> Option<usize> {
    let before = utf16_slice(text, 0, off);
    let cluster = before.graphemes(true).next_back()?;
    let taken = &before[before.len() - backspace_len(before)..];
    (taken.len() < cluster.len()).then(|| utf16_len(taken))
}

/// The first word end after `off` or the last word start before it (UTF-16).
/// Segment in document order in both directions so a word containing the
/// caret keeps its full context. Only the last start is needed going back.
fn word_edge(text: &str, off: usize, dir: i32) -> Option<usize> {
    let mut at = 0;
    let mut previous = None;
    for word in text.split_word_bounds() {
        let start = at;
        at += utf16_len(word);
        if dir > 0 {
            if at > off && word.chars().any(char::is_alphanumeric) {
                return Some(at);
            }
        } else {
            if start < off && word.chars().any(char::is_alphanumeric) {
                previous = Some(start);
            }
            if at >= off {
                break;
            }
        }
    }
    previous
}

/// The platform's dictionary word (UTF-16 range) at UTF-16 offset `off` of
/// `text` when the character there (the one before, at the end) is Chinese
/// or Japanese; `nsh_core::words`.
fn spaceless_word_at(text: &str, off: usize) -> Option<(usize, usize)> {
    let mut units = 0;
    let mut probe = None;
    for (i, c) in text.char_indices() {
        if units >= off {
            probe = Some(i);
            break;
        }
        units += c.len_utf16();
    }
    let probe = match probe {
        Some(i) => i,
        None => text.char_indices().next_back()?.0,
    };
    let word = nsh_core::words::spaceless_word_at(text, probe)?;
    let a = utf16_len(&text[..word.start]);
    Some((a, a + utf16_len(&text[word])))
}

/// The word or textblock under a double or triple press and its drag.
fn press_unit(doc: &Node, pos: usize, clicks: u32) -> Option<(usize, usize)> {
    if clicks == 2 {
        return word_at(doc, pos);
    }
    let p = doc.resolve(pos).ok()?;
    (p.depth > 0 && p.parent().is_textblock()).then(|| (p.start(p.depth), p.end(p.depth)))
}

/// The word at `pos` (document positions), for a double press.
pub(crate) fn word_at(doc: &Node, pos: usize) -> Option<(usize, usize)> {
    let p = doc.resolve(pos).ok()?;
    if !p.parent().inline_content() {
        return None;
    }
    let start = p.start(p.depth);
    let text = inline_text(p.parent());
    let off = pos - start;
    let end = utf16_len(&text);
    if let Some((a, b)) = spaceless_word_at(&text, off) {
        return Some((start + a, start + b));
    }
    let mut at = 0;
    for w in text.split_word_bounds() {
        let len = w.encode_utf16().count();
        if off >= at && off < at + len || (off == at + len && at + len == end) {
            return Some((start + at, start + at + len));
        }
        at += len;
    }
    Some((pos, pos))
}

/// The insertions a change of the sink's text makes: an input method's
/// commit as one, else each character on its own, as it was typed. A
/// platform may coalesce a frame's keys (or a test's typed string) into one
/// change; input rules must still see each character.
fn typed_pieces(text: &str, composed: bool) -> Vec<&str> {
    if composed {
        return vec![text];
    }
    text.char_indices()
        .map(|(i, c)| &text[i..i + c.len_utf8()])
        .collect()
}

/// `selection` widened to the whole sibling blocks it spans, when it spans
/// more than one parent.
fn blocks_selection(doc: &Node, selection: &Selection) -> Option<Selection> {
    let (a, h) = (
        doc.resolve(selection.anchor()).ok()?,
        doc.resolve(selection.head()).ok()?,
    );
    if a.same_parent(&h) {
        return None;
    }
    let range = a.block_range(&h, None)?;
    let (start, end) = (
        doc.resolve(range.start()).ok()?,
        doc.resolve(range.end()).ok()?,
    );
    let (anchor, head) = if h.pos >= a.pos {
        (start, end)
    } else {
        (end, start)
    };
    Some(TextSelection::between(&anchor, &head, None))
}

/// The boxes to give the mounted textblocks for selection `from..to`:
/// each mounted block in it whose part of it changed, and each block no
/// longer in it with boxes drawn, with `active` (the blocks with boxes)
/// and their `keys` brought up to date. Only the mounted blocks draw boxes
/// (a block mounting later finds its own), and a block whose part of the
/// selection is the one its boxes were found for keeps them: dragging
/// across many blocks finds boxes for the two ends, not for every block
/// between, and leaves the blocks between as they are.
fn selection_rect_updates(
    geo: &Geometry,
    from: usize,
    to: usize,
    active: &mut FxHashSet<u64>,
    keys: &mut FxHashMap<u64, SelectionKey>,
    mounted: impl Fn(u64) -> bool,
) -> Vec<(u64, BlockRects)> {
    let mut next_active = FxHashSet::default();
    let mut out = Vec::new();
    for id in geo.text_ids_in(from, to) {
        if !mounted(id) {
            continue;
        }
        let Some(key) = geo.selection_key(id, from, to) else {
            continue;
        };
        if active.contains(&id) && keys.get(&id) == Some(&key) {
            next_active.insert(id);
            continue;
        }
        let rects = geo.text_range_rects(id, from, to);
        if rects.is_empty() {
            keys.remove(&id);
            if active.contains(&id) {
                out.push((id, rects));
            }
        } else {
            next_active.insert(id);
            keys.insert(id, key);
            out.push((id, rects));
        }
    }
    for id in std::mem::replace(active, next_active) {
        if !active.contains(&id) {
            keys.remove(&id);
            if mounted(id) {
                out.push((id, Vec::new()));
            }
        }
    }
    out
}

/// The composition's `edit` of `state`. `None` when the document does not
/// read the text it replaces around the caret.
pub(super) fn composed_transaction(
    state: &EditorState,
    edit: &ComposedEdit,
) -> Option<Transaction> {
    let (before, after, text) = (&*edit.before, &*edit.after, &*edit.text);
    let mut tr = if before.is_empty() && after.is_empty() {
        let mut tr = match state.selection().is_gap_cursor() {
            true => fill_gap(state)?,
            false => state.tr(),
        };
        tr.insert_text(text, None, None);
        tr
    } else {
        let (from, to) = caret_text_range(state, before, after)?;
        let (gone, put) = replacement(before, after, text);
        let mut tr = state.tr();
        if let Some(replaced) = &edit.restores
            && restore(&mut tr, from, to, &replaced.0).is_some()
        {
            // Back as it was before the composition.
        } else if put.is_empty() {
            let to = from + gone;
            let marks = state.doc().resolve(to).ok()?.marks();
            tr.delete(from, to).ok()?;
            // What is composed next there keeps the marks. A caret further on
            // has those of the text it is in.
            if tr.selection().head() == from {
                tr.ensure_marks(marks);
            }
        } else {
            insert_over(&mut tr, text, from, before, after);
        }
        tr
    };
    tr.set_origin(TransactionOrigin::Input);
    tr.scroll_into_view();
    tr.set_meta("composition", Value::from(edit.composition));
    Some(tr)
}

/// The selection of `state` that a composed text goes in for, in place of
/// the text `before` the caret and `after` it.
fn replaced(state: &EditorState, before: &str, after: &str) -> Option<Replaced> {
    let over = before.is_empty() && after.is_empty() && !state.selection().empty();
    over.then(|| Replaced(state.clone()))
}

/// Puts what `was` has selected in place of `from..to`, the text that
/// replaced it, and selects it. `None`, with `tr` as it was, for what does
/// not go in where that text is (a block, table cells).
fn restore(tr: &mut Transaction, from: usize, to: usize, was: &EditorState) -> Option<()> {
    let selection = was.selection();
    if selection.is_all() {
        let doc = tr.doc();
        let only = doc.child_count() == 1 && doc.child(0).content().size() == to - from;
        let size = doc.content().size();
        if !only {
            return None;
        }
        tr.replace_with(0, size, was.doc().content().clone()).ok()?;
        let all = AllSelection::new(tr.doc());
        tr.set_selection(all.into());
        return Some(());
    }
    let node = selection.as_node();
    if !(selection.as_text().is_some() || node.is_some_and(|n| n.node().is_inline())) {
        return None;
    }
    let slice = was
        .doc()
        .slice(selection.from(), selection.to(), false)
        .ok()?;
    // The block can be of another type by now, which has no place for it.
    let mut fits = Transform::new(tr.doc().clone());
    fits.replace(from, to, slice.clone()).ok()?;
    let end = from + (selection.to() - selection.from());
    if fits.doc().slice(from, end, false).ok()? != slice {
        return None;
    }
    tr.replace(from, to, slice).ok()?;
    let at = |pos: usize| from + (pos - selection.from());
    let selection = match node {
        Some(_) => NodeSelection::create(tr.doc(), from),
        None => TextSelection::create(tr.doc(), at(selection.anchor()), Some(at(selection.head()))),
    };
    tr.set_selection(selection);
    Some(())
}

/// The selection as an input method's text replaces it: from the first text to
/// the last of a document selected as a whole.
fn selected_text(state: &EditorState) -> Selection {
    let selection = state.selection();
    if !selection.is_all() {
        return selection.clone();
    }
    TextSelection::between(selection.resolved_from(), selection.resolved_to(), None)
}

/// The range of the text `before` the caret and `after` it, when the
/// caret's textblock reads the two there.
fn caret_text_range(state: &EditorState, before: &str, after: &str) -> Option<(usize, usize)> {
    let selection = state.selection();
    if selection.as_text().is_none() || !selection.empty() {
        return None;
    }
    let head = selection.head();
    let at = state.doc().resolve(head).ok()?;
    if !at.parent().inline_content() {
        return None;
    }
    if before.is_empty() && after.is_empty() {
        return Some((head, head));
    }
    let line = inline_text(at.parent());
    let offset = head - at.start(at.depth);
    let (back, ahead) = (utf16_len(before), utf16_len(after));
    let reads = back <= offset
        && utf16_slice(&line, offset - back, offset) == before
        && utf16_slice(&line, offset, offset + ahead) == after;
    reads.then(|| (head - back, head + ahead))
}

/// The text `before` the caret and the `text` that replaces it and the text
/// `after` it, both cut where the rest is the same. That end stays as it is,
/// with its marks, mentions and links: a correction can be further back than
/// the caret (iOS makes one as a tap moves the caret). The first character is
/// replaced in any case: the new text has its marks.
fn changed_text<'a, 'b>(before: &'a str, after: &str, text: &'b str) -> (&'a str, &'b str) {
    let kept = match (before.char_indices().nth(1), after) {
        (Some((second, _)), "") => common_suffix(&before[second..], text),
        _ => 0,
    };
    (&before[..before.len() - kept], &text[..text.len() - kept])
}

/// How much of the text `before` the caret and `after` it goes for `text`
/// (UTF-16 units), from its start, and what comes in its place: what changes
/// ([`changed_text`]). What is only added where no word begins goes in as if
/// typed there ("wil now" to "will now"): the space or mention that stands
/// after the word has other marks.
fn replacement<'a>(before: &str, after: &str, text: &'a str) -> (usize, &'a str) {
    let (before, text) = changed_text(before, after, text);
    let word_begins = before.starts_with(char::is_alphanumeric)
        || before.is_empty() && after.starts_with(char::is_alphanumeric);
    let added = text
        .strip_suffix(after)
        .and_then(|text| text.strip_suffix(before))
        .filter(|added| !added.is_empty() && !word_begins);
    match added {
        Some(added) => (0, added),
        None => (utf16_len(before) + utf16_len(after), text),
    }
}

/// Puts `text` over the text from `from` on, which is `before` the caret and
/// `after` it. A caret there ends after it, where the sink's own caret stands
/// for it ([`SinkEdit::caret`]), also when the text replaced started at the
/// caret (which maps the caret before the new text).
fn insert_over(tr: &mut Transaction, text: &str, from: usize, before: &str, after: &str) {
    let (gone, put) = replacement(before, after, text);
    tr.insert_text(put, Some(from), Some(from + gone));
    let end = from + utf16_len(text);
    if tr.selection().head() < end {
        let caret = TextSelection::create(tr.doc(), end, None);
        tr.set_selection(caret);
    }
}

/// Whether the text an input method composes in (`old`: the document and
/// the caret) is as it was in the new one (`now`): the text of the caret's
/// textblock before the caret still ends with what it was, and the text
/// after it still starts with what it was.
/// A remote edit further along the line, or in another block, leaves it; a
/// clear or a new document replaces it.
fn same_caret_text(old: &(Node, usize), now: &(Node, usize)) -> bool {
    let around = |(doc, head): &(Node, usize)| {
        let at = doc.resolve(*head).ok()?;
        let parent = at.parent();
        let leaf = Some("\u{fffc}");
        Some((
            parent.text_between(0, at.parent_offset, None, leaf),
            parent.text_between(at.parent_offset, parent.content().size(), None, leaf),
        ))
    };
    match (around(old), around(now)) {
        (Some((old_before, old_after)), Some((before, after))) => {
            before.ends_with(&old_before) && after.starts_with(&old_after)
        }
        _ => false,
    }
}

fn focused_blocks_in(
    doc: &Node,
    tree: &Tree,
    from: usize,
    to: usize,
    mode: Option<&str>,
    out: &mut FxHashSet<u64>,
) {
    if from == to {
        if let Ok(rp) = doc.resolve(from) {
            let deepest = rp.depth.max(1);
            for d in 1..=rp.depth {
                let keep = match mode {
                    Some("shallowest") => d == 1,
                    Some("deepest") => d == deepest,
                    _ => true,
                };
                if keep && let Some(id) = tree.id_at(rp.before(d)) {
                    out.insert(id);
                }
            }
        }
    } else {
        let from_depth = if mode == Some("deepest") {
            doc.resolve(from).map(|r| r.depth).unwrap_or(0).max(1)
        } else {
            1
        };
        let mut by_pos_idx = None;
        collect_focused_blocks(
            doc,
            0,
            0,
            from,
            to,
            mode,
            from_depth,
            &tree.by_pos,
            &mut by_pos_idx,
            out,
        );
    }
}

#[allow(clippy::too_many_arguments, reason = "recursive tree walk state")]
fn collect_focused_blocks(
    node: &Node,
    node_start: usize,
    depth: usize,
    from: usize,
    to: usize,
    mode: Option<&str>,
    from_depth: usize,
    by_pos: &[(usize, u64)],
    by_pos_idx: &mut Option<usize>,
    out: &mut FxHashSet<u64>,
) {
    if node.is_leaf() || node.is_textblock() {
        return;
    }
    let content = node.content();
    let child_count = content.child_count();
    if child_count == 0 {
        return;
    }
    let rel_from = from.saturating_sub(node_start);
    let (mut i, mut off) = if rel_from > 0 {
        content.find_index(rel_from, -1)
    } else {
        (0, 0)
    };
    let keep_level = match mode {
        Some("shallowest") => depth == 0,
        Some("deepest") => depth + 1 == from_depth,
        _ => true,
    };
    let descend = match mode {
        Some("shallowest") => false,
        Some("deepest") => depth + 1 < from_depth,
        _ => true,
    };
    while i < child_count {
        let child = content.child(i);
        let pos = node_start + off;
        if pos >= to {
            break;
        }
        let size = child.node_size();
        let end = pos + size;
        if end > from && !child.is_inline() {
            if keep_level {
                let idx = match *by_pos_idx {
                    Some(idx) if by_pos.get(idx).is_some_and(|&(p, _)| p <= pos) => idx,
                    _ => by_pos.partition_point(|&(p, _)| p < pos),
                };
                let mut cur = idx;
                while cur < by_pos.len() && by_pos[cur].0 < pos {
                    cur += 1;
                }
                *by_pos_idx = Some(cur);
                if let Some(&(p, id)) = by_pos.get(cur)
                    && p == pos
                {
                    out.insert(id);
                }
            }
            if descend {
                collect_focused_blocks(
                    child,
                    pos + 1,
                    depth + 1,
                    from,
                    to,
                    mode,
                    from_depth,
                    by_pos,
                    by_pos_idx,
                    out,
                );
            }
        }
        off += size;
        i += 1;
    }
}

/// A wake-up that any thread or call may signal and one task awaits:
/// several signals before the task runs count as one.
#[derive(Clone, Default)]
struct Wake(Arc<std::sync::Mutex<(bool, Option<std::task::Waker>)>>);

impl Wake {
    fn wake(&self) {
        let waker = {
            let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
            inner.0 = true;
            inner.1.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    async fn wait(&self) {
        std::future::poll_fn(|cx| {
            let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if std::mem::take(&mut inner.0) {
                std::task::Poll::Ready(())
            } else {
                inner.1 = Some(cx.waker().clone());
                std::task::Poll::Pending
            }
        })
        .await;
    }
}

/// The box of the node at `pos` in the content box: a block's, else an
/// inline leaf's (image, node view, mention) on its line.
pub(super) fn node_box(
    tree: &Tree,
    geo: &Geometry,
    state: &EditorState,
    pos: usize,
) -> Option<Bounds<Points>> {
    let Some(id) = tree.id_at(pos) else {
        let node = state.doc().node_at(pos)?;
        if !node.is_inline() || node.is_text() {
            return None;
        }
        return geo.inline_rect(pos);
    };
    let origin = geo.origin(id)?;
    let (_, frame) = geo.frames.get(&id)?;
    Some(Bounds::new(origin, frame.size))
}

/// What a paste hook of the app's answered, or `None` (logged) when it
/// threw or answered something else.
fn answer<T>(result: Result<T, String>, hook: &str) -> Option<T> {
    result
        .map_err(|e| log::warn!("RichEditor: {hook} threw or answered wrong: {e}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `n` paragraphs of 120 characters in three lines of 40, one under
    /// another, each its own textblock (ids from 1).
    fn paragraphs(n: usize) -> Geometry {
        use super::super::geometry::{InlineMap, Run, TextGeo};
        let mut geo = Geometry::default();
        for i in 0..n {
            let id = i as u64 + 1;
            let start = 1 + i * 122;
            let frame = Bounds::new(
                Point::new(px(0.0), px(i as f32 * 60.0)),
                Size::new(px(400.0), px(60.0)),
            );
            geo.frames.insert(id, (Some(DOC), frame));
            let lines = (0..3)
                .map(|l| nsh_core::TextLine {
                    start: l * 40,
                    end: l * 40 + 40,
                    y: px(l as f32 * 20.0),
                    width: px(400.0),
                    height: px(20.0),
                    ..nsh_core::TextLine::default()
                })
                .collect();
            geo.texts.insert(
                id,
                TextGeo {
                    start,
                    map: InlineMap {
                        composed: None,
                        runs: vec![Run {
                            doc: 0,
                            doc_len: 120,
                            text: 0,
                            text_len: 120,
                            side: 0,
                        }],
                        units: 120,
                        len: 120,
                    },
                    lines,
                    frame: Bounds::new(Point::default(), frame.size),
                    owner: Some(id),
                    ..TextGeo::default()
                },
            );
            geo.text_order.push((start, id));
        }
        geo
    }

    /// The boxes each mounted block shows after a drag that grows and
    /// shrinks across many blocks: those of its part of the selection,
    /// found afresh, whether or not they were kept from before.
    #[test]
    fn kept_selection_boxes_match_boxes_found_afresh() {
        let geo = paragraphs(60);
        // Blocks 10..=50 are mounted.
        let mounted = |id: u64| (10..=50).contains(&id);
        let mut shown: FxHashMap<u64, BlockRects> = FxHashMap::default();
        let (mut active, mut keys) = (FxHashSet::default(), FxHashMap::default());
        let anchor = 1 + 5 * 122 + 17;
        let mut heads: Vec<usize> = (0..60).map(|i| 1 + i * 122 + (i * 37) % 120).collect();
        heads.extend((0..60).rev().map(|i| 1 + i * 122 + (i * 13) % 121));
        for head in heads {
            let (from, to) = (anchor.min(head), anchor.max(head));
            if from == to {
                continue;
            }
            for (id, rects) in
                selection_rect_updates(&geo, from, to, &mut active, &mut keys, mounted)
            {
                assert!(mounted(id));
                shown.insert(id, rects);
            }
            for id in 10..=50 {
                let fresh = geo.text_range_rects(id, from, to);
                assert_eq!(
                    shown.get(&id).cloned().unwrap_or_default(),
                    fresh,
                    "block {id} for {from}..{to}"
                );
            }
        }
    }

    /// Times one drag move across 400 of 500 paragraphs, the boxes kept
    /// against all found again: `cargo test -p nsh-base --release
    /// selection_rects_timing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn selection_rects_timing() {
        let geo = paragraphs(500);
        let anchor = 1 + 50 * 122 + 3;
        let moves: Vec<usize> = (0..200).map(|k| 1 + 450 * 122 + k % 120).collect();
        // Every block mounted (a short document), or a screenful of 30.
        for (name, mounted) in [
            (
                "all mounted",
                Box::new(|_| true) as Box<dyn Fn(u64) -> bool>,
            ),
            ("30 mounted", Box::new(|id| (430..460).contains(&id))),
        ] {
            let (mut active, mut keys) = (FxHashSet::default(), FxHashMap::default());
            selection_rect_updates(&geo, anchor, moves[0], &mut active, &mut keys, &mounted);
            let start = std::time::Instant::now();
            let mut sets = 0;
            for &head in &moves {
                sets +=
                    selection_rect_updates(&geo, anchor, head, &mut active, &mut keys, &mounted)
                        .len();
            }
            let kept = start.elapsed() / moves.len() as u32;
            // Before: every block in the selection found and set again.
            let start = std::time::Instant::now();
            let mut all_sets = 0;
            for &head in &moves {
                let computed: Vec<(u64, BlockRects)> = geo
                    .text_ids_in(anchor, head)
                    .into_iter()
                    .map(|id| (id, geo.text_range_rects(id, anchor, head)))
                    .collect();
                all_sets += computed
                    .iter()
                    .filter(|(id, r)| !r.is_empty() && mounted(*id))
                    .count();
                std::hint::black_box(computed);
            }
            let all = start.elapsed() / moves.len() as u32;
            println!(
                "{name}: per move kept {kept:?} ({} signal sets), found again {all:?} ({} signal sets)",
                sets as f32 / moves.len() as f32,
                all_sets as f32 / moves.len() as f32
            );
        }
        // Hit testing the pointer over the same document.
        let start = std::time::Instant::now();
        for k in 0..2000 {
            std::hint::black_box(geo.hit(Point::new(px(100.0), px((k * 13 % 30000) as f32))));
        }
        println!("hit over 500 paragraphs: {:?}", start.elapsed() / 2000);
    }

    #[test]
    fn reveal_offset_keeps_the_scroll_margin() {
        let p = |n: f32| px(n);
        // No margin: the default behavior, edge to edge.
        assert_eq!(
            reveal_offset(p(100.), p(300.), p(150.), p(20.), p(0.), p(0.)),
            None
        );
        assert_eq!(
            reveal_offset(p(100.), p(300.), p(90.), p(20.), p(0.), p(0.)),
            Some(p(90.))
        );
        assert_eq!(
            reveal_offset(p(100.), p(300.), p(390.), p(20.), p(0.), p(0.)),
            Some(p(110.))
        );
        // A floating header 60 tall: a caret visible but under it scrolls clear.
        assert_eq!(
            reveal_offset(p(100.), p(300.), p(120.), p(20.), p(60.), p(0.)),
            Some(p(60.))
        );
        assert_eq!(
            reveal_offset(p(100.), p(300.), p(170.), p(20.), p(60.), p(0.)),
            None
        );
        // Bottom margin.
        assert_eq!(
            reveal_offset(p(100.), p(300.), p(370.), p(20.), p(0.), p(40.)),
            Some(p(130.))
        );
        // Margins larger than the view shrink to fit.
        assert_eq!(
            reveal_offset(p(0.), p(100.), p(500.), p(20.), p(200.), p(200.)),
            Some(p(460.))
        );
    }

    #[test]
    fn coalesced_typing_goes_in_character_by_character() {
        assert_eq!(typed_pieces("a**b", false), ["a", "*", "*", "b"]);
        assert_eq!(typed_pieces("中文", false), ["中", "文"]);
        assert_eq!(typed_pieces("中文", true), ["中文"]);
        assert!(typed_pieces("", false).is_empty());
    }

    #[test]
    fn single_steps_match_all_stops_even_inside_a_cluster() {
        for text in [
            "",
            "ab\r\ncd",
            "e\u{301}\u{fffc}中👩‍💻👍🏽",
            "क्ष नमस्ते กิ 한각",
            "🇦🇧🇨🇩🇪",
            "中😀a👩‍💻e\u{301}👍🏽z",
        ] {
            let stops = boundaries(text);
            for off in 0..=utf16_len(text) + 1 {
                assert_eq!(
                    next_boundary(text, off),
                    stops.iter().copied().find(|&b| b > off),
                    "{text:?} at {off}"
                );
                assert_eq!(
                    prev_boundary(text, off),
                    stops.iter().rev().copied().find(|&b| b < off),
                    "{text:?} at {off}"
                );
            }
        }
    }

    #[test]
    fn graphemes_step_whole() {
        let text = "ae\u{301}👍🏽b";
        let b = boundaries(text);
        assert_eq!(b, [0, 1, 3, 7, 8]);
        assert_eq!(next_boundary(text, 1), Some(3));
        assert_eq!(prev_boundary(text, 7), Some(3));
    }

    fn state_of(json: serde_json::Value) -> EditorState {
        let schema = starter::schema();
        let doc = schema.node_from_json(&json).unwrap();
        EditorState::create(EditorStateConfig::new(schema).doc(doc)).unwrap()
    }

    fn para(t: &str) -> serde_json::Value {
        serde_json::json!({"type": "paragraph", "content": [{"type": "text", "text": t}]})
    }

    #[test]
    fn a_drop_moves_the_selection_and_selects_it() {
        let state =
            state_of(serde_json::json!({"type": "doc", "content": [para("abcd"), para("xy")]}));
        // Select "bc" (2..4) and drop it after "x" (8).
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(state.doc(), 2, Some(4)));
        let state = state.apply(tr).unwrap();
        let slice = state.selection().content();
        let tr = drop_transaction(&state, &slice, 8, true, None).unwrap();
        assert_eq!(
            tr.doc()
                .text_between(0, tr.doc().content().size(), Some("|"), None),
            "ad|xbcy"
        );
        assert_eq!((tr.selection().from(), tr.selection().to()), (6, 8));
        assert_eq!(tr.get_meta("uiEvent"), Some(&Value::from("drop")));
        // A copy keeps the source.
        let tr = drop_transaction(&state, &slice, 8, false, None).unwrap();
        assert_eq!(
            tr.doc()
                .text_between(0, tr.doc().content().size(), Some("|"), None),
            "abcd|xbcy"
        );
    }

    #[test]
    fn a_mod_drag_across_blocks_selects_them_whole() {
        let state = state_of(serde_json::json!({
            "type": "doc",
            "content": [para("one"), para("two"), para("three")],
        }));
        let doc = state.doc();
        // From inside "one" to inside "two": both blocks whole.
        let picked = blocks_selection(doc, &TextSelection::create(doc, 2, Some(7))).unwrap();
        assert_eq!((picked.from(), picked.to()), (1, 9));
        // Backwards keeps its direction.
        let back = blocks_selection(doc, &TextSelection::create(doc, 12, Some(2))).unwrap();
        assert_eq!((back.anchor(), back.head()), (16, 1));
        // Inside one block, nothing changes.
        assert!(blocks_selection(doc, &TextSelection::create(doc, 1, Some(3))).is_none());
    }

    #[test]
    fn filling_a_gap_inserts_the_default_textblock() {
        let state =
            state_of(serde_json::json!({"type": "doc", "content": [{"type": "horizontalRule"}]}));
        let mut tr = state.tr();
        tr.set_selection(GapCursor::create(state.doc().resolve(1).unwrap()));
        let state = state.apply(tr).unwrap();
        let tr = fill_gap(&state).unwrap();
        assert_eq!(tr.doc().child_count(), 2);
        assert!(tr.doc().child(1).is_textblock());
        assert_eq!(tr.selection().head(), 2);
    }

    #[test]
    fn word_steps_skip_punctuation_and_use_strict_edges() {
        let text = "hi, you!";
        assert_eq!(word_edge(text, 2, 1), Some(7));
        assert_eq!(word_edge(text, 4, -1), Some(0));
        assert_eq!(word_edge(text, 5, -1), Some(4));
        assert_eq!(word_edge(text, 7, 1), None);
        assert_eq!(word_edge(text, 0, -1), None);
    }

    #[test]
    fn word_steps_match_the_full_word_list_at_every_utf16_offset() {
        for text in [
            "",
            "...",
            "a.b don't 3.14",
            "中日 é 👩‍💻 hello",
            "אבג\u{fffc}𐐀x",
            "one\r\ntwo",
        ] {
            let mut at = 0;
            let mut words = Vec::new();
            for word in text.split_word_bounds() {
                let start = at;
                at += word.encode_utf16().count();
                if word.chars().any(char::is_alphanumeric) {
                    words.push(start..at);
                }
            }
            for off in 0..=at + 1 {
                let next = words.iter().map(|w| w.end).find(|&end| end > off);
                let prev = words
                    .iter()
                    .rev()
                    .map(|w| w.start)
                    .find(|&start| start < off);
                assert_eq!(word_edge(text, off, 1), next, "{text:?} at {off}");
                assert_eq!(word_edge(text, off, -1), prev, "{text:?} at {off}");
            }
        }
    }

    #[test]
    fn a_tables_cells_are_its_children() {
        use crate::rich_editor::tables::test_util::{cell_pos, doc, grid, p};
        let d = doc(vec![p("x"), grid(&[&["a", "b"], &["c", "d"]])]);
        let mut tree = Tree::default();
        let (mut alive, mut texts, mut text_order, mut atoms) = (
            FxHashSet::default(),
            FxHashMap::default(),
            Vec::new(),
            FxHashMap::default(),
        );
        let views = NodeViews::default();
        walk(
            &mut tree,
            &views,
            DOC,
            DOC,
            &d,
            0,
            &mut alive,
            &mut texts,
            &mut text_order,
            &mut atoms,
        );
        let table = tree.children[&DOC][1].clone();
        let cells = &tree.children[&table.id];
        // Rows have no blocks: the cells, row after row, at their positions.
        assert_eq!(
            cells
                .iter()
                .filter_map(|c| tree.pos(c.id))
                .collect::<Vec<_>>(),
            ["a", "b", "c", "d"].map(|t| cell_pos(&d, t))
        );
        assert!(cells.iter().all(|c| c.parent == table.id));
        // Each cell's paragraph is a textblock of the cell.
        let first = &tree.children[&cells[0].id][0];
        assert_eq!(texts[&first.id], cell_pos(&d, "a") + 2);
    }

    type ChildrenState = Vec<(u64, Vec<(u64, u64, usize)>)>;

    /// The tree and geometry [`sync_blocks`] gives, comparable.
    fn synced_state(tree: &Tree, geo: &Geometry) -> impl PartialEq + std::fmt::Debug {
        let mut positions: Vec<_> = tree
            .positions
            .keys()
            .map(|id| (*id, tree.pos(*id).unwrap()))
            .collect();
        positions.sort_unstable();
        let by_pos = tree.by_pos.clone();
        let mut children: ChildrenState = tree
            .children
            .iter()
            .map(|(id, items)| {
                (
                    *id,
                    items
                        .iter()
                        .map(|b| (b.id, b.parent, b.node.as_ptr()))
                        .collect(),
                )
            })
            .collect();
        children.sort_unstable();
        let nodes: FxHashMap<u64, Node> = tree
            .children
            .values()
            .flatten()
            .map(|item| (item.id, item.node.clone()))
            .collect();
        let mut texts: Vec<_> = geo
            .texts
            .iter()
            .map(|(id, g)| (*id, geo.start(g)))
            .collect();
        texts.sort_unstable();
        let text_order: Vec<(usize, u64, String)> = geo
            .text_order
            .iter()
            .map(|&(start, id)| {
                (
                    start,
                    id,
                    nodes
                        .get(&id)
                        .unwrap_or_else(|| panic!("text block {id} is rendered"))
                        .text_content(),
                )
            })
            .collect();
        let mut atoms: Vec<_> = geo
            .atoms
            .keys()
            .map(|id| (*id, geo.atom(*id).unwrap()))
            .collect();
        atoms.sort_unstable();
        let tables: Vec<(u64, usize)> = tree
            .tables
            .iter()
            .map(|(id, node)| (*id, node.as_ptr()))
            .collect();
        let mut table_holders: Vec<_> = tree
            .table_holders
            .iter()
            .map(|(id, tables)| (*id, tables.clone()))
            .collect();
        table_holders.sort_unstable();
        (
            positions,
            by_pos,
            children,
            texts,
            text_order,
            atoms,
            tables,
            table_holders,
            tree.doc_size,
            tree.next,
        )
    }

    /// Syncs `doc` into `tree`, checking that the incremental result is
    /// exactly what a full walk over the same blocks gives.
    fn sync_and_check_full_walk(
        tree: &mut Tree,
        geo: &mut Geometry,
        views: &NodeViews,
        doc: &Node,
        max_walked: usize,
        label: &str,
    ) -> usize {
        tree.walked = 0;
        sync_blocks(tree, geo, views, doc);
        let walked = tree.walked;
        assert!(
            walked <= max_walked,
            "{label}: walked {walked}, over {max_walked}"
        );
        assert_eq!(tree.shifts.len(), geo.shifts.len(), "{label}: shifts");
        let (mut fresh, mut fresh_geo) = (Tree::default(), Geometry::default());
        // A full walk's id reuse depends on the blocks it starts from;
        // giving it the blocks the edit left makes the trees comparable.
        fresh.children = tree.children.clone();
        fresh.next = tree.next;
        sync_all_blocks(&mut fresh, &mut fresh_geo, views, doc);
        assert_eq!(
            synced_state(tree, geo),
            synced_state(&fresh, &fresh_geo),
            "{label}: differs from a full walk"
        );
        walked
    }

    fn test_table(prefix: &str, rows: usize, cols: usize) -> Node {
        use crate::rich_editor::tables::test_util::{table, td, tr};
        table(
            (0..rows)
                .map(|row| {
                    tr((0..cols)
                        .map(|col| td(&format!("{prefix}r{row}c{col}")))
                        .collect())
                })
                .collect(),
        )
    }

    /// A test copy of a freshly synced tree. The renderer's geometry is
    /// layoutless here, so only what the sync fills needs copying.
    fn clone_synced(tree: &Tree, geo: &Geometry) -> (Tree, Geometry) {
        debug_assert!(tree.path.is_empty());
        debug_assert!(geo.frames.is_empty());
        debug_assert!(geo.insets.is_empty());
        debug_assert!(geo.holders.is_empty());
        debug_assert!(geo.table_scroll.is_empty());
        debug_assert!(geo.table_scroll_handles.is_empty());
        let tree = Tree {
            children: tree.children.clone(),
            positions: tree.positions.clone(),
            shifts: tree.shifts.clone(),
            by_pos: tree.by_pos.clone(),
            tables: tree.tables.clone(),
            table_holders: tree.table_holders.clone(),
            path: tree.path.clone(),
            next: tree.next,
            walked: tree.walked,
            doc_size: tree.doc_size,
        };
        let copied = Geometry {
            texts: geo.texts.clone(),
            text_order: geo.text_order.clone(),
            atoms: geo.atoms.clone(),
            shifts: geo.shifts.clone(),
            ..Geometry::default()
        };
        (tree, copied)
    }

    /// Documents of one to three blocks over five representatives: plain
    /// and shared paragraphs, plain and shared single-cell tables, and a
    /// quote holding a table. Repeating a shared representative reuses its
    /// node pointer; a plain representative is made again every time.
    fn small_documents() -> Vec<Node> {
        use crate::rich_editor::tables::test_util::{doc, grid, p, schema};
        let shared_paragraph = p("shared paragraph");
        let shared_table = grid(&[&["shared table"]]);
        let s = schema();
        let quote = || {
            s.node(
                "blockquote",
                None,
                Fragment::from(vec![
                    p("before the quoted table"),
                    grid(&[&["quoted table"]]),
                    p("after the quoted table"),
                ]),
                vec![],
            )
            .unwrap()
        };
        let block = |kind: usize| match kind {
            0 => p("paragraph"),
            1 => shared_paragraph.clone(),
            2 => grid(&[&["table"]]),
            3 => shared_table.clone(),
            4 => quote(),
            _ => unreachable!("five small-document representatives"),
        };
        let mut docs = Vec::new();
        for len in 1usize..=3 {
            for mut shape in 0..5usize.pow(len as u32) {
                let mut blocks = Vec::with_capacity(len);
                for _ in 0..len {
                    blocks.push(block(shape % 5));
                    shape /= 5;
                }
                docs.push(doc(blocks));
            }
        }
        docs
    }

    #[test]
    fn small_document_sync_matches_the_full_walk() {
        let docs = small_documents();
        assert_eq!(docs.len(), 155);
        let views = [
            ("editable quotes", NodeViews::default()),
            (
                "atomic quotes",
                NodeViews::new().with("blockquote", std::sync::Arc::new(AtomicView)),
            ),
        ];
        let started = std::time::Instant::now();
        let mut combinations = 0usize;
        for (mode, views) in views {
            for (initial_index, initial) in docs.iter().enumerate() {
                let (mut base_tree, mut base_geo) = (Tree::default(), Geometry::default());
                sync_blocks(&mut base_tree, &mut base_geo, &views, initial);
                for (edited_index, edited) in docs.iter().enumerate() {
                    let (mut incremental, mut incremental_geo) =
                        clone_synced(&base_tree, &base_geo);
                    let label = format!("{mode}: document {initial_index} -> {edited_index}");
                    sync_and_check_full_walk(
                        &mut incremental,
                        &mut incremental_geo,
                        &views,
                        edited,
                        usize::MAX,
                        &label,
                    );
                    combinations += 1;
                }
            }
        }
        assert_eq!(combinations, 48_050);
        eprintln!(
            "small-document differential: {combinations} combinations in {:?}",
            started.elapsed()
        );
    }

    fn long_table_document(sections: usize) -> Node {
        use crate::rich_editor::tables::test_util::{doc, p};
        let mut blocks = Vec::new();
        for section in 0..sections {
            for i in 0..5 {
                blocks.push(p(&format!("section {section} paragraph {i}")));
            }
            blocks.push(test_table(&format!("t{section}"), 3, 3));
        }
        doc(blocks)
    }

    fn apply_command(
        state: &EditorState,
        command: &crate::rich_editor::commands::BoxCommand,
    ) -> EditorState {
        let mut out = None;
        assert!(command(state, Some(&mut |tr| out = Some(tr))));
        state.apply(out.expect("the command dispatched")).unwrap()
    }

    fn edit_in_cell(
        doc: &Node,
        cell: &str,
        edit: impl FnOnce(&EditorState, usize) -> EditorState,
    ) -> Node {
        use crate::rich_editor::tables::test_util::{at, in_cell};
        let pos = in_cell(doc, cell);
        let state = at(doc.clone(), pos);
        let edited = edit(&state, pos);
        assert!(!edited.doc().ptr_eq(doc), "the edit changed the document");
        edited.doc().clone()
    }

    fn insert_in_cell(doc: &Node, cell: &str, text: &str) -> Node {
        edit_in_cell(doc, cell, |state, pos| {
            let mut tr = state.tr();
            tr.insert_text(text, Some(pos), None);
            state.apply(tr).unwrap()
        })
    }

    fn delete_in_cell(doc: &Node, cell: &str) -> Node {
        edit_in_cell(doc, cell, |state, pos| {
            let mut tr = state.tr();
            tr.insert_text("", Some(pos), Some(pos + 1));
            state.apply(tr).unwrap()
        })
    }

    fn split_in_cell(doc: &Node, cell: &str) -> Node {
        edit_in_cell(doc, cell, |state, _| {
            let mut out = None;
            assert!(crate::rich_editor::commands::split_block(
                state,
                Some(&mut |tr| out = Some(tr))
            ));
            state.apply(out.expect("the split dispatched")).unwrap()
        })
    }

    fn command_in_cell(
        doc: &Node,
        cell: &str,
        command: crate::rich_editor::commands::BoxCommand,
    ) -> Node {
        edit_in_cell(doc, cell, |state, _| apply_command(state, &command))
    }

    fn delete_across_tables(doc: &Node) -> Node {
        use crate::rich_editor::tables::test_util::in_cell;
        let from = in_cell(doc, "t8r1c1");
        let to = in_cell(doc, "t9r1c1");
        let state = crate::rich_editor::tables::test_util::at(doc.clone(), from);
        let mut tr = state.tr();
        tr.delete_range(from, to).unwrap();
        let edited = state.apply(tr).unwrap();
        assert!(
            !edited.doc().ptr_eq(doc),
            "the cross-table edit changed the document"
        );
        edited.doc().clone()
    }

    fn replace_top_blocks(doc: &Node, from: usize, to: usize, replacement: Vec<Node>) -> Node {
        use crate::rich_editor::tables::test_util::doc as make_doc;
        let mut blocks: Vec<Node> = doc.content().iter().cloned().collect();
        blocks.splice(from..to, replacement);
        make_doc(blocks)
    }

    fn check_table_edit(initial: &Node, edited: &Node, max_walked: usize, label: &str) -> usize {
        let views = NodeViews::default();
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut tree, &mut geo, &views, initial);
        let full_walk = tree.walked;
        assert!(
            full_walk > 600,
            "{label}: the document is long: {full_walk}"
        );
        let walked =
            sync_and_check_full_walk(&mut tree, &mut geo, &views, edited, max_walked, label);
        assert!(
            walked * 10 < full_walk,
            "{label}: walked {walked}, the whole document is {full_walk}"
        );
        walked
    }

    #[test]
    fn copying_a_table_keeps_the_original_tables_id() {
        use crate::rich_editor::tables::test_util::{at, doc, p, table, td, tr};
        let shared = table(vec![tr(vec![td("a")])]);
        let initial = doc(vec![p("x"), shared.clone()]);
        let state = at(initial.clone(), 2);
        let end = initial.content().size();
        let mut tr = state.tr();
        tr.insert_text("y", Some(1), Some(2));
        tr.insert(end, Fragment::from(vec![shared.clone()]))
            .unwrap();
        let edited = state.apply(tr).unwrap().doc().clone();
        assert!(edited.child(1).ptr_eq(edited.child(2)));

        let views = NodeViews::default();
        let (mut incremental, mut incremental_geo) = (Tree::default(), Geometry::default());
        let (mut full, mut full_geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut incremental, &mut incremental_geo, &views, &initial);
        sync_blocks(&mut full, &mut full_geo, &views, &initial);
        let original = incremental.children[&DOC][1].id;
        sync_blocks(&mut incremental, &mut incremental_geo, &views, &edited);
        sync_all_blocks(&mut full, &mut full_geo, &views, &edited);

        let items = &incremental.children[&DOC];
        assert_eq!(items[1].id, original, "the original table keeps its id");
        assert_ne!(items[2].id, original, "the copy gets a new id");
        let incremental_ids: Vec<u64> = items.iter().map(|item| item.id).collect();
        let full_ids: Vec<u64> = full.children[&DOC].iter().map(|item| item.id).collect();
        assert_eq!(incremental_ids, full_ids);
    }

    #[test]
    fn deleting_a_table_before_a_copied_paragraph_keeps_the_originals_id() {
        use crate::rich_editor::tables::test_util::{doc, p, table, td, tr};
        let original = p("x");
        let initial = doc(vec![table(vec![tr(vec![td("a")])]), original.clone()]);
        let edited = doc(vec![original.clone(), original.clone()]);
        let views = NodeViews::default();
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut tree, &mut geo, &views, &initial);
        let original_id = tree.children[&DOC][1].id;
        sync_blocks(&mut tree, &mut geo, &views, &edited);
        assert_eq!(tree.children[&DOC][0].id, original_id);
        assert_ne!(tree.children[&DOC][1].id, original_id);
    }

    struct AtomicView;
    impl NodeView for AtomicView {
        fn create(
            &self,
            _: &crate::rich_editor::view::node_view::NodeViewCx,
            _: &Node,
        ) -> nsh_core::prelude::AnyElement {
            nsh_core::prelude::view().into_element()
        }
    }

    #[test]
    fn an_atomic_container_with_a_table_still_uses_the_whole_walk() {
        use crate::rich_editor::tables::test_util::{doc, p, schema, table, td, tr};
        let original = p("x");
        let tail = table(vec![tr(vec![td("z")])]);
        let inner = table(vec![tr(vec![td("q")])]);
        let quote = schema()
            .node("blockquote", None, Fragment::from(vec![inner]), vec![])
            .unwrap();
        let initial = doc(vec![original.clone(), tail.clone()]);
        let edited = doc(vec![quote, original.clone(), original.clone(), tail]);
        let views = NodeViews::new().with("blockquote", std::sync::Arc::new(AtomicView));
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut tree, &mut geo, &views, &initial);
        let original_id = tree.children[&DOC][0].id;
        sync_blocks(&mut tree, &mut geo, &views, &edited);
        assert_eq!(tree.children[&DOC][1].id, original_id);
    }

    #[test]
    fn shared_paragraphs_before_a_table_stay_incremental() {
        use crate::rich_editor::tables::test_util::{at, doc, p, table, td, tr};
        let shared = p("ab");
        let big = table(vec![tr(vec![td("z")])]);
        let initial = doc(vec![shared.clone(), shared.clone(), big]);
        let state = at(initial.clone(), 1);
        let mut typing = state.tr();
        typing.insert_text("x", Some(1), None);
        let typed = state.apply(typing).unwrap().doc().clone();
        let views = NodeViews::default();
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut tree, &mut geo, &views, &initial);
        let unchanged = tree.children[&DOC][1].id;
        tree.walked = 0;
        sync_blocks(&mut tree, &mut geo, &views, &typed);
        assert_eq!(tree.walked, 1);

        let mut out = None;
        assert!(crate::rich_editor::commands::split_block(
            &state,
            Some(&mut |tr| out = Some(tr))
        ));
        let split_doc = state.apply(out.unwrap()).unwrap().doc().clone();
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut tree, &mut geo, &views, &initial);
        sync_and_check_full_walk(
            &mut tree,
            &mut geo,
            &views,
            &split_doc,
            10,
            "split shared paragraph",
        );
        assert_eq!(tree.children[&DOC][2].id, unchanged);
    }

    #[test]
    fn a_table_root_edit_keeps_the_rows_flattened_out() {
        let mut spec = crate::rich_editor::tables::test_util::schema().spec();
        spec.top_node = Some("table".into());
        let schema = crate::rich_editor::model::Schema::new(spec).unwrap();
        let p = |text: &str| {
            let content = Fragment::from(vec![schema.text(text, vec![])]);
            schema.node("paragraph", None, content, vec![]).unwrap()
        };
        let cell = |content: Vec<Node>| {
            let mut attrs = crate::rich_editor::model::Attrs::new();
            attrs.insert("colspan".into(), Value::from(1));
            attrs.insert("rowspan".into(), Value::from(1));
            schema
                .node("tableCell", Some(attrs), Fragment::from(content), vec![])
                .unwrap()
        };
        let inner = schema
            .node(
                "table",
                None,
                Fragment::from(vec![
                    schema
                        .node(
                            "tableRow",
                            None,
                            Fragment::from(vec![cell(vec![p("inner")])]),
                            vec![],
                        )
                        .unwrap(),
                ]),
                vec![],
            )
            .unwrap();
        let outer_cell = cell(vec![p("x"), inner]);
        let initial = schema
            .node(
                "table",
                None,
                Fragment::from(vec![
                    schema
                        .node("tableRow", None, Fragment::from(vec![outer_cell]), vec![])
                        .unwrap(),
                ]),
                vec![],
            )
            .unwrap();

        let state = EditorState::create(
            EditorStateConfig::new(schema)
                .doc(initial.clone())
                .selection(TextSelection::create(&initial, 3, None)),
        )
        .unwrap();
        let mut tr = state.tr();
        tr.insert_text("y", Some(3), None);
        let edited = state.apply(tr).unwrap().doc().clone();

        let views = NodeViews::default();
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut tree, &mut geo, &views, &initial);
        sync_blocks(&mut tree, &mut geo, &views, &edited);
        let items = &tree.children[&DOC];
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].node.ty().name(), "tableCell");
        assert_eq!(tree.pos(items[0].id), Some(1));
    }

    #[test]
    fn an_edit_spanning_every_top_level_block_uses_the_whole_walk() {
        use crate::rich_editor::tables::test_util::doc;
        let initial = doc(vec![test_table("big", 2, 2)]);
        let edited = insert_in_cell(&initial, "bigr0c0", "x");
        let views = NodeViews::default();
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut tree, &mut geo, &views, &initial);
        assert!(!sync_changed_blocks(&mut tree, &mut geo, &views, &edited));
    }

    #[test]
    fn table_edits_walk_their_table_and_match_a_full_walk() {
        use crate::rich_editor::tables::commands::{
            add_column_after, add_row_after, delete_column, delete_row, delete_table, set_cell_attr,
        };
        let initial = long_table_document(30);
        let typing = insert_in_cell(&initial, "t8r1c1", "x");
        let deleting = delete_in_cell(&initial, "t8r1c1");
        let newline = split_in_cell(&initial, "t8r1c1");
        let cell_attr = command_in_cell(
            &initial,
            "t8r1c1",
            set_cell_attr("colwidth".into(), serde_json::json!([80])),
        );
        let row_added = command_in_cell(&initial, "t8r1c1", add_row_after());
        let row_deleted = command_in_cell(&initial, "t8r1c1", delete_row());
        let column_added = command_in_cell(&initial, "t8r1c1", add_column_after());
        let column_deleted = command_in_cell(&initial, "t8r1c1", delete_column());
        let table_deleted = command_in_cell(&initial, "t8r1c1", delete_table());
        let table_inserted = replace_top_blocks(&initial, 20, 20, vec![test_table("new", 3, 3)]);
        let across_tables = delete_across_tables(&initial);
        let edits: Vec<(&str, Node, usize)> = vec![
            ("typing in a cell", typing, 32),
            ("deleting in a cell", deleting, 32),
            ("splitting a paragraph in a cell", newline, 32),
            ("changing a cell attribute", cell_attr, 32),
            ("adding a row", row_added, 32),
            ("deleting a row", row_deleted, 32),
            ("adding a column", column_added, 32),
            ("deleting a column", column_deleted, 32),
        ];
        for (label, edited, max) in edits {
            check_table_edit(&initial, &edited, max, label);
        }
        for (label, edited) in [
            ("deleting a table", table_deleted),
            ("inserting a table", table_inserted),
            ("deleting across tables", across_tables),
        ] {
            let views = NodeViews::default();
            let (mut tree, mut geo) = (Tree::default(), Geometry::default());
            sync_blocks(&mut tree, &mut geo, &views, &initial);
            sync_and_check_full_walk(&mut tree, &mut geo, &views, &edited, usize::MAX, label);
        }
    }

    fn document_with_boxed_tables() -> Node {
        use crate::rich_editor::tables::test_util::{doc, p, schema, table, td, tr};
        let base = long_table_document(30);
        let s = schema();
        let quoted_table = test_table("q", 2, 2);
        let quote = s
            .node(
                "blockquote",
                None,
                Fragment::from(vec![p("before q"), quoted_table, p("after q")]),
                vec![],
            )
            .unwrap();
        let inner = test_table("ninner", 2, 2);
        let nested_cell = s
            .node("tableCell", None, Fragment::from(vec![inner]), vec![])
            .unwrap();
        let nested = table(vec![
            tr(vec![nested_cell, td("noutera")]),
            tr(vec![td("nouterb"), td("nouterc")]),
        ]);
        let mut blocks: Vec<Node> = base.content().iter().cloned().collect();
        blocks[11] = quote;
        blocks[17] = nested;
        doc(blocks)
    }

    #[test]
    fn boxed_and_nested_table_edits_match_a_full_walk() {
        let initial = document_with_boxed_tables();
        let quoted = insert_in_cell(&initial, "qr0c0", "x");
        let nested = insert_in_cell(&initial, "ninnerr0c0", "x");
        check_table_edit(&initial, &quoted, 32, "typing in a table in a quote");
        check_table_edit(&initial, &nested, 32, "typing in a nested table");
    }

    /// The position before the `n`th cell in document order.
    fn nth_cell_pos(doc: &Node, n: usize) -> usize {
        let (mut seen, mut found) = (0, None);
        doc.descendants(&mut |node, pos, _, _| {
            if found.is_some() {
                return false;
            }
            if crate::rich_editor::tables::is_cell(node) {
                if seen == n {
                    found = Some(pos);
                    return false;
                }
                seen += 1;
            }
            true
        });
        found.unwrap_or_else(|| panic!("no cell {n}"))
    }

    #[test]
    fn repeated_table_edits_keep_positions_current_through_shift_flushes() {
        use crate::rich_editor::tables::test_util::at;
        let initial = long_table_document(12);
        let views = NodeViews::default();
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut tree, &mut geo, &views, &initial);
        let mut state = at(initial, 1);
        // Every edit changes the document's size, so the lazy shifts build
        // past MAX_SHIFTS and flush while table positions are still read.
        for step in 0..40 {
            let cell = (step % 12) * 9 + 4;
            let pos = nth_cell_pos(state.doc(), cell) + 2;
            let mut tr = state.tr();
            if step % 5 == 4 {
                tr.insert_text("", Some(pos), Some(pos + 1));
            } else {
                tr.insert_text("x", Some(pos), None);
            }
            state = state.apply(tr).unwrap();
            sync_and_check_full_walk(
                &mut tree,
                &mut geo,
                &views,
                state.doc(),
                32,
                &format!("repeated table edit {step}"),
            );
        }
    }

    fn insert_in_text(doc: &Node, text: &str, insert: &str) -> Node {
        use crate::rich_editor::tables::test_util::at;
        let mut found = None;
        doc.descendants(&mut |node, pos, _, _| {
            if found.is_some() {
                return false;
            }
            if node.text() == Some(text) {
                found = Some(pos);
                return false;
            }
            true
        });
        let pos = found.unwrap_or_else(|| panic!("no text {text:?}"));
        let state = at(doc.clone(), pos);
        let mut tr = state.tr();
        tr.insert_text(insert, Some(pos), None);
        state.apply(tr).unwrap().doc().clone()
    }

    /// `cargo test -p nsh-base --release bench_table_sync -- --ignored --nocapture --test-threads=1`
    #[test]
    #[ignore]
    fn bench_table_sync() {
        fn measure(
            initial: &Node,
            edited: &Node,
            views: &NodeViews,
            rounds: u32,
        ) -> (Duration, usize) {
            let mut elapsed = Duration::ZERO;
            let mut walked = 0;
            for _ in 0..rounds {
                let (mut tree, mut geo) = (Tree::default(), Geometry::default());
                sync_blocks(&mut tree, &mut geo, views, initial);
                tree.walked = 0;
                let start = std::time::Instant::now();
                sync_blocks(&mut tree, &mut geo, views, edited);
                elapsed += start.elapsed();
                walked = tree.walked;
                std::hint::black_box(tree.by_pos.len());
            }
            (elapsed, walked)
        }

        let views = NodeViews::default();
        let rounds = 20;
        let long = long_table_document(80);
        let table_edit = insert_in_cell(&long, "t40r1c1", "x");
        let paragraph_edit = insert_in_text(&long, "section 40 paragraph 2", "x");
        let big = crate::rich_editor::tables::test_util::doc(vec![test_table("big", 128, 8)]);
        let big_edit = insert_in_cell(&big, "bigr64c4", "x");

        let (table_time, table_walked) = measure(&long, &table_edit, &views, rounds);
        let (paragraph_time, paragraph_walked) = measure(&long, &paragraph_edit, &views, rounds);
        let (mut big_time, mut big_full_time) = (Duration::ZERO, Duration::ZERO);
        let (mut big_walked, mut big_full_walked) = (0, 0);
        for round in 0..rounds {
            let (mut sync_tree, mut sync_geo) = (Tree::default(), Geometry::default());
            let (mut full_tree, mut full_geo) = (Tree::default(), Geometry::default());
            sync_blocks(&mut sync_tree, &mut sync_geo, &views, &big);
            sync_blocks(&mut full_tree, &mut full_geo, &views, &big);
            let timed = |tree: &mut Tree, geo: &mut Geometry, whole: bool| {
                tree.walked = 0;
                let start = std::time::Instant::now();
                if whole {
                    sync_all_blocks(tree, geo, &views, &big_edit);
                } else {
                    sync_blocks(tree, geo, &views, &big_edit);
                }
                (start.elapsed(), tree.walked)
            };
            if round % 2 == 0 {
                let (elapsed, walked) = timed(&mut sync_tree, &mut sync_geo, false);
                big_time += elapsed;
                big_walked = walked;
                let (elapsed, walked) = timed(&mut full_tree, &mut full_geo, true);
                big_full_time += elapsed;
                big_full_walked = walked;
            } else {
                let (elapsed, walked) = timed(&mut full_tree, &mut full_geo, true);
                big_full_time += elapsed;
                big_full_walked = walked;
                let (elapsed, walked) = timed(&mut sync_tree, &mut sync_geo, false);
                big_time += elapsed;
                big_walked = walked;
            }
        }
        eprintln!(
            "80-section table edit: {table_walked} blocks, {:?} total, {:?}/edit",
            table_time,
            table_time / rounds
        );
        eprintln!(
            "80-section paragraph edit: {paragraph_walked} blocks, {:?} total, {:?}/edit",
            paragraph_time,
            paragraph_time / rounds
        );
        eprintln!(
            "single 128x8 table edit: {big_walked} blocks, {:?} total, {:?}/edit; direct full walk: {big_full_walked} blocks, {:?}, {:?}/edit",
            big_time,
            big_time / rounds,
            big_full_time,
            big_full_time / rounds
        );
    }

    #[test]
    fn an_edit_walks_the_blocks_it_changed() {
        use crate::rich_editor::tables::test_util::{doc, p, schema};
        let s = schema();
        let quote = |text: &str| {
            s.node(
                "blockquote",
                None,
                Fragment::from(vec![p(text), p("more")]),
                vec![],
            )
            .unwrap()
        };
        let views = NodeViews::default();
        for n in [250, 1000, 4000] {
            let blocks: Vec<Node> = (0..n)
                .map(|i| {
                    if i % 7 == 3 {
                        quote(&format!("quote {i}"))
                    } else {
                        p(&format!("paragraph {i}"))
                    }
                })
                .collect();
            let (mut tree, mut geo) = (Tree::default(), Geometry::default());
            sync_blocks(&mut tree, &mut geo, &views, &doc(blocks.clone()));
            assert!(tree.walked > n);

            // Typing in a paragraph, in a quote, splitting one, and deleting
            // one: each edit walks its blocks alone and leaves what a
            // new walk gives.
            let mut edits: Vec<Vec<Node>> = Vec::new();
            let mut typed = blocks.clone();
            typed[10] = p("paragraph 10!");
            edits.push(typed.clone());
            typed[3] = quote("quote 3!");
            edits.push(typed.clone());
            typed.splice(20..21, [p("para"), p("graph 20")]);
            edits.push(typed.clone());
            typed.remove(n / 2);
            edits.push(typed.clone());
            typed[n - 10] = p("near the end");
            edits.push(typed.clone());
            for (step, blocks) in edits.into_iter().enumerate() {
                let d = doc(blocks);
                let max = if step == 5 { 5 } else { 3 };
                sync_and_check_full_walk(
                    &mut tree,
                    &mut geo,
                    &views,
                    &d,
                    max,
                    &format!("{n} blocks, edit {step}"),
                );
            }
        }
    }

    #[test]
    fn the_boxes_around_a_table_hold_it() {
        use crate::rich_editor::{
            model::Fragment,
            tables::test_util::{doc, grid, p, schema, table, tr},
        };
        let s = schema();
        let cell = s
            .node(
                "tableCell",
                None,
                Fragment::from(vec![grid(&[&["inner"]])]),
                vec![],
            )
            .unwrap();
        let quote = s
            .node(
                "blockquote",
                None,
                Fragment::from(vec![table(vec![tr(vec![cell])])]),
                vec![],
            )
            .unwrap();
        let d = doc(vec![p("x"), grid(&[&["top"]]), quote]);
        let mut tree = Tree::default();
        let (mut alive, mut texts, mut text_order, mut atoms) = (
            FxHashSet::default(),
            FxHashMap::default(),
            Vec::new(),
            FxHashMap::default(),
        );
        // As `sync_tree` starts it: in the document's box.
        tree.path.push(DOC);
        walk(
            &mut tree,
            &NodeViews::default(),
            DOC,
            DOC,
            &d,
            0,
            &mut alive,
            &mut texts,
            &mut text_order,
            &mut atoms,
        );
        let ids: Vec<u64> = tree.tables.iter().map(|(id, _)| *id).collect();
        let [top, outer, inner] = ids[..] else {
            panic!("three tables: {ids:?}")
        };
        let quote = tree.children[&DOC][2].id;
        let cell = tree.children[&outer][0].id;
        // A box's move moves the tables in it, however deep, and nothing
        // else: a table holds only the tables in its cells.
        assert!(!tree.table_holders.contains_key(&DOC));
        assert_eq!(tree.table_holders[&quote], [outer, inner]);
        assert_eq!(tree.table_holders[&outer], [inner]);
        assert_eq!(tree.table_holders[&cell], [inner]);
        assert!(!tree.table_holders.contains_key(&top));
        assert!(!tree.table_holders.contains_key(&inner));
        assert_eq!(tree.table_holders.len(), 3);
    }

    /// `word_at` as it was: the text's UTF-16 length counted again for
    /// each word.
    fn word_at_counting_per_word(doc: &Node, pos: usize) -> Option<(usize, usize)> {
        let p = doc.resolve(pos).ok()?;
        if !p.parent().inline_content() {
            return None;
        }
        let start = p.start(p.depth);
        let text = inline_text(p.parent());
        let off = pos - start;
        let mut at = 0;
        for w in text.split_word_bounds() {
            let len = w.encode_utf16().count();
            if off >= at && off < at + len
                || (off == at + len && at + len == text.encode_utf16().count())
            {
                return Some((start + at, start + at + len));
            }
            at += len;
        }
        Some((pos, pos))
    }

    #[test]
    fn the_word_at_each_position_is_the_one_found_before() {
        use crate::rich_editor::tables::test_util::{doc, p, schema};
        let s = schema();
        let hard_break = s
            .node("hardBreak", None, Fragment::empty(), vec![])
            .unwrap();
        let mixed = s
            .node(
                "paragraph",
                None,
                Fragment::from(vec![
                    s.text("one two, 😀 three", vec![]),
                    hard_break,
                    s.text("four", vec![]),
                ]),
                vec![],
            )
            .unwrap();
        let d = doc(vec![p("hello world"), p(""), p("a"), mixed, p("end. ")]);
        for pos in 0..=d.content().size() {
            assert_eq!(
                word_at(&d, pos),
                word_at_counting_per_word(&d, pos),
                "at {pos}"
            );
        }
        // The end of a paragraph's text is in its last word.
        assert_eq!(word_at(&d, 12), Some((7, 12)));
    }

    /// Run with `--ignored --nocapture` in release for the numbers: the
    /// word at the end of a long paragraph (a double click, a long press).
    #[test]
    #[ignore = "timing"]
    fn bench_word_at_the_end_of_a_long_paragraph() {
        use std::{hint::black_box, time::Instant};

        use crate::rich_editor::tables::test_util::{doc, p};
        let d = doc(vec![p(&"word ".repeat(4_000))]);
        let end = d.content().size() - 1;
        let at = Instant::now();
        let mut before = None;
        for _ in 0..5 {
            before = black_box(word_at_counting_per_word(&d, end));
        }
        let before_time = at.elapsed() / 5;
        let at = Instant::now();
        let mut after = None;
        for _ in 0..5 {
            after = black_box(word_at(&d, end));
        }
        let after_time = at.elapsed() / 5;
        assert_eq!(before, after);
        eprintln!("4,000 words: counted per word {before_time:?}, counted once {after_time:?}");
    }
    #[test]
    #[ignore = "a benchmark"]
    fn bench_cmd_a_active_blocks() {
        use std::{hint::black_box, time::Instant};

        use crate::rich_editor::extensions::starter;

        let schema = starter::schema();
        let para_blocks: Vec<Node> = (0..2000)
            .map(|i| {
                schema
                    .node(
                        "paragraph",
                        None,
                        Fragment::from(vec![
                            schema.text(&format!("paragraph {i} content"), vec![]),
                        ]),
                        vec![],
                    )
                    .unwrap()
            })
            .collect();
        let doc = schema
            .node("doc", None, Fragment::from(para_blocks), vec![])
            .unwrap();
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut tree, &mut geo, &NodeViews::default(), &doc);
        let size = doc.content().size();

        let rounds = 30u32;
        for mode in [Some("shallowest"), Some("deepest"), None] {
            let start = Instant::now();
            for _ in 0..rounds {
                let mut out = FxHashSet::default();
                focused_blocks_in(&doc, &tree, 0, size, mode, &mut out);
                black_box(out);
            }
            let us = start.elapsed().as_secs_f64() * 1e6 / f64::from(rounds);
            eprintln!("Cmd+A focused_blocks_in (2000 paragraphs, mode={mode:?}): {us:.1} us");
        }
    }

    #[test]
    fn focused_blocks_in_matches_nodes_between_reference() {
        use crate::rich_editor::extensions::starter;

        let schema = starter::schema();
        let p = |s: &str| {
            schema
                .node(
                    "paragraph",
                    None,
                    Fragment::from(vec![schema.text(s, vec![])]),
                    vec![],
                )
                .unwrap()
        };
        let bq = |children: Vec<Node>| {
            schema
                .node("blockquote", None, Fragment::from(children), vec![])
                .unwrap()
        };
        let li = |children: Vec<Node>| {
            schema
                .node("listItem", None, Fragment::from(children), vec![])
                .unwrap()
        };
        let ul = |items: Vec<Node>| {
            schema
                .node("bulletList", None, Fragment::from(items), vec![])
                .unwrap()
        };
        let doc = schema
            .node(
                "doc",
                None,
                Fragment::from(vec![
                    p("first"),
                    bq(vec![p("quoted one"), bq(vec![p("deep")])]),
                    ul(vec![li(vec![p("a")]), li(vec![p("b")])]),
                    p("last"),
                ]),
                vec![],
            )
            .unwrap();
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        sync_blocks(&mut tree, &mut geo, &NodeViews::default(), &doc);
        let size = doc.content().size();

        let reference = |from: usize, to: usize, mode: Option<&str>| -> FxHashSet<u64> {
            let mut out = FxHashSet::default();
            let depth = |pos: usize| doc.resolve(pos).map(|r| r.depth).unwrap_or(0);
            let from_depth = depth(from).max(1);
            doc.nodes_between(from, to, &mut |n, pos, _, _| {
                if n.is_inline() {
                    return false;
                }
                if let Some(id) = tree.id_at(pos) {
                    let keep = match mode {
                        Some("shallowest") => depth(pos) == 0,
                        Some("deepest") => depth(pos) + 1 == from_depth,
                        _ => true,
                    };
                    if keep {
                        out.insert(id);
                    }
                }
                true
            });
            out
        };

        for mode in [None, Some("shallowest"), Some("deepest")] {
            for from in (0..size).step_by(3) {
                for to in ((from + 1)..=size).step_by(5) {
                    let mut got = FxHashSet::default();
                    focused_blocks_in(&doc, &tree, from, to, mode, &mut got);
                    assert_eq!(got, reference(from, to, mode), "{from}..{to} mode={mode:?}");
                }
            }
            let mut all = FxHashSet::default();
            focused_blocks_in(&doc, &tree, 0, size, mode, &mut all);
            assert_eq!(all, reference(0, size, mode), "all mode={mode:?}");
        }
    }

    #[test]
    fn sync_blocks_prunes_removed_insets_and_holders() {
        use crate::rich_editor::tables::test_util::{doc, p};
        let (mut tree, mut geo) = (Tree::default(), Geometry::default());
        let views = NodeViews::default();

        // 1. Incremental sync (`sync_changed_blocks`): keep `DOC` and
        // unchanged blocks, prune deleted blocks' `insets` and `holders`.
        let initial = doc(vec![p("keep"), p("remove"), p("tail")]);
        sync_blocks(&mut tree, &mut geo, &views, &initial);
        let ids: Vec<u64> = tree.children[&DOC].iter().map(|b| b.id).collect();
        let (keep_id, remove_id, tail_id) = (ids[0], ids[1], ids[2]);

        geo.insets.insert(DOC, Point::new(px(12.0), px(8.0)));
        geo.insets.insert(keep_id, Point::new(px(24.0), px(0.0)));
        geo.insets.insert(remove_id, Point::new(px(24.0), px(0.0)));
        geo.holders.insert(keep_id, Point::new(px(16.0), px(0.0)));
        geo.holders.insert(remove_id, Point::new(px(16.0), px(0.0)));
        geo.frames.insert(
            remove_id,
            (
                Some(DOC),
                Bounds::new(
                    Point::new(px(0.0), px(40.0)),
                    Size::new(px(200.0), px(20.0)),
                ),
            ),
        );

        let edited = doc(vec![
            initial.content().child(0).clone(),
            initial.content().child(2).clone(),
        ]);
        assert!(sync_changed_blocks(&mut tree, &mut geo, &views, &edited));
        assert_eq!(geo.insets.get(&DOC), Some(&Point::new(px(12.0), px(8.0))));
        assert_eq!(
            geo.insets.get(&keep_id),
            Some(&Point::new(px(24.0), px(0.0)))
        );
        assert!(!geo.insets.contains_key(&remove_id));
        assert_eq!(
            geo.holders.get(&keep_id),
            Some(&Point::new(px(16.0), px(0.0)))
        );
        assert!(!geo.holders.contains_key(&remove_id));
        assert!(!geo.before_holder(Point::new(px(10.0), px(50.0))));

        // 2. Full sync (`sync_all_blocks`): replacing the whole document
        // prunes removed blocks' `insets` and `holders` while keeping `DOC`.
        geo.insets.insert(tail_id, Point::new(px(24.0), px(0.0)));
        geo.holders.insert(tail_id, Point::new(px(16.0), px(0.0)));
        let replaced = doc(vec![p("brand new")]);
        sync_all_blocks(&mut tree, &mut geo, &views, &replaced);
        let new_id = tree.children[&DOC][0].id;
        assert_eq!(geo.insets.get(&DOC), Some(&Point::new(px(12.0), px(8.0))));
        // `new_id` reused `keep_id` (same index and node type), so `keep_id`
        // remains alive while `tail_id` is pruned.
        assert_eq!(new_id, keep_id);
        assert!(geo.insets.contains_key(&keep_id));
        assert!(geo.holders.contains_key(&keep_id));
        assert!(!geo.insets.contains_key(&tail_id));
        assert!(!geo.holders.contains_key(&tail_id));
    }
}
