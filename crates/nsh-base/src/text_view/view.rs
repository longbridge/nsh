//! The `TextView` component: a [`Document`] shown with the primitives.

use std::rc::Rc;

use nsh_core::{
    PayloadValue, ResizeMode, StyleDecl, StyleKey, StyleValue, TouchEvent,
    color::Hsla,
    desktop::MenuRole,
    element::{
        InContext, Reactive, Renderer, Style, StyleRefinement,
        desktop::{MenuItem, popup_menu_at},
    },
    geometry::{DefiniteLength, Edges, Length},
    keymap::Modifiers,
    platform::Os,
    prelude::*,
};

use super::{
    Alert, Block, CodeBlock, ColumnAlign, CustomNode, Document, Footnote, Image, ImageLength,
    Inline, ListItem, MarkdownExtension, MarkdownOptions, MarkdownPlugins, Parser, Table,
    highlight::{CodeChunk, CodeChunks, CodePart, HighlightedLater},
    link_menus::{LinkedView, held_menu, hold},
    markdown::{Incremental, Parsed, SharedBlock},
    merge_styles,
    parts::{TextViewClasses, TextViewPart as Part, TextViewParts, TextViewStyles},
    search::{MARKED_CODE, MARKED_KEYBOARD, TextViewRange},
    selection::{Reported, Source, TextSelectionFormat, TextSelectionOptions, selected},
};
use crate::{
    link_hint::{HintAt, link_hint},
    menu_button::{MenuButtonItem, desktop_items},
    terminal::is_terminal,
    theme::{Theme, theme},
};

nsh_core::pooled_thread_local! {
    /// The style of a code block's action, and the theme it was made with.
    /// One for all the text views: a chat has one for each message.
    static ACTION: std::cell::RefCell<Option<(std::sync::Arc<Theme>, StyleRefinement)>> =
        const { std::cell::RefCell::new(None) };
    /// The style of the row the actions are in, and whether it is one that
    /// waits for a pointer.
    static ACTIONS: std::cell::RefCell<Option<(bool, StyleRefinement)>> =
        const { std::cell::RefCell::new(None) };
}

/// The style of the button around a code block's action.
fn code_action_style() -> StyleRefinement {
    let theme = theme();
    ACTION.with_borrow_mut(|made| {
        if let Some((of, style)) = made
            && std::sync::Arc::ptr_eq(of, &theme)
        {
            return style.clone();
        }
        let hovered = theme.foreground.opacity(0.08);
        let pressed = theme.foreground.opacity(0.14);
        let ring = theme.ring;
        let style = view()
            .min_w(px(24.0))
            .h(px(24.0))
            .px(px(5.0))
            .rounded(px(6.0))
            .items_center()
            .justify_center()
            .hover(|s| s.bg(hovered))
            .active(|s| s.bg(pressed))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(ring))
            .style()
            .clone();
        made.insert((theme, style)).1.clone()
    })
}

/// The style of the row of a code block's actions, hidden where a pointer
/// hovers (`hover`) until one does.
fn code_actions_style(hover: bool) -> StyleRefinement {
    ACTIONS.with_borrow_mut(|made| {
        if let Some((of, style)) = made
            && *of == hover
        {
            return style.clone();
        }
        let style = view()
            .select_none()
            .absolute()
            .top(px(6.0))
            .right(px(6.0))
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .when(hover, |h| {
                h.opacity(0.0)
                    .group_hover(|s| s.opacity(1.0))
                    .focus_within(|s| s.opacity(1.0))
                    .transition_opacity()
                    .duration(150.0)
            })
            .style()
            .clone();
        made.insert((hover, style)).1.clone()
    })
}

/// The props of [`TextView`].
#[derive(Debug, Clone, Copy, PartialEq, Props)]
pub struct TextViewProps {
    /// The document as Markdown (CommonMark and GitHub's: tables, task
    /// lists, footnotes, alerts; formulas; HTML inside). A reply streamed
    /// by an AI model can be passed as it grows (with `options={{
    /// streaming: true }}`): only the blocks that changed are shown again.
    pub markdown: Prop<Option<SharedString>>,
    /// The document as HTML (simple markup as a reader shows it: no CSS or
    /// scripts), when `markdown` is not given.
    pub html: Prop<Option<SharedString>>,
    /// The document as blocks the app made, when neither `markdown` nor
    /// `html` is given.
    pub document: Prop<Option<Document>>,
    /// The Markdown syntax read beyond CommonMark and GitHub's.
    #[prop(default)]
    pub options: Prop<MarkdownOptions>,
    /// Syntax of the app's that becomes custom nodes, shown by
    /// `renderCustom` (mentions, charts, callouts, ...).
    #[prop(default)]
    pub extensions: Prop<Vec<MarkdownExtension>>,
    /// Tailwind classes by part (`{ heading1: "text-2xl font-bold", code:
    /// "font-mono bg-muted" }`), after the part's own styles.
    #[prop(default)]
    pub classes: Prop<TextViewClasses>,
    /// Inline styles by part, over their classes.
    #[prop(default)]
    pub styles: Prop<TextViewStyles>,
    /// Its texts can be selected and copied (a long press, or a drag with
    /// a pointer), each block on its own.
    #[prop(default)]
    pub selectable: Prop<bool>,
    /// Ranges of its plain text (`TextView.plainText`, in UTF-16 code
    /// units) to show as search matches: a background behind their glyphs
    /// (the `searchMatch` part, a translucent amber), their text and
    /// layout as they are. A find bar's results. Ranges in code blocks,
    /// formulas and images count but are not drawn; overlapping ranges
    /// keep what the ones before leave. They are the text's they were given
    /// with: once the text changes they show no more, until new ones are
    /// given.
    #[prop(default)]
    pub search_matches: Prop<Vec<TextViewRange>>,
    /// The match of `searchMatches` (its place, from 0) the find is on:
    /// drawn over its others (the `currentSearchMatch` part, a stronger
    /// amber). `revealRange` with its range brings it into view.
    pub current_search_match: Prop<Option<u32>>,
    /// What a press on a link does: `"report"` (the default) reports it
    /// (`onLinkPress`) and opens nothing; `"open"` also opens a link to
    /// another app or site outside the app (`openUrl` of `nsh/device`,
    /// under the app's `openUrl` capability; the embedding app may route
    /// it), while anchors in the document (`#…`) are only reported.
    #[prop(default)]
    pub links: Prop<TextViewLinks>,
    /// The items of the menu a right click opens on the desktops, in
    /// order. Built in: `{ id: "openLink" }` (does what a press on the link
    /// does) and `{ id: "copyLink" }` (copies its URL), shown over a link;
    /// `{ id: "copy" }`, the platform's Copy of the selection. Other ids are
    /// the app's, shown everywhere in the view. Every choice is reported
    /// (`onContextMenuSelect`). A `label` replaces a built-in item's own;
    /// `linkSchemes` restricts an item to links with one of those schemes,
    /// `"path"` matching paths.
    /// The default is the link's two items; `[]` leaves every right click
    /// to the platform. Whether the text outside links listens (an item
    /// that is not a link's) is read when the view is made.
    #[prop(default = default_context_menu())]
    pub context_menu: Prop<Vec<TextViewMenuItem>>,
    /// The items of the menu of its links, as `ContextMenu`'s `items`: a
    /// right click on a link opens it on the desktops, a long press on iOS
    /// and Android. An action of id `"openLink"` does what a press on the
    /// link does and `"copyLink"` copies its URL; every choice is reported
    /// with the `url` (`onContextMenuSelect`). The default is Open Link and
    /// Copy Link (on the desktops, `contextMenu`'s items for the link);
    /// `[]` gives links no menu.
    pub link_menus: Prop<Option<Vec<MenuButtonItem>>>,
    /// Whether code blocks show the scroll indicator of their horizontal
    /// scroll view (default true).
    #[prop(default = true)]
    pub code_block_scrollbar: Prop<bool>,
    /// Whether code blocks name their language where the view shows it:
    /// in a terminal, a label above the code (default true). Off where the
    /// app names the language itself, around the view (a header of its
    /// own over a view that shows only the code); the code is highlighted
    /// by its language either way.
    #[prop(default = true)]
    pub code_block_language_label: Prop<bool>,
    /// Whether tables show the scroll indicator of their horizontal scroll
    /// view (default true).
    #[prop(default = true)]
    pub table_scrollbar: Prop<bool>,
    /// Shown inline at the end of the last block (a streaming reply's
    /// caret).
    pub streaming_caret: Prop<Option<Slot>>,
    /// Shows a custom node (an extension's or the document's): `node.name`
    /// tells which. Without it, a custom node shows its content.
    pub render_custom: Prop<Option<Renderer<CustomNode>>>,
    /// Shows a code block in place of the default (the code in a
    /// horizontal scroll view): syntax highlighting of the app's.
    pub render_code_block: Prop<Option<Renderer<CodeBlock>>>,
    /// Content of the app's floating over each code block's top right
    /// The icon of a code block's action of the app's (`codeBlockActions`):
    /// the button around it (its size, hover and press backgrounds) is the
    /// text view's, so every action looks alike. Without it, an action
    /// shows its label.
    pub render_code_block_action: Prop<Option<Renderer<TextViewCodeAction>>>,
    /// The buttons over each code block's top right corner, in order:
    /// `{ id: "copy" }` is built in (it copies the code and shows a check
    /// for a moment), other ids are the app's (their icon from
    /// `renderCodeBlockAction`, a press reported by `onCodeBlockAction`).
    /// All are ghost buttons that show while a pointer hovers the block on
    /// desktops, always on touch screens.
    #[prop(default)]
    pub code_block_actions: Prop<Vec<TextViewCodeAction>>,
    /// Content of the app's above each table (a copy or export button).
    pub render_table_actions: Prop<Option<Renderer<Table>>>,
    /// Shows a formula (`$…$` in text, `$$…$$` blocks); without it, its
    /// TeX shows as code. Give a formula in text a `copyText` (its `$…$`
    /// source) so that a copy of the text keeps it in place, as the
    /// built-in formulas do.
    pub render_math: Prop<Option<Renderer<TextViewMath>>>,
    /// Shows an image in place of the default: alone in a paragraph, the
    /// image at the size it asks for (`width` / `height`) or its natural
    /// size, at most as wide as the text; in a line of text, the size it
    /// asks for, else three quarters of a line tall. A press on an image in
    /// a link reports the link (`onLinkPress`), on another the image
    /// (`onImagePress`). Beside the image it gets what surrounds it: the
    /// link it is in (`context.link`), to draw a linked image as a link.
    pub render_image: Prop<Option<Renderer<InContext<Image, TextViewImageContext>>>>,
}

/// What surrounds an image of a [`TextView`]'s document, beside the image
/// its `renderImage` gets.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct TextViewImageContext {
    /// The link the image is in (`[![alt](src)](url)`): the one a press on
    /// the image reports (`onLinkPress`). None for an image outside links.
    pub link: Option<TextViewImageLink>,
}

/// The link around an image of a [`TextView`] ([`TextViewImageContext`]).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct TextViewImageLink {
    /// The link's URL.
    pub url: SharedString,
    /// The link's title (`[..](url "title")`), if it has one.
    pub title: Option<SharedString>,
}

/// A formula of a [`TextView`]'s document, for its `renderMath`.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct TextViewMath {
    /// The formula, in TeX.
    pub tex: SharedString,
    /// A block of its own (`$$…$$`), not inside text.
    pub display: bool,
}

/// The items of a [`TextView`]'s context menu by default: the link's.
fn default_context_menu() -> Vec<TextViewMenuItem> {
    vec![
        TextViewMenuItem::new(TextViewMenuItem::OPEN_LINK),
        TextViewMenuItem::new(TextViewMenuItem::COPY_LINK),
    ]
}

/// An item of a [`TextView`]'s context menu (`contextMenu`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct TextViewMenuItem {
    /// Which it is: `"openLink"`, `"copyLink"` and `"copy"` are built in,
    /// other ids are the app's.
    pub id: SharedString,
    /// What it shows; a built-in item has its own.
    #[prop(skip_none)]
    pub label: Option<SharedString>,
    /// Restricts this item to links with one of these URI schemes.
    /// `"path"` matches links without a scheme, including Windows drive paths.
    #[prop(skip_none)]
    pub link_schemes: Option<Vec<SharedString>>,
}

impl TextViewMenuItem {
    /// Opens the link as a press on it does (`onLinkPress`, and `links`).
    pub const OPEN_LINK: &str = "openLink";
    /// Copies the link's URL.
    pub const COPY_LINK: &str = "copyLink";
    /// The platform's Copy of the selection.
    pub const COPY: &str = "copy";

    /// Item `id`.
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: None,
            link_schemes: None,
        }
    }

    /// Showing `label`.
    pub fn with_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    fn visible_for(&self, url: Option<&str>) -> bool {
        let Some(schemes) = &self.link_schemes else {
            return url.is_some() || (self.id != Self::OPEN_LINK && self.id != Self::COPY_LINK);
        };
        let Some(url) = url.map(str::trim) else {
            return false;
        };
        if url.is_empty() || url.starts_with(['#', '?']) {
            return false;
        }
        // `None`: a path (no scheme), matched by `"path"`.
        let scheme = match url.split_once(':') {
            Some((drive, tail)) if drive.len() == 1 && tail.starts_with(['/', '\\']) => None,
            Some((name, _))
                if name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) =>
            {
                Some(name)
            }
            _ => None,
        };
        schemes.iter().any(|s| match scheme {
            Some(scheme) => s.as_ref() != "path" && s.eq_ignore_ascii_case(scheme),
            None => s.as_ref() == "path",
        })
    }
}

/// An item of a [`TextView`]'s context menu was chosen
/// (`onContextMenuSelect`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct TextViewContextMenuSelectEvent {
    /// The item's id.
    pub id: SharedString,
    /// The URL of the link the menu was opened on, none outside links.
    #[prop(skip_none)]
    pub url: Option<SharedString>,
}

/// What a press on a link of a [`TextView`] does (`links`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum TextViewLinks {
    /// It is reported (`onLinkPress`); the app decides what opens.
    #[default]
    Report,
    /// It is reported, then a URL of another app or site (with a scheme:
    /// `https:`, `mailto:`, ...) opens outside the app
    /// ([`nsh_core::element::open_url`]); an anchor in the document (`#…`) is
    /// only reported.
    Open,
}

/// The events of a [`TextView`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum TextViewEvent {
    /// A link was pressed: its URL (`#anchor` for a heading of the
    /// document, `#footnote-<label>` for a footnote). Nothing opens it
    /// unless `links` is `"open"`: the app decides.
    #[args(event)]
    LinkPress(TextViewLinkPressEvent),
    /// An image that is not in a link was pressed: the image (its `src`,
    /// `alt`, `title`, size), for the app to show it larger (a zoomable
    /// viewer of its own).
    #[args(image)]
    ImagePress(Image),
    /// The box of a task item was pressed: which task of
    /// the document, and the state the press asks for. The document does
    /// not change: the app gives the view its edited source.
    #[args(event)]
    TaskPress(TextViewTaskPressEvent),
    /// An action of a code block was pressed (after the built-in `copy`
    /// copied): its id and the code block.
    #[args(event)]
    CodeBlockAction(TextViewCodeActionEvent),
    /// The selection of a `selectable` text view changed: the selected
    /// text, as a copy gives it, empty once nothing is selected (to quote
    /// a part of a reply). Inside another `selectable` view the outer
    /// view's selection is the one there is, and it reports it.
    #[args(event)]
    SelectionChange(TextViewSelectionEvent),
    /// An item of the context menu was chosen (after a built-in one did
    /// its part): its id, and the link's URL when it was opened on one.
    #[args(event)]
    ContextMenuSelect(TextViewContextMenuSelectEvent),
}

/// The methods of a [`TextView`]'s ref.
pub struct TextViewApi {
    document: Memo<Parsed>,
    props: TextViewProps,
    no_plugins: bool,
    reported: Rc<std::cell::RefCell<Reported>>,
    blocks: Rows,
}

#[methods]
impl TextViewApi {
    /// The selected part of a `selectable` view, in `options.format`: its
    /// text as a copy gives it (`plain`, the default), or the selected
    /// nodes as Markdown or HTML (the source as written when all of it is
    /// selected). Empty when nothing is selected; inside another
    /// `selectable` view, the outer view holds the selection and this
    /// view's is empty.
    pub fn selected_text(&self, options: Option<TextSelectionOptions>) -> String {
        let format = options.unwrap_or_default().format;
        let reported = self.reported.borrow();
        // A plain selection is the text the platform reported: it needs
        // neither the source nor a copy of the document, whose cost grows
        // with the document rather than the selection.
        if reported.text.is_empty() || format == TextSelectionFormat::Plain {
            return reported.text.clone();
        }
        let source = if let Some(md) = self.props.markdown.get_untracked() {
            Source::Markdown(md.to_string())
        } else if let Some(html) = self.props.html.get_untracked() {
            Source::Html(html.to_string())
        } else {
            Source::None
        };
        let custom_as_content =
            self.no_plugins && self.props.render_custom.with_untracked(Option::is_none);
        self.document.with_untracked(|doc| {
            selected(
                &doc.document(),
                &source,
                &reported,
                format,
                custom_as_content,
            )
        })
    }

    /// Scrolls the scroll views around the view so `range` of its plain
    /// text (`TextView.plainText`, as `searchMatches`) shows in their
    /// middle, from the next frame on, so a `currentSearchMatch` set just
    /// before is shown by then: the paragraph (or heading, list item, table
    /// cell) of the first search match it meets, else the block it starts
    /// in. A range past the end reveals the last block.
    pub fn reveal_range(&self, range: TextViewRange) {
        let blocks = self.blocks.clone();
        let (matches, document) = (self.props.search_matches, self.document);
        // The blocks a new current match leaves and enters are made again
        // with the change: their texts are known once that is shown.
        request_animation_frame(move |_| {
            let meets = |m: &TextViewRange| {
                m.start < m.end
                    && m.start < range.end.max(range.start.saturating_add(1))
                    && m.end > range.start
            };
            let met: Vec<u32> = matches.with_untracked(|matches| {
                matches
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| meets(m))
                    .map(|(i, _)| i as u32)
                    .collect()
            });
            let held = blocks.first_of(&met);
            let options = RevealOptions::default().vertical(ScrollAlignment::Center);
            match held {
                Some((_, RevealTarget::Text(text))) => text.reveal(options),
                Some((index, RevealTarget::Run(show))) => {
                    // Show the run now. Its texts take over its matches in
                    // this commit, so reveal the exact row in the same batch.
                    show.set(true);
                    nsh_core::element::after_render(move || {
                        if let Some(text) = blocks.text_of(index) {
                            text.reveal(options);
                        }
                    });
                }
                None => {
                    let block =
                        document.with_untracked(|d| super::search::block_at(d, range.start));
                    if let Some(root) = block.and_then(|i| blocks.roots.borrow().get(&i).copied()) {
                        root.reveal(options);
                    }
                }
            }
        });
    }
}

/// The rows a view shows, by their block's place: what `revealRange`
/// brings into view for a range outside the search matches.
pub(super) type Rows = Rc<RowsShown>;

/// The text holding a match, or the run that will make it when shown.
enum RevealTarget {
    Text(ElementRef),
    Run(Signal<bool>),
}

/// See [`Rows`]. What every block's render needs of its view is here: each
/// block keeps this one pointer.
pub(super) struct RowsShown {
    props: TextViewProps,
    document: Memo<Parsed>,
    os: Os,
    /// What `revealRange` brings into view, by the search match's place.
    found: std::cell::RefCell<Vec<Option<ElementRef>>>,
    /// The long lists that wait in runs, by their block's place: looked
    /// through only when a match has no text yet.
    lists: std::cell::RefCell<std::collections::HashMap<usize, (SharedBlock, ShownRuns)>>,
    roots: std::cell::RefCell<std::collections::HashMap<usize, ElementRef>>,
    /// iOS and Android: a block shown so far has a link (only blocks that
    /// changed are looked into).
    links: std::cell::Cell<bool>,
}

impl RowsShown {
    fn text_of(&self, index: usize) -> Option<ElementRef> {
        self.found.borrow().get(index).copied().flatten()
    }

    /// The first of the matches `met` (their places, in order) that a text
    /// or a waiting run holds. The lists are walked once, however many
    /// matches there are, and only for those before the first with a text.
    fn first_of(&self, met: &[u32]) -> Option<(usize, RevealTarget)> {
        let text = met
            .iter()
            .enumerate()
            .find_map(|(n, &i)| Some((n, self.text_of(i as usize)?)));
        // The place in `met` of the first match found so far.
        let mut first = text.map_or(met.len(), |(n, _)| n);
        let mut run = None;
        let mut held = Vec::new();
        'lists: for (block, shown) in self.lists.borrow().values() {
            let Block::List { items, .. } = &**block else {
                continue;
            };
            for (at, item) in items.iter().enumerate().skip(1) {
                if first == 0 {
                    break 'lists;
                }
                let [Block::Paragraph { content, .. }] = &item.children[..] else {
                    continue;
                };
                held.clear();
                Cx::match_indices(content, &mut held);
                for i in &held {
                    if let Ok(n) = met[..first].binary_search(i)
                        && let Some(show) = shown.runs.borrow().get(&((at - 1) / RUN * RUN + 1))
                    {
                        (first, run) = (n, Some(*show));
                    }
                }
            }
        }
        let target = match run {
            Some(show) => RevealTarget::Run(show),
            None => RevealTarget::Text(text?.1),
        };
        Some((met[first] as usize, target))
    }
}

/// The selection of a [`TextView`] changed (`onSelectionChange`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct TextViewSelectionEvent {
    /// The selected text, as a copy gives it (blocks joined by line
    /// breaks); empty when nothing is selected.
    pub text: SharedString,
    /// Where it starts in the view's whole text (UTF-16 units), when the
    /// platform knows it.
    pub start: Option<u32>,
    /// The box around it in the view, while something is selected and the
    /// platform knows it.
    pub bounds: Option<Bounds<Points>>,
    /// The same box in the root view the view is in, as of the event (an
    /// `Overlay`'s `anchor`).
    pub page_bounds: Option<Bounds<Points>>,
    /// True while a pointer or selection-handle drag is still extending the
    /// selection; flips to `false` once the drag ends.
    pub dragging: bool,
}

