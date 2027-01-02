//! What a [`super::TextView`]'s ref reads of its selection
//! (`selectedText`): the text, or the selected part of the document as
//! Markdown or HTML.
//!
//! A platform reports the selected text as a copy gives it, and where it
//! starts in the copy of the whole view. That text is found again in the
//! document's own text ([`Document::plain_text`]). Compare the characters
//! other than whitespace and generated markers. To tell repeated passages
//! apart, use the start in the copied content without markers or layout
//! separators. A copy gives a typeset formula as its source
//! (`$tex$` inline, `$$\ntex\n$$` for a block, via `copyText`), an
//! un-typesettable formula as its plain TeX without delimiters, and omits
//! custom-rendered formulas without `copyText` and images, so each atom is
//! matched in the form the copy has and kept when inside the range. The
//! document is then cut to the found range, node by node, and written out;
//! a selection of all of it gives the source as it came, when it came in
//! that format.

use std::{collections::HashMap, fmt::Write as _, rc::Rc};

use nsh_core::prelude::*;

use super::document::{
    Alert, Block, ColumnAlign, CustomNode, Document, Image, ImageLength, Inline, ListItem, Table,
    TableCell,
};
use crate::mdast_parse::starts_character_reference;

/// The form [`TextViewApi::selected_text`](super::TextViewApi::selected_text)
/// gives the selection in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PropEnum)]
#[non_exhaustive]
pub enum TextSelectionFormat {
    /// The text, as a copy gives it.
    #[default]
    Plain,
    /// The selected nodes as Markdown: the source as written when all of
    /// it is selected.
    Markdown,
    /// The selected nodes as HTML: the source as written when all of it is
    /// selected.
    Html,
}

/// The options of
/// [`TextViewApi::selected_text`](super::TextViewApi::selected_text).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, JsObject)]
#[non_exhaustive]
pub struct TextSelectionOptions {
    /// The form to give it in (default `plain`).
    #[prop(default)]
    pub format: TextSelectionFormat,
}

impl TextSelectionOptions {
    /// The selection in `format`.
    pub fn format(format: TextSelectionFormat) -> Self {
        Self { format }
    }
}

/// The selection a platform last reported.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Reported {
    pub text: String,
    pub start: Option<Start>,
}

/// When a long list has not yet shown a run, each marker is part of
/// its text. Its renderer records these actual UTF-16 widths by block
/// and item. A selection keeps the snapshot from the time of the copy.
pub(super) type EmbeddedMarkers = HashMap<usize, Vec<u8>>;

/// The content position excludes generated markers and layout separators.
/// A backend that only reports the public copy offset gives a UTF-16 hint.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Start {
    Content(u32),
    WithEmbedded(u32, Rc<EmbeddedMarkers>),
    Copy(u32),
}

/// Where to look for a match in the document's plain text.
#[derive(Clone, Copy)]
enum Hint {
    Byte(usize),
    Utf16(u32),
}

/// The source the document came from.
pub(crate) enum Source {
    Markdown(String),
    Html(String),
    None,
}

/// The selection `reported` of `doc` (from `source`) in `format`.
pub(crate) fn selected(
    doc: &Document,
    source: &Source,
    reported: &Reported,
    format: TextSelectionFormat,
    custom_as_content: bool,
) -> String {
    let text = reported.text.as_str();
    if text.is_empty() || format == TextSelectionFormat::Plain {
        return text.to_owned();
    }
    let (plain, atoms, ascii) = atom_spans(doc, reported.start.as_ref());
    let content = matches!(
        reported.start,
        Some(Start::Content(_) | Start::WithEmbedded(..))
    );
    // Custom renderers can select text absent from the document. Translate
    // the UTF-16 offset only when there is a candidate to locate.
    let start = std::cell::LazyCell::new(|| ascii.or_else(|| hint(doc, reported.start.as_ref())));
    let masked = if atoms.is_empty() {
        std::borrow::Cow::Borrowed(plain.as_str())
    } else {
        let mut bytes = plain.as_bytes().to_vec();
        for (_, range) in &atoms {
            bytes[range.clone()].fill(ATOM as u8);
        }
        std::borrow::Cow::Owned(String::from_utf8(bytes).expect("ATOM is ASCII"))
    };
    // A copy has the list items' markers, which the document's text has not.
    let unmarked = without_list_markers(text);
    let has_inline = atoms.iter().any(|(kind, _)| *kind == Atom::InlineMath);
    let has_block = atoms.iter().any(|(kind, _)| *kind == Atom::BlockMath);
    let has_math = has_inline || has_block;
    let has_both_math = has_inline && has_block;
    let math_count = atoms
        .iter()
        .filter(|(kind, _)| matches!(kind, Atom::InlineMath | Atom::BlockMath))
        .count();
    let omit_images = content && atoms.iter().any(|(kind, _)| *kind == Atom::Image);
    // Try the reported position before scanning for other occurrences.
    // Plain TeX participates in the first search just like ordinary text.
    let marked = unmarked != text;
    let exact = |text: &str| {
        let trimmed = text.trim();
        if !content
            || omit_images
            || (marked && has_math)
            || trimmed.is_empty()
            || trimmed.contains([ATOM, '\u{FFFC}'])
            || (ascii.is_none() && !plain.contains(trimmed))
        {
            return None;
        }
        let Some(Hint::Byte(at)) = *start else {
            return None;
        };
        if !plain[at..].starts_with(trimmed) {
            return None;
        }
        let to = at + trimmed.len();
        Some(if has_math {
            widen(&masked, text, at, to)
        } else {
            (at, to)
        })
    };
    let find = || {
        // Only formula delimiters can be supplied by a copy without
        // appearing in the document. Check the first and last required
        // character before decoding the whole document for a miss.
        let possible = |text: &str| {
            let mut required = text
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '\u{FFFC}' && *c != '$');
            required.next().is_none_or(|c| plain.contains(c))
                && required.next_back().is_none_or(|c| plain.contains(c))
        };
        if !possible(&unmarked) {
            return None;
        }
        let max = plain.len().saturating_add(math_count.saturating_mul(4));
        let mut search = Search {
            plain: &plain,
            start: || *start,
            literal: if !marked || possible(text) {
                Matcher::new(text, max)
            } else {
                None
            },
            item: if marked {
                Matcher::new(&unmarked, max)
            } else {
                None
            },
        };
        // Preserve the copy representations' order for each reading.
        // Stop trying new forms as soon as both searches have an answer.
        if omit_images {
            search.scan(hay_for(&plain, &atoms, Some(0), Some(0), false).into_iter());
        } else {
            search.scan(shown(&plain));
        }
        let dollars = has_math && text.contains('$');
        if dollars && search.pending() {
            search.scan(hay_for(&plain, &atoms, Some(1), Some(2), false).into_iter());
        }
        if !atoms.is_empty() && search.pending() {
            search.scan(shown(&masked));
        }
        if dollars && math_count >= 2 {
            // The typesetter prunes its work using the particular needle.
            for query in [&mut search.literal, &mut search.item]
                .into_iter()
                .flatten()
            {
                if query.best.is_none()
                    && let Some(hay) = hay_for_typeset(&plain, &atoms, query.text)
                {
                    query.scan(&plain, hay.into_iter(), &search.start);
                }
            }
        }
        if dollars && has_both_math {
            for (inline, block) in [(Some(1), None), (Some(1), Some(0)), (Some(0), Some(2))] {
                if !search.pending() {
                    break;
                }
                search.scan(hay_for(&plain, &atoms, inline, block, false).into_iter());
            }
        }

        // A paragraph may start with a literal marker (`2. place`, #3284).
        // Prefer it unless the item alone is at the reported position.
        let literal = search.literal.as_ref().and_then(|m| m.result(&masked));
        let item = search.item.as_ref().and_then(|m| m.result(&masked));
        match (literal, item) {
            (None, _) => item,
            (Some((from, _)), Some((pos, _)))
                if content
                    && from != pos
                    && matches!(*start, Some(Hint::Byte(at)) if pos == at) =>
            {
                item
            }
            _ => literal,
        }
    };
    let found = exact(text)
        .or_else(|| if marked { exact(&unmarked) } else { None })
        .or_else(find);
    let Some((from, to)) = found else {
        // Not found (text the document does not have, such as custom
        // rendered content or a marker made selectable by the app): the
        // text itself, in the format.
        return match format {
            TextSelectionFormat::Html => {
                let mut out = String::from("<p>");
                escape(text, &mut out);
                out.push_str("</p>");
                out
            }
            _ => escape_markdown(text),
        };
    };
    let outside = |s: &str| s.chars().all(|c| c.is_whitespace() || c == ATOM);
    let all = outside(&masked[..from]) && outside(&masked[to..]);
    match (format, source, all) {
        (TextSelectionFormat::Markdown, Source::Markdown(s), true)
        | (TextSelectionFormat::Html, Source::Html(s), true) => return s.clone(),
        _ => {}
    }
    let part = if all {
        doc.clone()
    } else {
        cut(doc, from, to, custom_as_content)
    };
    match format {
        TextSelectionFormat::Html => to_html(&part),
        _ => to_markdown(&part),
    }
}

/// `text` (a copy) without the markers of its list items: a bullet, a
/// number or a task's box, its own text before the item's text on its line
/// and a tab after it, as a copy joins the texts of a line
/// (`view.rs` puts the marker first in the item).
fn without_list_markers(text: &str) -> std::borrow::Cow<'_, str> {
    fn marker(line: &str) -> Option<usize> {
        // `•\tItem` (a marker cell) or `• Item` (a copy's marker, #3284).
        let (cell, _) = line.split_once('\t').or_else(|| line.split_once(' '))?;
        let cell_trimmed = cell.trim_end();
        let is_marker = matches!(cell_trimmed, "•" | "◦" | "▪" | "☐" | "☑" | "✓")
            || cell_trimmed
                .strip_suffix('.')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        is_marker.then_some(cell.len() + 1)
    }
    if !text.split('\n').any(|line| marker(line).is_some()) {
        return std::borrow::Cow::Borrowed(text);
    }
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| marker(line).map_or(line, |len| &line[len..]))
        .collect();
    std::borrow::Cow::Owned(lines.join("\n"))
}

/// What [`selected`] writes in place of each byte of an atom's text in
/// `masked`.
const ATOM: char = '\u{1}';

/// The kinds of atoms: what a copy gives otherwise than their text in the
/// document ([`Document::plain_text`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Atom {
    /// A formula in text.
    InlineMath,
    /// A formula block.
    BlockMath,
    /// An image (its `alt`).
    Image,
}

type AtomSpans = Vec<(Atom, std::ops::Range<usize>)>;

/// Both the document text and the copy position follow the same walk.
/// Layout separators and omitted images occupy bytes only in the former.
trait Output {
    fn len(&self) -> usize;
    fn push_str(&mut self, text: &str);
    fn skip(&mut self, text: &str);
    fn atom(&mut self, kind: Atom, text: &str);
    fn marker(&mut self, _width: u8) {}
    fn done(&self) -> bool {
        false
    }
}

#[derive(Default)]
struct Plain {
    text: String,
    atoms: AtomSpans,
    ascii: Option<usize>,
}

impl Output for Plain {
    fn len(&self) -> usize {
        self.text.len()
    }

    fn push_str(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn skip(&mut self, text: &str) {
        // If the prefix is ASCII, only layout separators shift the byte
        // position. A boundary belongs to the next piece of text.
        if let Some(at) = &mut self.ascii
            && self.text.len() <= *at
        {
            *at = at.saturating_add(text.len());
        }
        self.text.push_str(text);
    }

    fn atom(&mut self, kind: Atom, text: &str) {
        let start = self.len();
        self.text.push_str(text);
        self.atoms.push((kind, start..self.len()));
    }
}

/// Record each atom's exact byte range, including empty atoms.
fn atom_spans(doc: &Document, start: Option<&Start>) -> (String, AtomSpans, Option<Hint>) {
    let mut out = Plain {
        ascii: match start {
            Some(Start::Content(at)) => Some(*at as usize),
            _ => None,
        },
        ..Default::default()
    };
    walk(doc, &mut out, None);
    debug_assert_eq!(out.text, doc.plain_text());
    let ascii = out.ascii.filter(|&at| {
        !out.atoms.iter().any(|(kind, _)| *kind == Atom::Image)
            && out.text.as_bytes().get(..at).is_some_and(<[u8]>::is_ascii)
    });
    (out.text, out.atoms, ascii.map(Hint::Byte))
}

struct Cursor {
    byte: usize,
    remaining: usize,
    found: bool,
}

impl Output for Cursor {
    fn len(&self) -> usize {
        self.byte
    }

    fn push_str(&mut self, text: &str) {
        // At a boundary the next text owns the position, past any
        // intervening layout separators and omitted images.
        if self.found {
            return;
        }
        if text.is_ascii() {
            self.byte += self.remaining.min(text.len());
            self.found = self.remaining < text.len();
            self.remaining = self.remaining.saturating_sub(text.len());
        } else {
            for ch in text.chars() {
                if self.remaining < ch.len_utf16() {
                    self.found = true;
                    break;
                }
                self.remaining -= ch.len_utf16();
                self.byte += ch.len_utf8();
            }
        }
    }

    fn skip(&mut self, text: &str) {
        if !self.found {
            self.byte += text.len();
        }
    }

    fn atom(&mut self, kind: Atom, text: &str) {
        if kind == Atom::Image {
            self.skip(text);
        } else {
            self.push_str(text);
        }
    }

    fn marker(&mut self, width: u8) {
        self.remaining = self.remaining.saturating_sub(usize::from(width));
    }