/// An action of the code blocks of a [`TextView`] (`codeBlockActions`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct TextViewCodeAction {
    /// Which it is: `"copy"` (built in: copies the code, then shows a check
    /// for a moment), or an id of the app's.
    pub id: SharedString,
    /// What screen readers say for it (default: its id).
    pub label: Option<SharedString>,
}

impl TextViewCodeAction {
    /// Action `id`.
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: None,
        }
    }

    /// With label `label` for screen readers.
    pub fn with_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// A press on a link of a [`TextView`] (`onLinkPress`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct TextViewLinkPressEvent {
    /// The link's URL (`#anchor` for a heading of the document,
    /// `#footnote-<label>` for a footnote).
    pub url: SharedString,
    /// The modifier keys held when the press began: none when the
    /// keyboard or an assistive technology pressed the link.
    pub modifiers: Modifiers,
}

/// A press on a task item's box of a [`TextView`] (`onTaskPress`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct TextViewTaskPressEvent {
    /// Which task item of the document, counted from 0 in reading order
    /// (its footnotes' after its blocks').
    pub index: u32,
    /// The state the press asks for: the opposite of the one shown.
    pub checked: bool,
}

/// A press on a code block's action (`onCodeBlockAction`).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct TextViewCodeActionEvent {
    /// The action's id.
    pub id: SharedString,
    /// The code block.
    pub code: CodeBlock,
}

struct PendingCacheEntry {
    source: SharedString,
    options: MarkdownOptions,
    extensions: Vec<MarkdownExtension>,
    parsed: Parsed,
}

/// A document of Markdown, HTML or the app's own blocks (`markdown`,
/// `html` or `document`), shown with texts, views and images: headings,
/// paragraphs, emphasis, links, lists and task lists, quotes and alerts,
/// code, tables, images, formulas, footnotes and disclosures, and the
/// custom nodes of the app's extensions.
///
/// It has a reading typography of its own (15pt text in 25.5pt lines,
/// semibold headings with room above them, tinted alerts, code in bordered
/// boxes, ruled tables), colored with the theme's tokens, so a theme or the
/// dark appearance reaches it natively. The app restyles each part with
/// `classes` or `styles` (or a Rust view's [`TextViewParts`]), its root
/// with `class` and `style` (text styles there pass to every part): they
/// apply over these defaults. Links report presses
/// (`onLinkPress`). Content of the app's goes in with render functions:
/// custom nodes (`renderCustom`), code blocks and their actions, tables'
/// actions, formulas, images. Made for replies streamed by AI models:
/// blocks are kept by position, so only those that changed are made
/// again, and `streaming_caret` follows the end of the text.
#[component(methods = TextViewApi)]
pub fn TextView(props: TextViewProps, cx: Scope<TextViewEvent>) -> impl IntoElement {
    let plugins = use_context::<MarkdownPlugins>().unwrap_or_default();
    let parser_plugins = plugins.clone();
    // What was read of the Markdown last: a text that grew at its end (a
    // reply still arriving) is read from where it can still change, and
    // the blocks before are the ones made earlier, shared, so comparing
    // the documents and the rows compares pointers there.
    let read = std::cell::RefCell::new(Incremental::default());
    // Deferred cache slot: only written to the thread-local LRU cache on
    // unmount so live-editing a non-streaming document never flushes cached
    // replies.
    let cache_on_unmount: Rc<std::cell::RefCell<Option<PendingCacheEntry>>> = Rc::default();
    let pending_cache = cache_on_unmount.clone();
    cleanup(move || {
        if let Some(entry) = pending_cache.borrow_mut().take() {
            super::cache::insert(
                &entry.source,
                entry.options,
                &entry.extensions,
                entry.parsed,
            );
        }
    });
    let document = computed(move || {
        let options = props.options.get();
        let extensions = props.extensions.get();
        let parser = || {
            Parser::new()
                .options(options)
                .extensions(extensions.clone())
                .plugins(&parser_plugins)
        };
        if let Some(markdown) = props.markdown.get() {
            if !options.streaming && parser_plugins.is_empty() {
                let growing = cache_on_unmount.borrow().as_ref().is_some_and(|prev| {
                    !prev.source.is_empty()
                        && prev.options == options
                        && prev.extensions == extensions
                        && markdown.len() > prev.source.len()
                        && markdown.as_bytes().starts_with(prev.source.as_bytes())
                });
                if !growing && let Some(cached) = super::cache::get(&markdown, options, &extensions)
                {
                    read.borrow_mut().clear();
                    *cache_on_unmount.borrow_mut() = Some(PendingCacheEntry {
                        source: markdown,
                        options,
                        extensions,
                        parsed: cached.clone(),
                    });
                    return cached;
                }
                let parsed = read.borrow_mut().parse(&parser(), &markdown);
                *cache_on_unmount.borrow_mut() = Some(PendingCacheEntry {
                    source: markdown,
                    options,
                    extensions,
                    parsed: parsed.clone(),
                });
                return parsed;
            }
            *cache_on_unmount.borrow_mut() = None;
            return read.borrow_mut().parse(&parser(), &markdown);
        }
        *cache_on_unmount.borrow_mut() = None;
        read.borrow_mut().clear();
        if let Some(html) = props.html.get() {
            parser().html(&html).into()
        } else {
            props.document.get().unwrap_or_default().into()
        }
    });
    // The rows' items carry what a row needs of the blocks around it, so a
    // row hears of a change by its own item alone: an update of a long
    // document runs nothing per row but that item's comparison.
    // A row's block is compared by pointer (`Row`'s `PartialEq`). A block
    // read again equal to the one at its place (a whole read: an HTML or
    // app document given again, a Markdown text read from its start) takes
    // that one's allocation here, so its row is left as it is.
    let kept = std::cell::RefCell::new(Vec::<SharedBlock>::new());
    // The document as it shows: its search matches marked (`search.rs`).
    // Ranges are of the text they were given for: once the text changes,
    // they show no more until the app gives new ones.
    let given = std::cell::RefCell::new(None::<(Vec<TextViewRange>, Parsed)>);
    let no_plugins = plugins.is_empty();
    let search = computed(move || {
        let ranges = props.search_matches.get();
        if ranges.is_empty() {
            *given.borrow_mut() = None;
            return None;
        }
        let custom = no_plugins && props.render_custom.with(Option::is_none);
        document.with(|d| {
            let mut given = given.borrow_mut();
            if given.as_ref().is_none_or(|(old, _)| *old != ranges) {
                *given = Some((ranges, d.clone()));
            }
            match &*given {
                Some((ranges, of)) if of == d => Some(super::search::Marker::new(ranges, custom)),
                _ => None,
            }
        })
    });
    let body = computed(move || {
        document.with(|d| match search.get() {
            Some(marker) => marker.body(d, || props.current_search_match.get()),
            None => (d.blocks.clone(), None),
        })
    });
    // A change of the current match can update body rows without
    // changing the ranges or the place where the footnotes start.
    let tail = computed(move || body.with(|(_, tail)| tail.clone()));
    let marked_notes = computed(move || {
        tail.get()
            .map(|marker| document.with(|d| marker.notes(d)))
            .unwrap_or_default()
    });
    let os = os();
    if os == Os::Ios {
        // Here, as what JS renders reads the component's own context.
        provide_context(crate::menu::InTextView);
    }
    let blocks: Rows = Rc::new(RowsShown {
        props,
        document,
        os,
        found: Default::default(),
        lists: Default::default(),
        roots: Default::default(),
        links: Default::default(),
    });
    let row_blocks = blocks.clone();
    let (touch, links) = (is_touch(os), blocks.clone());
    let row_links = links.clone();
    let rows = computed(move || {
        body.with(|(blocks, _)| {
            let mut kept = kept.borrow_mut();
            let terminal = is_terminal();
            let count = blocks.len();
            // The last block before this one that shows (`shown_before`).
            let mut shown = None;
            let mut tasks = 0;
            let rows = blocks
                .iter()
                .enumerate()
                .map(|(index, block)| {
                    let before = Before::of(shown);
                    if !terminal || !blank_in_terminal(block) {
                        shown = Some(&**block);
                    }
                    let tasks_before = tasks;
                    tasks += block.tasks();
                    let block = match kept.get(index) {
                        Some(old) if old == block => old.clone(),
                        _ => {
                            if touch && !row_links.links.get() {
                                row_links.links.set(block.has_links());
                            }
                            block.clone()
                        }
                    };
                    Row {
                        index,
                        tasks_before,
                        block,
                        before,
                        last: index + 1 == count,
                    }
                })
                .collect::<Vec<_>>();
            kept.clear();
            kept.extend(rows.iter().map(|r| r.block.clone()));
            rows
        })
    });
    // The tasks of the blocks, which the footnotes' tasks are counted after:
    // a number, so a streamed token that adds no task changes nothing here.
    let tasks = computed(move || {
        rows.with(|rows| {
            rows.last()
                .map_or(0, |row| row.tasks_before + row.block.tasks())
        })
    });
    // The footnotes, shared: a document read again with the same footnotes
    // (every token of a stream) keeps the earlier ones, so their part is
    // not made again.
    let kept_notes = std::cell::RefCell::new(Footnotes::default());
    let footnotes = computed(move || {
        document.with(|d| {
            let mut kept = kept_notes.borrow_mut();
            if *kept.notes != *d.footnotes {
                kept.notes = d.footnotes.as_slice().into();
            }
            if touch && !kept.links {
                rows.with(|_| ());
                let mut notes = kept.notes.iter().flat_map(|note| &note.children);
                kept.links = links.links.get() || notes.any(Block::has_links);
            }
            kept.clone()
        })
    });
    let plugins = Rc::new(plugins);
    let row_plugins = plugins.clone();
    let math_loaded = super::formula::loaded();
    let reported = Rc::new(std::cell::RefCell::new(Reported::default()));
    cx.methods(TextViewApi {
        document,
        props,
        no_plugins,
        reported: reported.clone(),
        blocks: blocks.clone(),
    });
    // The text outside links listens only when the items have some for it:
    // without a listener the platform's own menu shows there.
    let text_menu = props
        .context_menu
        .with_untracked(|items| context_menu(items, None, cx, TextViewLinks::Report));
    let menu_blocks = blocks.clone();
    let (link_menus, link_presses) = (props.link_menus, props.links);
    // The menu of its links on iOS and Android, while one is held; `alone`
    // in its region.
    let link_menu = move |alone: bool| -> Option<AnyElement> {
        let view = LinkedView {
            cx,
            links: link_presses,
            rows: menu_blocks.clone(),
        };
        // Beside footnotes a region of its own, so that opening the menu does
        // not make them again.
        let menu = move || held_menu(&view, link_menus);
        if alone {
            menu()
        } else {
            Some(dynamic(menu).into_element())
        }
    };
    view()
        .when_some(text_menu, |v, menu| v.on_context_menu(menu))
        .flex_col()
        .gap(px(BLOCK_GAP))
        .text_size(px(BODY_SIZE))
        .line_height(px(BODY_SIZE * BODY_LINE))
        .text_color(move || theme().foreground)
        // Selectable: its texts share one selection, block to block (inside
        // a `selectable` view, the outer one's).
        .selectable(props.selectable)
        .on_text_selection_change(move |e: &nsh_core::element::TextSelectionEvent| {
            *reported.borrow_mut() = Reported {
                text: e.text.clone(),
                start: e.start,
            };
            cx.emit(TextViewEvent::SelectionChange(TextViewSelectionEvent {
                text: e.text.clone().into(),
                start: e.start,
                bounds: e.bounds,
                page_bounds: e.page_bounds,
                dragging: e.dragging,
            }));
        })
        .map(|mut el| {
            if let Some(parts) = use_context::<TextViewParts>() {
                let style = std::mem::take(el.style());
                *el.style() = parts.refine(Part::Root, style);
            }
            el
        })
        .app_class(move || props.classes.with(|c| c.root.clone()))
        .inline_style(move || {
            props
                .styles
                .with(|s| s.root.as_ref().map(|s| s.0.clone()).unwrap_or_default())
        })
        .child(each(
            rows,
            // By position and kind: the block a stream is writing keeps its
            // row, and its row alone is made again.
            |row: &Row| BlockKey::of(row.index, &row.block),
            move |row, _| {
                let plugins = row_plugins.clone();
                // The row's root, kept for `revealRange` by its block's place.
                let root = element_ref();
                let index = row.with_untracked(|r| r.index);
                row_blocks.roots.borrow_mut().insert(index, root);
                let (blocks, shown_rows) = (row_blocks.clone(), row_blocks.clone());
                cleanup(move || {
                    let mut blocks = shown_rows.roots.borrow_mut();
                    if blocks.get(&index) == Some(&root) {
                        blocks.remove(&index);
                    }
                });
                // The runs of a long list this row has shown (`deferred_list`):
                // kept by the row, so a render of it again keeps them shown.
                let shown = ShownRuns::default();
                // A node as the row's root: an `Each` keeps rows by their
                // root's key, which a region has none of. The block takes
                // the row's place among the blocks (`first:`, `last:`).
                let table_shape = row
                    .with_untracked(|r| matches!(&*r.block, Block::Table(_)))
                    .then(|| computed(move || row.with(|r| regular_table_shape(&r.block))));
                // A code block of a streaming view that the built-in
                // highlighter colors: its frame is made once, and only
                // the lines still being written are made again
                // (`Cx::streaming_code`). Read out of the row's render, which
                // hears of its shape alone.
                let app_highlighter = use_context::<CodeHighlighter>().is_some();
                let streamed_code = row
                    .with_untracked(|r| matches!(&*r.block, Block::CodeBlock(_)))
                    .then(|| {
                        // Whether the view has streamed since the row was
                        // made: its code stays in the texts it was streamed in
                        // once the stream ends. One text of it all would be
                        // laid out and drawn again whole, and a selection in
                        // it would go.
                        let has_streamed = std::cell::Cell::new(false);
                        let streamed = computed(move || {
                            let streaming = props.options.with(|o| o.streaming);
                            has_streamed.set(streaming || has_streamed.get());
                            has_streamed.get()
                        });
                        let later = HighlightedLater::new();
                        let code = computed(move || {
                            let built_in = !is_terminal()
                                && !app_highlighter
                                && streamed.get()
                                && props.render_code_block.with(Option::is_none);
                            if built_in {
                                row.with(|r| StreamedCode::of(r, &later))
                            } else {
                                None
                            }
                        });
                        (streamed, code)
                    });
                // A list of a streaming view without tasks at any depth (their
                // boxes number the document's tasks): its column is
                // made once, and only the items that changed are made again
                // (`Cx::streaming_list`). Its shape alone is heard here.
                let list_shape = row
                    .with_untracked(|r| matches!(&*r.block, Block::List { .. }))
                    .then(|| {
                        computed(move || {
                            if is_terminal() || !props.options.with(|o| o.streaming) {
                                return None;
                            }
                            row.with(|r| match &*r.block {
                                Block::List {
                                    ordered,
                                    start,
                                    loose,
                                    items,
                                    ..
                                } if r.block.tasks() == 0 && !items.is_empty() => {
                                    Some((*ordered, *start, *loose))
                                }
                                _ => None,
                            })
                        })
                    });
                let (streamed, streamed_code) = streamed_code.unzip();
                let code_shape = streamed_code.map(|code| {
                    computed(move || code.with(|c| c.as_ref().map(|c| c.shape.clone())))
                });
                view()
                    .__pass_position(true)
                    .element_ref(&root)
                    .child(dynamic(move || {
                        let props = &blocks.props;
                        let mut cx =
                            Cx::read(props, cx, plugins.clone(), math_loaded, blocks.clone());
                        cx.streamed = streamed.is_some_and(|streamed| streamed.get());
                        if !is_terminal()
                            && let Some(shape) = table_shape
                            && props.options.get().streaming
                            && let Some((width, align)) = shape.get()
                            && cx.render_table_actions.with(Option::is_none)
                        {
                            return cx.streaming_grid(row, width, align);
                        }
                        if let Some(shape) = list_shape.and_then(|shape| shape.get()) {
                            return cx.streaming_list(row, shape);
                        }
                        if let Some(code) = streamed_code
                            && let Some(shape) = code_shape.and_then(|shape| shape.get())
                        {
                            return cx.streaming_code(row, code, shape);
                        }
                        let row = row.get();
                        cx.task.set(row.tasks_before);
                        // Only a list hears of the stream's end here.
                        if matches!(&*row.block, Block::List { .. })
                            && !props.options.get().streaming
                            && let Some(list) = cx.deferred_list(&row, &shown)
                        {
                            return list;
                        }
                        cx.block(&row.block, &row.index.to_string(), row.last, row.before)
                    }))
            },
        ))
        .child(dynamic(move || {
            let Footnotes { notes, links } = footnotes.get();
            let menu = if links {
                link_menu(notes.is_empty())
            } else {
                None
            };
            if notes.is_empty() {
                return Vec::from_iter(menu);
            }
            let mut cx = Cx::read(&props, cx, plugins.clone(), math_loaded, blocks.clone());
            cx.matches = cx.footnote_matches();
            let cx = Rc::new(cx);
            let mut tasks_before = tasks.get();
            // A terminal's blank row before them, as before a block.
            let footnotes = view()
                .flex_col()
                .gap(px(4.0))
                .text_size(px(SMALL_SIZE))
                .line_height(px(SMALL_SIZE * 1.6))
                .text_color(move || theme().muted_foreground);
            let gap = is_terminal().then(|| view().h(crate::terminal::cell_height()));
            // Regions of up to 16 notes, each made again when one of its
            // notes gains or loses matches. A note that holds state of its
            // own (an open `<details>`) is alone in its region. Unlike a
            // lazy Each, every note has a target even outside a culled
            // viewport.
            let mut runs = Vec::new();
            let mut from = 0;
            while from < notes.len() {
                let mut end = from + 1;
                if !holds_state(&notes[from].children) {
                    while end < notes.len()
                        && end - from < NOTES_PER_REGION
                        && !holds_state(&notes[end].children)
                    {
                        end += 1;
                    }
                }
                let before = tasks_before;
                tasks_before += notes[from..end]
                    .iter()
                    .flat_map(|note| &note.children)
                    .map(Block::tasks)
                    .sum::<u32>();
                let marked = computed(move || {
                    marked_notes.with(|n| {
                        let n = n.get(from..end.min(n.len())).unwrap_or_default();
                        n.iter().any(Option::is_some).then(|| n.to_vec())
                    })
                });
                let (notes, cx) = (notes.clone(), cx.clone());
                runs.push(dynamic(move || {
                    let marked = marked.get().unwrap_or_default();
                    cx.task.set(before);
                    notes[from..end]
                        .iter()
                        .enumerate()
                        .map(|(i, note)| {
                            let marked = marked.get(i).and_then(Option::as_deref);
                            cx.part(view().flex_row().gap(px(6.0)), Part::Footnote)
                                .child(cx.part(
                                    cx.chrome(text(format!("{}.", note.index))),
                                    Part::FootnoteLabel,
                                ))
                                .child(cx.with_line(SMALL_SIZE * 1.6, || {
                                    cx.blocks(
                                        view().flex_col().flex_1().gap(px(4.0)),
                                        marked.unwrap_or(&note.children),
                                        &format!("f{}", note.index),
                                        false,
                                    )
                                }))
                                .into_element()
                        })
                        .collect::<Vec<_>>()
                }));
                from = end;
            }
            let footnotes = cx
                .part(footnotes.child(gap), Part::Footnotes)
                .children(runs);
            Vec::from_iter([Some(footnotes.into_element()), menu].into_iter().flatten())
        }))
}

/// How many footnotes without state of their own share a region.
const NOTES_PER_REGION: usize = 16;

/// Whether making `blocks` again could lose what the reader did in them.
fn holds_state(blocks: &[Block]) -> bool {
    fn inlines(content: &[Inline]) -> bool {
        content.iter().any(|inline| match inline {
            Inline::Strong { content }
            | Inline::Emphasis { content }
            | Inline::Strikethrough { content }
            | Inline::Underline { content }
            | Inline::Highlight { content, .. }
            | Inline::TextStyle { content, .. }
            | Inline::Superscript { content }
            | Inline::Subscript { content }
            | Inline::Small { content }
            | Inline::Link { content, .. } => inlines(content),
            Inline::Custom(_) | Inline::Image(_) => true,
            _ => false,
        })
    }
    blocks.iter().any(|block| match block {
        Block::Paragraph { content, .. } | Block::Heading { content, .. } => inlines(content),
        Block::Blockquote { children, .. } => holds_state(children),
        Block::List { items, .. } => items.iter().any(|item| holds_state(&item.children)),
        Block::Rule | Block::Math { .. } => false,
        _ => true,
    })
}

/// Whether a long press opens a link's menu on `os`, not a right click.
fn is_touch(os: Os) -> bool {
    matches!(os, Os::Ios | Os::Android)
}

/// Syntax highlighting of code blocks, for Rust views: given to the text
/// views below with `provide_context`, in place of the built-in one
/// (feature `highlight`, on by default: syntect, in Allsum's reading palette). The
/// app's (`tree-sitter`, its own theme, ...) returns the styles of byte
/// ranges of the code; the text view shows the code with them. A TS app
/// shows its own highlighted code with `renderCodeBlock`.
///
/// ```ignore
/// provide_context(CodeHighlighter::new(|code: &CodeBlock| my_highlighter(code)));
/// ```
#[derive(Clone)]
pub struct CodeHighlighter(Rc<HighlightFn>);

type HighlightFn = dyn Fn(&CodeBlock) -> Vec<(std::ops::Range<usize>, StyleRefinement)>;

impl CodeHighlighter {
    /// A highlighter returning the styles of byte ranges of a block's
    /// code (in order, not overlapping; what they leave out is plain).
    pub fn new(
        highlight: impl Fn(&CodeBlock) -> Vec<(std::ops::Range<usize>, StyleRefinement)> + 'static,
    ) -> Self {
        Self(Rc::new(highlight))
    }

    /// `code` in spans styled as the highlighter says.
    fn spans(&self, code: &CodeBlock) -> Vec<AnyElement> {
        let source = code.code.as_str();
        let mut out = Vec::new();
        let mut at = 0;
        for (range, style) in (self.0)(code) {
            // Ranges out of order, overlapping or off a character boundary
            // are skipped rather than trusted.
            if range.start < at
                || range.end <= range.start
                || source.get(range.clone()).is_none()
                || !source.is_char_boundary(range.start)
            {
                continue;
            }
            if range.start > at {
                out.push(text(source[at..range.start].to_owned()).into_element());
            }
            let mut span = text(source[range.clone()].to_owned());
            *span.style() = style;
            out.push(span.into_element());
            at = range.end;
        }
        if at < source.len() {
            out.push(text(source[at..].to_owned()).into_element());
        }
        out
    }
}

impl std::fmt::Debug for CodeHighlighter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CodeHighlighter")
    }
}

/// Body rows are remade when the current match moves. Footnotes stay
/// mounted, so their spans follow the current index directly.
#[derive(Clone)]
enum Matches {
    Body,
    Footnote,
    /// The two parts can differ in more than their background. Share one
    /// context for applying them to the marked text across all the notes.
    StyledFootnote(Rc<Cx>),
}

/// What the blocks of one run are made with: the props read.
#[derive(Clone)]
struct Cx {
    classes: TextViewClasses,
    styles: TextViewStyles,
    selectable: bool,
    matches: Matches,
    // The props only some blocks need are read by those.
    code_scroll_indicator: Prop<bool>,
    /// Whether a terminal's code block names its language above it.
    code_language_label: Prop<bool>,
    table_scrollbar: Prop<bool>,
    caret: Option<Slot>,
    render_custom: Prop<Option<Renderer<CustomNode>>>,
    render_code_block: Prop<Option<Renderer<CodeBlock>>>,
    render_code_block_action: Prop<Option<Renderer<TextViewCodeAction>>>,
    code_block_actions: Prop<Vec<TextViewCodeAction>>,
    render_table_actions: Prop<Option<Renderer<Table>>>,
    render_math: Prop<Option<Renderer<TextViewMath>>>,
    render_image: Prop<Option<Renderer<InContext<Image, TextViewImageContext>>>>,
    plugins: Rc<MarkdownPlugins>,
    /// Set when the formula typesetter finished loading (`formula.rs`).
    math_loaded: Option<Signal<bool>>,
    typed: TextViewParts,
    /// Whether the caret is placed in this run.
    caret_placed: Rc<std::cell::Cell<bool>>,
    /// How many lists the blocks being made are in (a copy keeps the depth
    /// it was made at, for content made later).
    list_depth: std::cell::Cell<u8>,
    /// Inside a checked task item's content: its muted, struck-through
    /// style is inherited, so the items nested in it reset it.
    in_done: std::cell::Cell<bool>,
    /// Which task item of the document the next one made is (a copy keeps
    /// its place, for content made later).
    task: std::cell::Cell<u32>,
    /// The line height of the text being made, which images in it are
    /// sized by.
    line: std::cell::Cell<f32>,
    /// The URL and title of the link the content being made is in: a press
    /// on an image there is the link's, and its hint the link's.
    link: std::cell::RefCell<Option<LinkTo>>,
    highlighter: Option<CodeHighlighter>,
    /// Whether code is in the texts a stream shows it in
    /// (`highlight::chunks`): the view streams, or did when it was made.
    streamed: bool,
    links: TextViewLinks,
    /// `contextMenu` and `linkMenus`, read for a link: most blocks have none.
    context_menu: Prop<Vec<TextViewMenuItem>>,
    link_menus: Prop<Option<Vec<MenuButtonItem>>>,
    rows: Rows,
    scope: Scope<TextViewEvent>,
}

impl Cx {
    fn read(
        props: &TextViewProps,
        scope: Scope<TextViewEvent>,
        plugins: Rc<MarkdownPlugins>,
        math_loaded: Option<Signal<bool>>,
        rows: Rows,
    ) -> Self {
        Self {
            classes: props.classes.get(),
            styles: props.styles.get(),
            selectable: props.selectable.get(),
            matches: Matches::Body,
            code_scroll_indicator: props.code_block_scrollbar,
            code_language_label: props.code_block_language_label,
            table_scrollbar: props.table_scrollbar,
            caret: props.streaming_caret.get(),
            render_custom: props.render_custom,
            render_code_block: props.render_code_block,
            render_code_block_action: props.render_code_block_action,
            code_block_actions: props.code_block_actions,
            render_table_actions: props.render_table_actions,
            render_math: props.render_math,
            render_image: props.render_image,
            plugins,
            math_loaded,
            typed: use_context::<TextViewParts>().unwrap_or_default(),
            highlighter: use_context::<CodeHighlighter>(),
            streamed: false,
            caret_placed: Rc::default(),
            list_depth: std::cell::Cell::new(0),
            in_done: std::cell::Cell::new(false),
            task: std::cell::Cell::new(0),
            line: std::cell::Cell::new(BODY_SIZE * BODY_LINE),
            link: std::cell::RefCell::new(None),
            links: props.links.get(),
            context_menu: props.context_menu,
            link_menus: props.link_menus,
            rows,
            scope,
        }
    }

    /// `tex` typeset, when it can be now.
    fn formula(&self, tex: &str, display: bool) -> Option<AnyElement> {
        if !super::formula::ready(self.math_loaded) {
            return None;
        }
        super::formula::formula(tex, display)
    }