    fn done(&self) -> bool {
        self.found
    }
}

fn hint(doc: &Document, start: Option<&Start>) -> Option<Hint> {
    let (at, embedded) = match start? {
        Start::Copy(at) => return Some(Hint::Utf16(*at)),
        Start::Content(at) => (at, None),
        Start::WithEmbedded(at, widths) => (at, Some(widths.as_ref())),
    };
    let mut cursor = Cursor {
        byte: 0,
        remaining: *at as usize,
        found: false,
    };
    walk(doc, &mut cursor, embedded);
    Some(Hint::Byte(cursor.byte))
}

fn walk(doc: &Document, out: &mut impl Output, markers: Option<&EmbeddedMarkers>) {
    fn walk_custom(node: &CustomNode, out: &mut impl Output) {
        if !node.content.is_empty() {
            walk_inlines(&node.content, out);
        } else if !node.children.is_empty() {
            walk_blocks(&node.children, "\n\n", out);
        } else {
            out.push_str(&node.text);
        }
    }
    fn walk_inlines(list: &[Inline], out: &mut impl Output) {
        for inline in list {
            if out.done() {
                return;
            }
            match inline {
                Inline::Text { text } | Inline::Keyboard { text } => out.push_str(text),
                Inline::Code { code } => out.push_str(code),
                Inline::Math { tex } => {
                    out.atom(Atom::InlineMath, tex);
                }
                Inline::Strong { content }
                | Inline::Emphasis { content }
                | Inline::Strikethrough { content }
                | Inline::Underline { content }
                | Inline::Highlight { content, .. }
                | Inline::SearchMatch { content, .. }
                | Inline::TextStyle { content, .. }
                | Inline::Superscript { content }
                | Inline::Subscript { content }
                | Inline::Small { content }
                | Inline::Link { content, .. } => walk_inlines(content, out),
                Inline::Image(image)
                    if !super::view::loadable(&image.src) && !image.alt.trim().is_empty() =>
                {
                    // Unresolved mail attachments render their alt as ordinary text.
                    out.push_str(&image.alt);
                }
                Inline::Image(image) => {
                    out.atom(Atom::Image, &image.alt);
                }
                Inline::Break => out.push_str("\n"),
                Inline::FootnoteReference { index, .. } => {
                    out.push_str("[");
                    out.push_str(&index.to_string());
                    out.push_str("]");
                }
                Inline::Custom(node) => walk_custom(node, out),
            }
        }
    }
    fn walk_blocks(list: &[Block], sep: &str, out: &mut impl Output) {
        for (i, block) in list.iter().enumerate() {
            if out.done() {
                return;
            }
            if i > 0 {
                out.skip(sep);
            }
            walk_block(block, out, &[]);
        }
    }
    fn walk_block(block: &Block, out: &mut impl Output, embedded: &[u8]) {
        match block {
            Block::Paragraph { content, .. } | Block::Heading { content, .. } => {
                walk_inlines(content, out)
            }
            Block::Blockquote { children, .. } => walk_blocks(children, "\n\n", out),
            Block::List { items, .. } => {
                for (i, item) in items.iter().enumerate() {
                    if out.done() {
                        return;
                    }
                    if i > 0 {
                        out.skip("\n");
                    }
                    if let Some(&width) = embedded.get(i) {
                        out.marker(width);
                    }
                    walk_blocks(&item.children, "\n", out);
                }
            }
            Block::CodeBlock(code) => out.push_str(code.code.trim_end_matches('\n')),
            Block::Math { tex } => {
                out.atom(Atom::BlockMath, tex);
            }
            Block::Table(table) => {
                for (i, row) in table.all_rows().enumerate() {
                    if out.done() {
                        return;
                    }
                    if i > 0 {
                        out.skip("\n");
                    }
                    for (j, cell) in row.iter().enumerate() {
                        if j > 0 {
                            out.skip("\t");
                        }
                        walk_inlines(&cell.content, out);
                    }
                }
            }
            Block::Rule => {}
            Block::Details {
                summary, children, ..
            } => {
                walk_inlines(summary, out);
                if !children.is_empty() {
                    out.skip("\n\n");
                    walk_blocks(children, "\n\n", out);
                }
            }
            Block::Custom(node) => walk_custom(node, out),
        }
    }

    let notes = doc.footnotes.iter().flat_map(|f| f.children.iter());
    for (index, block) in doc.blocks.iter().chain(notes).enumerate() {
        if out.done() {
            break;
        }
        if out.len() > 0 {
            out.skip("\n\n");
        }
        let embedded = markers
            .and_then(|m| m.get(&index))
            .map_or(&[][..], Vec::as_slice);
        walk_block(block, out, embedded);
    }
}

/// A character of `plain` as a copy may give it, with the byte range it
/// covers in `plain`. Synthetic formula delimiters (`$`) use a zero-width
/// range at the formula's start or end so both ends stay on UTF-8
/// character boundaries of `plain`. `delim` marks block `$$` halves so a
/// single-`$` inline query never matches inside a `$$…$$` block delimiter:
/// `0` for normal text or inline `$`, `1` for the first `$` of a block
/// `$$`, and `2` for the second `$` of a block `$$`.
#[derive(Clone, Copy)]
struct Hay {
    start: usize,
    end: usize,
    ch: char,
    delim: u8,
}

/// Builds a linear search sequence for `plain` from `spans`, asking
/// `wrap_of(kind, atom_text)` how each atom is represented: `None` omits it,
/// `Some(0)` emits its plain text without delimiters, `Some(1)` wraps it in
/// `$…$`, and `Some(2)` wraps it in block `$$…$$` (marked with `delim`
/// `1`/`2`).
fn hay_for_with(
    plain: &str,
    spans: &[(Atom, std::ops::Range<usize>)],
    mut wrap_of: impl FnMut(Atom, &str) -> Option<usize>,
) -> Vec<Hay> {
    let push_slice = |out: &mut Vec<Hay>, start: usize, end: usize| {
        for (rel, ch) in plain[start..end].char_indices() {
            if !ch.is_whitespace() {
                let at = start + rel;
                out.push(Hay {
                    start: at,
                    end: at + ch.len_utf8(),
                    ch,
                    delim: 0,
                });
            }
        }
    };
    let push_delims = |out: &mut Vec<Hay>, at: usize, count: usize| match count {
        1 => out.push(Hay {
            start: at,
            end: at,
            ch: '$',
            delim: 0,
        }),
        2 => {
            out.push(Hay {
                start: at,
                end: at,
                ch: '$',
                delim: 1,
            });
            out.push(Hay {
                start: at,
                end: at,
                ch: '$',
                delim: 2,
            });
        }
        _ => {}
    };
    let mut out = Vec::with_capacity(plain.len() + spans.len() * 4);
    let mut cursor = 0;
    for (kind, range) in spans {
        push_slice(&mut out, cursor, range.start);
        if let Some(count) = wrap_of(*kind, &plain[range.start..range.end]) {
            if count > 0 && !range.is_empty() {
                push_delims(&mut out, range.start, count);
                push_slice(&mut out, range.start, range.end);
                push_delims(&mut out, range.end, count);
            } else if count == 0 {
                push_slice(&mut out, range.start, range.end);
            }
        }
        cursor = range.end;
    }
    push_slice(&mut out, cursor, plain.len());
    out
}

/// Builds a linear search sequence for `plain` from `spans`:
/// - `inline_math` / `block_math`: `None` omits the formula, `Some(0)` emits
///   its plain TeX without delimiters, `Some(1)` wraps it in `$…$`, and
///   `Some(2)` wraps it in block `$$…$$` (marked with `delim` `1`/`2`).
/// - `images`: whether image `alt` text is included or omitted.
fn hay_for(
    plain: &str,
    spans: &[(Atom, std::ops::Range<usize>)],
    inline_math: Option<usize>,
    block_math: Option<usize>,
    images: bool,
) -> Vec<Hay> {
    hay_for_with(plain, spans, |kind, _| match kind {
        Atom::Image => images.then_some(0),
        Atom::InlineMath => inline_math,
        Atom::BlockMath => block_math,
    })
}

/// Builds a linear search sequence using the cached built-in formula
/// typesetter so a selection mixing typeset (`$`/`$$`) and un-typesettable
/// (plain TeX) formulas of the same kind matches in one KMP pass.
///
/// Formulas whose first and last non-whitespace characters do not appear in
/// `text` cannot have their delimiter boundary crossed by `text`, so they
/// skip `can_typeset` and keep their default delimiter width.
fn hay_for_typeset(
    plain: &str,
    spans: &[(Atom, std::ops::Range<usize>)],
    text: &str,
) -> Option<Vec<Hay>> {
    super::formula::can_typeset("", false)?;
    let mut needle = String::with_capacity(text.len());
    let mut ascii = 0u128;
    let mut non_ascii: Option<std::collections::HashSet<char>> = None;
    for c in text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{FFFC}')
    {
        needle.push(c);
        if c.is_ascii() {
            ascii |= 1u128 << (c as u32);
        } else {
            non_ascii.get_or_insert_with(Default::default).insert(c);
        }
    }
    let nb = needle.as_bytes();
    let hash2 = |w: &[u8]| -> usize {
        (((u32::from(w[0]) << 8) | u32::from(w[1])).wrapping_mul(0x9E37) & 16383) as usize
    };
    let mut pairs2 = [0u64; 256];
    for w in nb.windows(2) {
        let h = hash2(w);
        pairs2[h >> 6] |= 1u64 << (h & 63);
    }
    let hash4 = |w: &[u8]| -> (usize, usize) {
        let v = u32::from_ne_bytes([w[0], w[1], w[2], w[3]]);
        (
            (v.wrapping_mul(0x9E37_79B1) >> 16) as usize,
            (v.wrapping_mul(0x85EB_CA6B) >> 16) as usize,
        )
    };
    let windows4 = (nb.len() >= 4).then(|| {
        let mut bits = vec![0u64; 1024];
        for w in nb.windows(4) {
            let (h1, h2) = hash4(w);
            bits[h1 >> 6] |= 1u64 << (h1 & 63);
            bits[h2 >> 6] |= 1u64 << (h2 & 63);
        }
        bits
    });
    let in_text = |c: char| {
        if c.is_ascii() {
            (ascii & (1u128 << (c as u32))) != 0
        } else {
            non_ascii.as_ref().is_some_and(|set| set.contains(&c))
        }
    };
    let has_window4 = |bits: &[u64], w: &[u8]| {
        let (h1, h2) = hash4(w);
        (bits[h1 >> 6] & (1u64 << (h1 & 63))) != 0 && (bits[h2 >> 6] & (1u64 << (h2 & 63))) != 0
    };
    let mut compact = String::new();
    Some(hay_for_with(plain, spans, |kind, tex| match kind {
        Atom::Image => None,
        Atom::InlineMath | Atom::BlockMath => {
            let is_block = kind == Atom::BlockMath;
            let default_wrap = if is_block { 2 } else { 1 };
            if let Some(ok) = super::formula::cached_can_typeset(tex, is_block) {
                return Some(if ok { default_wrap } else { 0 });
            }
            let first = tex.chars().find(|c| !c.is_whitespace());
            let last = tex.chars().rev().find(|c| !c.is_whitespace());
            let first_hit = first.is_some_and(in_text);
            let last_hit = last.is_some_and(in_text);
            if !first_hit && !last_hit {
                return Some(default_wrap);
            }
            compact.clear();
            compact.extend(tex.chars().filter(|c| !c.is_whitespace()));
            let cb = compact.as_bytes();
            let may_contain = if cb.len() > nb.len() {
                false
            } else if cb.len() == 1 {
                first_hit
            } else if cb.len() < 4 {
                cb.windows(2).all(|w| {
                    let h = hash2(w);
                    (pairs2[h >> 6] & (1u64 << (h & 63))) != 0
                })
            } else if let Some(bits) = &windows4 {
                let mid = (cb.len() / 2).saturating_sub(2).min(cb.len() - 4);
                has_window4(bits, &cb[..4])
                    && has_window4(bits, &cb[mid..mid + 4])
                    && has_window4(bits, &cb[cb.len() - 4..])
            } else {
                false
            };
            let overlaps = may_contain
                || (first_hit
                    && compact
                        .char_indices()
                        .skip(1)
                        .map(|(i, _)| i)
                        .chain(std::iter::once(compact.len()))
                        .take_while(|&p| p <= nb.len())
                        .any(|p| needle.ends_with(&compact[..p])))
                || (last_hit
                    && compact
                        .char_indices()
                        .map(|(i, _)| i)
                        .filter(|&s| compact.len() - s <= nb.len())
                        .any(|s| needle.starts_with(&compact[s..])));
            if !overlaps {
                return Some(default_wrap);
            }
            if super::formula::can_typeset(tex, is_block) == Some(true) {
                Some(default_wrap)
            } else {
                Some(0)
            }
        }
    }))
}

/// The characters of `text` (the document's plain text) that a copy is
/// compared by, with their byte ranges: all but whitespace and masked atoms.
fn shown(text: &str) -> impl Iterator<Item = Hay> {
    text.char_indices()
        .filter(|(_, c)| !c.is_whitespace() && *c != ATOM)
        .map(|(at, ch)| Hay {
            start: at,
            end: at + ch.len_utf8(),
            ch,
            delim: 0,
        })
}

/// `from..to` widened over the atoms just before or after it when `text`
/// reaches past its first or last line there: an atom alone in its line (a
/// formula block) leaves only that line break in the copy.
fn widen(masked: &str, text: &str, mut from: usize, mut to: usize) -> (usize, usize) {
    fn breaks(chars: impl Iterator<Item = char>) -> bool {
        chars.take_while(|c| c.is_whitespace()).any(|c| c == '\n')
    }
    let atom_or_space = |c: char| c.is_whitespace() || c == ATOM;
    if breaks(text.chars()) {
        let before = &masked[..from];
        let kept = before.trim_end_matches(atom_or_space);
        if before[kept.len()..].contains(ATOM) {
            from =
                kept.len() + (before[kept.len()..].len() - before[kept.len()..].trim_start().len());
        }
    }
    if breaks(text.chars().rev()) {
        let after = &masked[to..];
        let kept = after.trim_start_matches(atom_or_space);
        let gap = &after[..after.len() - kept.len()];
        if gap.contains(ATOM) {
            to += gap.trim_end().len();
        }
    }
    (from, to)
}

type Match = (usize, usize);

/// KMP keeps the matching prefix after a mismatch or a full match. A ring
/// of the same length as the needle gives each match's start, including
/// across whitespace, omitted images and synthetic formula delimiters.
struct Matcher<'a> {
    text: &'a str,
    needle: Vec<char>,
    prefix: Vec<usize>,
    positions: Vec<usize>,
    next: usize,
    matched: usize,
    byte: usize,
    utf16: usize,
    best: Option<(usize, Match)>,
}

impl<'a> Matcher<'a> {
    fn new(text: &'a str, max: usize) -> Option<Self> {
        let needle: Vec<char> = text
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '\u{FFFC}')
            .collect();
        if needle.is_empty() || needle.len() > max {
            return None;
        }
        let mut prefix = vec![0; needle.len()];
        for i in 1..needle.len() {
            let mut n = prefix[i - 1];
            while n > 0 && needle[n] != needle[i] {
                n = prefix[n - 1];
            }
            prefix[i] = n + usize::from(needle[n] == needle[i]);
        }
        Some(Self {
            text,
            positions: vec![0; needle.len()],
            needle,
            prefix,
            next: 0,
            matched: 0,
            byte: 0,
            utf16: 0,
            best: None,
        })
    }

    /// Returns true once no later match can be nearer the selection.
    #[inline]
    fn feed(&mut self, plain: &str, h: Hay, start: &impl Fn() -> Option<Hint>) -> bool {
        while self.matched > 0 && self.needle[self.matched] != h.ch {
            self.matched = self.prefix[self.matched - 1];
        }
        if self.needle[self.matched] != h.ch {
            return false;
        }
        // A mismatch retains a suffix of the positions already written.
        // A full match always fills the ring, even after a restart.
        // The second $ of a block delimiter cannot start a match.
        self.positions[self.next] = if h.delim == 2 { usize::MAX } else { h.start };
        self.next += 1;
        if self.next == self.needle.len() {
            self.next = 0;
        }
        self.matched += 1;
        if self.matched < self.needle.len() {
            return false;
        }
        self.matched = self.prefix[self.matched - 1];
        let from = self.positions[self.next];
        // Reject a synthetic delimiter alone and either half of a block delimiter.
        if from >= h.end || h.delim == 1 {
            return false;
        }
        let (at, want) = match start() {
            None | Some(Hint::Utf16(0)) => (from, 0),
            Some(Hint::Byte(want)) => (from, want),
            Some(Hint::Utf16(want)) => {
                // Starts only advance. Count each intervening UTF-16 unit once.
                self.utf16 += plain[self.byte..from].encode_utf16().count();
                self.byte = from;
                (self.utf16, want as usize)
            }
        };
        let distance = at.abs_diff(want);
        if self.best.is_none_or(|(d, _)| distance < d) {
            self.best = Some((distance, (from, h.end)));
        }
        at >= want
    }

    fn range(&self) -> Option<Match> {
        self.best.map(|(_, range)| range)
    }

    fn result(&self, masked: &str) -> Option<Match> {
        self.range()
            .map(|(from, to)| widen(masked, self.text, from, to))
    }

    fn scan(
        &mut self,
        plain: &str,
        mut hay: impl Iterator<Item = Hay>,
        start: &impl Fn() -> Option<Hint>,
    ) {
        self.matched = 0;
        hay.any(|h| self.feed(plain, h, start));
    }
}