    /// What a press on a link to `url` does: reported, and opened outside
    /// the app when `links` says so.
    fn link_press(&self, url: SharedString) -> impl Fn(&PressEvent) + Clone + 'static {
        let (scope, links) = (self.scope, self.links);
        move |press: &PressEvent| press_link(scope, links, &url, press.modifiers)
    }

    /// Whether links have a menu on iOS and Android.
    fn has_touch_link_menu(&self) -> bool {
        self.link_menus
            .with(|items| items.as_ref().is_none_or(|items| !items.is_empty()))
    }

    /// `el`, a link to `url`, with the link's menu.
    fn link_menu<E: Interactive>(&self, el: E, url: &SharedString) -> E {
        if !has_link_url(url) {
            return el;
        }
        let os = self.rows.os;
        if !is_touch(os) {
            let (scope, links) = (self.scope, self.links);
            if let Some(items) = self.link_menus.get() {
                if items.is_empty() {
                    return el;
                }
                let url = url.clone();
                return el.on_context_menu(move |e: &ContextMenuEvent| {
                    let url = url.clone();
                    let menu = desktop_items(&items, move |id| {
                        select_menu_item(scope, links, id, Some(url.clone()));
                    });
                    drop(popup_menu_at(menu, e.page_position));
                });
            }
            let menu = self
                .context_menu
                .with(|items| context_menu(items, Some(url.clone()), scope, links));
            return el.when_some(menu, |el, menu| el.on_context_menu(menu));
        }
        if !self.has_touch_link_menu() {
            return el;
        }
        // A `ContextMenu` around the view leaves the finger to the link.
        let el = if use_context::<crate::menu::InContextMenu>().is_some() {
            let me = element_ref();
            el.element_ref(&me).on_touch(move |e: &TouchEvent| {
                crate::menu::claim_touch_hold(e, me.node());
            })
        } else {
            el
        };
        let (rows, url) = (self.rows.clone(), url.clone());
        if os == Os::Ios {
            // The platform opens a menu on the links that listen to this, and
            // tells the one held where the finger is.
            return el.on(EventKind::Menu, move |e: &EventPayload| {
                let EventPayload::Map(at) = e else { return };
                let side = |name| {
                    let side = at.iter().find(|(key, _)| *key == name);
                    match side {
                        Some((_, PayloadValue::Number(side))) => px(*side as f32),
                        _ => px(0.0),
                    }
                };
                hold(&rows, &url, point(side("x"), side("y")));
            });
        }
        el.on_long_press(move |e: &PressEvent| hold(&rows, &url, e.page_position))
    }

    /// [`Self::link_menu`] of a linked image, which has to carry where it
    /// goes for iOS, and hears a mouse's right click on Android.
    fn image_link_menu<E: Interactive>(&self, el: E, url: &SharedString) -> E {
        let el = self.link_menu(el, url);
        let os = self.rows.os;
        if !is_touch(os) || !has_link_url(url) || !self.has_touch_link_menu() {
            return el;
        }
        if os == Os::Ios {
            return el.__link_href(Reactive::Static(Some(url.clone())));
        }
        let (rows, url) = (self.rows.clone(), url.clone());
        el.on_context_menu(move |e: &ContextMenuEvent| hold(&rows, &url, e.page_position))
    }

    /// Marks generated document chrome (list markers, task boxes, alert
    /// icons, disclosure triangles, footnote numbers, action bars and
    /// terminal borders) as outside text selection (`userSelect: "none"`).
    /// Applied before [`Self::part`] / [`Self::parts`] so an app's own part
    /// classes or styles can still override it.
    fn chrome<E: Styled>(&self, el: E) -> E {
        el.select_none()
    }

    /// `el` with part `part`'s classes and style.
    fn part<E: Element>(&self, el: E, part: Part) -> E {
        self.parts(el, &[part])
    }

    /// `el` with the classes and styles of `parts`, in order.
    fn parts<E: Element>(&self, mut el: E, parts: &[Part]) -> E {
        if !self.typed.is_empty() {
            for part in parts {
                let style = std::mem::take(el.style());
                *el.style() = self.typed.refine(*part, style);
            }
        }
        let mut classes = String::new();
        for part in parts {
            if let Some(c) = self.classes.get(*part) {
                if !classes.is_empty() {
                    classes.push(' ');
                }
                classes.push_str(c);
            }
        }
        let el = if classes.is_empty() {
            el
        } else {
            el.app_class(Some(SharedString::from(classes)))
        };
        let mut styles = parts.iter().filter_map(|p| self.styles.get(*p)).peekable();
        if styles.peek().is_none() {
            return el;
        }
        // Later parts win, as later classes do.
        let style = merge_styles(styles);
        // A static style's typed styles join the element's own static ones,
        // which its bound ones (theme colors) come after; bound, they come
        // after those, as the app's style is over the element's own. A style
        // of declarations alone (JS's) stays static, costing no binding.
        if style.is_typed() {
            el.inline_style(move || style.clone())
        } else {
            el.inline_style(style)
        }
    }

    /// A text of the block's inline content, selectable when asked.
    fn paragraph(&self, content: &[Inline], key: &str, tail: bool) -> Text {
        let mut el = text("")
            .when(self.selectable, |t| t.select_text())
            .children(self.inlines(content, key));
        let mut held = Vec::new();
        Self::match_indices(content, &mut held);
        if !held.is_empty() {
            let target = element_ref();
            self.hold_matches(held, target);
            el = el.element_ref(&target);
        }
        self.caret_after(el, tail)
    }

    fn match_indices(inlines: &[Inline], out: &mut Vec<u32>) {
        for inline in inlines {
            match inline {
                Inline::SearchMatch { index, .. } => out.push(*index),
                Inline::Strong { content }
                | Inline::Emphasis { content }
                | Inline::Strikethrough { content }
                | Inline::Underline { content }
                | Inline::Highlight { content, .. }
                | Inline::TextStyle { content, .. }
                | Inline::Superscript { content }
                | Inline::Subscript { content }
                | Inline::Small { content }
                | Inline::Link { content, .. }
                | Inline::Custom(CustomNode { content, .. }) => Self::match_indices(content, out),
                _ => {}
            }
        }
    }

    /// Keep a target for just the matches it holds. A new target may
    /// have taken its place by the time it goes.
    fn hold_matches(&self, held: Vec<u32>, target: ElementRef) {
        let rows = self.rows.clone();
        {
            let mut found = rows.found.borrow_mut();
            for &i in &held {
                let i = i as usize;
                // Indices are places in the app's ranges. Grow once on
                // the first hit, keeping the targets of unchanged rows.
                if i >= found.len() {
                    let count = rows.props.search_matches.with_untracked(Vec::len);
                    if i >= count {
                        continue;
                    }
                    found.resize(count, None);
                }
                found[i] = Some(target);
            }
        }
        cleanup(move || {
            let mut found = rows.found.borrow_mut();
            for i in held {
                if let Some(slot) = found.get_mut(i as usize)
                    && *slot == Some(target)
                {
                    *slot = None;
                }
            }
        });
    }

    /// The caret at the end of `el` when it is the last text.
    fn caret_after<E: ParentElement>(&self, el: E, tail: bool) -> E {
        if tail && !self.caret_placed.replace(true) {
            el.slot(self.caret, |s| s)
        } else {
            el
        }
    }

    /// `blocks` in `column`, each keyed under `key`; the last one is
    /// `tail`'s.
    fn blocks<E: ParentElement + Styled>(
        &self,
        column: E,
        blocks: &[Block],
        key: &str,
        tail: bool,
    ) -> E {
        // A terminal draws nothing for a rule (the blank row between the
        // blocks around it is the break) nor for a paragraph of images
        // without alt text: they take no row, and no blank row either.
        let terminal = is_terminal();
        let shown: Vec<(usize, &Block)> = blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| !terminal || !blank_in_terminal(b))
            .collect();
        let n = shown.len();
        column.children(shown.iter().enumerate().map(|(at, &(i, b))| {
            let before = Before::of(shown_before(shown[..at].iter().map(|(_, b)| *b)));
            self.block(b, &format!("{key}.{i}"), tail && at + 1 == n, before)
        }))
    }

    fn block(&self, block: &Block, key: &str, tail: bool, before: Before) -> AnyElement {
        if is_terminal() && blank_in_terminal(block) {
            return view().into_element();
        }
        let el = self.block_content(block, key, tail, before);
        // A terminal's blocks carry no margins: a block after another, a
        // heading's included, takes one blank row before it, as a Markdown
        // source has. Not in a list (its items' blocks stay together).
        let after_block = !matches!(before, Before::Nothing);
        // The wrappers below pass their place on: the block keeps its own
        // among the blocks around it (`first:`, `last:`).
        let el = if is_terminal() && self.list_depth.get() == 0 && after_block {
            view()
                .flex_col()
                .__pass_position(true)
                .child(view().h(crate::terminal::cell_height()))
                .child(el)
                .into_element()
        } else {
            el
        };
        // A block with no text of its own at its end (a rule, the app's
        // content): the caret goes on a line after it.
        if tail && self.caret.is_some() && !self.caret_placed.get() {
            view()
                .flex_col()
                .__pass_position(true)
                .child(el)
                .child(self.caret_after(self.chrome(text("")), true))
                .into_element()
        } else {
            el
        }
    }

    fn block_content(&self, block: &Block, key: &str, tail: bool, before: Before) -> AnyElement {
        match block {
            Block::Paragraph { content, align } => match lone_image(content) {
                Some((image, link)) => self
                    .part(self.lone_image(image, link, *align, key), Part::Paragraph)
                    .into_element(),
                None => self
                    .part(
                        aligned(self.paragraph(content, key, tail), *align),
                        Part::Paragraph,
                    )
                    .into_element(),
            },
            Block::Heading {
                level,
                content,
                align,
                ..
            } => {
                let part = match level {
                    1 => Part::Heading1,
                    2 => Part::Heading2,
                    3 => Part::Heading3,
                    4 => Part::Heading4,
                    5 => Part::Heading5,
                    _ => Part::Heading6,
                };
                if is_terminal() {
                    return self
                        .parts(
                            self.terminal_heading(*level, content, tail),
                            &[Part::Heading, part],
                        )
                        .into_element();
                }
                let h = Heading::of(*level);
                let el = self
                    .with_line(h.size * h.line, || {
                        aligned(self.paragraph(content, key, tail), *align)
                    })
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(h.size))
                    .line_height(px(h.size * h.line))
                    .letter_spacing(px(h.size * h.tracking))
                    // A terminal's blank row before it is the one every
                    // block after another takes (`block`).
                    .mt(px(h.margin_top(before)))
                    .role(AccessibilityRole::Header)
                    .accessibility_level(u32::from(*level));
                self.parts(el, &[Part::Heading, part]).into_element()
            }
            Block::Blockquote {
                children,
                alert: None,
            } => {
                let column = view().flex_col().gap(px(BLOCK_GAP));
                // A terminal's quote is a bar of `▎` in the accent down its
                // left side, a Cell before its text, which is muted, as a
                // Markdown source's `>`: a one-sided border has no Cell of
                // its own there.
                let quote = match is_terminal() {
                    true => crate::terminal::quoted(self.blocks(
                        column.text_color(move || theme().muted_foreground),
                        children,
                        key,
                        tail,
                    )),
                    false => self.blocks(
                        column
                            .text_color(move || theme().foreground.opacity(0.8))
                            .border_s(px(2.0))
                            .border_color(strong_border)
                            .ps(px(BODY_SIZE * 0.9)),
                        children,
                        key,
                        tail,
                    ),
                };
                self.part(quote, Part::Blockquote).into_element()
            }
            Block::Blockquote {
                children,
                alert: Some(alert),
            } => self.alert(*alert, children, key, tail),
            Block::List {
                ordered,
                start,
                loose,
                items,
            } => self.list(*ordered, *start, *loose, items, key, tail),
            Block::CodeBlock(code) => self.code_block(code, key, tail),
            Block::Math { tex } => match self.render_math.get() {
                Some(render) => render
                    .render(
                        format!("math:{key}"),
                        TextViewMath {
                            tex: tex.clone().into(),
                            display: true,
                        },
                    )
                    .into_element(),
                // A terminal's as text in a band as a code block's.
                None if is_terminal() => self
                    .part(
                        view().flex_col().items_start().child(
                            terminal_band(
                                text(super::tex_text::tex_text(tex))
                                    .font_family(mono_font)
                                    .when(self.selectable, |t| t.select_text()),
                            )
                            .bg(move || theme().muted),
                        ),
                        Part::MathBlock,
                    )
                    .into_element(),
                // Typeset, centered, scrolling sideways when wider than
                // the view. In a text, as the one thing in its line, so a
                // selection takes it in as it does an inline formula
                // (#2121), and a copy gives its source.
                None if let Some(formula) = self.formula(tex, true) => self
                    .part(
                        scroll()
                            .horizontal()
                            .scrollbar(false)
                            .text_size(relative(1.1))
                            .child(
                                view()
                                    .flex_row()
                                    .justify_center()
                                    .min_w(relative(1.0))
                                    .py(px(BODY_SIZE * 0.25))
                                    .child(
                                        text("").when(self.selectable, |t| t.select_text()).child(
                                            view()
                                                .flex_row()
                                                .align_middle()
                                                .label(tex.clone())
                                                .copy_text(format!("$$\n{tex}\n$$"))
                                                .child(formula),
                                        ),
                                    ),
                            ),
                        Part::MathBlock,
                    )
                    .into_element(),
                // TeX it cannot read: in a box as a code block's, as gpui-kit
                // shows a formula it has no renderer for.
                None => self
                    .part(
                        view()
                            .py(px(14.0))
                            .px(px(16.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(move || theme().border)
                            .bg(move || theme().muted)
                            .child(
                                text(tex.clone())
                                    .font_family(mono_font)
                                    .text_size(px(CODE_SIZE))
                                    .line_height(px(CODE_SIZE * CODE_LINE))
                                    .when(self.selectable, |t| t.select_text()),
                            ),
                        Part::MathBlock,
                    )
                    .into_element(),
            },
            Block::Table(table) => self.table(table, key, tail),
            Block::Rule => self
                .part(
                    view()
                        .border_t_1()
                        .border_color(strong_border)
                        // 1.6em in all with the gap.
                        .my(px(BODY_SIZE * 1.6 - BLOCK_GAP)),
                    Part::Rule,
                )
                .into_element(),
            Block::Details {
                open,
                summary,
                children,
            } => self.details(*open, summary, children, key, tail),
            Block::Custom(node) => self.custom_block(node, key, tail),
        }
    }

    /// A heading in a terminal, which has one text size: its text in its
    /// level's weight and color, over any inline styles in it, so the line
    /// reads as one heading (h1 and h2 bold in the accent, h3 bold, the
    /// others bold and muted); h1 has a rule in the border color across
    /// the view under it.
    fn terminal_heading(&self, level: u8, content: &[Inline], tail: bool) -> View {
        let mut line = String::new();
        super::document::inline_text(content, &mut line);
        let color: AdaptiveColor = match level {
            1 | 2 => crate::terminal::ACCENT.into(),
            3 => theme().foreground,
            _ => theme().muted_foreground,
        };
        let heading = self.caret_after(
            text(line)
                .font_weight(FontWeight::BOLD)
                .text_color(color)
                .when(self.selectable, |t| t.select_text())
                .role(AccessibilityRole::Header)
                .accessibility_level(u32::from(level)),
            tail,
        );
        view()
            .flex_col()
            .child(heading)
            .child((level == 1).then(crate::terminal::rule_line))
    }

    fn list(
        &self,
        ordered: bool,
        start: u32,
        loose: bool,
        items: &[ListItem],
        key: &str,
        tail: bool,
    ) -> AnyElement {
        self.list_column(ordered)
            .children(self.list_rows((ordered, start, loose), items, key, tail, 0..items.len()))
            .into_element()
    }

    fn list_column(&self, ordered: bool) -> View {
        let kind = if ordered {
            Part::OrderedList
        } else {
            Part::UnorderedList
        };
        self.parts(view().flex_col().gap(px(ITEM_GAP)), &[Part::List, kind])
    }

    fn list_rows(
        &self,
        (ordered, start, loose): (bool, u32, bool),
        items: &[ListItem],
        key: &str,
        tail: bool,
        range: std::ops::Range<usize>,
    ) -> Vec<View> {
        let n = items.len();
        let depth = self.list_depth.get();
        // A terminal's numbers right-aligned to the widest, so the items'
        // content stays in line.
        let digits = decimal_digits((start as usize).saturating_add(n.saturating_sub(1)));
        let indent = ListIndent::Static(list_indent(ordered, start, n));
        self.list_depth.set(depth.saturating_add(1));
        let rows = range
            .map(|i| {
                let key = format!("{key}.{i}");
                self.list_item(
                    (ordered, start, loose),
                    &items[i],
                    i,
                    (depth, digits, indent),
                    &key,
                    tail && i + 1 == n,
                )
            })
            .collect();
        self.list_depth.set(depth);
        rows
    }

    /// Item `i` of a list, its nested blocks at the depth past `depth`
    /// (`list_depth` as the caller set it); `tail` when it is the last
    /// item of the document's last block.
    fn list_item(
        &self,
        (ordered, start, loose): (bool, u32, bool),
        item: &ListItem,
        i: usize,
        (depth, digits, indent): (u8, usize, ListIndent),
        key: &str,
        tail: bool,
    ) -> View {
        let terminal = is_terminal();
        // A press on a task's box reports it; the item's first line
        // names the box to an assistive technology.
        let press = item.checked.map(|checked| {
            let index = self.task.get();
            let scope = self.scope;
            let mut label = String::new();
            if let Some(Block::Paragraph { content, .. }) = item.children.first() {
                super::document::inline_text(content, &mut label);
            }
            let press = move || {
                scope.emit(TextViewEvent::TaskPress(TextViewTaskPressEvent {
                    index,
                    checked: !checked,
                }))
            };
            (label, press)
        });
        if item.checked.is_some() {
            self.task.set(self.task.get() + 1);
        }
        fn pressable<E: Accessible + Interactive>(
            marker: E,
            press: Option<(String, impl Fn() + 'static)>,
        ) -> E {
            marker.when_some(press, |m, (label, press)| m.label(label).on_press(press))
        }
        // A bullet or a number takes no room, so an item with nothing else in
        // it would be 0 tall, the next item's marker over its own (#9171).
        // The marker is in the flow there and its line is the item's; with
        // the streaming caret, the line is the caret's.
        let empty = item.children.is_empty() && item.checked.is_none() && !terminal;
        let caret_line = (empty && tail && self.caret.is_some())
            .then(|| self.caret_after(self.chrome(text("\u{200b}")), true));
        let holds_line = empty && caret_line.is_none();
        let marker = match item.checked {
            // A ballot box and a space before the content.
            Some(checked) if terminal => {
                let mut parts = vec![Part::ListMarker, Part::TaskMarker];
                if checked {
                    parts.push(Part::TaskMarkerChecked);
                }
                // A ballot box, as a Markdown reader in a terminal
                // shows `[ ]` and `[x]`: checked in the accent.
                let marker = self
                    .chrome(text(if checked { "☑ " } else { "☐ " }))
                    .flex_none()
                    .text_color(move || match checked {
                        true => AdaptiveColor::from(crate::terminal::ACCENT),
                        false => theme().muted_foreground,
                    })
                    .role(AccessibilityRole::Checkbox)
                    .accessibility_state(AccessibilityState {
                        checked: Some(if checked {
                            nsh_core::Checked::True
                        } else {
                            nsh_core::Checked::False
                        }),
                        ..AccessibilityState::default()
                    });
                self.parts(pressable(marker, press), &parts).into_element()
            }
            None if terminal => {
                let marker = if ordered {
                    format!("{:>digits$}. ", start as usize + i)
                } else {
                    format!("{} ", bullet(depth))
                };
                let marker = self
                    .chrome(text(marker))
                    .flex_none()
                    .text_color(move || theme().muted_foreground);
                self.part(marker, Part::ListMarker).into_element()
            }
            Some(checked) => {
                let mut parts = vec![Part::ListMarker, Part::TaskMarker];
                if checked {
                    parts.push(Part::TaskMarkerChecked);
                }
                // A box centered on the first line.
                let marker = self
                    .chrome(view())
                    .flex_none()
                    .size(px(TASK_BOX))
                    .mt(px((BODY_SIZE * BODY_LINE - TASK_BOX) / 2.0))
                    .rounded(px(4.0))
                    .border(px(1.5))
                    .items_center()
                    .justify_center()
                    .role(AccessibilityRole::Checkbox)
                    .accessibility_state(AccessibilityState {
                        checked: Some(if checked {
                            nsh_core::Checked::True
                        } else {
                            nsh_core::Checked::False
                        }),
                        ..AccessibilityState::default()
                    });
                let marker = if checked {
                    marker
                        .bg(move || theme().primary)
                        .border_color(move || theme().primary)
                        .child(
                            text("✓")
                                .text_size(px(11.0))
                                .line_height(px(13.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(move || theme().primary_foreground),
                        )
                } else {
                    marker.border_color(move || theme().muted_foreground)
                };
                self.parts(pressable(marker, press), &parts).into_element()
            }
            None => {
                let marker = if ordered {
                    format!("{}.", start as usize + i)
                } else {
                    bullet(depth).to_owned()
                };
                // In the indent before the content, its end against
                // it, as a browser places CSS `::marker`: wider numbers
                // reach further into the indent and the content stays in
                // line, on the right in a right-to-left layout. Kept
                // out of text selection and pointer hit-testing so drags
                // across the indent or past an item's end never capture
                // the marker.
                let marker_box = MARKER_BOX.max(list_indent(ordered, start, i + 1));
                let marker = self
                    .chrome(text(marker))
                    .map(|marker| {
                        if holds_line {
                            marker.self_end()
                        } else {
                            marker.absolute().top(px(0.0))
                        }
                    })
                    .end(relative(1.0))
                    .w(px(marker_box))
                    .pe(px(MARKER_GAP))
                    .text_end()
                    .pointer_events(PointerEvents::None)
                    .text_color(move || theme().muted_foreground);
                self.part(marker, Part::ListMarker).into_element()
            }
        };
        let task = item.checked.is_some();
        let done = item.checked == Some(true);
        let content = view()
            .flex_col()
            .flex_1()
            .gap(px(if loose { BLOCK_GAP } else { ITEM_GAP }))
            .when(done, |v| {
                v.text_color(move || theme().muted_foreground)
                    .line_through()
                    .text_decoration_color(move || theme().muted_foreground.opacity(0.6))
            });
        // A checked item's style is its own: an item nested in one,
        // its marker included, takes the document's again.
        let row = view()
            .flex_row()
            .when(self.in_done.get(), |v| {
                v.text_color(move || theme().foreground).no_underline()
            })
            .map(|v| {
                if terminal {
                    v
                } else if task {
                    v.gap(px(8.0)).ps(px(1.5))
                } else {
                    match indent {
                        ListIndent::Static(indent) => v.ps(px(indent)),
                        ListIndent::Reactive(indent) => v.ps(move || px(indent.get())),
                    }
                }
            });
        // Before the content when a box, inside it (placed over the
        // indent) when a bullet or a number.
        // In a terminal the marker is text before the content, always.
        let (before, inside) = if task || terminal {
            (Some(marker), None)
        } else {
            (None, Some(marker))
        };
        // Inside, it is the content's first child: a selection takes
        // the texts in tree order, and a marker comes before the
        // item's text and its nested lists, as it reads.
        let content = content.child(inside).child(caret_line);
        let in_done = self.in_done.replace(done);
        let content = self.blocks(content, &item.children, key, tail);
        self.in_done.set(in_done);
        self.part(row, Part::ListItem)
            .child(before)
            .child(self.part(content, Part::ListItemContent))
    }

    fn deferred_list(&self, row: &Row, shown: &ShownRuns) -> Option<AnyElement> {
        let Block::List {
            ordered,
            start,
            loose,
            items,
        } = &*row.block
        else {
            return None;
        };
        if items.len() < 6 * RUN
            || is_terminal()
            || self.caret.is_some()
            || !self.typed.is_empty()
            || self.classes != TextViewClasses::default()
            || self.styles.changes_copy()
        {
            return None;
        }
        // Every unvisited run is a real text in reading order. Only use this
        // representation when a native copy consists of the list markers and
        // paragraph texts: task controls, attachments and custom renderers
        // keep their own views.
        let shape = (*ordered, *start, *loose);
        let count = items.len();
        let key = Rc::<str>::from(row.index.to_string());
        let context = Rc::new(self.clone());
        let (rows, index, runs) = (self.rows.clone(), row.index, shown.runs.clone());
        rows.lists
            .borrow_mut()
            .insert(index, (row.block.clone(), shown.clone()));
        cleanup(move || {
            let mut lists = rows.lists.borrow_mut();
            if lists
                .get(&index)
                .is_some_and(|(_, s)| Rc::ptr_eq(&s.runs, &runs))
            {
                lists.remove(&index);
            }
        });
        let mut column = self.list_column(*ordered);
        // Permanent endpoints let Select All keep its anchor and focus while
        // intervening runs gain their styled rows.
        column = column.children(self.list_rows(shape, items, &key, false, 0..1));
        for from in (1..count - 1).step_by(RUN) {
            let end = (from + RUN).min(count - 1);
            let plain = items[from..end].iter().all(|item| {
                let [Block::Paragraph { content, .. }] = &item.children[..] else {
                    return false;
                };
                item.checked.is_none() && copyable_inlines(content)
            });
            if !plain {
                column = column.children(self.list_rows(shape, items, &key, false, from..end));
                continue;
            }
            let revealed = shown.run(from);
            let block = row.block.clone();
            let cx = context.clone();
            let key = key.clone();
            let lines = end - from;
            let shown = shown.clone();
            column = column.child(dynamic(move || {
                if revealed.get() {
                    let Block::List { items, .. } = &*block else {
                        unreachable!()
                    };
                    return cx
                        .list_rows(shape, items, &key, false, from..end)
                        .into_iter()
                        .map(IntoElement::into_element)
                        .collect();
                }
                // Plain texts supply wrapping and the complete copy until
                // the parent's overscan reaches this run. The probe asks for the rows once, after this render: a
                // render writes no state.
                let asked = std::cell::Cell::new(false);
                let shown = shown.clone();
                // A probe above the match must not shrink from its estimate
                // to zero and pull the scroll back when it is measured.
                let height = px(lines as f32 * (BODY_SIZE * BODY_LINE + ITEM_GAP) - ITEM_GAP);
                let probe = list(1, move |_| {
                    if !asked.replace(true) {
                        shown.show(from);
                    }
                    view().h(height)
                })
                .viewport(ListViewport::Parent)
                .estimated_item_size(height)
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None);
                // A text a row: laid out as the rows are (each its own
                // line box, so rounded as theirs; the gaps between them;
                // bold and code runs as wide as theirs), so showing them
                // moves nothing after the run. Its characters are the
                // copy's, the marker and the item's text.
                let Block::List { items, .. } = &*block else {
                    unreachable!()
                };
                let (ordered, start, _) = shape;
                let rows = items[from..end].iter().enumerate().map(|(i, item)| {
                    let [Block::Paragraph { content, .. }] = &item.children[..] else {
                        unreachable!()
                    };
                    let mut plain = String::new();
                    super::document::inline_text(content, &mut plain);
                    let marker = if ordered {
                        std::borrow::Cow::Owned(format!("{}.", start as usize + from + i))
                    } else {
                        std::borrow::Cow::Borrowed(bullet(0))
                    };
                    // Match `nsh_core::selection::marker_of` and `SelectionModel`:
                    // copies prepend markers up to 4 chars, and an empty item has no
                    // selected characters to take one.
                    let marker = if !plain.is_empty() && marker.chars().count() <= 4 {
                        format!("{marker} ")
                    } else {
                        String::new()
                    };
                    text("")
                        .when(!marker.is_empty(), |t| t.child(text(marker)))
                        .children(cx.inlines(content, &format!("{key}.{}.0", from + i)))
                        .when(cx.selectable, |t| t.select_text())
                });
                vec![
                    view()
                        .flex_col()
                        .gap(px(ITEM_GAP))
                        .ps(px(list_indent(ordered, start, items.len())))
                        .children(rows)
                        .child(probe)
                        .into_element(),
                ]
            }));
        }
        Some(
            column
                .children(self.list_rows(shape, items, &key, row.last, count - 1..count))
                .into_element(),
        )
    }

    /// A GitHub alert: a box tinted with its kind's color, its icon before
    /// its blocks.
    fn alert(&self, alert: Alert, children: &[Block], key: &str, tail: bool) -> AnyElement {
        let (part, glyph) = match alert {
            Alert::Note => (Part::AlertNote, "i"),
            Alert::Tip => (Part::AlertTip, "✓"),
            Alert::Important => (Part::AlertImportant, "i"),
            Alert::Warning => (Part::AlertWarning, "!"),
            Alert::Caution => (Part::AlertCaution, "!"),
        };
        let tint = move || alert_color(alert);
        if is_terminal() {
            // One band across the text's width (in a row, so it does not
            // reach across a card's padding), a Cell of padding each side
            // and no rows: its icon in its color, its text right after.
            // Where a terminal shows no bands (16 colors, none), its line
            // on the left in its color instead, where a quote's bar is.
            let icon = self
                .chrome(text(glyph))
                .flex_none()
                .font_weight(FontWeight::BOLD)
                .text_color(tint);
            let band = view()
                .flex_row()
                .flex_1()
                .min_w(px(0.0))
                .px(crate::terminal::cell_width())
                .bg(move || tint().opacity(0.12))
                .border_l(px(1.0))
                .border_color(tint)
                .child(self.part(icon, Part::AlertIcon))
                .child(self.blocks(
                    view().flex_col().flex_1().min_w(px(0.0)),
                    children,
                    key,
                    tail,
                ));
            return view()
                .flex_row()
                .child(self.parts(band, &[Part::Blockquote, Part::Alert, part]))
                .into_element();
        }
        let icon = self
            .chrome(view())
            .flex_none()
            .size(px(ALERT_ICON))
            .mt(px((BODY_SIZE * BODY_LINE - ALERT_ICON) / 2.0))
            .rounded_full()
            .border(px(1.5))
            .border_color(tint)
            .items_center()
            .justify_center()
            .child(
                text(glyph)
                    .text_size(px(10.0))
                    .line_height(px(12.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(tint),
            );
        let column = view().flex_col().flex_1().gap(px(BLOCK_GAP));
        let row = view()
            .flex_row()
            .gap(px(10.0))
            .py(px(12.0))
            .px(px(16.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(move || tint().opacity(0.3))
            .bg(move || tint().opacity(0.08));
        self.parts(row, &[Part::Blockquote, Part::Alert, part])
            .child(self.part(icon, Part::AlertIcon))
            .child(self.blocks(column, children, key, tail))
            .into_element()
    }

    fn code_block(&self, code: &CodeBlock, key: &str, tail: bool) -> AnyElement {
        if let Some(render) = self.render_code_block.get() {
            return render
                .render(format!("code:{key}"), code.clone())
                .into_element();
        }
        if is_terminal() {
            return self.terminal_code_block(code, tail);
        }
        // The block's own annotated content, else the app's highlighter, else
        // the built-in one (which may color the code a moment after it
        // shows), else plain.
        let body = match annotated(code) {
            Some(content) => self.span(content, key),
            None => match &self.highlighter {
                Some(h) => text("").children(h.spans(code)),
                None => match super::highlight::built_in(code) {
                    Some(spans) => text("").children(spans),
                    None if self.streamed && self.code_in_texts(code.wrap) => {
                        return self.streamed_plain_code(code, key, tail);
                    }
                    None => text(code.code.clone()),
                },
            },
        };
        let body = self.caret_after(self.code_text(body, code.wrap), tail);
        let block = code.clone();
        self.code_frame(body, None, code.wrap, key, move || block.clone())
    }

    /// A code block of a streaming view in no language highlighted, in texts
    /// of a few dozen lines each, one under the other (`highlight::chunks`):
    /// matched in place on each change, so only the last one's is a change.
    fn streamed_plain_code(&self, code: &CodeBlock, key: &str, tail: bool) -> AnyElement {
        let mut chunks = super::highlight::chunks(&code.code).peekable();
        let index = key.parse().unwrap_or_default();
        let mut above = false;
        let mut texts = std::iter::from_fn(|| {
            let chunk = chunks.next()?;
            let below = chunks.peek().is_some();
            let code_text = if above || below {
                let style = self.styles.get(Part::CodeBlockCode);
                let style = joined(style.unwrap_or(&Style::default()), above, below);
                self.part_of_code(self.code_text(text(chunk.to_owned()), code.wrap), index)
                    .inline_style(style)
            } else {
                self.code_text(text(code.code.clone()), code.wrap)
            };
            above = true;
            Some(self.caret_after(code_text, tail && !below))
        });
        let first = texts.next().unwrap_or_else(|| text(""));
        let rest: Vec<_> = texts.map(IntoElement::into_element).collect();
        let more = Reactive::Static(!rest.is_empty());
        let block = code.clone();
        self.code_frame(first, Some((rest, more)), code.wrap, key, move || {
            block.clone()
        })
    }

    /// A top-level code block of a streaming view that the built-in
    /// highlighter colors: its frame is made once, and its lines are in
    /// texts of a few dozen each, one under the other
    /// (`highlight::CodeChunks`), so a token streamed in makes, lays out and
    /// draws again only the last of them, whose spans are in runs made again
    /// on their own. The texts share one selection as blocks do, and a copy
    /// breaks the line between two. Its actions are handed the block as it
    /// is when pressed.
    fn streaming_code(
        &self,
        row: ReadSignal<Row>,
        code: Memo<Option<StreamedCode>>,
        shape: CodeShape,
    ) -> AnyElement {
        let in_texts = self.code_in_texts(shape.wrap);
        let cache = std::cell::RefCell::new(CodeChunks::new(!in_texts));
        let chunks = computed(move || {
            let tokens = code.with(|c| c.as_ref().map(|c| (c.tokens.clone(), c.all)));
            row.with(|r| {
                let mut cache = cache.borrow_mut();
                match (&*r.block, tokens) {
                    (Block::CodeBlock(block), Some((tokens, all))) => {
                        cache.update(&block.code, &tokens, all).to_vec()
                    }
                    // On its way back to the general path, which makes the
                    // block again: nothing to make here meanwhile.
                    _ => cache.current().to_vec(),
                }
            })
        });
        let wrap = shape.wrap;
        let first = self.code_text(
            text("").children((0..CodeChunk::PARTS).map(|i| {
                let part = computed(move || {
                    chunks.with(|c| c.first().map(|chunk| chunk.parts[i].clone()))
                });
                dynamic(move || part.with(|p| p.as_ref().map(CodePart::spans).unwrap_or_default()))
            })),
            wrap,
        );
        let index = row.with_untracked(|r| r.index);
        let key = index.to_string();
        let block = move || {
            row.with_untracked(|r| match &*r.block {
                Block::CodeBlock(block) => block.clone(),
                _ => CodeBlock::default(),
            })
        };
        if !in_texts {
            let first = self.caret_after(first, shape.last);
            return self.code_frame(first, None, wrap, &key, block);
        }
        let caret = self
            .caret
            .filter(|_| shape.last && !self.caret_placed.replace(true));
        let style = self.styles.get(Part::CodeBlockCode).cloned();
        let style = style.unwrap_or_default();
        // Chunks are in views of 32: an `each` in a scroll view makes rows
        // past its first 32 as they come near, where a copy would miss them.
        let groups = computed(move || {
            chunks.with(|c| {
                let rest = c.get(1..).unwrap_or_default().chunks(32);
                rest.map(<[CodeChunk]>::to_vec).collect::<Vec<_>>()
            })
        });
        // Read from the groups, which most updates leave as they are.
        let below = computed(move || groups.with(|groups| !groups.is_empty()));
        let first = self.part_of_code(first, index);
        let first = caret_in_last(first, caret, move || !below.get()).inline_style({
            let style = style.clone();
            move || joined(&style, false, below.get())
        });
        let cx = Rc::new(self.clone());
        let rest = each(
            groups,
            |group| group[0].index,
            move |group, _| {
                let (cx, style) = (cx.clone(), style.clone());
                view()
                    .flex_col()
                    .inline_style(with(&Style::default(), WIDEST))
                    .child(each(
                        computed(move || group.get()),
                        |chunk| chunk.index,
                        move |chunk, _| {
                            let last = computed(move || chunk.with(|c| c.last));
                            let code = text("").children((0..CodeChunk::PARTS).map(|i| {
                                let part = computed(move || chunk.with(|c| c.parts[i].clone()));
                                dynamic(move || part.with(CodePart::spans))
                            }));
                            let style = style.clone();
                            let code = cx.part_of_code(cx.code_text(code, wrap), index);
                            caret_in_last(code, caret, move || last.get())
                                .inline_style(move || joined(&style, true, !last.get()))
                        },
                    ))
            },
        );
        let more = (move || below.get()).into_reactive();
        self.code_frame(first, Some((vec![rest], more)), wrap, &key, block)
    }

    /// Whether code that streams can be in several texts: not when it wraps,
    /// where the block's gap would be between them, and not with a style
    /// of the app's for it that is of one text (a limit on its lines, an
    /// ellipsis) or of the box around it (a background, a border). One that
    /// sets its font, color and padding is each text's. What typed styles
    /// set cannot be read.
    fn code_in_texts(&self, wrap: bool) -> bool {
        use StyleKey as K;
        let part = Part::CodeBlockCode;
        !wrap
            && !self.typed.has(part)
            && self.classes.get(part).is_none_or(|classes| {
                classes.split_whitespace().all(|class| {
                    let class = class.strip_prefix("dark:").unwrap_or(class);
                    // An important one is over the paddings left out.
                    !class.ends_with('!')
                        && !matches!(
                            class,
                            // Each text is as wide as its own longest line.
                            "text-ellipsis"
                                | "text-clip"
                                | "text-center"
                                | "text-right"
                                | "text-end"
                                | "text-justify"
                        )
                        && class.split_once('-').is_some_and(|(name, _)| {
                            matches!(
                                name,
                                "text"
                                    | "font"
                                    | "leading"
                                    | "tracking"
                                    | "p"
                                    | "px"
                                    | "py"
                                    | "pt"
                                    | "pr"
                                    | "pb"
                                    | "pl"
                            )
                        })
                })
            })
            && self.styles.get(part).is_none_or(|style| {
                !style.is_typed()
                    && style.decls().iter().all(|decl| {
                        matches!(
                            decl,
                            StyleDecl::Set(
                                K::Color
                                    | K::FontFamily
                                    | K::FontSize
                                    | K::FontStyle
                                    | K::FontWeight
                                    | K::LetterSpacing
                                    | K::LineHeight
                                    | K::Padding
                                    | K::PaddingHorizontal
                                    | K::PaddingVertical
                                    | K::PaddingTop
                                    | K::PaddingRight
                                    | K::PaddingBottom
                                    | K::PaddingLeft,
                                _
                            )
                        )
                    })
            })
    }

    /// `text`, one of those that show the code of block `index`: they name
    /// the same line, so that a triple click selects all the code. No line
    /// of a document has that name, where the view is in a diff's
    /// annotation.
    fn part_of_code(&self, text: Text, index: usize) -> Text {
        text.when(self.selectable, |t| {
            t.__document_line((i32::MAX as u32).saturating_sub(index as u32))
        })
    }

    /// `body`, a text of a code block's code, with the code's font and
    /// padding and the app's style of it.
    fn code_text(&self, body: Text, wrap: bool) -> Text {
        // The padding is the code's, inside the scroll view: the code
        // scrolls to the edges, and the scroll bar sits in the bottom
        // padding rather than over the last line.
        // Code reads left to right in every language, as a browser shows
        // `<pre>` in an RTL page with `dir="ltr"`: unpinned, the bidi
        // algorithm moves a line's trailing punctuation to its other end.
        let body = body
            .font_family(mono_font)
            .writing_direction(WritingDirection::Ltr)
            .px(px(16.0))
            .py(px(14.0))
            .when(self.selectable, |t| t.select_text());
        let body = self.part(body, Part::CodeBlockCode);
        if wrap { body.w_full().min_w_0() } else { body }
    }

    /// A code block's frame around its code, the text `first` and those
    /// under it, with whether there are any: the app's actions floating over its top
    /// right corner, handed the block `code` gives when pressed, and a
    /// horizontal scroll view unless the code wraps.
    fn code_frame(
        &self,
        first: Text,
        rest: Option<(Vec<AnyElement>, Reactive<bool>)>,
        wrap: bool,
        key: &str,
        code: impl Fn() -> CodeBlock + Clone + 'static,
    ) -> AnyElement {
        // The app's actions float over the top right corner, so the code
        // keeps its first line (no row is kept for them). Where a pointer
        // hovers (desktops, desktop browsers) they show while it is over the
        // block, or the keyboard is on one of them (Tab stops at them all
        // the same); touch screens have no hover, so there they always show.
        let hover = is_desktop();
        let actions = self.code_block_actions.get();
        let header = (!actions.is_empty()).then(|| {
            let mut header = view();
            *header.style() = code_actions_style(hover);
            self.part(header, Part::CodeBlockHeader).children(
                actions.iter().enumerate().map(|(i, action)| {
                    self.code_action(action, code.clone(), &format!("{key}.{i}"))
                }),
            )
        });
        let block = view()
            .flex_col()
            .direction(LayoutDirection::Ltr)
            .when(hover, |b| b.group())
            .rounded(px(8.0))
            .border_1()
            .border_color(move || theme().border)
            .bg(move || theme().muted)
            .text_size(px(CODE_SIZE))
            .line_height(px(CODE_SIZE * CODE_LINE));
        let content = if wrap {
            first.into_element()
        } else {
            let scroll = self.part(
                scroll()
                    .horizontal()
                    .scrollbar(self.code_scroll_indicator.get()),
                Part::CodeBlockScroll,
            );
            // It lays out in a row, but as a block one under the other.
            let style = self.styles.get(Part::CodeBlockScroll);
            let stacked =
                |style: &Style| with(style, [(StyleKey::Display, StyleValue::Str("block"))]);
            let (scroll, rest) = match rest {
                None | Some((_, Reactive::Static(false))) => (scroll, Vec::new()),
                Some((rest, Reactive::Static(true))) => {
                    let style = stacked(style.unwrap_or(&Style::default()));
                    (scroll.inline_style(style), rest)
                }
                Some((rest, Reactive::Bound(more))) => {
                    let style = style.cloned().unwrap_or_default();
                    let style = move || {
                        if more() {
                            stacked(&style)
                        } else {
                            style.clone()
                        }
                    };
                    (scroll.inline_style(style), rest)
                }
            };
            scroll.child(first).children(rest).into_element()
        };
        // The actions last, so they are drawn over the code.
        self.part(block, Part::CodeBlock)
            .child(content)
            .child(header)
            .into_element()
    }

    /// A code block in a terminal: a band as wide as its longest line and
    /// a Cell each side (at most the text's width, its longer lines
    /// wrapping), from the text's left edge, with no rows of padding; its
    /// language named above it in reverse (` ts `, bold, on the border
    /// color), unless the app names it (`codeBlockLanguageLabel`).
    fn terminal_code_block(&self, code: &CodeBlock, tail: bool) -> AnyElement {
        let body = match &self.highlighter {
            Some(h) => text("").children(h.spans(code)),
            None => match super::highlight::built_in(code) {
                Some(spans) => text("").children(spans),
                None => text(code.code.clone()),
            },
        };
        let body = self.caret_after(
            body.font_family(mono_font)
                .when(self.selectable, |t| t.select_text()),
            tail,
        );
        let language = code
            .language
            .as_deref()
            .map(str::trim)
            .filter(|l| self.code_language_label.get() && !l.is_empty())
            .map(|l| {
                self.chrome(text(format!(" {l} ")))
                    .flex_none()
                    .font_weight(FontWeight::BOLD)
                    .text_color(move || theme().background)
                    .bg(move || theme().border)
            });
        let band = terminal_band(self.part(body, Part::CodeBlockCode)).bg(move || theme().muted);
        self.part(
            view().flex_col().items_start().child(language).child(band),
            Part::CodeBlock,
        )
        .into_element()
    }

    /// A table as one grid, so its columns line up across rows: each column
    /// takes a share of the width in proportion to its estimated content
    /// ([`grid_tracks`]), shrinks (its cells wrapping) down to a floor when the view is
    /// narrower, and below the floors the grid keeps them and scrolls
    /// horizontally ([`column_floor`]).
    ///
    /// A row is a view behind its cells (the same grid row, every column),
    /// so its classes draw backgrounds and borders; text styles go on the
    /// cells.
    fn table(&self, table: &Table, key: &str, tail: bool) -> AnyElement {
        if is_terminal() {
            return self.table_cells(table, key, tail);
        }
        self.with_line(TABLE_SIZE * TABLE_LINE, || {
            self.table_grid(table, key, tail)
        })
    }

    fn table_actions(&self, table: &Table, key: &str) -> Option<View> {
        let render = self.render_table_actions.get()?;
        // The app gets the original cells. The view's search marks are
        // private, and cannot be serialized for a JS renderer.
        let table = if self.rows.props.search_matches.with_untracked(Vec::is_empty) {
            table.clone()
        } else {
            self.rows
                .document
                .with_untracked(|doc| source_table(doc, key).cloned())?
        };
        Some(
            self.chrome(view())
                .child(render.render(format!("table:{key}"), table)),
        )
    }

    /// A table in a terminal: its rows one after the other, each column as
    /// many Cells wide as its widest cell's text, ruled in box drawing
    /// (`┌─┬─┐` above, `│` between the cells, `├─┼─┤` under the header,
    /// `└─┴─┘` below), the header bold. A cell spanning columns takes their
    /// Cells and the rules between them. A table wider than the view
    /// scrolls, as everywhere.
    fn table_cells(&self, table: &Table, key: &str, tail: bool) -> AnyElement {
        let columns = table.columns().max(1);
        let align = |i: usize| table.align.get(i).copied().unwrap_or_default();
        let glyph = measure_text("", "0");
        let natural = Rc::new(column_cells(table, |line| match glyph.0 > 0.0 {
            true => (measure_text("", line).0 / glyph.0 - 0.01).ceil().max(0.0) as usize,
            false => line.chars().count(),
        }));
        let cell = crate::terminal::cell_width();
        // The Cells the text is wide, once laid out: the columns fit them
        // (their cells wrapping), or the table scrolls.
        let room = signal(0usize);
        let widths = computed(move || fit_columns(&natural, room.get()));
        let ruled = |ends: [char; 3]| {
            self.chrome(text(move || {
                widths.with(|widths| SharedString::from(table_rule(widths, ends)))
            }))
            .number_of_lines(1u32)
            .text_color(move || theme().border)
            .into_element()
        };
        // A side as tall as its row: cells that wrap keep it on every line.
        let bar =
            |glyph: &'static str| crate::terminal::glyph_column(glyph, move || theme().border);
        let last_row = table.rows.len();
        let mut lines = vec![ruled(['┌', '┬', '┐'])];
        // Row 0 is the header's, when there is one.
        let headless = usize::from(table.head.is_empty());
        let rows = std::iter::once(&table.head).chain(&table.rows);
        for (r, cells) in rows.enumerate().skip(headless) {
            let head = r == 0;
            let row_parts: &[Part] = if head {
                &[Part::TableRow, Part::TableHead]
            } else {
                &[Part::TableRow]
            };
            let cell_parts: &[Part] = if head {
                &[Part::TableCell, Part::TableHeaderCell]
            } else {
                &[Part::TableCell]
            };
            let placed = super::document::placed_cells(cells, columns);
            let mut row = view().flex_row().child(bar("│ "));
            for (n, (c, span, content)) in placed.into_iter().enumerate() {
                if n > 0 {
                    row = row.child(bar(" │ "));
                }
                let end = tail && r == last_row && c + span == columns;
                let key = format!("{key}.{r}.{c}");
                // The columns it spans and the ` │ ` between them.
                let cells = move || {
                    widths.with(|widths| widths[c..c + span].iter().sum::<usize>() + 3 * (span - 1))
                };
                let t = self.paragraph(content, &key, end);
                let t = match align(c) {
                    ColumnAlign::Center => t.text_center(),
                    ColumnAlign::Right => t.text_right(),
                    ColumnAlign::Left => t.text_left(),
                    ColumnAlign::None => t,
                };
                let t = t.when(head, |t| t.font_weight(FontWeight::BOLD));
                let cell = view()
                    .flex_none()
                    .w(move || Length::from(cell * cells() as f32));
                row = row.child(self.parts(cell, cell_parts).child(t));
            }
            lines.push(self.parts(row.child(bar(" │")), row_parts).into_element());
            if head {
                lines.push(ruled(['├', '┼', '┤']));
            }
        }
        lines.push(ruled(['└', '┴', '┘']));
        let actions = self.table_actions(table, key);
        let table_view = view().flex_col().on_layout(move |frame: &Bounds<Points>| {
            let n = crate::terminal::columns_in(frame.size.width, cell);
            if room.get_untracked() != n {
                room.set(n);
            }
        });
        self.part(table_view, Part::Table)
            .child(actions)
            .child(
                self.part(
                    scroll().horizontal().scrollbar(self.table_scrollbar.get()),
                    Part::TableScroll,
                )
                .child(
                    self.part(view().flex_col().items_start(), Part::TableGrid)
                        .children(lines),
                ),
            )
            .into_element()
    }

    /// A code block's action: a ghost button (its background shows while
    /// hovered or pressed) around the action's icon.
    fn code_action(
        &self,
        action: &TextViewCodeAction,
        code: impl Fn() -> CodeBlock + 'static,
        key: &str,
    ) -> AnyElement {
        let scope = self.scope;
        let copy = action.id.as_ref() == "copy";
        let label = action.label.clone().unwrap_or_else(|| action.id.clone());
        // 0: the action's icon, 1: the check a copy shows for a moment.
        let done = animated_value(0.0);
        let icon = if copy {
            copy_icon(&done)
        } else if let Some(render) = self.render_code_block_action.get() {
            render
                .render(format!("action:{key}"), action.clone())
                .into_element()
        } else {
            text(label.clone())
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground)
                .into_element()
        };
        let id = action.id.clone();
        // The button looks 24 x 24; its press area reaches the
        // accessibility floor around it: 44 points on touch, 28 for a
        // pointer. Slop never takes a press from a neighbor's frame.
        let slop = px(if is_desktop() { 2.0 } else { 10.0 });
        let mut button = view();
        *button.style() = code_action_style();
        button
            .hit_slop(Edges::all(slop))
            .role(AccessibilityRole::Button)
            .label(label)
            .on_press(move || {
                // The block as it is now: a streamed one grows after its
                // actions are made.
                let event = TextViewCodeActionEvent {
                    id: id.clone(),
                    code: code(),
                };
                if copy {
                    drop(set_clipboard_text(event.code.code.clone()));
                    let _ = done.spring(
                        1.0,
                        Spring {
                            stiffness: 320.0,
                            damping: 18.0,
                            ..Spring::default()
                        },
                    );
                    set_timeout(std::time::Duration::from_millis(1600), move || {
                        let _ = done.timing(0.0, 180.0, Easing::EaseOut);
                    });
                }
                scope.emit(TextViewEvent::CodeBlockAction(event));
            })
            .child(icon)
            .into_element()
    }

    fn table_grid(&self, table: &Table, key: &str, tail: bool) -> AnyElement {
        let last_row = table.rows.len();
        let columns = table.columns();
        let align = |i: usize| table.align.get(i).copied().unwrap_or_default();
        // The cells that start at column `c` and span it alone (a spanning
        // cell's width is shared by its columns).
        let at = |row: &'_ [super::TableCell], c: usize| -> Option<usize> {
            let mut col = 0;
            for (i, cell) in row.iter().enumerate() {
                if col == c {
                    return (cell.span() == 1).then_some(i);
                }
                col += cell.span();
                if col > c {
                    return None;
                }
            }
            None
        };
        let (floors, widths): (Vec<f32>, Vec<f32>) = (0..columns)
            .map(|c| {
                let cells = std::iter::once(&table.head).chain(&table.rows);
                let cells = cells.filter_map(|row| at(row, c).map(|i| &row[i]));
                (column_floor(cells.clone()), column_width(cells))
            })
            .unzip();
        let tracks = grid_tracks(&floors, &widths);
        let mut grid = Vec::with_capacity((columns + 1) * (last_row + 1));
        // Row 0 is the header's, when there is one.
        let headless = usize::from(table.head.is_empty());
        let rows = std::iter::once(&table.head).chain(&table.rows);
        for (r, cells) in rows.enumerate().skip(headless) {
            let line = i16::try_from(r + 1 - headless).unwrap_or(i16::MAX);
            grid.push(self.grid_row_background(r, line));
            // Each cell where it starts, as wide as it spans; the columns no
            // cell covers (a short row) are empty cells.
            let placed = super::document::placed_cells(cells, columns);
            grid.extend(placed.into_iter().map(|(c, span, content)| {
                let end = tail && r == last_row && c + span == columns;
                let content = self.grid_content(content, &format!("{key}.{r}.{c}"), end, align(c));
                self.grid_cell(r, line, c, span)
                    .child(content)
                    .into_element()
            }));
        }
        let actions = self.table_actions(table, key);
        self.grid_frame(
            tracks,
            Length::from(rems(floors.iter().sum())),
            actions,
            grid,
        )
    }

    /// Keep the grid and the cells of completed Markdown rows mounted while
    /// their last sibling is being written. Other document shapes (including
    /// spanning HTML cells) and action slots use the general renderer.
    fn streaming_grid(
        &self,
        row: ReadSignal<Row>,
        columns: usize,
        align: Vec<ColumnAlign>,
    ) -> AnyElement {
        let cache = std::cell::RefCell::new(GridRowCache::default());
        let has_caret = self.caret.is_some();
        let projection = computed(move || {
            row.with(|r| {
                let Block::Table(table) = &*r.block else {
                    return Vec::new();
                };
                cache
                    .borrow_mut()
                    .update(table, columns, has_caret && r.last)
            })
        });
        let floors = computed(move || {
            projection.with(|rows| rows.last().map(|r| r.floors.clone()).unwrap_or_default())
        });
        let widths = computed(move || {
            projection.with(|rows| rows.last().map(|r| r.widths.clone()).unwrap_or_default())
        });
        // Rows in fixed blocks, each its own grid on the same tracks: a
        // change in the row being written lays out its block only, and the
        // settled blocks answer from the layout cache. One grid of every
        // row re-ran grid placement over all of them on each update.
        let chunks = computed(move || {
            projection.with(|rows| {
                rows.chunks(GRID_CHUNK)
                    .enumerate()
                    .map(|(index, rows)| GridChunk {
                        index,
                        rows: rows.to_vec(),
                    })
                    .collect::<Vec<_>>()
            })
        });
        let key = row.with_untracked(|r| r.index.to_string());
        let cx = self.clone();
        cx.line.set(TABLE_SIZE * TABLE_LINE);
        let blocks = each(
            chunks,
            |c| c.index,
            move |chunk, _| {
                let cx = cx.clone();
                let key = key.clone();
                let align = align.clone();
                let rows = each(
                    move || chunk.with(|c| c.rows.clone()),
                    |r| r.index,
                    move |item, _| {
                        let r = item.with_untracked(|r| r.index);
                        let line = i16::try_from(r % GRID_CHUNK + 1).unwrap_or(i16::MAX);
                        let mut cells = Vec::with_capacity(columns + 1);
                        cells.push(cx.grid_row_background(r, line));
                        for c in 0..columns {
                            let cx = cx.clone();
                            let text_key = format!("{key}.{r}.{c}");
                            let alignment = align.get(c).copied().unwrap_or_default();
                            let cell = cx.grid_cell(r, line, c, 1);
                            cells.push(
                                cell.child(dynamic(move || {
                                    item.with(|record| {
                                        let end = record.tail && c + 1 == columns;
                                        if end {
                                            cx.caret_placed.set(false);
                                        }
                                        cx.grid_content(
                                            record
                                                .cells
                                                .get(c)
                                                .map_or(&[], |cell| cell.content.as_slice()),
                                            &text_key,
                                            end,
                                            alignment,
                                        )
                                    })
                                }))
                                .into_element(),
                            );
                        }
                        cells
                    },
                );
                view()
                    .grid()
                    .grid_template_columns(move || {
                        floors.with(|f| widths.with(|w| grid_tracks(f, w)))
                    })
                    .child(rows)
            },
        );
        let frame = view()
            .flex_col()
            .w_full()
            .min_w(move || Length::from(rems(floors.with(|f| f.iter().sum()))))
            .border_t_1()
            .border_l_1()
            .border_color(move || theme().border);
        let grid = self.table_frame(self.part(frame, Part::TableGrid).child(blocks), None);
        if self.caret.is_none() {
            return grid;
        }
        // A last cell of an image alone has no text to carry the caret. As in
        // the general renderer it goes on a line after the table; the tail
        // cell's content decides this, so no render-pass state can race it.
        let image_tail = computed(move || {
            projection.with(|rows| {
                rows.last().is_some_and(|r| {
                    r.tail
                        && r.cells
                            .get(columns.saturating_sub(1))
                            .is_some_and(|cell| lone_image(&cell.content).is_some())
                })
            })
        });
        let cx = self.clone();
        view()
            .flex_col()
            .__pass_position(true)
            .child(grid)
            .child(dynamic(move || {
                if image_tail.get() {
                    vec![cx.chrome(text("")).slot(cx.caret, |s| s).into_element()]
                } else {
                    Vec::new()
                }
            }))
            .into_element()
    }

    /// Keep the column and the items of a list mounted while its last item
    /// is being written: an item is made again only when it changes, or
    /// when it stops being the last. Lists with tasks (whose boxes number
    /// the document's tasks) and terminals (whose numbers align to the
    /// widest) use the general renderer.
    fn streaming_list(
        &self,
        row: ReadSignal<Row>,
        (ordered, start, loose): (bool, u32, bool),
    ) -> AnyElement {
        let cache = std::cell::RefCell::new(ListItemCache::default());
        let items = computed(move || {
            row.with(|r| {
                let Block::List { items, .. } = &*r.block else {
                    return Vec::new();
                };
                cache.borrow_mut().update(items, r.last)
            })
        });
        let indent = computed(move || {
            row.with(|r| match &*r.block {
                Block::List {
                    ordered,
                    start,
                    items,
                    ..
                } => list_indent(*ordered, *start, items.len()),
                _ => LIST_INDENT,
            })
        });
        let key = row.with_untracked(|r| r.index.to_string());
        let depth = self.list_depth.get();
        let cx = self.clone();
        let rows = each(
            items,
            |r| r.index,
            move |item, _| {
                let cx = cx.clone();
                let key = key.clone();
                dynamic(move || {
                    item.with(|r| {
                        if r.tail {
                            cx.caret_placed.set(false);
                        }
                        cx.list_depth.set(depth.saturating_add(1));
                        let el = cx.list_item(
                            (ordered, start, loose),
                            &r.item,
                            r.index,
                            (depth, 0, ListIndent::Reactive(indent)),
                            &format!("{key}.{}", r.index),
                            r.tail,
                        );
                        cx.list_depth.set(depth);
                        // An empty tail item runs no block whose fallback
                        // takes the caret: as in `Cx::block` it goes on a
                        // line of its own after the list. Decided here, in
                        // the item's own render pass, so no state read
                        // across passes can race it.
                        if r.tail && cx.caret.is_some() && !cx.caret_placed.get() {
                            return view()
                                .flex_col()
                                .__pass_position(true)
                                .child(el)
                                .child(cx.caret_after(cx.chrome(text("")), true))
                                .into_element();
                        }
                        el.into_element()
                    })
                })
            },
        );
        self.list_column(ordered).child(rows).into_element()
    }

    fn grid_row_background(&self, r: usize, line: i16) -> AnyElement {
        let head = r == 0;
        let parts: &[Part] = if head {
            &[Part::TableRow, Part::TableHead]
        } else {
            &[Part::TableRow]
        };
        self.parts(
            view()
                .row_start(line)
                .col_span_full()
                .when(head, |v| v.bg(move || theme().muted)),
            parts,
        )
        .into_element()
    }

    fn grid_content(
        &self,
        content: &[Inline],
        key: &str,
        end: bool,
        align: ColumnAlign,
    ) -> AnyElement {
        match lone_image(content) {
            Some((image, link)) => self.lone_image(image, link, align, key).into_element(),
            None => {
                let t = self.paragraph(content, key, end);
                // A stretched paragraph typesets at the final width before its animated
                // frame gets there, clipping the last glyphs. Move the text box instead.
                match align {
                    ColumnAlign::Center => t.text_center().mx(auto()),
                    ColumnAlign::Right => t.text_right().ml(auto()),
                    ColumnAlign::Left => t.text_left(),
                    ColumnAlign::None => t,
                }
                .into_element()
            }
        }
    }

    fn grid_cell(&self, r: usize, line: i16, c: usize, span: usize) -> View {
        let head = r == 0;
        let cell_parts: &[Part] = if head {
            &[Part::TableCell, Part::TableHeaderCell]
        } else {
            &[Part::TableCell]
        };
        // On the cell, so its classes can set another weight. Each
        // cell draws its right and bottom lines, the grid the top
        // and left ones: no line is drawn twice.
        let cell = view()
            .row_start(line)
            // Start and end lines: a span would replace the start.
            .col_start(i16::try_from(c + 1).unwrap_or(i16::MAX))
            .col_end(i16::try_from(c + 1 + span).unwrap_or(i16::MAX))
            .py(px(8.0))
            .px(px(12.0))
            .border_r_1()
            .border_b_1()
            .border_color(move || theme().border)
            .when(head, |v| {
                v.text_size(px(CODE_SIZE))
                    .text_color(move || theme().muted_foreground)
            });
        self.parts(cell, cell_parts)
    }

    fn grid_frame(
        &self,
        tracks: impl IntoReactive<SharedString>,
        minimum: impl IntoReactive<Length>,
        actions: Option<View>,
        grid: Vec<AnyElement>,
    ) -> AnyElement {
        // As wide as the view, never narrower than the floors: past them,
        // the scroll view moves it.
        let frame = view()
            .grid()
            .grid_template_columns(tracks)
            .w_full()
            .min_w(minimum)
            .border_t_1()
            .border_l_1()
            .border_color(move || theme().border);
        let grid = self.part(frame, Part::TableGrid).children(grid);
        self.table_frame(grid, actions)
    }

    /// The table around a grid: text size, the actions, the scroll view.
    fn table_frame(&self, grid: View, actions: Option<View>) -> AnyElement {
        let table = view()
            .flex_col()
            .text_size(px(TABLE_SIZE))
            .line_height(px(TABLE_SIZE * TABLE_LINE));
        self.part(table, Part::Table)
            .child(actions)
            .child(
                self.part(
                    scroll().horizontal().scrollbar(self.table_scrollbar.get()),
                    Part::TableScroll,
                )
                .child(grid),
            )
            .into_element()
    }

    fn details(
        &self,
        open: bool,
        summary: &[Inline],
        children: &[Block],
        key: &str,
        tail: bool,
    ) -> AnyElement {
        let shown = signal(open);
        let marker = self
            .chrome(text(move || {
                SharedString::from(if shown.get() { "▾ " } else { "▸ " })
            }))
            .text_color(move || theme().muted_foreground);
        let summary = self.part(
            view()
                .flex_row()
                .role(AccessibilityRole::Button)
                .accessibility_state(move || AccessibilityState {
                    expanded: Some(shown.get()),
                    ..AccessibilityState::default()
                })
                .on_press(move || shown.set(!shown.get()))
                .child(self.part(marker, Part::SummaryMarker))
                .child(self.paragraph(summary, &format!("{key}.s"), false).flex_1()),
            Part::Summary,
        );
        // The content is made each time it opens, its tasks counted from
        // the same place each time; what follows counts on after them.
        let cx = self.clone();
        let first_task = self.task.get();
        self.task
            .set(first_task + children.iter().map(Block::tasks).sum::<u32>());
        let children = children.to_vec();
        let key = key.to_owned();
        let body = move || {
            cx.task.set(first_task);
            cx.blocks(view().flex_col().gap(px(BLOCK_GAP)), &children, &key, tail)
        };
        self.part(view().flex_col().gap(px(ITEM_GAP * 2.0)), Part::Details)
            .child(summary)
            .child(when(move || shown.get(), body))
            .into_element()
    }

    fn custom_block(&self, node: &CustomNode, key: &str, tail: bool) -> AnyElement {
        if let Some(el) = self.plugins.render(node) {
            return el;
        }
        if let Some(render) = self.render_custom.get() {
            return render
                .render(format!("custom:{key}"), node.clone())
                .into_element();
        }
        let el = if !node.children.is_empty() {
            self.blocks(
                view().flex_col().gap(px(BLOCK_GAP)),
                &node.children,
                key,
                tail,
            )
            .into_element()
        } else if !node.content.is_empty() {
            self.paragraph(&node.content, key, tail).into_element()
        } else {
            self.caret_after(
                text(node.text.clone()).when(self.selectable, |t| t.select_text()),
                tail,
            )
            .into_element()
        };
        self.part(view().flex_col().child(el), Part::Custom)
            .into_element()
    }

    /// The spans of `content`.
    fn inlines(&self, content: &[Inline], key: &str) -> Vec<AnyElement> {
        content
            .iter()
            .enumerate()
            .map(|(i, inline)| self.inline(inline, &format!("{key}.{i}")))
            .collect()
    }

    fn span(&self, content: &[Inline], key: &str) -> Text {
        text("").children(self.inlines(content, key))
    }

    fn footnote_matches(&self) -> Matches {
        if [Part::SearchMatch, Part::CurrentSearchMatch]
            .into_iter()
            .any(|part| {
                self.typed.has(part)
                    || self.classes.get(part).is_some()
                    || self.styles.get(part).is_some()
            })
        {
            Matches::StyledFootnote(Rc::new(self.clone()))
        } else {
            Matches::Footnote
        }
    }

    fn inline(&self, inline: &Inline, key: &str) -> AnyElement {
        match inline {
            Inline::Text { text: t } => text(t.clone()).into_element(),
            Inline::Strong { content } => self
                .part(
                    self.span(content, key).font_weight(FontWeight::SEMIBOLD),
                    Part::Strong,
                )
                .into_element(),
            Inline::Emphasis { content } => self
                .part(self.span(content, key).italic(), Part::Emphasis)
                .into_element(),
            Inline::Strikethrough { content } => self
                .part(self.span(content, key).line_through(), Part::Strikethrough)
                .into_element(),
            Inline::Underline { content } => self
                .part(self.span(content, key).underline(), Part::Underline)
                .into_element(),
            Inline::Highlight { content, color } => {
                // The document's color, else the view's own.
                let color = color.as_deref().and_then(|c| c.parse::<Hsla>().ok());
                let span = self
                    .span(content, key)
                    .bg(move || color.map_or_else(|| HIGHLIGHT.opacity(0.4), AdaptiveColor::from))
                    .rounded(px(3.0));
                // A solid color of the document's is the same in both
                // appearances: its text takes the ink that reads on it
                // (as Allsum's `--mark-solid-text`), not the page's.
                let span = match color {
                    Some(c) => span.text_color(ink_on(c)),
                    None => span,
                };
                self.part(span, Part::Highlight).into_element()
            }
            // Footnotes keep their rows when the current match moves.
            // Reapply custom parts through the same path as body text.
            Inline::SearchMatch { content, index, .. }
                if !matches!(self.matches, Matches::Body) =>
            {
                let (current, index) = (self.rows.props.current_search_match, *index);
                let selected = computed(move || current.get() == Some(index));
                if let Matches::StyledFootnote(cx) = &self.matches {
                    let (cx, content, key) = (cx.clone(), content.clone(), key.to_owned());
                    dynamic(move || {
                        cx.inline(
                            &Inline::SearchMatch {
                                content: content.clone(),
                                index,
                                current: selected.get(),
                            },
                            &key,
                        )
                    })
                } else {
                    self.span(content, key)
                        .bg(move || search_background(selected.get()))
                        .rounded(px(2.0))
                        .into_element()
                }
            }
            // A search match: a background behind its glyphs (as the
            // `Editor`'s: amber, stronger on the current one), its text as
            // it is.
            Inline::SearchMatch {
                content, current, ..
            } => {
                let selected = *current;
                let span = self
                    .span(content, key)
                    .bg(move || search_background(selected))
                    .rounded(px(2.0));
                let parts: &[Part] = if *current {
                    &[Part::SearchMatch, Part::CurrentSearchMatch]
                } else {
                    &[Part::SearchMatch]
                };
                self.parts(span, parts).into_element()
            }
            // A span in the document's color, which the app's `textStyle`
            // part can override (a theme's own colors in dark appearance).
            Inline::TextStyle { content, color } => {
                let color = color.as_deref().and_then(|c| c.trim().parse::<Hsla>().ok());
                let span = self.span(content, key);
                let span = match color {
                    Some(c) => span.text_color(c),
                    None => span,
                };
                self.part(span, Part::TextStyle).into_element()
            }
            // Smaller, and off the baseline as a browser's `<sup>` and
            // `<sub>` (`vertical-align: super` / `sub`).
            Inline::Superscript { content } => self
                .part(
                    self.span(content, key).text_size(rems(0.75)).align_super(),
                    Part::Superscript,
                )
                .into_element(),
            Inline::Subscript { content } => self
                .part(
                    self.span(content, key).text_size(rems(0.75)).align_sub(),
                    Part::Subscript,
                )
                .into_element(),
            // As a browser's `smaller`: 13 of the body's 15.
            Inline::Small { content } => self
                .part(self.span(content, key).text_size(px(13.0)), Part::Small)
                .into_element(),
            Inline::Code { code } => self
                .part(code_span(text(code.clone())), Part::Code)
                .into_element(),
            Inline::Keyboard { text: keys } => self
                .part(code_span(text(keys.clone())), Part::Keyboard)
                .into_element(),
            Inline::Link {
                url,
                title,
                content,
            } => {
                let url = SharedString::from(url.clone());
                let outer = self
                    .link
                    .replace(Some((url.clone(), title.clone().map(SharedString::from))));
                let span = self.span(content, key);
                self.link.replace(outer);
                // Where it goes, shown while the pointer rests on it (an
                // `#anchor` of the document and a path too: every
                // destination shows, in a terminal too, where the keyboard's
                // focus on the link shows it as well).
                let hint = {
                    let href = url.clone();
                    let title = title.clone().map(SharedString::from);
                    Some(link_hint(
                        move || Some(href.clone()),
                        move || title.clone(),
                        HintAt::Pointer,
                    ))
                };
                let el = span
                    .text_color(move || theme().primary)
                    .underline()
                    .text_decoration_color(move || theme().primary.opacity(0.4))
                    .text_decoration_thickness(px(1.0))
                    // No offset of its own: the native backends clip a
                    // decoration to the text's box, so a fixed one below a
                    // tight line's box hides the underline (#447).
                    .role(AccessibilityRole::Link)
                    .when_some(title.clone(), |t, title| t.hint(title))
                    .when_some(hint, |t, hint| t.child(hint))
                    // Where it goes, as data for the platform (the web
                    // draws its characters as an `<a href>`), as a `Link`
                    // carries its `href`.
                    .__link_href(Reactive::Static(Some(url.clone())))
                    .map(|t| self.link_menu(t, &url))
                    .on_press(self.link_press(url));
                self.part(el, Part::Link).into_element()
            }
            Inline::Image(image) => {
                let link = self.link.borrow().clone();
                self.image(image, link, ImageFlow::Inline(self.line.get()), key)
            }
            Inline::Math { tex } => match self.render_math.get() {
                Some(render) => render
                    .render(
                        format!("math:{key}"),
                        TextViewMath {
                            tex: tex.clone().into(),
                            display: false,
                        },
                    )
                    .__pass_position(true)
                    .into_element(),
                // A terminal reads the formula as text (`16.7 ms`), not
                // its source.
                None if is_terminal() => self
                    .part(text(super::tex_text::tex_text(tex)), Part::Math)
                    .into_element(),
                // Typeset in the line, its middle on the text's; a copy
                // of the text keeps its source in place.
                None => match self.formula(tex, false) {
                    Some(formula) => self
                        .part(
                            view()
                                .flex_row()
                                .align_middle()
                                .label(tex.clone())
                                .copy_text(format!("${tex}$"))
                                .child(formula),
                            Part::Math,
                        )
                        .into_element(),
                    None => self
                        .part(code_span(text(tex.clone())), Part::Math)
                        .into_element(),
                },
            },
            Inline::Break => text("\n").into_element(),
            Inline::FootnoteReference { label, index } => {
                let scope = self.scope;
                let url = SharedString::from(format!("#footnote-{label}"));
                // A terminal has one text size: the number in brackets,
                // apart from the word it follows.
                let number = match is_terminal() {
                    true => format!("[{index}]"),
                    false => index.to_string(),
                };
                self.part(
                    text(number)
                        .text_size(rems(0.75))
                        .align_super()
                        .text_color(move || theme().primary)
                        .role(AccessibilityRole::Link)
                        .on_press(move |press: &PressEvent| {
                            scope.emit(TextViewEvent::LinkPress(TextViewLinkPressEvent {
                                url: url.clone(),
                                modifiers: press.modifiers,
                            }))
                        }),
                    Part::FootnoteReference,
                )
                .into_element()
            }
            Inline::Custom(node) => {
                if let Some(part) = marked_span_part(node) {
                    return self
                        .part(code_span(self.span(&node.content, key)), part)
                        .into_element();
                }
                if let Some(el) = self.plugins.render(node) {
                    return el;
                }
                if let Some(render) = self.render_custom.get() {
                    return render
                        .__render_inline(format!("custom:{key}"), node.clone())
                        .into_element();
                }
                let el = if node.content.is_empty() {
                    text(node.text.clone())
                } else {
                    self.span(&node.content, key)
                };
                self.part(el, Part::Custom).into_element()
            }
        }
    }

    /// `f`'s result, made with images in text sized by line height
    /// `line`.
    fn with_line<R>(&self, line: f32, f: impl FnOnce() -> R) -> R {
        let outer = self.line.replace(line);
        let out = f();
        self.line.set(outer);
        out
    }

    /// An image that is all of a paragraph or a cell, aligned as that is.
    fn lone_image(
        &self,
        image: &Image,
        link: Option<LinkRef<'_>>,
        align: ColumnAlign,
        key: &str,
    ) -> View {
        let link = link.map(|(url, title)| {
            (
                SharedString::from(url.to_owned()),
                title.map(|t| SharedString::from(t.to_owned())),
            )
        });
        let column = view().flex_col();
        match align {
            ColumnAlign::Center => column.items_center(),
            ColumnAlign::Right => column.items_end(),
            ColumnAlign::Left | ColumnAlign::None => column.items_start(),
        }
        .child(self.image(image, link, ImageFlow::Block, &format!("{key}.0")))
    }

    /// Image `image`, in a link to `link` (its URL and title) if it is in
    /// one (a press on it is the link's, and so is its hint), sized as
    /// `flow` says.
    fn image(&self, image: &Image, link: Option<LinkTo>, flow: ImageFlow, key: &str) -> AnyElement {
        let scope = self.scope;
        let pressed = image.clone();
        let is_link = link.is_some();
        let context = TextViewImageContext {
            link: link
                .clone()
                .map(|(url, title)| TextViewImageLink { url, title }),
        };
        // Where the link goes, on the image that takes its press (below
        // it: the image's own title, a tooltip, shows above), as on a link
        // of text.
        let hint = link.clone().map(|(url, title)| {
            LinkImageHint(link_hint(
                move || Some(url.clone()),
                move || title.clone(),
                HintAt::Link,
            ))
        });
        let link_url = link.as_ref().map(|(url, _)| url.clone());
        let link = link.map(|(url, _)| self.link_press(url));
        // In a link it is the link's; else a press reports the image.
        let press = Some(move |e: &PressEvent| match &link {
            Some(press) => press(e),
            None => scope.emit(TextViewEvent::ImagePress(pressed.clone())),
        });
        let role = if is_link {
            AccessibilityRole::Link
        } else {
            AccessibilityRole::ImageButton
        };
        if let Some(render) = self.render_image.get() {
            let el = render
                .render(format!("image:{key}"), InContext(image.clone(), context))
                .__pass_position(true);
            let wrapper = if is_link {
                view()
                    .role(role)
                    .label(SharedString::from(image.alt.clone()))
            } else {
                view().__fallback_image_button(&image.alt)
            };
            return match press {
                Some(press) => {
                    // On its own, as wide as the text: the app's image
                    // sizes against this view, so a `w_full()` of its own
                    // fills the column and a `max_w(relative(1.0))` holds
                    // it to the column, as the document's own images are
                    // held (one of a fixed width keeps it, at the start).
                    // Inline, shrink to fit up to the text's width: the
                    // app's image is the one in the line, so its own
                    // alignment and percentages count there.
                    let wrapper = match flow {
                        ImageFlow::Block => wrapper.w_full(),
                        ImageFlow::Inline(_) => wrapper.max_w(relative(1.0)).__pass_position(true),
                    };
                    wrapper
                        .on_press(press)
                        .when_some(link_url, |v, url| self.image_link_menu(v, &url))
                        .child(el)
                        // The view taking the press is the image's anchor.
                        .when_some(hint, |v, hint| v.child(hint.0))
                        .into_element()
                }
                None => el.into_element(),
            };
        }
        // A source no image loads from (an email's `cid:` part the app
        // did not resolve) shows its alt text, not a blank box its size.
        if !loadable(&image.src) {
            return alt_text(image.alt.clone());
        }
        // A terminal draws the picture as the desktops do (in half
        // blocks or with kitty graphics); one that cannot shows its alt text
        // in brackets in its box instead.
        let (width, height) = (image.width, image.height);
        let in_line = matches!(flow, ImageFlow::Inline(_));
        // It failed to load: it takes no room, and its alt text shows.
        let failed = signal(false);
        let says_both = match (width, height) {
            (Some(ImageLength::Points(_)), Some(ImageLength::Points(_))) => true,
            // On its own, its height follows from its share of the text's width.
            (Some(ImageLength::Fraction(_)), Some(ImageLength::Points(_))) => in_line,
            _ => false,
        };
        // Its natural size (a pixel a point, as a browser takes it), once
        // known, for what it does not say itself.
        let natural = (!says_both).then(|| {
            let (natural, src) = (signal(None::<Size<Points>>), image.src.clone());
            spawn(async move {
                if let Ok(size) = image_size(src).await {
                    natural.set(Some(Size::new(
                        px(size.width.0 as f32),
                        px(size.height.0 as f32),
                    )));
                }
            });
            natural
        });
        let natural = move || natural.and_then(|size| size.get());
        // Until then: on its own nothing, or a square of the size it asks
        // for; in a line most of the line, or as tall as the line.
        let (blank, blank_ratio) = match (flow, width) {
            (ImageFlow::Block, _) => (px(0.0), 1.0),
            (ImageFlow::Inline(line), Some(ImageLength::Points(w))) if w > px(0.0) => {
                (px(0.0), w / px(line))
            }
            (ImageFlow::Inline(line), _) => (px(line * 0.75), 1.0),
        };
        let aspect = move || match natural() {
            Some(s) if s.width > px(0.0) && s.height > px(0.0) => s.width / s.height,
            _ => blank_ratio,
        };
        // As wide as it asks, else as it is, and at most as the text; the
        // height follows.
        let asked = move || -> Length {
            match (width, height) {
                (Some(w), _) => DefiniteLength::from(w).into(),
                (None, Some(ImageLength::Points(h))) => (h * aspect()).into(),
                (None, _) => natural().map_or(blank, |s| s.width).into(),
            }
        };
        let el = nsh_core::element::image(image.src.clone())
            .on_error(move |_: &str| failed.set(true))
            .object_fit(ResizeMode::Contain)
            .label(SharedString::from(image.alt.clone()))
            .when_some(image.title.clone(), |el, title| el.hint(title));
        let el = match (width, height) {
            (Some(ImageLength::Points(w)), Some(ImageLength::Points(h)))
                if w > px(0.0) && h > px(0.0) =>
            {
                el.aspect_ratio(w / h)
            }
            // A side is zero, or the width a share: the height is as it says.
            (_, Some(ImageLength::Points(h))) if says_both && in_line => {
                el.h(move || match failed.get() {
                    true => px(0.0),
                    false => h,
                })
            }
            _ => el.aspect_ratio(aspect),
        };
        let el = match press {
            Some(press) => el.role(role).on_press(press),
            None => el.role(AccessibilityRole::Image),
        };
        let el = el
            .when_some(link_url, |el, url| self.image_link_menu(el, &url))
            .when_some(hint, |el, hint| el.tooltip(hint));
        let around = view().max_w(relative(1.0));
        let (el, around) = match flow {
            ImageFlow::Block => (el.rounded(px(8.0)), around),
            ImageFlow::Inline(line) => {
                // How far it moves down follows from the height it asks for.
                // One narrowed to the text's width is lower than that and
                // sits nearer to the bottom of its line, which is all its own.
                let shift = move |height| inline_image_shift(height, line);
                let el = match (width, height) {
                    (_, Some(ImageLength::Points(h))) => el.translate_y(shift(h)),
                    (Some(ImageLength::Points(w)), _) => {
                        el.translate_y(move || shift(w / aspect()))
                    }
                    (None, _) => {
                        el.translate_y(move || shift(natural().map_or(blank, |s| s.height)))
                    }
                    // As tall as it is laid out.
                    (Some(ImageLength::Fraction(_)), _) => {
                        let tall = signal(px(line));
                        el.on_layout(move |b: &Bounds<Points>| {
                            tall.set(b.size.height.min(px(line)));
                        })
                        .translate_y(move || shift(tall.get()))
                    }
                };
                (el, around.flex_row())
            }
        };
        let (el, around) = match width {
            None | Some(ImageLength::Points(_)) if in_line => {
                let el = el.max_w(relative(1.0)).w(move || match failed.get() {
                    true => px(0.0).into(),
                    false => asked(),
                });
                (el, around)
            }
            // The width is that of the box around it: a share is of the
            // text's, and on its own the image's height follows the width it
            // ends up with, not the one it asked for.
            _ => (
                el.w(move || -> Length {
                    match failed.get() {
                        true => px(0.0).into(),
                        false => relative(1.0).into(),
                    }
                }),
                around.w(move || match failed.get() {
                    true => Length::Auto,
                    false => asked(),
                }),
            ),
        };
        let alt = image.alt.clone();
        around
            .child(self.part(el, Part::Image))
            .child(when(failed, move || alt_text(alt.clone())))
            .into_element()
    }
}

/// Whether an image may load from `src`: not from a part of an email
/// (`cid:`, `mid:`, RFC 2392), which only the app that has the email can
/// resolve (to a `data:` URL, or with its own `renderImage`).
fn loadable(src: &str) -> bool {
    let scheme = src.trim_start().split_once(':').map(|(s, _)| s);
    !scheme.is_some_and(|s| s.eq_ignore_ascii_case("cid") || s.eq_ignore_ascii_case("mid"))
}

/// An image's alt text, in its place when the image cannot show: as much
/// room as its text, none when it has none.
fn alt_text(alt: String) -> AnyElement {
    match alt.trim().is_empty() {
        true => view().into_element(),
        false => text(alt)
            .text_color(move || theme().muted_foreground)
            .into_element(),
    }
}

/// How far an image `height` tall in text with lines `line` tall is moved
/// down (drawing only) from the baseline it sits on. One as tall as the
/// line or less: its middle on the middle of the lowercase letters (about
/// 0.35 em above the baseline; the text's size is its line's over 1.7),
/// centered on the line. A taller one (a picture on a line of its own)
/// stays as low as a line-tall one: its bottom near the line's, as a
/// browser's, not half its height below the room the line made for it.
fn inline_image_shift(height: Points, line: f32) -> Points {
    let em = line / 1.7;
    height.min(px(line)) / 2.0 - px(0.35 * em)
}

/// A link's URL and title.
type LinkTo = (SharedString, Option<SharedString>);

/// A press on the link to `url`: reported, and opened outside the app
/// when `links` says so.
fn press_link(
    scope: Scope<TextViewEvent>,
    links: TextViewLinks,
    url: &SharedString,
    modifiers: Modifiers,
) {
    scope.emit(TextViewEvent::LinkPress(TextViewLinkPressEvent {
        url: url.clone(),
        modifiers,
    }));
    if links == TextViewLinks::Open && !url.starts_with('#') {
        // Whether it opened is the platform's to show; a refused URL or
        // capability is logged.
        drop(open_url(url.to_string()));
    }
}

/// Only empty or whitespace-only hrefs omit the link context menu; scheme
/// validation belongs to link opening (`open_url` / host routing), while
/// copying a link only writes plain text.
fn has_link_url(url: &str) -> bool {
    !url.trim().is_empty()
}

/// Item `id` was chosen in the menu of the link to `url` (none outside
/// links): a built-in one does its part, then it is reported.
pub(super) fn select_menu_item(
    scope: Scope<TextViewEvent>,
    links: TextViewLinks,
    id: SharedString,
    url: Option<SharedString>,
) {
    match (&*id, &url) {
        (TextViewMenuItem::OPEN_LINK, Some(url)) if has_link_url(url) => {
            press_link(scope, links, url, Modifiers::default())
        }
        (TextViewMenuItem::COPY_LINK, Some(url)) if has_link_url(url) => {
            drop(set_clipboard_text(url.to_string()))
        }
        _ => {}
    }
    scope.emit(TextViewEvent::ContextMenuSelect(
        TextViewContextMenuSelectEvent { id, url },
    ));
}

/// None when no items apply, so the platform's own menu shows.
fn context_menu(
    items: &[TextViewMenuItem],
    url: Option<SharedString>,
    scope: Scope<TextViewEvent>,
    links: TextViewLinks,
) -> Option<impl Fn(&ContextMenuEvent) + Clone + use<>> {
    let items: Vec<_> = items
        .iter()
        .filter(|item| item.visible_for(url.as_deref()))
        .map(|item| (item.id.clone(), item.label.clone()))
        .collect();
    if items.is_empty() {
        return None;
    }
    Some(move |e: &ContextMenuEvent| {
        let menu = items
            .iter()
            .map(|(item_id, label)| {
                let id = item_id.clone();
                let url = url.clone();
                let chosen = move || select_menu_item(scope, links, id.clone(), url.clone());
                let entry = match item_id.as_ref() {
                    TextViewMenuItem::OPEN_LINK => MenuItem::new("Open Link"),
                    TextViewMenuItem::COPY_LINK => MenuItem::new("Copy Link"),
                    TextViewMenuItem::COPY => MenuItem::role(MenuRole::Copy),
                    other => MenuItem::new(other),
                };
                let entry = match label {
                    Some(label) => entry.label(label.to_string()),
                    None => entry,
                };
                entry.on_select(chosen)
            })
            .collect();
        drop(popup_menu_at(menu, e.page_position));
    })
}

/// A link's URL and title, borrowed from its document.
type LinkRef<'a> = (&'a str, Option<&'a str>);

/// A link's hint on an image in the link: a child of the image, which
/// takes the link's press and is the hint's anchor (an image takes no
/// children but its tooltip, which this is, as `Tooltip` is an element's).
struct LinkImageHint(nsh_core::element::Overlay);

impl IntoTooltip for LinkImageHint {
    fn apply_tooltip(self, node: &mut nsh_core::element::ElNode) {
        nsh_core::element::__hint_tooltip(node, self.0.into_element());
    }
}

/// Where an image is laid out.
#[derive(Debug, Clone, Copy)]
enum ImageFlow {
    /// On its own: a block.
    Block,
    /// In text whose lines are this tall.
    Inline(f32),
}

/// Text `t` aligned by `align` (a paragraph's, a heading's).
fn aligned(t: Text, align: ColumnAlign) -> Text {
    match align {
        ColumnAlign::Center => t.text_center(),
        ColumnAlign::Right => t.text_right(),
        ColumnAlign::Left => t.text_left(),
        ColumnAlign::None => t,
    }
}

/// The image of content that is one image and nothing else, with its link
/// (URL and title) if it is in one: shown as a block. Several share the
/// text's lines, as in a browser.
fn lone_image(content: &[Inline]) -> Option<(&Image, Option<LinkRef<'_>>)> {
    match content {
        [Inline::Image(image)] => Some((image, None)),
        [
            Inline::Link {
                url,
                title,
                content,
            },
        ] => {
            let (image, inner) = lone_image(content)?;
            Some((image, inner.or(Some((url.as_str(), title.as_deref())))))
        }
        _ => None,
    }
}

#[module]
impl TextView {
    /// Markdown `markdown` read into a document, as the `markdown` prop
    /// reads it (with `options` and `extensions`).
    pub fn parse(
        markdown: String,
        options: Option<MarkdownOptions>,
        extensions: Option<Vec<MarkdownExtension>>,
    ) -> Document {
        let options = options.unwrap_or_default();
        let extensions = extensions.unwrap_or_default();
        if !options.streaming
            && let Some(cached) = super::cache::get(&markdown, options, &extensions)
        {
            return cached.document();
        }
        Parser::new()
            .options(options)
            .extensions(extensions)
            .markdown(&markdown)
    }

    /// HTML `html` read into a document, as the `html` prop reads it.
    pub fn parse_html(html: String, extensions: Option<Vec<MarkdownExtension>>) -> Document {
        Parser::new()
            .extensions(extensions.unwrap_or_default())
            .html(&html)
    }

    /// The text of `document` without markup (what copying a whole reply
    /// gives): blocks separated by blank lines, list items and table rows
    /// by line breaks, cells by tabs.
    pub fn plain_text(document: Document) -> String {
        document.plain_text()
    }
}

/// Lines that stand out more than the theme's borders (quotes' and
/// rules'): the text's color, faint.
fn strong_border() -> AdaptiveColor {
    theme().foreground.opacity(0.15)
}

/// Code in text: monospace, smaller, on a rounded background (the text's
/// color, faint, so it shows on any surface).
fn code_span(span: Text) -> Text {
    span.font_family(mono_font)
        .text_size(px(CODE_SIZE))
        .bg(move || theme().foreground.opacity(0.06))
        .rounded(px(4.0))
}

/// The color of an alert of kind `alert`: GitHub's alert colors (shadcn's
/// tokens have no status colors), a caution the theme's `destructive`.
fn alert_color(alert: Alert) -> AdaptiveColor {
    match alert {
        Alert::Note => AdaptiveColor::rgb(0x0969da, 0x4493f8),
        Alert::Tip => AdaptiveColor::rgb(0x1a7f37, 0x3fb950),
        Alert::Important => AdaptiveColor::rgb(0x8250df, 0xab7df8),
        Alert::Warning => AdaptiveColor::rgb(0x9a6700, 0xd29922),
        Alert::Caution => theme().destructive,
    }
}

/// Search matches' background (the `Editor`'s amber), at 25%, the
/// current one's at 55%.
const SEARCH_MATCH: AdaptiveColor = AdaptiveColor::rgb(0xfbbf24, 0xd97706);

fn search_background(current: bool) -> AdaptiveColor {
    SEARCH_MATCH.opacity(if current { 0.55 } else { 0.25 })
}

/// Highlighted text's background, at 40% (`==text==`, `<mark>`): a
/// marker's yellow.
const HIGHLIGHT: AdaptiveColor = AdaptiveColor::rgb(0xfde047, 0xca8a04);

/// The theme's monospaced font (`font-mono`), else the system's.
fn mono_font() -> SharedString {
    theme()
        .font_mono
        .clone()
        .unwrap_or_else(|| SharedString::from("monospace"))
}

// The reading typography (sizes in points), after Allsum's documents.

/// The text's size.
const BODY_SIZE: f32 = 15.0;
/// The text's line height, a multiple of its size.
const BODY_LINE: f32 = 1.7;
/// The size of code.
const CODE_SIZE: f32 = 13.0;
/// The line height of code blocks, a multiple of [`CODE_SIZE`].
const CODE_LINE: f32 = 1.6;
/// How many Cells each of `table`'s columns takes in a terminal: its
/// widest cell's widest line (`cells` measures one), at least one; a
/// spanning cell widens its last column by what its columns and the rules
/// between them lack.
fn column_cells(table: &Table, cells: impl Fn(&str) -> usize) -> Vec<usize> {
    let columns = table.columns().max(1);
    let mut widths = vec![1; columns];
    let mut spans = Vec::new();
    for row in std::iter::once(&table.head).chain(&table.rows) {
        let mut col = 0;
        for cell in row {
            if col >= columns {
                break;
            }
            let span = cell.span().min(columns - col);
            let mut text = String::new();
            super::document::inline_text(&cell.content, &mut text);
            let width = text.lines().map(&cells).max().unwrap_or(0);
            match span {
                1 => widths[col] = widths[col].max(width),
                _ => spans.push((col, span, width)),
            }
            col += span;
        }
    }
    for (col, span, width) in spans {
        let has = widths[col..col + span].iter().sum::<usize>() + 3 * (span - 1);
        if width > has {
            widths[col + span - 1] += width - has;
        }
    }
    widths
}

/// The narrowest a terminal's table narrows a column to: 6 Cells.
const MIN_COLUMN: usize = 6;

/// `natural`'s column widths fitted to `room` Cells (none yet: as they
/// are): the widest column narrowed a Cell at a time, its cells wrapping,
/// until the table and its rules (a `│` before each column and after the
/// last, a Cell each side in each) fit or every column is down to
/// [`MIN_COLUMN`], when it scrolls.
fn fit_columns(natural: &[usize], room: usize) -> Vec<usize> {
    let mut widths = natural.to_vec();
    if room == 0 {
        return widths;
    }
    let budget = room.saturating_sub(3 * widths.len() + 1);
    while widths.iter().sum::<usize>() > budget {
        let widest = widths
            .iter()
            .enumerate()
            .filter(|(_, w)| **w > MIN_COLUMN)
            .max_by_key(|(i, w)| (**w, std::cmp::Reverse(*i)))
            .map(|(i, _)| i);
        let Some(i) = widest else {
            break;
        };
        widths[i] -= 1;
    }
    widths
}

/// A table's rule in a terminal across columns `widths` Cells wide, each
/// padded a Cell on both sides: `ends[0]`, `ends[1]` between two columns,
/// `ends[2]`.
fn table_rule(widths: &[usize], ends: [char; 3]) -> String {
    let mut line = String::from(ends[0]);
    for (i, w) in widths.iter().enumerate() {
        if i > 0 {
            line.push(ends[1]);
        }
        line.extend(std::iter::repeat_n('─', w + 2));
    }
    line.push(ends[2]);
    line
}

/// `content` in a terminal's band: a Cell of padding each side, no rows,
/// as wide as `content` up to the text's width, from the text's left
/// edge (not stretched, so it does not reach across the padding of a card
/// around the document, as a band of its own would).
fn terminal_band(content: impl IntoElement) -> View {
    view()
        .flex_none()
        .max_w(relative(1.0))
        .px(crate::terminal::cell_width())
        .child(content)
}

/// The last of `blocks` (those before one) that shows: in a terminal, not
/// one it leaves out ([`blank_in_terminal`]).
fn shown_before<'a>(blocks: impl DoubleEndedIterator<Item = &'a Block>) -> Option<&'a Block> {
    let terminal = is_terminal();
    blocks.rev().find(|b| !terminal || !blank_in_terminal(b))
}

/// Whether a terminal leaves `block` out, its row and the blank row
/// before it with it: a rule, as the blank row between the blocks around
/// it is the break. Images show, with alt text or without: the terminal
/// draws the picture.
fn blank_in_terminal(block: &Block) -> bool {
    matches!(block, Block::Rule)
}

/// A browser's list markers by depth: disc, circle, square.
fn bullet(depth: u8) -> &'static str {
    match depth {
        0 => "•",
        1 => "◦",
        _ => "▪",
    }
}

/// The size of footnotes' text.
const SMALL_SIZE: f32 = 13.0;
/// The size of tables' text.
const TABLE_SIZE: f32 = 14.0;
/// The line height of tables' text, a multiple of [`TABLE_SIZE`].
const TABLE_LINE: f32 = 1.55;
/// The space between blocks (0.75em).
const BLOCK_GAP: f32 = BODY_SIZE * 0.75;
/// The space between list items (0.25em).
const ITEM_GAP: f32 = BODY_SIZE * 0.25;
/// The indent of list items, their markers in it (1.4em).
const LIST_INDENT: f32 = BODY_SIZE * 1.4;
/// Extra leading indent per decimal digit past single-digit ordered markers
/// (0.7em), keeping wide numbers inside the item's indent so clipping
/// ancestors (such as scroll views or overflow-hidden containers) do not clip
/// their leading digits.
const ORDERED_DIGIT_STEP: f32 = BODY_SIZE * 0.7;
/// Gap between a list marker and its item's content.
const MARKER_GAP: f32 = 6.0;
/// Minimum width of the box a list marker is right-aligned in before content.
const MARKER_BOX: f32 = BODY_SIZE * 3.0;

#[derive(Clone, Copy)]
enum ListIndent {
    Static(f32),
    Reactive(Memo<f32>),
}

fn decimal_digits(mut n: usize) -> usize {
    let mut digits = 1;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}

fn list_indent(ordered: bool, start: u32, total: usize) -> f32 {
    if !ordered {
        return LIST_INDENT;
    }
    let last = (start as usize).saturating_add(total.saturating_sub(1));
    let extra = decimal_digits(last).saturating_sub(1);
    LIST_INDENT + extra as f32 * ORDERED_DIGIT_STEP
}
/// The size of a task item's box.
const TASK_BOX: f32 = 15.0;
/// The size of an alert's icon.
const ALERT_ICON: f32 = 16.0;

/// A grid of one cell per column can keep the same positioned cell nodes.
fn regular_table_shape(block: &Block) -> Option<(usize, Vec<ColumnAlign>)> {
    let Block::Table(table) = block else {
        return None;
    };
    let n = table.head.len();
    (n > 0
        && table.align.len() <= n
        && std::iter::once(&table.head)
            .chain(&table.rows)
            .all(|row| row.len() == n && row.iter().all(|c| c.span() == 1)))
    .then(|| (n, table.align.clone()))
}

/// Each column at least its floor, and the spare width shared out in
/// proportion to its estimated content width ([`column_width`]). The
/// shares are flexible (`fr`), not `auto`: an `auto` maximum is the cells'
/// measured max-content, so the cell being written (or a text measured
/// again in a later layout round of the same commit) would move every
/// column and re-place every cell of every row. These tracks change only
/// when the estimates do.
fn grid_tracks(floors: &[f32], widths: &[f32]) -> SharedString {
    if floors.is_empty() {
        return SharedString::from("");
    }
    // `Part::TableGrid` draws a 1 pt left border (`border_l_1`), so its
    // content box is 1 pt narrower than its `min_w` (`rems(floors.sum())`).
    // Reserve that 1 pt out of the track floors (and floor to 0.01 pt
    // instead of rounding up) so the tracks never push the grid 1 pt past
    // its own `min_w` and spuriously overflow `Part::TableScroll`.
    let share = 1.0 / floors.len() as f32;
    floors
        .iter()
        .zip(widths)
        .map(|(f, w)| {
            let floor =
                (((*f * nsh_core::geometry::REM_SIZE.0 - share).max(0.0)) * 100.0).floor() / 100.0;
            format!("minmax({floor:.2}px, {:.2}fr)", w.max(*f).max(1.0))
        })
        .collect::<Vec<_>>()
        .join(" ")
        .into()
}

#[derive(Clone, PartialEq)]
struct GridRow {
    index: usize,
    cells: Rc<[super::TableCell]>,
    // The document's last row, whose last cell the caret follows.
    tail: bool,
    // Column floors through this row, so replacing even the widest last
    // cell restores the right minimum without measuring earlier cells.
    floors: Rc<[f32]>,
    // Estimated content widths through this row ([`column_width`]), the
    // columns' shares of the spare width.
    widths: Rc<[f32]>,
}

/// Rows per grid block of a streaming table.
const GRID_CHUNK: usize = 32;

#[derive(Clone, PartialEq)]
struct GridChunk {
    index: usize,
    rows: Vec<GridRow>,
}

#[derive(Default)]
struct GridRowCache(Vec<GridRow>);

impl GridRowCache {
    fn update(&mut self, table: &Table, columns: usize, last: bool) -> Vec<GridRow> {
        let rows = std::iter::once(&table.head).chain(&table.rows);
        let same = self
            .0
            .iter()
            .zip(rows.clone())
            .take_while(|(old, row)| old.cells.as_ref() == row.as_slice())
            .count();
        self.0.truncate(same);
        for (index, cells) in rows.enumerate().skip(same) {
            let (mut floors, mut widths) = self.0.last().map_or_else(
                || (vec![0.0; columns], vec![0.0; columns]),
                |r| (r.floors.to_vec(), r.widths.to_vec()),
            );
            for ((floor, width), cell) in floors.iter_mut().zip(&mut widths).zip(cells) {
                *floor = floor.max(column_floor(std::iter::once(cell)));
                *width = width.max(column_width(std::iter::once(cell)));
            }
            self.0.push(GridRow {
                index,
                cells: cells.clone().into(),
                tail: false,
                floors: floors.into(),
                widths: widths.into(),
            });
        }
        // Cells can compare equal while the table stops being last (or
        // shrinks): the document's last row changes independently of them.
        let n = self.0.len();
        for (i, r) in self.0.iter_mut().enumerate() {
            r.tail = last && i + 1 == n;
        }
        self.0.clone()
    }
}

#[derive(Clone)]
struct ListRow {
    index: usize,
    item: Rc<ListItem>,
    // The last item of the document's last block, which the caret and a
    // fading tail follow.
    tail: bool,
}

/// By pointer: the cache keeps an unchanged item's allocation, so another
/// allocation is a changed item.
impl PartialEq for ListRow {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.tail == other.tail && Rc::ptr_eq(&self.item, &other.item)
    }
}