/// The same reported text can have a literal or generated marker.
/// Each reading keeps its first successful representation.
struct Search<'a, F> {
    plain: &'a str,
    start: F,
    literal: Option<Matcher<'a>>,
    item: Option<Matcher<'a>>,
}

impl<F: Fn() -> Option<Hint>> Search<'_, F> {
    fn pending(&self) -> bool {
        self.literal.as_ref().is_some_and(|m| m.best.is_none())
            || self.item.as_ref().is_some_and(|m| m.best.is_none())
    }

    fn scan(&mut self, hay: impl Iterator<Item = Hay>) {
        let literal = self.literal.as_mut().filter(|m| m.best.is_none());
        let item = self.item.as_mut().filter(|m| m.best.is_none());
        match (literal, item) {
            (Some(a), Some(b)) => {
                a.matched = 0;
                b.matched = 0;
                let (mut done, mut item_done) = (false, false);
                for h in hay {
                    done = done || a.feed(self.plain, h, &self.start);
                    item_done = item_done || b.feed(self.plain, h, &self.start);
                    if done && item_done {
                        break;
                    }
                }
            }
            (Some(m), None) | (None, Some(m)) => m.scan(self.plain, hay, &self.start),
            (None, None) => {}
        }
    }
}

#[cfg(test)]
fn locate(
    plain: &str,
    hay: impl Iterator<Item = Hay>,
    text: &str,
    start: impl Fn() -> Option<Hint>,
) -> Option<Match> {
    let mut m = Matcher::new(text, hay.size_hint().1.unwrap_or(usize::MAX))?;
    m.scan(plain, hay, &start);
    m.range()
}

// --- Cutting ----------------------------------------------------------------
//
// Walks the document as `Document::plain_text` writes it, keeping what
// falls in `from..to` (bytes of that text).

struct Cut {
    pos: usize,
    from: usize,
    to: usize,
    custom_as_content: bool,
}

impl Cut {
    fn advance(&mut self, s: &str) {
        self.pos += s.len();
    }

    /// The part of `s` (at the current position) in the range, if any.
    fn take(&mut self, s: &str) -> Option<String> {
        let start = self.pos;
        let end = start + s.len();
        self.pos = end;
        if end <= self.from || start >= self.to {
            return None;
        }
        let a = self.from.saturating_sub(start);
        let b = (self.to - start).min(s.len());
        let (a, b) = (floor(s, a), ceil(s, b));
        (a < b).then(|| s[a..b].to_owned())
    }

    /// Whether `len` bytes from the current position meet the range
    /// (moving past them); an empty node, when it is inside.
    fn meets(&mut self, len: usize) -> bool {
        let start = self.pos;
        self.pos += len;
        if len == 0 {
            return start > self.from && start < self.to;
        }
        start < self.to && start + len > self.from
    }

    /// Follow `CustomNode::write_text` when the view shows the node's own
    /// content. An app's renderer may show something else entirely.
    fn custom(&mut self, node: &CustomNode) -> Option<CustomNode> {
        let part = || CustomNode::new(&node.name);
        if !node.content.is_empty() {
            let content = self.inlines(&node.content);
            (!content.is_empty()).then(|| part().with_content(content))
        } else if !node.children.is_empty() {
            let children = self.blocks(&node.children, "\n\n");
            (!children.is_empty()).then(|| part().with_children(children))
        } else {
            self.take(&node.text).map(|text| part().with_text(text))
        }
    }

    fn inlines(&mut self, inlines: &[Inline]) -> Vec<Inline> {
        let mut out = Vec::new();
        for inline in inlines {
            let kept = match inline {
                Inline::Text { text } => self.take(text).map(Inline::text),
                Inline::Keyboard { text } => self.take(text).map(|text| Inline::Keyboard { text }),
                Inline::Code { code } => self.take(code).map(|code| Inline::Code { code }),
                Inline::Custom(node) if self.custom_as_content => {
                    self.custom(node).map(Inline::Custom)
                }
                Inline::Strong { content }
                | Inline::Emphasis { content }
                | Inline::Strikethrough { content }
                | Inline::Underline { content }
                | Inline::Highlight { content, .. }
                | Inline::TextStyle { content, .. }
                | Inline::Superscript { content }
                | Inline::Subscript { content }
                | Inline::Small { content }
                | Inline::Link { content, .. } => {
                    let inner = self.inlines(content);
                    (!inner.is_empty()).then(|| {
                        let mut node = inline.clone();
                        if let Some(c) = content_mut(&mut node) {
                            *c = inner;
                        }
                        node
                    })
                }
                other => {
                    let len = other.plain_text().len();
                    self.meets(len).then(|| other.clone())
                }
            };
            out.extend(kept);
        }
        out
    }

    fn blocks(&mut self, blocks: &[Block], sep: &str) -> Vec<Block> {
        let mut out = Vec::new();
        for (i, b) in blocks.iter().enumerate() {
            if i > 0 {
                self.advance(sep);
            }
            out.extend(self.block(b));
        }
        out
    }

    fn block(&mut self, block: &Block) -> Option<Block> {
        match block {
            Block::Custom(node) if self.custom_as_content => {
                let part = self.custom(node)?;
                Some(if part.content.is_empty() {
                    Block::Custom(part)
                } else {
                    Block::paragraph(part.content)
                })
            }
            Block::Paragraph { content, align } => {
                let content = self.inlines(content);
                (!content.is_empty()).then_some(Block::Paragraph {
                    content,
                    align: *align,
                })
            }
            Block::Heading {
                level,
                content,
                anchor,
                align,
            } => {
                let content = self.inlines(content);
                (!content.is_empty()).then(|| Block::Heading {
                    level: *level,
                    content,
                    anchor: anchor.clone(),
                    align: *align,
                })
            }
            Block::Blockquote { children, alert } => {
                let children = self.blocks(children, "\n\n");
                (!children.is_empty()).then_some(Block::Blockquote {
                    children,
                    alert: *alert,
                })
            }
            Block::List {
                ordered,
                start,
                loose,
                items,
            } => {
                let mut kept = Vec::new();
                let mut first = None;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        self.advance("\n");
                    }
                    let children = self.blocks(&item.children, "\n");
                    if !children.is_empty() {
                        first.get_or_insert(i);
                        kept.push(ListItem {
                            checked: item.checked,
                            children,
                        });
                    }
                }
                (!kept.is_empty()).then(|| Block::List {
                    ordered: *ordered,
                    start: start + first.unwrap_or(0) as u32,
                    loose: *loose,
                    items: kept,
                })
            }
            Block::CodeBlock(code) => {
                let text = code.code.trim_end_matches('\n');
                self.take(text).map(|part| {
                    let mut code = code.clone();
                    code.code = part;
                    code.content.clear();
                    Block::CodeBlock(code)
                })
            }
            Block::Table(table) => {
                let has_head = !table.head.is_empty();
                let rows: Vec<&Vec<TableCell>> = table.all_rows().collect();
                let mut kept = Vec::new();
                for (i, row) in rows.iter().enumerate() {
                    if i > 0 {
                        self.advance("\n");
                    }
                    let mut any = false;
                    let mut cells = Vec::new();
                    for (j, cell) in row.iter().enumerate() {
                        if j > 0 {
                            self.advance("\t");
                        }
                        let content = self.inlines(&cell.content);
                        any |= !content.is_empty();
                        cells.push(TableCell {
                            content,
                            colspan: cell.colspan,
                        });
                    }
                    if any {
                        kept.push((i, cells));
                    }
                }
                if kept.is_empty() {
                    return None;
                }
                // The header stays a header; rows without it keep the
                // table's own header.
                let mut kept = kept.into_iter();
                let head = if has_head && kept.as_slice()[0].0 == 0 {
                    kept.next().map(|(_, c)| c).unwrap_or_default()
                } else {
                    table.head.clone()
                };
                Some(Block::Table(Table {
                    align: table.align.clone(),
                    head,
                    rows: kept.map(|(_, c)| c).collect(),
                }))
            }
            Block::Details {
                open,
                summary,
                children,
            } => {
                let summary_part = self.inlines(summary);
                let children = if children.is_empty() {
                    Vec::new()
                } else {
                    self.advance("\n\n");
                    self.blocks(children, "\n\n")
                };
                if summary_part.is_empty() && children.is_empty() {
                    return None;
                }
                if children.is_empty() {
                    return Some(Block::paragraph(summary_part));
                }
                Some(Block::Details {
                    open: *open,
                    summary: summary.clone(),
                    children,
                })
            }
            other => {
                let len = other.plain_text().len();
                self.meets(len).then(|| other.clone())
            }
        }
    }
}

fn content_mut(inline: &mut Inline) -> Option<&mut Vec<Inline>> {
    match inline {
        Inline::Strong { content }
        | Inline::Emphasis { content }
        | Inline::Strikethrough { content }
        | Inline::Underline { content }
        | Inline::Highlight { content, .. }
        | Inline::TextStyle { content, .. }
        | Inline::Superscript { content }
        | Inline::Subscript { content }
        | Inline::Small { content }
        | Inline::Link { content, .. } => Some(content),
        _ => None,
    }
}

/// `color` when it is a CSS color, so a `style` attribute can carry it.
fn style_color(color: Option<&str>) -> Option<&str> {
    color.map(str::trim).filter(|c| c.parse::<Hsla>().is_ok())
}

fn floor(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// The part of `doc` in bytes `from..to` of its plain text.
fn cut(doc: &Document, from: usize, to: usize, custom_as_content: bool) -> Document {
    let mut cut = Cut {
        pos: 0,
        from,
        to,
        custom_as_content,
    };
    let mut blocks = Vec::new();
    let notes = doc.footnotes.iter().flat_map(|f| f.children.iter());
    for block in doc.blocks.iter().chain(notes) {
        if cut.pos >= cut.to {
            break;
        }
        // Match `Document::plain_text` (`!out.is_empty()`): only separate once
        // prior blocks emitted text, so leading empty-text blocks do not shift
        // offsets.
        if cut.pos > 0 {
            cut.advance("\n\n");
        }
        blocks.extend(cut.block(block));
    }
    Document::new(blocks)
}

// --- Markdown ---------------------------------------------------------------

/// `doc` as Markdown.
pub(crate) fn to_markdown(doc: &Document) -> String {
    let mut out = String::new();
    md_blocks(&doc.blocks, "", &mut out);
    if !doc.footnotes.is_empty() {
        for note in &doc.footnotes {
            out.push_str("\n\n");
            let mut body = String::new();
            md_blocks(&note.children, "    ", &mut body);
            let _ = write!(out, "[^{}]: {}", note.label, body.trim_start());
        }
    }
    out
}

/// Writes `blocks`, each line after the first prefixed by `indent`.
fn md_blocks(blocks: &[Block], indent: &str, out: &mut String) {
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(indent.trim_end());
            out.push('\n');
            out.push_str(indent);
        }
        md_block(b, indent, out);
    }
}

/// Whether `next` starts on the line right after `last`, with no empty
/// line between them: under a paragraph, most blocks do, but of the lists
/// only one with text in its first item, numbered from 1 if at all.
fn continues(last: &Block, next: &Block) -> bool {
    matches!(last, Block::Paragraph { .. })
        && match next {
            Block::List {
                ordered,
                start,
                items,
                ..
            } => {
                (!ordered || *start == 1)
                    && items
                        .first()
                        .and_then(|item| item.children.first())
                        .is_some_and(|b| !b.plain_text().is_empty())
            }
            Block::CodeBlock(_) | Block::Blockquote { .. } | Block::Heading { .. } => true,
            _ => false,
        }
}