/// The items of a streaming list, an unchanged one keeping its allocation.
#[derive(Default)]
struct ListItemCache(Vec<ListRow>);

impl ListItemCache {
    fn update(&mut self, items: &[ListItem], last: bool) -> Vec<ListRow> {
        let same = self
            .0
            .iter()
            .zip(items)
            .take_while(|(old, item)| *old.item == **item)
            .count();
        self.0.truncate(same);
        self.0.extend(
            items
                .iter()
                .enumerate()
                .skip(same)
                .map(|(index, item)| ListRow {
                    index,
                    item: Rc::new(item.clone()),
                    tail: false,
                }),
        );
        let n = self.0.len();
        for (i, r) in self.0.iter_mut().enumerate() {
            r.tail = last && i + 1 == n;
        }
        self.0.clone()
    }
}

/// A block of the top level, as its row gets it.
#[derive(Clone)]
struct Row {
    /// Where it is among the blocks.
    index: usize,
    /// The tasks before this row, including those in closed disclosures.
    tasks_before: u32,
    block: SharedBlock,
    /// What comes before it: a heading's room above it.
    before: Before,
    /// Whether it is the last block, which the caret follows.
    last: bool,
}

/// Rows compare their blocks by pointer: a block is never changed once
/// shared, so another allocation is another block (`TextView`'s `rows`
/// hands a block read again the allocation of the equal one it replaces).
/// The streamed block, new with every token, is not compared in depth
/// again.
impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
            && self.tasks_before == other.tasks_before
            && SharedBlock::ptr_eq(&self.block, &other.block)
            && self.before == other.before
            && self.last == other.last
    }
}

/// The footnotes of a `TextView`'s document, compared by pointer: the
/// view keeps the earlier allocation while they read the same.
#[derive(Clone, Default)]
struct Footnotes {
    notes: Rc<[Footnote]>,
    /// The document has had a link (told on iOS and Android).
    links: bool,
}

impl PartialEq for Footnotes {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.notes, &other.notes) && self.links == other.links
    }
}

/// Key for an `Each` row in [`TextView`]: position and block kind, avoiding a
/// heap allocation for every built-in block variant.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BlockKey {
    index: usize,
    kind: BlockKindKey,
}

/// Discriminant of a [`Block`]'s kind for [`BlockKey`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum BlockKindKey {
    Paragraph,
    Heading,
    Blockquote,
    List,
    CodeBlock,
    Math,
    Table,
    Rule,
    Details,
    Custom(Box<str>),
}

impl BlockKey {
    /// Key for `block` at `index`.
    fn of(index: usize, block: &Block) -> Self {
        let kind = match block {
            Block::Paragraph { .. } => BlockKindKey::Paragraph,
            Block::Heading { .. } => BlockKindKey::Heading,
            Block::Blockquote { .. } => BlockKindKey::Blockquote,
            Block::List { .. } => BlockKindKey::List,
            Block::CodeBlock(_) => BlockKindKey::CodeBlock,
            Block::Math { .. } => BlockKindKey::Math,
            Block::Table(_) => BlockKindKey::Table,
            Block::Rule => BlockKindKey::Rule,
            Block::Details { .. } => BlockKindKey::Details,
            Block::Custom(node) => BlockKindKey::Custom(Box::from(node.name.as_str())),
        };
        Self { index, kind }
    }
}