fn md_block(block: &Block, indent: &str, out: &mut String) {
    match block {
        Block::Paragraph { content, .. } => {
            let from = out.len();
            // A sized image alone on its line can start an HTML block,
            // even after a hard break in a paragraph following a list.
            for (i, line) in content
                .split(|node| matches!(node, Inline::Break))
                .enumerate()
            {
                if i > 0 {
                    md_inline(&Inline::Break, out);
                }
                let standalone = (i > 0 || !indent.is_empty())
                    && matches!(line,
                        [Inline::Image(image)] if image.width.is_some() || image.height.is_some());
                if standalone {
                    out.push_str("<span>");
                }
                md_inlines(line, out);
                if standalone {
                    out.push_str("</span>");
                }
            }
            escape_block_start(out, from);
            // A hard break keeps the rest of the paragraph inside the item
            // or quote, even when the following line starts with an HTML tag.
            if !indent.is_empty() && out[from..].contains('\n') {
                let lines = out[from..].replace('\n', &format!("\n{indent}"));
                out.truncate(from);
                out.push_str(&lines);
            }
        }
        Block::Heading { level, content, .. } => {
            out.push_str(&"#".repeat((*level).clamp(1, 6) as usize));
            out.push(' ');
            out.push_str(&md_line(content));
        }
        Block::Blockquote { children, alert } => {
            let inner = format!("{indent}> ");
            if let Some(alert) = alert {
                let name = match alert {
                    Alert::Note => "NOTE",
                    Alert::Tip => "TIP",
                    Alert::Important => "IMPORTANT",
                    Alert::Warning => "WARNING",
                    Alert::Caution => "CAUTION",
                };
                let _ = write!(out, "> [!{name}]\n{inner}");
            } else {
                out.push_str("> ");
            }
            md_blocks(children, &inner, out);
        }
        Block::List {
            ordered,
            start,
            loose,
            items,
        } => {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                    if *loose {
                        out.push('\n');
                    }
                    out.push_str(indent);
                }
                let marker = if *ordered {
                    format!("{}. ", start + i as u32)
                } else {
                    "- ".to_owned()
                };
                out.push_str(&marker);
                match item.checked {
                    Some(true) => out.push_str("[x] "),
                    Some(false) => out.push_str("[ ] "),
                    None => {}
                }
                let inner = format!("{indent}{}", " ".repeat(marker.len()));
                let mut last: Option<&Block> = None;
                for b in &item.children {
                    if let Some(last) = last {
                        out.push('\n');
                        // An empty line would make a tight list loose.
                        if *loose || !continues(last, b) {
                            out.push_str(inner.trim_end());
                            out.push('\n');
                        }
                        out.push_str(&inner);
                    }
                    md_block(b, &inner, out);
                    last = Some(b);
                }
            }
        }
        Block::CodeBlock(code) => {
            // A fence in a Markdown example must stay inside the copied block.
            let longest = code
                .code
                .split(|c| c != '`')
                .map(str::len)
                .max()
                .unwrap_or(0);
            let fence = "`".repeat(3.max(longest + 1));
            out.push_str(&fence);
            if let Some(lang) = &code.language {
                out.push_str(lang);
            }
            if let Some(meta) = &code.meta {
                out.push(' ');
                out.push_str(meta);
            }
            for line in code.code.trim_end_matches('\n').split('\n') {
                out.push('\n');
                out.push_str(indent);
                out.push_str(line);
            }
            out.push('\n');
            out.push_str(indent);
            out.push_str(&fence);
        }
        Block::Math { tex } => {
            let _ = write!(out, "$$\n{indent}{tex}\n{indent}$$");
        }
        Block::Table(table) => {
            let columns = table.columns().max(1);
            let row = |cells: &[TableCell], out: &mut String| {
                out.push('|');
                for cell in cells {
                    out.push(' ');
                    let text = md_line(&cell.content);
                    // Plain text is already escaped. Inline code and link
                    // destinations can still contain a bare separator.
                    let mut escaped = false;
                    for c in text.chars() {
                        if c == '|' && !escaped {
                            out.push('\\');
                        }
                        out.push(c);
                        escaped = c == '\\' && !escaped;
                    }
                    out.push_str(" |");
                    // Keep the following cells under their headings even
                    // though Markdown has no colspan.
                    for _ in 1..cell.span() {
                        out.push_str("  |");
                    }
                }
            };
            // Markdown has no table without a header: a table with none
            // takes its first row as one.
            let (head, body) = match table.head.is_empty() {
                true => table
                    .rows
                    .split_first()
                    .map_or((&[][..], &[][..]), |(h, b)| (h.as_slice(), b)),
                false => (table.head.as_slice(), table.rows.as_slice()),
            };
            row(head, out);
            // The reader leaves a row short that misses many cells: a header
            // must have as many as the line under it, or it is no table.
            for _ in head.iter().map(TableCell::span).sum::<usize>()..columns {
                out.push_str("  |");
            }
            out.push('\n');
            out.push_str(indent);
            out.push('|');
            for i in 0..columns {
                out.push_str(match table.align.get(i).copied().unwrap_or_default() {
                    ColumnAlign::None => " --- |",
                    ColumnAlign::Left => " :-- |",
                    ColumnAlign::Center => " :-: |",
                    ColumnAlign::Right => " --: |",
                });
            }
            for r in body {
                out.push('\n');
                out.push_str(indent);
                row(r, out);
            }
        }
        Block::Rule => out.push_str("---"),
        Block::Details {
            open,
            summary,
            children,
        } => {
            out.push_str(if *open { "<details open>" } else { "<details>" });
            out.push_str("<summary>");
            html_inlines(summary, out);
            let _ = write!(out, "</summary>\n{indent}\n{indent}");
            md_blocks(children, indent, out);
            let _ = write!(out, "\n{indent}\n{indent}</details>");
        }
        Block::Custom(node) => {
            if node.children.is_empty() {
                out.push_str(&escape_markdown(&block.plain_text()));
            } else {
                md_blocks(&node.children, indent, out);
            }
        }
    }
}

/// `inlines` as the one line a heading or a cell of a table is: a break,
/// written as a backslash at the end of its line, is `<br>` there.
fn md_line(inlines: &[Inline]) -> String {
    let mut text = String::new();
    md_inlines(inlines, &mut text);
    if !text.contains('\n') {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut escaped = false;
    for c in text.chars() {
        match c {
            '\n' if escaped => {
                out.pop();
                out.push_str("<br>");
            }
            '\n' => out.push(' '),
            c => out.push(c),
        }
        escaped = c == '\\' && !escaped;
    }
    out
}

/// A line ending in inline code or math is a space, not a hard break
/// followed by a possible Markdown block marker.
fn inline_source(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains(['\r', '\n']) {
        text.replace("\r\n", "\n").replace(['\r', '\n'], " ").into()
    } else {
        text.into()
    }
}

fn md_inlines(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        md_inline(inline, out);
    }
}

fn md_inline(inline: &Inline, out: &mut String) {
    let wrap = |mark: &str, content: &[Inline], out: &mut String| {
        let mut text = String::new();
        md_inlines(content, &mut text);
        // Asterisks beside a space are no mark: the spaces and breaks at
        // the edges go outside it.
        let inner = without_edges(&text);
        if inner.is_empty() {
            out.push_str(&text);
            return;
        }
        out.push_str(&text[..inner.start]);
        out.push_str(mark);
        out.push_str(&text[inner.clone()]);
        out.push_str(mark);
        out.push_str(&text[inner.end..]);
    };
    let tag = |name: &str, content: &[Inline], out: &mut String| {
        let _ = write!(out, "<{name}>");
        md_inlines(content, out);
        let _ = write!(out, "</{name}>");
    };
    match inline {
        Inline::Text { text } => out.push_str(&escape_markdown(text)),
        Inline::Strong { content } => wrap("**", content, out),
        Inline::Emphasis { content } => wrap("*", content, out),
        Inline::Strikethrough { content } => wrap("~~", content, out),
        Inline::Underline { content } => tag("u", content, out),
        Inline::Highlight { content, color } => {
            html_mark(color.as_deref(), out);
            md_inlines(content, out);
            out.push_str("</mark>");
        }
        Inline::SearchMatch { content, .. } => md_inlines(content, out),
        // Markdown has no colors: a colored run is written as the HTML
        // span that carries its color, its content Markdown.
        Inline::TextStyle { content, color } => match style_color(color.as_deref()) {
            Some(color) => {
                out.push_str("<span style=\"color: ");
                escape(color, out);
                out.push_str("\">");
                md_inlines(content, out);
                out.push_str("</span>");
            }
            None => md_inlines(content, out),
        },
        Inline::Superscript { content } => tag("sup", content, out),
        Inline::Subscript { content } => tag("sub", content, out),
        Inline::Small { content } => tag("small", content, out),
        Inline::Code { code } => {
            let code = inline_source(code);
            // The delimiter is longer than any run of backticks inside, and
            // a space on each side keeps a backtick from touching it or a
            // space of the code from being stripped as the span's own.
            let longest = code
                .split(|c| c != '`')
                .map(str::len)
                .max()
                .unwrap_or_default();
            let ticks = "`".repeat(longest + 1);
            let edge = code.starts_with('`') || code.ends_with('`');
            let spaced =
                code.starts_with(' ') && code.ends_with(' ') && !code.trim_matches(' ').is_empty();
            let pad = if edge || spaced { " " } else { "" };
            let _ = write!(out, "{ticks}{pad}{code}{pad}{ticks}");
        }
        Inline::Keyboard { text } => {
            out.push_str("<kbd>");
            escape(text, out);
            out.push_str("</kbd>");
        }
        Inline::Link {
            url,
            title,
            content,
        } => {
            out.push('[');
            md_inlines(content, out);
            let _ = write!(out, "]({}", md_url(url));
            if let Some(title) = title {
                let _ = write!(out, " \"{}\"", title.replace('"', "\\\""));
            }
            out.push(')');
        }
        // Markdown's own image has no size.
        Inline::Image(image) if image.width.is_some() || image.height.is_some() => {
            let from = out.len();
            html_image(image, out);
            // A table's backslash escape would stay in the HTML attribute.
            if out[from..].contains('|') {
                let escaped = out[from..].replace('|', "&#124;");
                out.truncate(from);
                out.push_str(&escaped);
            }
        }
        Inline::Image(image) => {
            let _ = write!(
                out,
                "![{}]({}",
                escape_markdown(&image.alt),
                md_url(&image.src)
            );
            if let Some(title) = &image.title {
                let _ = write!(out, " \"{}\"", title.replace('"', "\\\""));
            }
            out.push(')');
        }
        Inline::Math { tex } => {
            let _ = write!(out, "${}$", inline_source(tex));
        }
        Inline::Break => out.push_str("\\\n"),
        Inline::FootnoteReference { label, .. } => {
            let _ = write!(out, "[^{label}]");
        }
        Inline::Custom(node) => {
            if node.content.is_empty() {
                out.push_str(&escape_markdown(&inline.plain_text()));
            } else {
                md_inlines(&node.content, out);
            }
        }
    }
}

/// Where `text`, written as Markdown, is without the spaces and the breaks
/// (`\` at the end of a line) at its edges.
fn without_edges(text: &str) -> std::ops::Range<usize> {
    let mut inner = text.trim_start();
    while let Some(rest) = inner.strip_prefix("\\\n") {
        inner = rest.trim_start();
    }
    let start = text.len() - inner.len();
    loop {
        let trimmed = inner.trim_end();
        // An odd backslash before the line's end is a break's own, not an
        // escaped one of the text.
        let slashes = trimmed.len() - trimmed.trim_end_matches('\\').len();
        if slashes.is_multiple_of(2) {
            return start..start + trimmed.len();
        }
        inner = &trimmed[..trimmed.len() - 1];
    }
}

fn md_url(url: &str) -> String {
    if url.contains([' ', '(', ')']) {
        format!("<{url}>")
    } else {
        url.to_owned()
    }
}

/// `text` with Markdown's markup characters escaped.
/// Escapes what would make the paragraph written from `from` in `out` a
/// list item: a number and `.` or `)` (`2. place`), or `-` or `+`, then a
/// space or the end (#3284). Other marks are escaped where they are
/// written ([`escape_markdown`]). A line after a break could start one too,
/// or make a heading of those before it (`---`, `===`).
fn escape_block_start(out: &mut String, from: usize) {
    escape_line_start(out, from);
    let mut at = from;
    while let Some(end) = out[at..].find('\n') {
        at += end + 1;
        let line = out[at..].split('\n').next().unwrap_or_default().trim();
        // A column alignment marker can turn the preceding line into a table.
        let dashes = line.strip_prefix(':').unwrap_or(line);
        let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
        if (!dashes.is_empty() && dashes.trim_matches('-').is_empty())
            || (!line.is_empty() && line.trim_matches('=').is_empty())
        {
            out.insert(at, '\\');
        } else {
            escape_line_start(out, at);
        }
    }
}

fn escape_line_start(out: &mut String, from: usize) {
    let line = out[from..].split('\n').next().unwrap_or_default();
    // Three dashes, even with spaces between them, would become a rule.
    if line.starts_with('-')
        && line.bytes().all(|b| matches!(b, b'-' | b' ' | b'\t'))
        && line.bytes().filter(|&b| b == b'-').count() >= 3
    {
        out.insert(from, '\\');
        return;
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let at = match line.as_bytes().get(digits) {
        Some(b'.' | b')') if (1..=9).contains(&digits) => digits,
        Some(b'-' | b'+') if digits == 0 => 0,
        _ => return,
    };
    if matches!(line.as_bytes().get(at + 1), None | Some(b' ' | b'\t')) {
        out.insert(from + at, '\\');
    }
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '~' | '|' | '$'
        ) || (c == '&' && starts_character_reference(&text[i + 1..]))
        {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// --- HTML -------------------------------------------------------------------

/// `doc` as HTML.
pub(crate) fn to_html(doc: &Document) -> String {
    let mut out = String::new();
    html_blocks(&doc.blocks, &mut out);
    if !doc.footnotes.is_empty() {
        out.push_str("<section class=\"footnotes\"><ol>");
        for note in &doc.footnotes {
            out.push_str("<li id=\"fn-");
            escape(&note.label, &mut out);
            out.push_str("\">");
            html_blocks(&note.children, &mut out);
            out.push_str("</li>");
        }
        out.push_str("</ol></section>");
    }
    out
}

fn html_blocks(blocks: &[Block], out: &mut String) {
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        html_block(b, out);
    }
}

fn html_block(block: &Block, out: &mut String) {
    match block {
        Block::Paragraph { content, .. } => {
            out.push_str("<p>");
            html_inlines(content, out);
            out.push_str("</p>");
        }
        Block::Heading { level, content, .. } => {
            let level = (*level).clamp(1, 6);
            let _ = write!(out, "<h{level}>");
            html_inlines(content, out);
            let _ = write!(out, "</h{level}>");
        }
        Block::Blockquote { children, .. } => {
            out.push_str("<blockquote>");
            html_blocks(children, out);
            out.push_str("</blockquote>");
        }
        Block::List {
            ordered,
            start,
            loose,
            items,
        } => {
            if *ordered {
                if *start == 1 {
                    out.push_str("<ol>");
                } else {
                    let _ = write!(out, "<ol start=\"{start}\">");
                }
            } else {
                out.push_str("<ul>");
            }
            for item in items {
                out.push_str("<li>");
                match item.checked {
                    Some(true) => out.push_str("<input type=\"checkbox\" checked disabled> "),
                    Some(false) => out.push_str("<input type=\"checkbox\" disabled> "),
                    None => {}
                }
                // A tight item's paragraph is its text.
                match item.children.as_slice() {
                    [Block::Paragraph { content, .. }] => html_inlines(content, out),
                    [Block::Paragraph { content, .. }, rest @ ..] if !loose => {
                        html_inlines(content, out);
                        out.push('\n');
                        html_blocks(rest, out);
                    }
                    children => html_blocks(children, out),
                }
                out.push_str("</li>");
            }
            out.push_str(if *ordered { "</ol>" } else { "</ul>" });
        }
        Block::CodeBlock(code) => {
            out.push_str("<pre><code");
            if let Some(lang) = &code.language {
                out.push_str(" class=\"language-");
                escape(lang, out);
                out.push('"');
            }
            out.push('>');
            escape(code.code.trim_end_matches('\n'), out);
            out.push_str("</code></pre>");
        }
        Block::Math { tex } => {
            out.push_str("<div class=\"math\">$$");
            escape(tex, out);
            out.push_str("$$</div>");
        }
        Block::Table(table) => {
            let align = |i: usize| match table.align.get(i).copied().unwrap_or_default() {
                ColumnAlign::None => "",
                ColumnAlign::Left => " align=\"left\"",
                ColumnAlign::Center => " align=\"center\"",
                ColumnAlign::Right => " align=\"right\"",
            };
            let row = |cells: &[TableCell], tag: &str, out: &mut String| {
                out.push_str("<tr>");
                let mut col = 0;
                for cell in cells {
                    let _ = write!(out, "<{tag}{}", align(col));
                    if let Some(span) = cell.colspan.filter(|&n| n > 1) {
                        let _ = write!(out, " colspan=\"{span}\"");
                    }
                    out.push('>');
                    html_inlines(&cell.content, out);
                    let _ = write!(out, "</{tag}>");
                    col += cell.span();
                }
                out.push_str("</tr>");
            };
            out.push_str("<table>");
            if !table.head.is_empty() {
                out.push_str("<thead>");
                row(&table.head, "th", out);
                out.push_str("</thead>");
            }
            if !table.rows.is_empty() {
                out.push_str("<tbody>");
                for r in &table.rows {
                    row(r, "td", out);
                }
                out.push_str("</tbody>");
            }
            out.push_str("</table>");
        }
        Block::Rule => out.push_str("<hr>"),
        Block::Details {
            open,
            summary,
            children,
        } => {
            out.push_str(if *open { "<details open>" } else { "<details>" });
            out.push_str("<summary>");
            html_inlines(summary, out);
            out.push_str("</summary>");
            html_blocks(children, out);
            out.push_str("</details>");
        }
        Block::Custom(node) => {
            if !node.children.is_empty() {
                html_blocks(&node.children, out);
            } else {
                out.push_str("<p>");
                escape(&block.plain_text(), out);
                out.push_str("</p>");
            }
        }
    }
}

fn html_inlines(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        html_inline(inline, out);
    }
}