/// A name alone could intercept an app's own node before its renderer.
fn marked_span_part(node: &CustomNode) -> Option<Part> {
    let part = match node.name.as_str() {
        MARKED_CODE => Part::Code,
        MARKED_KEYBOARD => Part::Keyboard,
        _ => return None,
    };
    node.content
        .iter()
        .any(|part| matches!(part, Inline::SearchMatch { .. }))
        .then_some(part)
}

/// Inlines whose rendered copy is exactly their document text.
fn copyable_inlines(inlines: &[Inline]) -> bool {
    inlines.iter().all(|inline| match inline {
        Inline::Text { .. } | Inline::Code { .. } | Inline::Keyboard { .. } | Inline::Break => true,
        Inline::Strong { content }
        | Inline::Emphasis { content }
        | Inline::Strikethrough { content }
        | Inline::Underline { content }
        | Inline::Highlight { content, .. }
        | Inline::SearchMatch { content, .. }
        | Inline::TextStyle { content, .. }
        | Inline::Superscript { content }
        | Inline::Subscript { content }
        | Inline::Small { content } => copyable_inlines(content),
        Inline::Custom(node) if marked_span_part(node).is_some() => copyable_inlines(&node.content),
        _ => false,
    })
}

/// How many items of a long list wait in one run.
const RUN: usize = 16;