fn html_inline(inline: &Inline, out: &mut String) {
    let tag = |name: &str, content: &[Inline], out: &mut String| {
        let _ = write!(out, "<{name}>");
        html_inlines(content, out);
        let _ = write!(out, "</{name}>");
    };
    match inline {
        Inline::Text { text } => escape(text, out),
        Inline::Strong { content } => tag("strong", content, out),
        Inline::Emphasis { content } => tag("em", content, out),
        Inline::Strikethrough { content } => tag("del", content, out),
        Inline::Underline { content } => tag("u", content, out),
        Inline::Highlight { content, color } => {
            html_mark(color.as_deref(), out);
            html_inlines(content, out);
            out.push_str("</mark>");
        }
        Inline::SearchMatch { content, .. } => html_inlines(content, out),
        Inline::TextStyle { content, color } => match style_color(color.as_deref()) {
            Some(color) => {
                out.push_str("<span style=\"color: ");
                escape(color, out);
                out.push_str("\">");
                html_inlines(content, out);
                out.push_str("</span>");
            }
            None => html_inlines(content, out),
        },
        Inline::Superscript { content } => tag("sup", content, out),
        Inline::Subscript { content } => tag("sub", content, out),
        Inline::Small { content } => tag("small", content, out),
        Inline::Code { code } => {
            out.push_str("<code>");
            escape(code, out);
            out.push_str("</code>");
        }
        Inline::Keyboard { text } => {
            out.push_str("<kbd>");
            escape(text, out);
            out.push_str("</kbd>");
        }
        Inline::Link {
            url,
            title,
            content,
        } => {
            out.push_str("<a href=\"");
            escape(url, out);
            out.push('"');
            if let Some(title) = title {
                out.push_str(" title=\"");
                escape(title, out);
                out.push('"');
            }
            out.push('>');
            html_inlines(content, out);
            out.push_str("</a>");
        }
        Inline::Image(image) => html_image(image, out),
        Inline::Math { tex } => {
            out.push_str("<span class=\"math\">$");
            escape(tex, out);
            out.push_str("$</span>");
        }
        Inline::Break => out.push_str("<br>"),
        Inline::FootnoteReference { label, index } => {
            out.push_str("<sup><a href=\"#fn-");
            escape(label, out);
            let _ = write!(out, "\">{index}</a></sup>");
        }
        Inline::Custom(node) => {
            if node.content.is_empty() {
                escape(&inline.plain_text(), out);
            } else {
                html_inlines(&node.content, out);
            }
        }
    }
}

/// Opens a highlight, in its own background when it has one.
fn html_mark(color: Option<&str>, out: &mut String) {
    match style_color(color) {
        Some(color) => {
            out.push_str("<mark style=\"background-color: ");
            escape(color, out);
            out.push_str("\">");
        }
        None => out.push_str("<mark>"),
    }
}

fn html_image(image: &Image, out: &mut String) {
    out.push_str("<img src=\"");
    escape(&image.src, out);
    out.push_str("\" alt=\"");
    escape(&image.alt, out);
    out.push('"');
    if let Some(title) = &image.title {
        out.push_str(" title=\"");
        escape(title, out);
        out.push('"');
    }
    for (name, length) in [("width", image.width), ("height", image.height)] {
        let _ = match length {
            Some(ImageLength::Points(points)) => write!(out, " {name}=\"{}\"", points.0),
            Some(ImageLength::Fraction(fraction)) => {
                let percent = (f64::from(fraction.0) * 1_000_000.).round() / 10_000.;
                write!(out, " {name}=\"{percent}%\"")
            }
            None => Ok(()),
        };
    }
    out.push('>');
}

/// Writes `text` with HTML's special characters escaped.
fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_view::{MarkdownExtension, Parser};

    /// [`super::selected`] for a view that shows custom nodes as their content.
    fn selected(
        doc: &Document,
        source: &Source,
        reported: &Reported,
        format: TextSelectionFormat,
    ) -> String {
        super::selected(doc, source, reported, format, true)
    }

    fn doc(md: &str) -> Document {
        Parser::new().markdown(md)
    }

    fn sel(md: &str, text: &str, format: TextSelectionFormat) -> String {
        let reported = Reported {
            text: text.to_owned(),
            start: None,
        };
        selected(
            &doc(md),
            &Source::Markdown(md.to_owned()),
            &reported,
            format,
        )
    }

    #[test]
    fn plain_is_the_text() {
        assert_eq!(
            sel("Quote **this**", "this", TextSelectionFormat::Plain),
            "this"
        );
    }

    #[test]
    fn all_gives_the_source() {
        let md = "# Title\n\nQuote **this** part";
        assert_eq!(
            sel(md, "Title\nQuote this part", TextSelectionFormat::Markdown),
            md
        );
        assert_eq!(
            sel(md, "Title\nQuote this part", TextSelectionFormat::Html),
            "<h1>Title</h1>\n<p>Quote <strong>this</strong> part</p>"
        );
    }

    #[test]
    fn a_part_keeps_its_marks() {
        let md = "Quote **this** part";
        assert_eq!(
            sel(md, "ote this pa", TextSelectionFormat::Markdown),
            "ote **this** pa"
        );
        assert_eq!(sel(md, "is pa", TextSelectionFormat::Markdown), "**is** pa");
        assert_eq!(
            sel(md, "is pa", TextSelectionFormat::Html),
            "<p><strong>is</strong> pa</p>"
        );
    }

    #[test]
    fn a_selection_in_custom_nodes_keeps_only_the_selected_content() {
        let html = concat!(
            "<aside><p>omitted 🦀</p><p>the <strong>needle</strong></p></aside>",
            "<p>See <badge>the <em>guide</em></badge> by @amy.</p>",
        );
        let doc = Parser::new()
            .extension(MarkdownExtension::tag("aside", "aside"))
            .extension(MarkdownExtension::tag("badge", "badge"))
            .extension(MarkdownExtension::pattern("mention", "@[a-z]+"))
            .html(html);
        let source = Source::Html(html.into());
        for (text, markdown, html) in [
            ("needle", "**needle**", "<p><strong>needle</strong></p>"),
            ("guide", "*guide*", "<p><em>guide</em></p>"),
            ("am", "am", "<p>am</p>"),
            (
                "dle\nSee the gu",
                "**dle**\n\nSee the *gu*",
                "<p><strong>dle</strong></p>\n<p>See the <em>gu</em></p>",
            ),
        ] {
            let reported = Reported {
                text: text.into(),
                start: None,
            };
            let copy = |format| selected(&doc, &source, &reported, format);
            assert_eq!(copy(TextSelectionFormat::Markdown), markdown);
            assert_eq!(copy(TextSelectionFormat::Html), html);
        }
    }

    #[test]
    fn a_selection_can_end_in_a_custom_node_at_a_footnote_boundary() {
        let doc = Parser::new()
            .extension(MarkdownExtension::pattern("mention", "@[a-z]+"))
            .markdown("Body[^a][^b]\n\n---\n\n[^a]: @amy\n\n[^b]: @bob");
        for (text, markdown) in [("my", "my"), ("my\n@b", "my\n\n@b")] {
            let reported = Reported {
                text: text.into(),
                start: None,
            };
            assert_eq!(
                selected(
                    &doc,
                    &Source::None,
                    &reported,
                    TextSelectionFormat::Markdown
                ),
                markdown
            );
        }
    }

    #[test]
    fn marks_leave_the_spaces_at_their_edges_out() {
        // As a page or a rich editor writes it: `**Note: **` is no mark in
        // Markdown but its asterisks.
        let html = "<p>So <b>Note: </b>read<i> this </i>or<s> that<br></s>one</p>";
        let source = Parser::new().html(html);
        let copy = |text: &str| {
            let reported = Reported {
                text: text.to_owned(),
                start: None,
            };
            let format = TextSelectionFormat::Markdown;
            selected(&source, &Source::Html(html.to_owned()), &reported, format)
        };
        assert_eq!(copy("Note: read this"), "**Note:** read *this*");
        let all = copy("So Note: read this or that\none");
        assert_eq!(all, "So **Note:** read *this* or ~~that~~\\\none");
        assert_eq!(doc(&all).plain_text(), source.plain_text());
        // A mark of spaces alone writes them alone.
        let source = Parser::new().html("<p>a<b> </b>b</p>");
        assert_eq!(to_markdown(&source), "a b");
    }

    #[test]
    fn a_part_keeps_its_colors() {
        let md = r#"Quote <span style="color: #e54545">this **red**</span> part"#;
        assert_eq!(
            sel(md, "is red pa", TextSelectionFormat::Markdown),
            r#"<span style="color: #e54545">is **red**</span> pa"#
        );
        assert_eq!(
            sel(md, "is red pa", TextSelectionFormat::Html),
            r#"<p><span style="color: #e54545">is <strong>red</strong></span> pa</p>"#
        );
    }

    #[test]
    fn sized_images_after_a_break_stay_in_their_list_or_quote() {
        for html in [
            r#"<ul><li>Logo<br><img src="a.png" width="20"></li><li>next</li></ul>"#,
            r#"<blockquote>Logo<br><img src="a.png" width="20"></blockquote><p>next</p>"#,
        ] {
            let source = Parser::new().html(html);
            let copied = to_markdown(&source);
            assert_eq!(doc(&copied), source, "{copied}");
        }
    }

    #[test]
    fn a_sized_image_after_a_list_stays_in_its_paragraph() {
        for html in [
            r#"<ul><li>x</li></ul><p><strong>Logo</strong><br><img src="a.png" width="20"></p>"#,
            r#"<ol><li>x</li></ol><p><code>Logo</code><br><img src="a.png" alt="图" height="30%"></p><p>Next</p>"#,
        ] {
            let source = Parser::new().html(html);
            let copied = to_markdown(&source);
            let read = doc(&copied);
            assert_eq!(read, source, "{copied}");
            assert_eq!(to_markdown(&read), copied);
        }
    }

    #[test]
    fn a_sized_image_leaves_the_following_block_intact() {
        for next in [
            "<ul><li>nested</li></ul>",
            "<h2>Heading</h2>",
            "<pre>code</pre>",
        ] {
            let html = format!(r#"<ul><li><img src="a.png" width="20">{next}</li></ul>"#);
            let source = Parser::new().html(&html);
            let copied = to_markdown(&source);
            assert_eq!(doc(&copied).plain_text(), source.plain_text(), "{copied}");
        }
    }

    #[test]
    fn sized_images_keep_percentages_and_pipes_in_a_table() {
        let source = Parser::new().html(
            r#"<table><tr><th><img src="a.png" alt="x|y" title="A|B" width="30%" height="15%"></th></tr></table>"#,
        );
        let copied = to_markdown(&source);
        assert!(
            copied.contains(r#"alt="x&#124;y" title="A&#124;B" width="30%" height="15%""#),
            "{copied}"
        );
        assert_eq!(to_markdown(&doc(&copied)), copied);
    }

    #[test]
    fn a_part_keeps_its_highlight_color_and_image_size() {
        let md = concat!(
            r#"Quote <mark style="background-color: #ffd700">this</mark> "#,
            r#"<img src="a.png" alt="logo" title="The &quot;logo&quot;" width="32" height="50%"> part"#
        );
        for (format, copied) in [
            (TextSelectionFormat::Markdown, md.to_owned()),
            (TextSelectionFormat::Html, format!("<p>{md}</p>")),
        ] {
            let source = doc(md);
            let out = match format {
                TextSelectionFormat::Html => to_html(&source),
                _ => to_markdown(&source),
            };
            assert_eq!(out, copied);
        }
        assert_eq!(doc(md), Parser::new().html(&format!("<p>{md}</p>")));
        // One of no size stays Markdown's own, a highlight of no color the
        // view's.
        let md = "<mark>a</mark> ![logo](a.png)";
        assert_eq!(to_markdown(&doc(md)), md);
    }

    #[test]
    fn a_color_that_is_no_css_color_is_not_written() {
        // The app's document may carry anything; a style carries colors only.
        let doc = Document::new(vec![Block::paragraph(vec![Inline::TextStyle {
            content: vec![Inline::text("x")],
            color: Some("red; background: url(a.png)".into()),
        }])]);
        let reported = Reported {
            text: "x".into(),
            start: None,
        };
        for format in [TextSelectionFormat::Markdown, TextSelectionFormat::Html] {
            let out = selected(&doc, &Source::None, &reported, format);
            assert!(!out.contains("style"), "{out}");
            assert!(out.contains('x'), "{out}");
        }
    }

    #[test]
    fn across_blocks() {
        let md = "# Head\n\n- one\n- two *x*\n- three\n\n```rust\nlet a = 1;\nlet b = 2;\n```";
        assert_eq!(
            sel(md, "two x\nthree\nlet a", TextSelectionFormat::Markdown),
            "- two *x*\n- three\n\n```rust\nlet a\n```"
        );
        assert_eq!(
            sel(md, "ad\none", TextSelectionFormat::Html),
            "<h1>ad</h1>\n<ul><li>one</li></ul>"
        );
    }

    #[test]
    fn ordered_list_keeps_its_numbers() {
        let md = "1. a\n2. b\n3. c";
        assert_eq!(sel(md, "b\nc", TextSelectionFormat::Markdown), "2. b\n3. c");
    }

    #[test]
    fn a_tight_list_stays_tight_around_the_lists_in_it() {
        for md in [
            "- a\n  - b\n    1. c\n    2. d\n- e",
            "1. a\n   - [x] b\n2. c",
        ] {
            let copied = to_markdown(&doc(md));
            assert_eq!(copied, md);
            assert_eq!(doc(&copied), doc(md));
        }
        assert_eq!(
            to_html(&doc("- a\n  - b\n- c")),
            "<ul><li>a\n<ul><li>b</li></ul></li><li>c</li></ul>"
        );
        // A loose list keeps its empty lines, and its paragraphs.
        let md = "- a\n\n  - b\n\n- c";
        assert_eq!(to_markdown(&doc(md)), md);
        assert_eq!(
            to_html(&doc(md)),
            "<ul><li><p>a</p>\n<ul><li>b</li></ul></li><li>c</li></ul>"
        );
        // A list that would not start right under the text it follows (it
        // starts at another number) keeps the empty line.
        let source = Parser::new().html("<ul><li>a<ol start=\"3\"><li>b</li></ol></li></ul>");
        let copied = to_markdown(&source);
        assert_eq!(doc(&copied).plain_text(), source.plain_text(), "{copied}");
    }

    // Platforms report a list item's marker before its text, a tab between.
    #[test]
    fn list_markers_in_the_copy_are_left_out() {
        let md = "- one\n- two\n\n1. first\n2. second\n\n- [ ] task";
        assert_eq!(
            sel(md, "e\n•\ttw", TextSelectionFormat::Markdown),
            "- e\n- tw"
        );
        assert_eq!(
            sel(md, "•\tone\n•\ttwo", TextSelectionFormat::Markdown),
            "- one\n- two"
        );
        assert_eq!(
            sel(md, "rst\n2.\tsec", TextSelectionFormat::Markdown),
            "1. rst\n2. sec"
        );
        assert_eq!(
            sel(md, "two\n1.\tfirst", TextSelectionFormat::Html),
            "<ul><li>two</li></ul>\n<ol><li>first</li></ol>"
        );
        // A copy's marker before the text, a space between (#3284).
        assert_eq!(
            sel(md, "• one\n• two", TextSelectionFormat::Markdown),
            "- one\n- two"
        );
        assert_eq!(
            sel(md, "rst\n2. sec", TextSelectionFormat::Markdown),
            "1. rst\n2. sec"
        );
        // A cell of a table row is no marker.
        assert_eq!(without_list_markers("1\t2"), "1\t2");
        assert_eq!(without_list_markers("1.5\tx"), "1.5\tx");
    }

    #[test]
    fn copied_character_references_stay_text() {
        let md = "Write \\&nbsp; or &amp;lt; at AT&T & Co;";
        assert_eq!(
            sel(
                md,
                "rite &nbsp; or &lt; at AT&T & Co;",
                TextSelectionFormat::Markdown
            ),
            "rite \\&nbsp; or \\&lt; at AT&T & Co;"
        );
        let source = Parser::new().html("<p>&amp;lt;b&amp;gt;</p>");
        assert_eq!(doc(&to_markdown(&source)).plain_text(), "&lt;b&gt;");
    }

    #[test]
    fn copied_hyphens_remain_a_paragraph() {
        for text in ["---", "------", "-- --", "--hello"] {
            let source = Parser::new().html(&format!("<p>{text}</p>"));
            let md = to_markdown(&source);
            assert_eq!(doc(&md).plain_text(), text);
        }
        assert_eq!(to_markdown(&doc("---")), "---");
    }

    // A paragraph that starts as a list item would: its number is its
    // text, not a marker (#3284).
    #[test]
    fn a_paragraph_starting_with_a_number_keeps_it() {
        let md = "2\\. place\n\nNext • point";
        assert_eq!(
            sel(
                md,
                "2. place\n\nNext • point",
                TextSelectionFormat::Markdown
            ),
            md
        );
        assert_eq!(sel(md, "2. pla", TextSelectionFormat::Markdown), "2\\. pla");
        assert_eq!(
            sel(md, "2. place\n\nNe", TextSelectionFormat::Html),
            "<p>2. place</p>\n<p>Ne</p>"
        );
        assert_eq!(sel(md, "• point", TextSelectionFormat::Markdown), "• point");
        assert_eq!(
            sel("\\- dash\n\nx", "- da", TextSelectionFormat::Markdown),
            "\\- da"
        );
        // A number that starts no list item stays as it is.
        assert_eq!(
            sel("2.5 kg\n\nx", "2.5 k", TextSelectionFormat::Markdown),
            "2.5 k"
        );
    }

    #[test]
    fn overlapping_matches_use_utf16_distance_and_keep_the_earlier_tie() {
        let plain = "😀  a a a a";
        // The overlapping matches start at UTF-16 positions 4, 6 and 8.
        for (start, expected) in [
            (None, (6, 9)),
            (Some(5), (6, 9)),
            (Some(6), (8, 11)),
            (Some(7), (8, 11)),
            (Some(u32::MAX), (10, 13)),
        ] {
            assert_eq!(
                locate(plain, shown(plain), "a a", || start.map(Hint::Utf16)),
                Some(expected)
            );
        }
        let plain = "abababac";
        assert_eq!(locate(plain, shown(plain), "ababac", || None), Some((2, 8)));
    }

    #[test]
    #[ignore]
    fn bench_locate_repeated_text() {
        let plain = "item ".repeat(20_000);
        let hay = shown(&plain);
        let text = "item ".repeat(8);
        let start = std::time::Instant::now();
        let found = locate(&plain, hay, &text, || Some(Hint::Utf16(90_000)));
        eprintln!("locate repeated: {:?}", start.elapsed());
        assert_eq!(found, Some((90_000, 90_039)));
    }

    #[test]
    fn repeated_text_by_start() {
        let md = "same\n\nsame";
        let reported = Reported {
            text: "same".into(),
            start: Some(Start::Copy(5)),
        };
        let d = doc(md);
        let source = Source::Markdown(md.into());
        let out = selected(&d, &source, &reported, TextSelectionFormat::Html);
        assert_eq!(out, "<p>same</p>");
        let plain = d.plain_text();
        assert_eq!(
            locate(&plain, shown(&plain), "same", || Some(Hint::Utf16(5))),
            Some((6, 10))
        );
        assert_eq!(
            locate(&plain, shown(&plain), "same", || Some(Hint::Utf16(0))),
            Some((0, 4))
        );
    }

    #[test]
    fn marker_readings_keep_independent_overlapping_matches() {
        let plain = "x\nx\nx\n• x";
        let text = "x\n• x";
        let bare = without_list_markers(text);
        for (pos, expected) in [(0, (0, 3)), (2, (2, 5))] {
            let mut seen = 0;
            let hay = shown(plain).inspect(|_| seen += 1);
            let mut search = Search {
                plain,
                start: || Some(Hint::Byte(pos)),
                literal: Matcher::new(text, plain.len()),
                item: Matcher::new(&bare, plain.len()),
            };
            search.scan(hay);
            assert_eq!(search.literal.unwrap().range(), Some((4, 11)));
            assert_eq!(search.item.unwrap().range(), Some(expected));
            assert_eq!(seen, 5);
        }
    }

    #[test]
    fn an_exact_match_in_text_with_math_keeps_the_selected_line_break() {
        let d = doc("one\n\n$$\nx^2\n$$\n\ntwo");
        let reported = Reported {
            text: "one\n".into(),
            start: Some(Start::Content(0)),
        };
        assert_eq!(
            selected(&d, &Source::None, &reported, TextSelectionFormat::Markdown),
            "one\n\n$$\nx^2\n$$"
        );
    }

    #[test]
    fn absent_text_does_not_need_a_position_in_the_copy() {
        let plain = "同一行\n同一行";
        assert_eq!(
            locate(plain, shown(plain), "同一段", || panic!("no match")),
            None
        );
        let reported = Reported {
            text: "<custom>".into(),
            start: Some(Start::Content(4)),
        };
        assert_eq!(
            selected(
                &doc("- 同一行\n- 同一行"),
                &Source::None,
                &reported,
                TextSelectionFormat::Html
            ),
            "<p>&lt;custom&gt;</p>"
        );
    }

    #[test]
    fn repeated_list_items_use_the_start_in_the_copy() {
        let d = doc("1. x\n2. **x**\n3. [x](https://example.com)");
        for text in ["2. x", "2.\tx", "x"] {
            let reported = Reported {
                text: text.into(),
                start: Some(Start::Content(1)),
            };
            assert_eq!(
                selected(&d, &Source::None, &reported, TextSelectionFormat::Markdown),
                "2. **x**"
            );
            assert_eq!(
                selected(&d, &Source::None, &reported, TextSelectionFormat::Html),
                r#"<ol start="2"><li><strong>x</strong></li></ol>"#
            );
        }
    }

    #[test]
    fn a_copied_marker_does_not_match_literal_text_in_another_block() {
        let d = doc("- [x] **x**\n\n✓ x");
        for (at, expected) in [(0, "- [x] **x**"), (1, "✓ x")] {
            let reported = Reported {
                text: "✓ x".into(),
                start: Some(Start::Content(at)),
            };
            assert_eq!(
                selected(&d, &Source::None, &reported, TextSelectionFormat::Markdown),
                expected
            );
        }
    }

    #[test]
    fn partial_selection_counts_utf16_units_in_list_text() {
        for (md, at) in [
            ("- 😀x\n- 😀**x**\n- 😀x", 5), // two emoji and the first x
            ("- x\n- 😀**x**\n- x", 3),     // the guessed byte falls inside the emoji
        ] {
            let reported = Reported {
                text: "x".into(),
                start: Some(Start::Content(at)),
            };
            assert_eq!(
                selected(
                    &doc(md),
                    &Source::None,
                    &reported,
                    TextSelectionFormat::Markdown
                ),
                "- **x**"
            );
        }
    }

    #[test]
    fn repeated_list_items_skip_controls_and_long_numbers() {
        for (md, text, expected) in [
            ("- [ ] x\n- [x] **x**\n- [ ] x", "✓ x", "- [x] **x**"),
            ("- [x] x\n- [x] **x**\n- [ ] x", "☑ x", "- [x] **x**"),
            ("- [x] x\n- [ ] **x**\n- [ ] x", "☐ x", "- [ ] **x**"),
            ("1000. x\n1001. **x**\n1002. x", "x", "1001. **x**"),
            ("- ![a](cid:logo)\n- **x**\n- *x*", "x", "- **x**"),
        ] {
            let reported = Reported {
                text: text.into(),
                start: Some(Start::Content(1)),
            };
            assert_eq!(
                selected(
                    &doc(md),
                    &Source::None,
                    &reported,
                    TextSelectionFormat::Markdown
                ),
                expected
            );
        }
    }

    #[test]
    fn repeated_items_count_prefixes_embedded_in_deferred_texts() {
        let d = doc("1. x\n2. x\n3. **x**\n4. x\n5. x");
        // Only the second item is a single text containing its own marker.
        let widths = Rc::new(HashMap::from([(0, vec![0, 3, 0, 0, 0])]));
        let reported = Reported {
            text: "3. x".into(),
            start: Some(Start::WithEmbedded(5, widths)),
        };
        assert_eq!(
            selected(&d, &Source::None, &reported, TextSelectionFormat::Markdown),
            "3. **x**"
        );
    }

    #[test]
    fn repeated_links_skip_image_alt_in_the_same_or_preceding_item() {
        for sep in ["", "\n- "] {
            let md = (0..8)
                .map(|i| format!("- ![abcd](a.png){sep}[abcd](https://example.com/{i})"))
                .collect::<Vec<_>>()
                .join("\n");
            let d = doc(&md);
            for i in 0..8 {
                let reported = Reported {
                    text: "cd".into(),
                    start: Some(Start::Content(4 * i + 2)),
                };
                assert_eq!(
                    selected(&d, &Source::None, &reported, TextSelectionFormat::Markdown),
                    format!("- [cd](https://example.com/{i})")
                );
            }
        }
    }

    #[test]
    fn repeated_items_count_internal_breaks_but_not_layout_separators() {
        let d = doc("a  \nb\n\n- x\n- **x**\n- x");
        let reported = Reported {
            text: "x".into(),
            start: Some(Start::Content(4)), // a, hard break, b, first x
        };
        assert_eq!(
            selected(&d, &Source::None, &reported, TextSelectionFormat::Markdown),
            "- **x**"
        );
    }

    // #2121: a copy leaves formulas out, so the reported text lacks them.
    #[test]
    fn a_part_keeps_the_formulas_inside_it() {
        let md = "First two\n\nAlpha $x^2$ omega\n\nLast two";
        assert_eq!(
            sel(md, "Alpha  omega\nLast two", TextSelectionFormat::Markdown),
            "Alpha $x^2$ omega\n\nLast two"
        );
        let md = "First four\n\nAlpha **bold** $x^2$ omega\n\nLast four";
        assert_eq!(
            sel(
                md,
                "Alpha bold  omega\nLast four",
                TextSelectionFormat::Markdown
            ),
            "Alpha **bold** $x^2$ omega\n\nLast four"
        );
        let md = "First three\n\n$$\nx^2\n$$\n\nLast three";
        assert_eq!(
            sel(md, "First three\nLast three", TextSelectionFormat::Markdown),
            md
        );
        // From the end of the first line: the block's line break leads.
        assert_eq!(
            sel(md, "\nLast three", TextSelectionFormat::Markdown),
            "$$\nx^2\n$$\n\nLast three"
        );
        assert_eq!(
            sel(md, "First three\n", TextSelectionFormat::Markdown),
            "First three\n\n$$\nx^2\n$$"
        );
        // Within a line, an atom at the edge stays out.
        let md = "Alpha $x^2$ omega";
        assert_eq!(sel(md, " omega", TextSelectionFormat::Markdown), "omega");
    }

    #[test]
    fn a_reported_formula_still_matches() {
        // A typeset formula copies as its source (`copyText`).
        let md = "Alpha $x^2$ omega";
        assert_eq!(
            sel(md, "pha $x^2$ om", TextSelectionFormat::Markdown),
            "pha $x^2$ om"
        );
        // One shown as its TeX (not typeset) reads as that.
        assert_eq!(
            sel(md, "pha x^2 om", TextSelectionFormat::Markdown),
            "pha $x^2$ om"
        );
    }

    #[test]
    fn a_formula_copied_as_its_source_keeps_the_markup_around_it() {
        let md = "First two\n\nAlpha **bold** $x^2$ omega\n\nLast two";
        assert_eq!(
            sel(
                md,
                "Alpha bold $x^2$ omega\nLast two",
                TextSelectionFormat::Markdown
            ),
            "Alpha **bold** $x^2$ omega\n\nLast two"
        );
        // All of it selected: the source as written.
        let md = "Alpha **bold** $x^2$ omega";
        assert_eq!(
            sel(md, "Alpha bold $x^2$ omega", TextSelectionFormat::Markdown),
            md
        );
        assert!(
            sel(md, "Alpha bold $x^2$ omega", TextSelectionFormat::Html)
                .contains("<strong>bold</strong>"),
        );
    }

    #[test]
    fn copied_pipes_stay_in_the_cell() {
        let html = "<table><tr><th>A</th><th>B</th></tr><tr><td>a|b</td><td><code>c|d</code></td></tr></table>";
        let md = to_markdown(&Parser::new().html(html));
        assert_eq!(md, "| A | B |\n| --- | --- |\n| a\\|b | `c\\|d` |");
        assert_eq!(doc(&md).plain_text(), "A\tB\na|b\tc|d");
    }

    #[test]
    fn table_rows_keep_the_header() {
        let md = "| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |";
        assert_eq!(
            sel(md, "3\t4", TextSelectionFormat::Markdown),
            "| a | b |\n| --- | --- |\n| 3 | 4 |"
        );
    }

    #[test]
    fn copied_spanning_cells_keep_their_columns() {
        let html = "<table><tr><th colspan=2>Group</th><th>C</th></tr>\
                    <tr><td>A</td><td>B</td><td>3</td></tr>\
                    <tr><td colspan=2>Total</td><td>4</td></tr></table>";
        let md = to_markdown(&Parser::new().html(html));
        assert_eq!(
            md,
            "| Group |  | C |\n| --- | --- | --- |\n| A | B | 3 |\n| Total |  | 4 |"
        );
        assert!(matches!(&doc(&md).blocks[..], [Block::Table(_)]));
    }

    /// A table without a header copies without one: no empty header row
    /// in its HTML, its first row as Markdown's (which needs one), and
    /// its plain text has no blank line first.
    #[test]
    fn headless_table_copies() {
        let html = "<table><tr><td>a</td><td>b</td></tr><tr><td>1</td><td>2</td></tr></table>";
        let doc = Parser::new().html(html);
        assert_eq!(doc.plain_text(), "a\tb\n1\t2");
        assert_eq!(
            to_html(&doc),
            "<table><tbody><tr><td>a</td><td>b</td></tr><tr><td>1</td><td>2</td></tr></tbody></table>"
        );
        assert_eq!(to_markdown(&doc), "| a | b |\n| --- | --- |\n| 1 | 2 |");
        let reported = Reported {
            text: "1\t2".to_owned(),
            start: None,
        };
        assert_eq!(
            selected(
                &doc,
                &Source::Html(html.to_owned()),
                &reported,
                TextSelectionFormat::Markdown
            ),
            "| 1 | 2 |\n| --- | --- |"
        );
    }

    /// The reader leaves a row short that misses many cells. Copied as the
    /// header it is filled up: Markdown reads no table whose header has fewer
    /// cells than the line under it.
    #[test]
    fn a_short_first_row_copies_as_a_full_header() {
        let wide = "<td>b</td>".repeat(70);
        for cell in ["td", "th"] {
            let first = format!("<{cell}>a</{cell}>");
            let html = format!("<table><tr>{first}</tr><tr>{wide}</tr></table>");
            let md = to_markdown(&Parser::new().html(&html));
            let copied = doc(&md);
            let [Block::Table(table)] = &copied.blocks[..] else {
                panic!("{cell}: {md}");
            };
            assert_eq!(table.head.len(), 70, "{cell}");
            assert_eq!(table.rows.len(), 1, "{cell}");
            assert_eq!(table.rows[0].len(), 70, "{cell}");
        }
    }

    #[test]
    fn copied_code_keeps_a_fence_inside_the_block() {
        for run in ["```", "````", "```````"] {
            let html = format!("<pre>before\n{run}\nafter</pre>");
            let source = Parser::new().html(&html);
            let md = to_markdown(&source);
            assert_eq!(doc(&md).plain_text(), source.plain_text(), "{md}");
            assert_eq!(doc(&md).blocks.len(), 1);
        }
    }

    /// Copied as Markdown, an inline code span reads back as the same
    /// code, whatever backticks or edge spaces it holds.
    #[test]
    fn inline_code_round_trips_through_markdown() {
        for code in ["a``b", "a```b", "``", "`a`", " a ", "`", "a`b"] {
            let source = Parser::new().html(&format!("<p><code>{code}</code></p>"));
            assert_eq!(source.plain_text(), code);
            let md = to_markdown(&source);
            let read = Parser::new().markdown(&md);
            assert_eq!(read.plain_text(), code, "copied as {md:?}");
        }
    }

    #[test]
    fn unknown_text_falls_back() {
        assert_eq!(
            sel("abc", "<x>", TextSelectionFormat::Html),
            "<p>&lt;x&gt;</p>"
        );
    }

    #[test]
    fn preserved_line_breaks_copy_across_formats() {
        let doc = Parser::new()
            .options(crate::text_view::MarkdownOptions {
                preserve_line_breaks: true,
                ..Default::default()
            })
            .markdown("one\ntwo");
        assert_eq!(doc.plain_text(), "one\ntwo");
        assert_eq!(to_html(&doc), "<p>one<br>two</p>");
        assert_eq!(to_markdown(&doc), "one\\\ntwo");
    }

    #[test]
    fn wrapped_code_and_math_keep_their_contents() {
        for md in ["See `a\n2. b` here", "See $x =\n2. y$ here"] {
            let copied = to_markdown(&doc(md));
            assert_eq!(copied, md.replace('\n', " "), "{copied}");
        }
    }

    #[test]
    fn line_breaks_stay_in_their_cell_heading_and_paragraph() {
        // A cell and a heading are one line in Markdown: a backslash at its
        // end is no break there.
        for md in ["| a<br>b |\n| --- |\n| c<br>**d<br>e** |", "# a<br>b\n\nc"] {
            let copied = to_markdown(&doc(md));
            assert_eq!(copied, md);
            assert_eq!(doc(&copied), doc(md));
        }
        // A line after a break starts no list, heading or rule.
        for text in ["- b", "+ b", "1. b", "---", "===", ":-:", ":--", "--:"] {
            let source = Parser::new().html(&format!("<p>a<br>{text}</p>"));
            let copied = to_markdown(&source);
            assert_eq!(doc(&copied), source, "{copied}");
        }
    }

    #[test]
    fn leading_empty_text_blocks_do_not_shift_selection_offsets() {
        for md in [
            "---\n\nHello **world**",
            "![](banner.png)\n\nHello **world**",
            "---\n\n---\n\nHello **world**",
            "---\n\n![](banner.png)\n\nHello **world**",
        ] {
            assert_eq!(
                sel(md, "He", TextSelectionFormat::Markdown),
                "He",
                "markdown: {md:?}"
            );
            assert_eq!(
                sel(md, "He", TextSelectionFormat::Html),
                "<p>He</p>",
                "html: {md:?}"
            );
            assert_eq!(
                sel(md, "world", TextSelectionFormat::Markdown),
                "**world**",
                "markdown: {md:?}"
            );
            assert_eq!(
                sel(md, "world", TextSelectionFormat::Html),
                "<p><strong>world</strong></p>",
                "html: {md:?}"
            );
        }
    }

    #[test]
    fn empty_text_blocks_between_paragraphs_keep_selection_offsets() {
        for md in [
            "Hello\n\n---\n\n**world**",
            "---\n\nHello\n\n---\n\n**world**\n\n---",
        ] {
            assert_eq!(
                sel(md, "He", TextSelectionFormat::Markdown),
                "He",
                "markdown: {md:?}"
            );
            assert_eq!(
                sel(md, "He", TextSelectionFormat::Html),
                "<p>He</p>",
                "html: {md:?}"
            );
            assert_eq!(
                sel(md, "world", TextSelectionFormat::Markdown),
                "**world**",
                "markdown: {md:?}"
            );
            assert_eq!(
                sel(md, "world", TextSelectionFormat::Html),
                "<p><strong>world</strong></p>",
                "html: {md:?}"
            );
            assert_eq!(
                sel(md, "llo\nwor", TextSelectionFormat::Markdown),
                "llo\n\n---\n\n**wor**",
                "markdown: {md:?}"
            );
            assert_eq!(
                sel(md, "llo\nwor", TextSelectionFormat::Html),
                "<p>llo</p>\n<hr>\n<p><strong>wor</strong></p>",
                "html: {md:?}"
            );
        }

        let with_image = "Hello\n\n![](banner.png)\n\n**world**";
        assert_eq!(sel(with_image, "He", TextSelectionFormat::Markdown), "He");
        assert_eq!(
            sel(with_image, "He", TextSelectionFormat::Html),
            "<p>He</p>"
        );
        assert_eq!(
            sel(with_image, "world", TextSelectionFormat::Markdown),
            "**world**"
        );
        assert_eq!(
            sel(with_image, "world", TextSelectionFormat::Html),
            "<p><strong>world</strong></p>"
        );
        assert_eq!(
            sel(with_image, "llo\nwor", TextSelectionFormat::Markdown),
            "llo\n\n![](banner.png)\n\n**wor**"
        );
        assert_eq!(
            sel(with_image, "llo\nwor", TextSelectionFormat::Html),
            "<p>llo</p>\n<p><img src=\"banner.png\" alt=\"\"></p>\n<p><strong>wor</strong></p>"
        );
    }

    #[test]
    fn sourced_closing_math_delimiter_stays_on_utf8_boundary() {
        let locate_doc = |d: &Document, needle: &str, start: Option<u32>| {
            let (plain, atoms, _) = atom_spans(d, None);
            let hay = hay_for(&plain, &atoms, Some(1), Some(2), false);
            locate(&plain, hay.iter().copied(), needle, || {
                start.map(Hint::Utf16)
            })
        };

        // Inline formulas ending with 2-, 3-, and 4-byte UTF-8 characters
        // followed immediately by multi-byte text.
        for (tex, suffix) in [
            ("α", "α$"),
            ("π", "π$"),
            ("∑", "∑$"),
            ("∞", "∞$"),
            ("中文", "文$"),
            ("x + π", "π$"),
            ("𝑥", "𝑥$"),
        ] {
            let md = format!("前${tex}$后");
            let d = doc(&md);
            let plain = d.plain_text();

            let start_of_tex = "前".len();
            let end_of_tex = start_of_tex + tex.len();
            let full = format!("${tex}$");
            let with_after = format!("${tex}$后");
            let suffix_len = suffix.trim_end_matches('$').len();
            let near_close = plain[..end_of_tex].encode_utf16().count() as u32;

            assert_eq!(
                locate_doc(&d, &full, None),
                Some((start_of_tex, end_of_tex)),
                "full formula: {tex:?}"
            );
            assert_eq!(
                locate_doc(&d, suffix, None),
                Some((end_of_tex - suffix_len, end_of_tex)),
                "formula suffix: {tex:?}"
            );
            assert_eq!(
                locate_doc(&d, &with_after, None),
                Some((start_of_tex, plain.len())),
                "formula with trailing CJK: {tex:?}"
            );
            assert_eq!(
                locate_doc(&d, "$后", None),
                Some((end_of_tex, plain.len())),
                "closing delimiter into trailing CJK: {tex:?}"
            );
            assert_eq!(
                locate_doc(&d, "前$", None),
                Some((0, start_of_tex)),
                "leading CJK into opening delimiter: {tex:?}"
            );
            assert_eq!(
                locate_doc(&d, "$", Some(near_close)),
                None,
                "closing delimiter alone: {tex:?}"
            );

            assert_eq!(sel(&md, &full, TextSelectionFormat::Markdown), full);
            assert_eq!(sel(&md, suffix, TextSelectionFormat::Markdown), full);
            assert_eq!(
                sel(&md, &with_after, TextSelectionFormat::Markdown),
                with_after
            );
            assert_eq!(
                sel(&md, &with_after, TextSelectionFormat::Html),
                format!("<p><span class=\"math\">${tex}$</span>后</p>")
            );
            assert_eq!(sel(&md, "$后", TextSelectionFormat::Markdown), "后");
            assert_eq!(sel(&md, "前$", TextSelectionFormat::Markdown), "前");
            assert_eq!(
                selected(
                    &d,
                    &Source::Markdown(md),
                    &Reported {
                        text: "$".into(),
                        start: Some(Start::Copy(near_close)),
                    },
                    TextSelectionFormat::Markdown,
                ),
                "\\$"
            );
        }

        // Disambiguating `"$中"` when the formula also starts with `'中'`.
        let repeated = "前$中文$中";
        let d = doc(repeated);
        let plain = d.plain_text();
        let near_close = plain[.."前中文".len()].encode_utf16().count() as u32;
        assert_eq!(
            locate_doc(&d, "$中", Some(near_close)),
            Some(("前中文".len(), plain.len()))
        );
        assert_eq!(
            selected(
                &d,
                &Source::Markdown(repeated.to_owned()),
                &Reported {
                    text: "$中".into(),
                    start: Some(Start::Copy(near_close)),
                },
                TextSelectionFormat::Markdown,
            ),
            "中"
        );

        // Formula at the very end of `plain` (end == plain.len()).
        for md in ["$α$", "值=$∑$", "前$$π$$"] {
            let d = doc(md);
            let plain = d.plain_text();
            let near_end = plain.encode_utf16().count() as u32;
            assert_eq!(locate_doc(&d, "$", Some(near_end)), None, "{md:?}");
            assert_eq!(
                selected(
                    &d,
                    &Source::Markdown(md.to_owned()),
                    &Reported {
                        text: "$".into(),
                        start: Some(Start::Copy(near_end)),
                    },
                    TextSelectionFormat::Markdown,
                ),
                "\\$",
                "{md:?}"
            );
        }
        assert_eq!(sel("$α$", "$α$", TextSelectionFormat::Markdown), "$α$");
        assert_eq!(sel("$α$", "α$", TextSelectionFormat::Markdown), "$α$");
        assert_eq!(
            sel("$α$", "$α$", TextSelectionFormat::Html),
            "<p><span class=\"math\">$α$</span></p>"
        );
        assert_eq!(sel("值=$∑$", "$∑$", TextSelectionFormat::Markdown), "$∑$");
        assert_eq!(sel("值=$∑$", "∑$", TextSelectionFormat::Markdown), "$∑$");
        assert_eq!(sel("前$$π$$", "$π$", TextSelectionFormat::Markdown), "$π$");

        // Adjacent inline formulas ending in multi-byte characters.
        let adjacent = Document::new(vec![Block::paragraph(vec![
            Inline::text("a "),
            Inline::Math { tex: "α".into() },
            Inline::Math { tex: "π".into() },
            Inline::text(" b"),
        ])]);
        assert_eq!(locate_doc(&adjacent, "$α$", None), Some((2, 4)));
        assert_eq!(locate_doc(&adjacent, "$π$", None), Some((4, 6)));
        assert_eq!(locate_doc(&adjacent, "$$", None), None);
        assert_eq!(
            selected(
                &adjacent,
                &Source::None,
                &Reported {
                    text: "$α$".into(),
                    start: None,
                },
                TextSelectionFormat::Markdown,
            ),
            "$α$"
        );
        assert_eq!(
            selected(
                &adjacent,
                &Source::None,
                &Reported {
                    text: "$π$".into(),
                    start: None,
                },
                TextSelectionFormat::Markdown,
            ),
            "$π$"
        );
        assert_eq!(
            selected(
                &adjacent,
                &Source::None,
                &Reported {
                    text: "$$".into(),
                    start: None,
                },
                TextSelectionFormat::Markdown,
            ),
            "\\$\\$"
        );

        // Display/block formula containing multi-byte UTF-8 characters.
        let block_md = "前\n\n$$\nα + ∑\n$$\n\n中";
        assert_eq!(
            sel(block_md, "前\n中", TextSelectionFormat::Markdown),
            block_md
        );
        assert_eq!(
            sel(block_md, "\n中", TextSelectionFormat::Markdown),
            "$$\nα + ∑\n$$\n\n中"
        );
        assert_eq!(
            sel(block_md, "前\n", TextSelectionFormat::Markdown),
            "前\n\n$$\nα + ∑\n$$"
        );
        assert_eq!(
            sel(block_md, "α + ∑", TextSelectionFormat::Markdown),
            "$$\nα + ∑\n$$"
        );
    }

    #[test]
    fn formula_block_and_mixed_math_copy_as_markdown_and_html() {
        // Formula block selected alone.
        let single_md = "$$\nx^2\n$$";
        assert_eq!(
            sel(single_md, "$$\nx^2\n$$", TextSelectionFormat::Markdown),
            "$$\nx^2\n$$"
        );
        assert_eq!(
            sel(single_md, "$$\nx^2\n$$", TextSelectionFormat::Html),
            "<div class=\"math\">$$x^2$$</div>"
        );

        // Both inline formula and formula block in one selection.
        let mixed = "Given $a^2 + b^2 = c^2$, we have:\n\n$$\n\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}\n$$\n\nHence the Gaussian integral converges.";
        let copied_both = "Given $a^2 + b^2 = c^2$, we have:\n\n$$\n\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}\n$$\n\nHence the Gaussian integral converges.";
        assert_eq!(
            sel(mixed, copied_both, TextSelectionFormat::Markdown),
            mixed
        );
        let mixed_html = sel(mixed, copied_both, TextSelectionFormat::Html);
        assert!(
            mixed_html.contains("<span class=\"math\">$a^2 + b^2 = c^2$</span>")
                && mixed_html.contains(
                    "<div class=\"math\">$$\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}$$</div>"
                ),
            "unexpected mixed html: {mixed_html}"
        );

        // Partial selection spanning an inline formula and a formula block.
        let partial_copy =
            "have:\n\n$$\n\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}\n$$\n\nHence";
        assert_eq!(
            sel(mixed, partial_copy, TextSelectionFormat::Markdown),
            "have:\n\n$$\n\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}\n$$\n\nHence"
        );
        let partial_mixed = "$a^2 + b^2 = c^2$, we have:\n\n$$\n\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}\n$$\n\nHence";
        assert_eq!(
            sel(mixed, partial_mixed, TextSelectionFormat::Markdown),
            partial_mixed
        );
        assert_eq!(
            sel(mixed, partial_mixed, TextSelectionFormat::Html),
            "<p><span class=\"math\">$a^2 + b^2 = c^2$</span>, we have:</p>\n<div class=\"math\">$$\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}$$</div>\n<p>Hence</p>"
        );

        // Inline formula copied with `$…$` while a custom-rendered formula block is omitted.
        let omitted_block =
            "Given $a^2 + b^2 = c^2$, we have:\n\nHence the Gaussian integral converges.";
        assert_eq!(
            sel(mixed, omitted_block, TextSelectionFormat::Markdown),
            mixed
        );
        assert!(
            sel(mixed, omitted_block, TextSelectionFormat::Html)
                .contains("<div class=\"math\">$$\\int_0^\\infty"),
        );

        // Un-typesettable formula block (no `$$`) next to a typeset inline formula (`$…$`).
        let un_typeset_block = "Start $a^2$ mid\n\n$$\n\\unknowncmd\n$$\n\nEnd";
        assert_eq!(
            sel(
                un_typeset_block,
                "Start $a^2$ mid\n\n\\unknowncmd\n\nEnd",
                TextSelectionFormat::Markdown
            ),
            un_typeset_block
        );
        assert_eq!(
            sel(
                un_typeset_block,
                "Start $a^2$ mid\n\n\\unknowncmd\n\nEnd",
                TextSelectionFormat::Html
            ),
            "<p>Start <span class=\"math\">$a^2$</span> mid</p>\n<div class=\"math\">$$\\unknowncmd$$</div>\n<p>End</p>"
        );

        // Un-typesettable inline formula (no `$`) next to a typeset formula block (`$$\n…\n$$`).
        let un_typeset_inline = "Start $\\unknowncmd$ mid\n\n$$\nx^2\n$$\n\nEnd";
        assert_eq!(
            sel(
                un_typeset_inline,
                "Start \\unknowncmd mid\n\n$$\nx^2\n$$\n\nEnd",
                TextSelectionFormat::Markdown
            ),
            un_typeset_inline
        );
        assert_eq!(
            sel(
                un_typeset_inline,
                "Start \\unknowncmd mid\n\n$$\nx^2\n$$\n\nEnd",
                TextSelectionFormat::Html
            ),
            "<p>Start <span class=\"math\">$\\unknowncmd$</span> mid</p>\n<div class=\"math\">$$x^2$$</div>\n<p>End</p>"
        );

        // Typeset formula alongside an omitted image with non-empty alt text.
        let with_image = "Look $x^2$\n\n![diagram](a.png)\n\nDone";
        assert_eq!(
            sel(
                with_image,
                "Look $x^2$\n\nDone",
                TextSelectionFormat::Markdown
            ),
            with_image
        );
        assert_eq!(
            sel(with_image, "Look $x^2$\n\nDone", TextSelectionFormat::Html),
            "<p>Look <span class=\"math\">$x^2$</span></p>\n<p><img src=\"a.png\" alt=\"diagram\"></p>\n<p>Done</p>"
        );

        // Repeated formula blocks disambiguated by `reported.start`.
        let repeated = "One\n\n$$\nx^2\n$$\n\nTwo\n\n$$\nx^2\n$$\n\nThree";
        let d = doc(repeated);
        let second_start = repeated.rfind("$$\nx^2\n$$").unwrap();
        let plain_before = d.plain_text();
        let near_second = plain_before[..plain_before.rfind("x^2").unwrap()]
            .encode_utf16()
            .count() as u32;
        assert_eq!(
            selected(
                &d,
                &Source::Markdown(repeated.into()),
                &Reported {
                    text: "$$\nx^2\n$$".into(),
                    start: Some(Start::Copy(near_second)),
                },
                TextSelectionFormat::Markdown,
            ),
            "$$\nx^2\n$$"
        );
        let (_, atoms, _) = atom_spans(&d, None);
        let hay = hay_for(&plain_before, &atoms, Some(1), Some(2), false);
        let found_second = locate(&plain_before, hay.iter().copied(), "$$\nx^2\n$$", || {
            Some(Hint::Utf16(near_second))
        })
        .unwrap();
        assert!(second_start > 0);
        assert_eq!(
            found_second,
            (
                plain_before.rfind("x^2").unwrap(),
                plain_before.rfind("x^2").unwrap() + 3
            )
        );
    }

    #[test]
    fn repeated_word_after_image_alt_is_kept() {
        // Paragraph with image alt repeating the word that follows it.
        let md = "Links: ![Rust](r.png) Rust, ![GitHub](g.png) GitHub";
        let copied = "Links:  Rust,  GitHub";
        assert_eq!(sel(md, copied, TextSelectionFormat::Markdown), md);
        assert_eq!(
            sel(md, copied, TextSelectionFormat::Html),
            "<p>Links: <img src=\"r.png\" alt=\"Rust\"> Rust, <img src=\"g.png\" alt=\"GitHub\"> GitHub</p>"
        );

        // Same case inside a table cell.
        let table = "| Col |\n| --- |\n| Links: ![Rust](r.png) Rust, ![GitHub](g.png) GitHub |";
        assert_eq!(
            sel(
                table,
                "Col\nLinks:  Rust,  GitHub",
                TextSelectionFormat::Markdown
            ),
            table
        );
        assert!(
            sel(table, "Links:  Rust,  GitHub", TextSelectionFormat::Html)
                .contains("<img src=\"g.png\" alt=\"GitHub\"> GitHub"),
        );

        // Same case when the document also contains a formula.
        let with_formula = "Intro $x^2$\n\nLinks: ![Rust](r.png) Rust, ![GitHub](g.png) GitHub";
        let copied_with_formula = "Intro $x^2$\nLinks:  Rust,  GitHub";
        assert_eq!(
            sel(
                with_formula,
                copied_with_formula,
                TextSelectionFormat::Markdown
            ),
            with_formula
        );
        assert!(
            sel(with_formula, copied_with_formula, TextSelectionFormat::Html)
                .contains("<img src=\"g.png\" alt=\"GitHub\"> GitHub"),
        );
    }

    #[test]
    fn single_dollar_inline_query_never_matches_display_block() {
        let md = "$$\nx\n$$\n\n$$\ny\n$$\n\nInline $x$ end";
        let d = doc(md);
        let (plain, atoms, _) = atom_spans(&d, None);
        let hay = hay_for(&plain, &atoms, Some(1), Some(2), false);
        let inline_pos = plain.rfind('x').unwrap();
        // Even with reported.start pointing at the start (closer to `$$x$$`),
        // `$x$` must not match the display block.
        assert_eq!(
            locate(&plain, hay.iter().copied(), "$x$", || Some(Hint::Utf16(0))),
            Some((inline_pos, inline_pos + 1))
        );
        assert_eq!(
            selected(
                &d,
                &Source::Markdown(md.into()),
                &Reported {
                    text: "$x$".into(),
                    start: Some(Start::Copy(0)),
                },
                TextSelectionFormat::Markdown,
            ),
            "$x$"
        );
        assert_eq!(
            selected(
                &d,
                &Source::Markdown(md.into()),
                &Reported {
                    text: "$x$".into(),
                    start: Some(Start::Copy(0)),
                },
                TextSelectionFormat::Html,
            ),
            "<p><span class=\"math\">$x$</span></p>"
        );
        // Same check when the inline formula appears before the blocks.
        let before = "Inline $x$ start\n\n$$\nx\n$$\n\n$$\ny\n$$";
        let d_before = doc(before);
        let plain_before = d_before.plain_text();
        let near_block = plain_before.rfind('x').unwrap() as u32;
        assert_eq!(
            selected(
                &d_before,
                &Source::Markdown(before.into()),
                &Reported {
                    text: "$x$".into(),
                    start: Some(Start::Copy(near_block)),
                },
                TextSelectionFormat::Html,
            ),
            "<p><span class=\"math\">$x$</span></p>"
        );
        // Explicit `$$x$$` still matches the block.
        assert_eq!(
            selected(
                &d,
                &Source::Markdown(md.into()),
                &Reported {
                    text: "$$\nx\n$$".into(),
                    start: Some(Start::Copy(0)),
                },
                TextSelectionFormat::Html,
            ),
            "<div class=\"math\">$$x$$</div>"
        );
    }

    #[test]
    #[ignore]
    fn bench_selected_repetitive_with_atoms() {
        let make_table = |rows: usize| {
            let mut md = String::from(
                "Intro $x^2$\n\n| c0 | c1 | c2 | c3 | c4 | c5 | c6 | c7 |\n| --- | --- | --- | --- | --- | --- | --- | --- |\n",
            );
            for _ in 0..rows {
                md.push_str("| 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |\n");
            }
            md
        };
        for rows in [1_000, 4_000] {
            let md = make_table(rows);
            let d = doc(&md);
            let near_end = d.plain_text().encode_utf16().count().saturating_sub(200) as u32;
            let copied = "0\t0\t0\t0\t0\t0\t0\t0\n".repeat(4);
            let start = std::time::Instant::now();
            let out = selected(
                &d,
                &Source::Markdown(md),
                &Reported {
                    text: copied,
                    start: Some(Start::Copy(near_end)),
                },
                TextSelectionFormat::Markdown,
            );
            let elapsed = start.elapsed();
            assert!(out.contains("| 0 |"));
            eprintln!("bench 1 formula + {rows}x8 zeros table: {elapsed:?}");
        }

        let code = "=".repeat(40_000);
        let md = format!("![logo](l.png)\n\n```\n{code}\n```");
        let d = doc(&md);
        let near_end = d.plain_text().encode_utf16().count().saturating_sub(600) as u32;
        let copied = "=".repeat(500);
        let start = std::time::Instant::now();
        let out = selected(
            &d,
            &Source::Markdown(md),
            &Reported {
                text: copied.clone(),
                start: Some(Start::Copy(near_end)),
            },
            TextSelectionFormat::Markdown,
        );
        let elapsed = start.elapsed();
        assert!(out.contains(&copied));
        eprintln!("bench 1 image + 40,000 '=' code block: {elapsed:?}");
    }

    #[test]
    #[ignore]
    fn bench_selected_4000_formulas() {
        let mut md = String::with_capacity(64_000);
        for i in 0..4_000 {
            let _ = write!(md, "$x_{{{i}}} + 1$ ");
        }
        md.push_str("\n\n$$\n\\unknowncmd\n$$");
        let d = doc(&md);
        let source = Source::Markdown(md);
        for query in ["not_present", "$not_present$"] {
            // Run twice to measure steady-state (second call should hit the
            // validity cache / fast gates with zero repeated typesetting).
            for run in 1..=2 {
                let start = std::time::Instant::now();
                let _ = selected(
                    &d,
                    &source,
                    &Reported {
                        text: query.into(),
                        start: Some(Start::Copy(0)),
                    },
                    TextSelectionFormat::Markdown,
                );
                let elapsed = start.elapsed();
                eprintln!("bench 4,000 formulas miss {query:?} run {run}: {elapsed:?}");
                if run == 2 {
                    assert!(
                        elapsed < std::time::Duration::from_millis(25),
                        "4,000 formulas miss {query:?} took {elapsed:?}"
                    );
                }
            }
        }
        let near_end = d.plain_text().encode_utf16().count().saturating_sub(40) as u32;
        let query = "$x_{3999} + 1$\n\n\\unknowncmd";
        for run in 1..=2 {
            let start = std::time::Instant::now();
            let out = selected(
                &d,
                &source,
                &Reported {
                    text: query.into(),
                    start: Some(Start::Copy(near_end)),
                },
                TextSelectionFormat::Markdown,
            );
            let elapsed = start.elapsed();
            assert!(out.contains("$$\\n\\unknowncmd") || out.contains("$$\n\\unknowncmd\n$$"));
            eprintln!("bench 4,000 formulas mixed tail hit run {run}: {elapsed:?}");
            assert!(
                elapsed < std::time::Duration::from_millis(25),
                "4,000 formulas mixed tail hit run {run} took {elapsed:?}"
            );
        }

        // 8,000 formulas with a half-document selection (~40k+ bytes) containing
        // `$` and `\unknowncmd`, forcing `hay_for_typeset` across all 8,000 formulas.
        let mut md8 = String::with_capacity(128_000);
        for i in 0..8_000 {
            let _ = write!(md8, "$z_{{{i}}} + 1$ ");
        }
        md8.push_str("\n\n$$\n\\unknowncmd\n$$");
        let d8 = doc(&md8);
        let mut half = String::with_capacity(64_000);
        for i in 4_000..8_000 {
            let _ = write!(half, "$z_{{{i}}} + 1$ ");
        }
        half.push_str("absent_marker");
        let (plain8, atoms8, _) = atom_spans(&d8, None);
        for run in 1..=2 {
            let start = std::time::Instant::now();
            let hay8 = hay_for_typeset(&plain8, &atoms8, &half).unwrap();
            let elapsed = start.elapsed();
            assert!(!hay8.is_empty());
            eprintln!(
                "bench 8,000 formulas hay_for_typeset (half-doc selection) run {run}: {elapsed:?}"
            );
            if run == 2 {
                assert!(
                    elapsed < std::time::Duration::from_millis(15),
                    "8,000 formulas hay_for_typeset run {run} took {elapsed:?}"
                );
            }
        }
    }
}