/// The runs of a long list (`Cx::deferred_list`) a row has shown, by their
/// first item: made with the row, outside its renders, so a render again
/// (a theme, a prop) keeps the rows a scroll brought in.
#[derive(Clone)]
struct ShownRuns {
    owner: Owner,
    runs: Rc<std::cell::RefCell<std::collections::HashMap<usize, Signal<bool>>>>,
}

impl Default for ShownRuns {
    fn default() -> Self {
        Self {
            owner: Owner::current(),
            runs: Rc::default(),
        }
    }
}

impl ShownRuns {
    /// Whether the run from item `from` is shown, made in the row's scope.
    fn run(&self, from: usize) -> Signal<bool> {
        *self
            .runs
            .borrow_mut()
            .entry(from)
            .or_insert_with(|| self.owner.run(|| signal(false)))
    }

    /// Shows the run from item `from` at the next frame, not in the render
    /// that asks: a task of the row's, so it outlives the probe that asked.
    fn show(&self, from: usize) {
        let run = self.run(from);
        self.owner.run(|| {
            request_animation_frame(move |_| run.set(true));
        });
    }
}

/// What comes before a block in its column, for the room above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    /// Nothing: the block is the first.
    Nothing,
    /// A heading.
    Heading,
    /// Another block.
    Block,
    /// An alert (another block).
    Alert,
}

impl Before {
    fn of(block: Option<&Block>) -> Self {
        match block {
            None => Self::Nothing,
            Some(Block::Heading { .. }) => Self::Heading,
            Some(Block::Blockquote { alert: Some(_), .. }) => Self::Alert,
            Some(_) => Self::Block,
        }
    }
}

/// A heading level's typography.
struct Heading {
    size: f32,
    /// The line height, a multiple of the size.
    line: f32,
    /// The letter spacing, in ems.
    tracking: f32,
    /// The room above it after a block, in ems.
    above: f32,
}

impl Heading {
    fn of(level: u8) -> Self {
        match level {
            1 => Self {
                size: 27.0,
                line: 1.25,
                tracking: -0.02,
                above: 1.1,
            },
            2 => Self {
                size: 20.0,
                line: 1.35,
                tracking: -0.012,
                above: 1.6,
            },
            3 => Self {
                size: 17.0,
                line: 1.35,
                tracking: -0.012,
                above: 1.4,
            },
            _ => Self {
                size: BODY_SIZE,
                line: 1.35,
                tracking: -0.012,
                above: 1.4,
            },
        }
    }

    /// Its top margin: its room above it less the column's gap (none
    /// first, less after another heading).
    fn margin_top(&self, before: Before) -> f32 {
        let above = match before {
            Before::Nothing => return 0.0,
            Before::Heading => 0.6,
            Before::Block | Before::Alert => self.above,
        };
        (self.size * above - BLOCK_GAP).max(0.0)
    }
}

/// Marking changes inlines, not block positions. Follow the same key as
/// `blocks` and `list_rows` in the document before marking.
fn source_table<'a>(doc: &'a Parsed, key: &str) -> Option<&'a Table> {
    let mut path = key.split('.');
    let root = path.next()?;
    let mut path = path.map(str::parse::<usize>);
    let mut block: &Block = if let Some(number) = root.strip_prefix('f') {
        let index = number.parse::<u32>().ok()?;
        let note = doc.footnotes.iter().find(|note| note.index == index)?;
        note.children.get(path.next()?.ok()?)?
    } else {
        doc.blocks.get(root.parse::<usize>().ok()?)?
    };
    while let Some(index) = path.next() {
        let index = index.ok()?;
        block = match block {
            Block::Blockquote { children, .. }
            | Block::Details { children, .. }
            | Block::Custom(CustomNode { children, .. }) => children.get(index)?,
            Block::List { items, .. } => items.get(index)?.children.get(path.next()?.ok()?)?,
            _ => return None,
        };
    }
    match block {
        Block::Table(table) => Some(table),
        _ => None,
    }
}

/// The width in rems below which a table column stops shrinking (and the
/// table scrolls): about half its content, so long text wraps to two lines
/// or so, clamped to 10 to 30 rems so a huge column cannot push the scroll
/// threshold arbitrarily far; a narrower column keeps its content width
/// plus room for the cells' padding, so it never wraps. The content is
/// estimated from the cells' text, as text is measured on the platforms.
fn column_floor<'a>(cells: impl Iterator<Item = &'a super::TableCell>) -> f32 {
    const MIN: f32 = 10.0;
    const MAX: f32 = 30.0;
    const PADDING: f32 = 2.0;
    let content = column_content(cells);
    (content + PADDING).min((content / 2.0).clamp(MIN, MAX))
}

/// A column's estimated width in ems when nothing wraps: its widest line
/// and the cell padding.
fn column_width<'a>(cells: impl Iterator<Item = &'a super::TableCell>) -> f32 {
    column_content(cells) + 2.0
}

fn column_content<'a>(cells: impl Iterator<Item = &'a super::TableCell>) -> f32 {
    cells
        .map(|cell| {
            let mut text = String::new();
            super::document::inline_text(&cell.content, &mut text);
            text.lines().map(text_width).fold(0.0, f32::max)
        })
        .fold(0.0, f32::max)
}

/// The width of `line` in ems, estimated: wide (East Asian) characters
/// are an em, spaces a third, the rest a little over half.
fn text_width(line: &str) -> f32 {
    line.chars()
        .map(|c| match c as u32 {
            0x20 => 0.3,
            0x1100..=0x115f
            | 0x2e80..=0xa4cf
            | 0xac00..=0xd7a3
            | 0xf900..=0xfaff
            | 0xfe30..=0xfe4f
            | 0xff00..=0xff60
            | 0xffe0..=0xffe6
            | 0x1f300..=0x1faff
            | 0x20000..=0x3fffd => 1.0,
            _ => 0.6,
        })
        .sum()
}

/// The built-in copy action's icon (the gallery's copy glyph), which fades
/// and shrinks away as a check springs in once `done` goes to 1.
fn copy_icon(done: &AnimatedValue) -> AnyElement {
    let muted = theme().muted_foreground;
    let ok = theme().foreground;
    // The gallery's copy and check glyphs, drawn on a 20 unit grid scaled
    // to the icon's 14 pt.
    const K: f32 = 14.0 / 20.0;
    let polyline = |painter: Painter, points: &[f32]| {
        let mut painter = painter.begin_path().move_to(points[0] * K, points[1] * K);
        for p in points[2..].chunks(2) {
            painter = painter.line_to(p[0] * K, p[1] * K);
        }
        painter.stroke()
    };
    let pen = |painter: Painter, c| {
        painter
            .stroke_style(c)
            .line_width(1.6 * K)
            .line_cap(nsh_core::canvas::LineCap::Round)
            .line_join(nsh_core::canvas::LineJoin::Round)
    };
    let sheets = canvas(move || {
        let painter = pen(Painter::new(), color(muted))
            .begin_path()
            .round_rect(
                bounds(
                    point(px(7.0 * K), px(7.0 * K)),
                    size(px(10.0 * K), px(10.0 * K)),
                ),
                px(2.5 * K),
            )
            .stroke();
        polyline(
            painter,
            &[
                13.0, 4.5, 13.0, 4.0, 12.0, 3.0, 4.0, 3.0, 3.0, 4.0, 3.0, 12.0, 4.0, 13.0, 4.5,
                13.0,
            ],
        )
    });
    let check = canvas(move || {
        polyline(
            pen(Painter::new(), color(ok)),
            &[4.5, 10.5, 8.5, 14.0, 15.5, 6.0],
        )
    });
    let layer = |v: View| v.absolute().inset(px(0.0));
    view()
        .size(px(14.0))
        .child(
            layer(view())
                .bind_opacity(&done.interpolate(&[0.0, 1.0], &[1.0, 0.0]))
                .bind_scale(&done.interpolate(&[0.0, 1.0], &[1.0, 0.4]))
                .child(sheets.size(px(14.0))),
        )
        .child(
            layer(view())
                .bind_opacity(&done.interpolate(&[0.0, 1.0], &[0.0, 1.0]))
                .bind_scale(&done.interpolate(&[0.0, 1.0], &[0.4, 1.0]))
                .child(check.size(px(14.0))),
        )
        .into_element()
}

/// The text color that reads on background `bg`: near black on a light
/// color, near white on a dark one (by relative luminance).
fn ink_on(bg: Hsla) -> Hsla {
    let c = nsh_core::color::Rgba::from(bg);
    let lin = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b);
    if luminance > 0.18 {
        rgb(0x1f1e1c).into()
    } else {
        rgb(0xf4f3f0).into()
    }
}

/// What a streamed code block's frame is made of (`Cx::streaming_code`):
/// the frame is made again when it changes, the code's spans when the code
/// does.
#[derive(Clone, PartialEq)]
struct CodeShape {
    /// Its parts' tokens are of it: a block in another language is made
    /// again.
    language: Option<String>,
    wrap: bool,
    /// Whether it is the last block, which the caret follows.
    last: bool,
}

/// A top-level code block the built-in highlighter colors, with its tokens.
/// Compared by the tokens' pointer: the cache hands out the same ones for the
/// same code and new ones for code that changed.
#[derive(Clone)]
struct StreamedCode {
    shape: CodeShape,
    tokens: super::highlight::SharedTokens,
    /// Whether these are all of them: the rest come later.
    all: bool,
}

impl PartialEq for StreamedCode {
    fn eq(&self, other: &Self) -> bool {
        self.shape == other.shape && std::sync::Arc::ptr_eq(&self.tokens, &other.tokens)
    }
}

impl StreamedCode {
    fn of(row: &Row, later: &HighlightedLater) -> Option<Self> {
        let Block::CodeBlock(code) = &*row.block else {
            return None;
        };
        // The app's annotated content shows in place of the tokens.
        if !code.content.is_empty() {
            return None;
        }
        let (tokens, all) = later.tokens(code)?;
        Some(Self {
            tokens,
            all,
            shape: CodeShape {
                language: code.language.clone(),
                wrap: code.wrap,
                last: row.last,
            },
        })
    }
}

/// `style`, the app's of a code block's code, for one of its texts: no
/// padding where the code goes on in the text `above` or `below`, and then
/// as wide as its longest line.
fn joined(style: &Style, above: bool, below: bool) -> Style {
    if !above && !below {
        return style.clone();
    }
    let edges = [
        above.then_some((StyleKey::PaddingTop, StyleValue::Number(0.0))),
        below.then_some((StyleKey::PaddingBottom, StyleValue::Number(0.0))),
    ];
    with(style, edges.into_iter().flatten().chain(WIDEST))
}

/// As wide as the longest line, whatever room there is.
const WIDEST: [(StyleKey, StyleValue); 1] = [(StyleKey::Width, StyleValue::Str("max-content"))];

/// `style` with `values` over it.
fn with(style: &Style, values: impl IntoIterator<Item = (StyleKey, StyleValue<'static>)>) -> Style {
    let values = values.into_iter().filter_map(|(key, value)| {
        let value = key.parse_value(value).ok()?;
        Some(StyleDecl::Set(key, value))
    });
    style.then(&Style::from_decls(values))
}

/// `code`, one of the texts of a streamed code block, with the caret after
/// it while it is the `last`.
fn caret_in_last(code: Text, caret: Option<Slot>, last: impl Fn() -> bool + 'static) -> Text {
    if caret.is_none() {
        return code;
    }
    code.child(when(last, move || text("").slot(caret, |s| s)))
}

/// A code block's annotated `content`, when it has one whose plain text is
/// its `code` (what copying takes): other content would show one text and
/// copy another, so it is ignored with a warning.
fn annotated(code: &CodeBlock) -> Option<&[Inline]> {
    if code.content.is_empty() {
        return None;
    }
    let mut plain = String::new();
    super::document::inline_text(&code.content, &mut plain);
    if plain == code.code {
        Some(&code.content)
    } else {
        log::warn!("TextView: a code block's content does not spell its code; showing the code");
        None
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::geometry::Points;

    use super::*;

    #[test]
    fn marked_spans_stay_copyable_but_custom_nodes_of_the_same_names_do_not() {
        use crate::text_view::search::mark;

        let doc = Document::new(vec![Block::paragraph(vec![
            Inline::Code { code: "abc".into() },
            Inline::Keyboard { text: "def".into() },
            Inline::Custom(CustomNode::new(MARKED_CODE).with_text("abc")),
            Inline::Custom(CustomNode::new(MARKED_KEYBOARD).with_text("def")),
        ])])
        .into();
        for custom in [false, true] {
            let shown = mark(&doc, &[TextViewRange::new(1, 11)], None, custom);
            let Block::Paragraph { content, .. } = &*shown.blocks[0] else {
                panic!()
            };
            assert!(copyable_inlines(&content[..2]));
            assert!(!copyable_inlines(&content[2..3]));
            assert!(!copyable_inlines(&content[3..]));
        }
    }

    #[test]
    fn context_menu_link_schemes() {
        let mut item = TextViewMenuItem::new("custom");
        assert!(item.visible_for(None));
        assert!(!TextViewMenuItem::new("openLink").visible_for(None));
        assert!(TextViewMenuItem::new("copyLink").visible_for(Some("#heading")));
        item.link_schemes = Some(vec!["path".into(), "file".into(), "app+doc".into()]);
        assert!(!item.visible_for(None));
        for url in [
            "docs/a.md",
            "src/main.rs:42",
            "/tmp/a",
            r"C:\a",
            "D:/a",
            "FILE:///a",
            "app+doc:1",
        ] {
            assert!(item.visible_for(Some(url)), "{url}");
        }
        for url in [
            "",
            " #heading",
            "?q=1",
            "https://x",
            "mailto:a",
            "data:text",
            "app+doc2:x",
            "path:x",
        ] {
            assert!(!item.visible_for(Some(url)), "{url}");
        }
        item.link_schemes = Some(vec![]);
        assert!(!item.visible_for(Some("docs/a.md")));
    }

    #[test]
    fn streaming_table_retains_completed_cells_and_restores_column_floors() {
        let cell =
            |text: &str| super::super::TableCell::new(vec![Inline::Text { text: text.into() }]);
        let mut table = Table {
            head: vec![cell("H")],
            rows: vec![vec![cell("a")]],
            ..Default::default()
        };
        let mut cache = GridRowCache::default();
        let initial = cache.update(&table, 1, true);
        table.rows.push(vec![cell(&"宽".repeat(40))]);
        let wider = cache.update(&table, 1, true);
        assert!(Rc::ptr_eq(&initial[1].cells, &wider[1].cells));
        assert!(wider[2].floors[0] > initial[1].floors[0]);
        table.rows[1] = vec![cell("")];
        let narrower = cache.update(&table, 1, true);
        assert!(Rc::ptr_eq(&initial[1].cells, &narrower[1].cells));
        assert_eq!(narrower[2].floors, initial[1].floors);
        assert_eq!(narrower[2].widths, initial[1].widths);
        table.rows.clear();
        let truncated = cache.update(&table, 1, true);
        assert_eq!(truncated.len(), 1);
        assert!(Rc::ptr_eq(&initial[0].cells, &truncated[0].cells));
    }

    #[test]
    fn table_tracks_share_the_spare_width_by_estimated_content() {
        // Flexible shares, so measuring a cell again cannot move a column;
        // 1 pt is reserved across the floors for `TableGrid`'s left border.
        assert_eq!(
            grid_tracks(&[10.0, 4.0], &[24.0, 0.5]),
            "minmax(159.50px, 24.00fr) minmax(63.50px, 4.00fr)"
        );
    }

    fn image(src: &str) -> Inline {
        Inline::Image(Image::new(src))
    }

    #[test]
    fn a_terminals_table_columns_are_their_widest_cells_and_spans_widen_the_last() {
        let cell = |t: &str| super::super::TableCell::new(vec![Inline::Text { text: t.into() }]);
        let mut wide = cell("A cell spanning both");
        wide.colspan = Some(2);
        let table = Table {
            head: vec![cell("Platform"), cell("Views")],
            rows: vec![vec![cell("iOS"), cell("UIKit")], vec![wide]],
            ..Table::default()
        };
        let widths = column_cells(&table, |l| l.chars().count());
        // "Platform" 8; "Views" 5, widened so the span's 20 fit 8 + 3 + 9.
        assert_eq!(widths, vec![8, 9]);
        assert_eq!(table_rule(&[2, 1], ['┌', '┬', '┐']), "┌────┬───┐");
    }

    #[test]
    fn an_image_that_is_all_of_its_content_is_a_block() {
        let link = |content| Inline::Link {
            url: "https://x.y".into(),
            title: Some("X".into()),
            content,
        };
        let found = |content: &[Inline]| {
            lone_image(content).map(|(i, l)| {
                let l = l.map(|(url, title)| (url.to_owned(), title.map(str::to_owned)));
                (i.src.clone(), l)
            })
        };
        assert_eq!(found(&[image("a.png")]), Some(("a.png".into(), None)));
        // The link's title too: the image's hint shows it.
        let x = Some(("https://x.y".to_owned(), Some("X".to_owned())));
        assert_eq!(
            found(&[link(vec![image("b.png")])]),
            Some(("b.png".into(), x))
        );
        // Several, or one with text beside it, even a space, are in lines.
        assert_eq!(found(&[image("a.png"), link(vec![image("b.png")])]), None);
        assert_eq!(found(&[image("a.png"), Inline::text(" ")]), None);
        assert_eq!(
            found(&[link(vec![image("a.png"), Inline::text("x")])]),
            None
        );
        assert_eq!(found(&[]), None);
    }

    /// An inline image as tall as its line or less is centered on it; a
    /// taller one (a 300pt picture after a `<br>`) is not moved down half
    /// its height, which left a blank as tall above it.
    #[test]
    fn a_tall_inline_image_is_not_moved_down_half_its_height() {
        let line = 25.5;
        let em = line / 1.7;
        let close = |a: Points, b: f32| (a.0 - b).abs() < 1e-3;
        assert!(close(inline_image_shift(px(10.0), line), 5.0 - 0.35 * em));
        let at_line = 12.75 - 0.35 * em;
        assert!(close(inline_image_shift(px(line), line), at_line));
        assert!(close(inline_image_shift(px(300.0), line), at_line));
    }

    /// An email's `cid:` / `mid:` parts never load: their images show
    /// their alt text instead of a blank box their size.
    #[test]
    fn email_part_images_are_not_loadable() {
        assert!(!loadable("cid:logo@example.com"));
        assert!(!loadable(" CID:logo"));
        assert!(!loadable("mid:a@b/c"));
        assert!(loadable("https://example.com/a.png"));
        assert!(loadable("data:image/png;base64,AAAA"));
        assert!(loadable("images/cid.png"));
    }

    /// Render props take closures of the value they render, events their
    /// data, as the setters of other props take their values (built, not
    /// run: an element is made in a component's reactive scope; the core's
    /// tests render a render prop set so).
    #[test]
    fn builds_with_render_closures_and_listeners() {
        let _build = || {
            text_view()
                .markdown("# Title")
                .selectable(true)
                .render_image(
                    |InContext(image, _): &InContext<Image, TextViewImageContext>| {
                        text(image.alt.clone())
                    },
                )
                .render_code_block(|code: &CodeBlock| text(code.code.clone()))
                .on_link_press(|_event: &TextViewLinkPressEvent| {})
                .into_element()
        };
    }

    #[test]
    fn block_key_distinguishes_every_variant_and_custom_name() {
        use std::hash::{DefaultHasher, Hash, Hasher};

        let hash_of = |key: &BlockKey| {
            let mut hasher = DefaultHasher::new();
            key.hash(&mut hasher);
            hasher.finish()
        };

        let blocks = [
            Block::paragraph(vec![Inline::text("p")]),
            Block::Heading {
                level: 1,
                content: vec![Inline::text("h1")],
                anchor: None,
                align: ColumnAlign::None,
            },
            Block::Blockquote {
                children: Vec::new(),
                alert: None,
            },
            Block::List {
                ordered: false,
                start: 1,
                loose: false,
                items: Vec::new(),
            },
            Block::CodeBlock(CodeBlock::new(Some("rust".into()), "fn main() {}")),
            Block::Math { tex: "x^2".into() },
            Block::Table(Table::default()),
            Block::Rule,
            Block::Details {
                open: false,
                summary: Vec::new(),
                children: Vec::new(),
            },
            Block::Custom(CustomNode::new("callout")),
            Block::Custom(CustomNode::new("chart")),
        ];

        // Every pair at the same index matches `Block::kind()` equality and
        // hashes identically when equal.
        for (i, a) in blocks.iter().enumerate() {
            for (j, b) in blocks.iter().enumerate() {
                let ka = BlockKey::of(3, a);
                let kb = BlockKey::of(3, b);
                assert_eq!(ka == kb, a.kind() == b.kind(), "pair ({i}, {j})");
                if ka == kb {
                    assert_eq!(hash_of(&ka), hash_of(&kb), "hash pair ({i}, {j})");
                }
            }
            // Different indices always produce distinct keys.
            assert_ne!(BlockKey::of(0, a), BlockKey::of(1, a));
        }

        // Same variant with different fields keeps the same key at the same index.
        let h2 = Block::Heading {
            level: 2,
            content: vec![Inline::text("h2")],
            anchor: Some("h2".into()),
            align: ColumnAlign::Center,
        };
        assert_eq!(BlockKey::of(1, &blocks[1]), BlockKey::of(1, &h2));
        assert_eq!(
            hash_of(&BlockKey::of(1, &blocks[1])),
            hash_of(&BlockKey::of(1, &h2))
        );

        // Same custom block name with different payloads keeps the same key.
        let callout_b = Block::Custom(CustomNode::new("callout").with_text("updated"));
        assert_eq!(BlockKey::of(2, &blocks[9]), BlockKey::of(2, &callout_b));
        assert_eq!(
            hash_of(&BlockKey::of(2, &blocks[9])),
            hash_of(&BlockKey::of(2, &callout_b))
        );

        // A custom node whose name collides with a built-in kind stays
        // distinct from the built-in block variant so row state is never shared.
        let custom_table = Block::Custom(CustomNode::new("table"));
        assert_ne!(BlockKey::of(0, &blocks[6]), BlockKey::of(0, &custom_table));
    }
}
