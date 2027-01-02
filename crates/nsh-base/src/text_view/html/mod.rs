//! HTML into a [`Document`]: fragments (an AI model's reply, HTML inside
//! Markdown) and whole pages (their body, as a reader mode shows it).
//!
//! html5ever builds the tree as a browser does (unclosed and misplaced tags
//! included); the reader then walks it in one of two contexts. In block
//! context each element is a block of the model, or a container whose
//! children are read in block context (a `<div>`, a `<section>`, an unknown
//! element holding blocks), and runs of inline content between blocks
//! become paragraphs. A link or formatting around blocks (a card's `<a>`)
//! goes around the content of each. In inline context elements are inline
//! content, and blocks met there (`<span><p>…</p></span>`) are their content
//! on lines of their own. Whitespace collapses as a browser collapses it,
//! except in `<pre>`.

use std::{collections::BTreeMap, mem, rc::Rc};

use html5ever::{LocalName, ParseOpts, local_name, parse_document, tendril::TendrilSink};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use regex::Regex;

use super::{
    Document, Parser,
    common::{Slugger, apply_patterns},
    document::{
        Alert, Block, CodeBlock, ColumnAlign, CustomNode, Image, ImageLength, Inline, ListItem,
        MAX_FILLED_CELLS, Table, TableCell, fill_row, inline_text,
    },
};

#[cfg(test)]
mod tests;

/// Elements below this depth are not read: the tree is walked recursively,
/// and malformed or hostile input may nest without bound.
const MAX_DEPTH: usize = 256;
/// How many links and formatting elements around a block are read: each is
/// made again for every block in them, and the input is untrusted.
const MAX_AROUND: usize = 16;

/// Columns a cell's `colspan` spans at most.
const MAX_COLSPAN: usize = 64;

/// A cell whose `rowspan` goes on into the rows below it.
struct Spanning {
    /// The column it starts at.
    column: usize,
    /// The columns it spans.
    span: usize,
    /// How many more rows it covers.
    rows: usize,
}

/// Elements that are blocks: read in block context, and the reason an
/// unknown element holding them is a container.
pub(super) fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "center"
            | "dd"
            | "details"
            | "dialog"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "legend"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "search"
            | "section"
            | "summary"
            | "table"
            | "ul"
    )
}

/// Elements whose content is never shown: metadata, scripts, form controls
/// and embedded objects with no text of their own.
pub(super) fn is_dropped(name: &str) -> bool {
    matches!(
        name,
        "audio"
            | "base"
            | "canvas"
            | "colgroup"
            | "datalist"
            | "embed"
            | "head"
            | "iframe"
            | "input"
            | "link"
            | "meta"
            | "noscript"
            | "object"
            | "option"
            | "param"
            | "script"
            | "select"
            | "source"
            | "style"
            | "svg"
            | "template"
            | "textarea"
            | "title"
            | "track"
            | "video"
    )
}

/// HTML's elements (the living standard's, and the obsolete ones browsers
/// still show), in order: a tag of another name in Markdown is text.
const ELEMENTS: &[&str] = &[
    "a",
    "abbr",
    "acronym",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "font",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "math",
    "menu",
    "meta",
    "meter",
    "nav",
    "nobr",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "param",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "search",
    "section",
    "select",
    "slot",
    "small",
    "source",
    "span",
    "strike",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "svg",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "tt",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];

/// Whether `name` (any case) is one of HTML's elements.
pub(crate) fn is_element(name: &str) -> bool {
    ELEMENTS
        .binary_search_by(|e| e.bytes().cmp(name.bytes().map(|b| b.to_ascii_lowercase())))
        .is_ok()
}

/// Void elements: a `<tag … />` extension of one of these names is left as
/// written, the rewrite to `<tag …></tag>` would add a second element.
pub(super) const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// HTML `source` (a fragment or a whole page) read into a document.
pub(crate) fn parse(parser: &Parser, source: &str) -> Document {
    Document::new(blocks(parser, source))
}

/// HTML fragment `source` read as blocks (flow HTML in Markdown), with
/// the parser's pattern extensions applied.
pub(crate) fn blocks(parser: &Parser, source: &str) -> Vec<Block> {
    let (_dom, body) = body(parser, source);
    Reader::new(parser).blocks_of(&body, 0, None)
}

/// How the element opened by tag `open` (`<div align="center">`) aligns
/// the blocks inside it.
pub(crate) fn opening_align(parser: &Parser, open: &str) -> ColumnAlign {
    let (_dom, body) = body(parser, open);
    let Some(element) = children(&body)
        .into_iter()
        .find(|c| element_name(c).is_some())
    else {
        return ColumnAlign::None;
    };
    match element_name(&element) {
        Some("center") => ColumnAlign::Center,
        _ => element_align(&element),
    }
}

/// HTML fragment `source` read as inline content (inline HTML in Markdown:
/// `<b>x</b>`, `<sup>2</sup>`, `<br>`). It is part of a longer text, so a
/// space at either end stays (one, collapsed), and pattern extensions are
/// left to the caller, which applies them to the whole text.
pub(crate) fn inlines(parser: &Parser, source: &str) -> Vec<Inline> {
    let (_dom, body) = body(parser, source);
    let mut reader = Reader::new(parser);
    let mut out = Vec::new();
    reader.inline_children(&body, &mut out, 0);
    // A block at the end leaves the line break that would separate it from
    // what follows in its block.
    let last = body
        .children
        .borrow()
        .iter()
        .rev()
        .find(|c| !is_blank_text(c))
        .cloned();
    if last.as_ref().and_then(element_name).is_some_and(is_block)
        && matches!(out.last(), Some(Inline::Break))
    {
        out.pop();
    }
    // html5ever drops whitespace before the body's first content.
    let mut ws = Whitespace {
        pending: source.starts_with(is_html_space),
        line_start: false,
    };
    let mut out = collapse(out, &mut ws);
    if ws.pending {
        push_text(&mut out, " ");
    }
    out
}

/// `source` parsed, and its body (the document itself if it has none).
///
/// The tree is returned to be held while the body is read: dropping it
/// empties its nodes (rcdom drops without recursion by taking every
/// node's children), those still referenced included.
fn body(parser: &Parser, source: &str) -> (RcDom, Handle) {
    let source = close_extension_tags(parser, source);
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(source.as_ref());
    let html = dom
        .document
        .children
        .borrow()
        .iter()
        .find(|c| element_name(c) == Some("html"))
        .cloned();
    let body = html
        .and_then(|html| {
            html.children
                .borrow()
                .iter()
                .find(|c| element_name(c) == Some("body"))
                .cloned()
        })
        .unwrap_or_else(|| dom.document.clone());
    (dom, body)
}

/// `source` with `<tag … />` of the extensions' tags written
/// `<tag …></tag>`: HTML ignores the slash of a non-void element, so the
/// element would otherwise hold everything after it, while extension tags
/// are written as JSX writes them.
fn close_extension_tags<'s>(parser: &Parser, source: &'s str) -> std::borrow::Cow<'s, str> {
    let mut source = std::borrow::Cow::Borrowed(source);
    for ext in &parser.extensions {
        let Some(tag) = ext.tag.as_deref() else {
            continue;
        };
        if tag.is_empty()
            || VOID.contains(&tag.to_ascii_lowercase().as_str())
            || !source.contains("/>")
        {
            continue;
        }
        let Ok(regex) = Regex::new(&format!(
            r"(?i)<({})((?:\s[^<>]*?)?)\s*/>",
            regex::escape(tag)
        )) else {
            continue;
        };
        if let std::borrow::Cow::Owned(replaced) = regex.replace_all(&source, "<$1$2></$1>") {
            source = std::borrow::Cow::Owned(replaced);
        }
    }
    source
}

/// One walk of a tree.
struct Reader<'p> {
    parser: &'p Parser,
    slugger: Slugger,
    /// A task item's checkbox, read as its state rather than as content.
    checkbox: Option<Handle>,
    /// The links and formatting around the block being read, outermost
    /// first.
    around: Vec<Handle>,
}

/// Blocks being read, and the run of inline content after the last one.
#[derive(Default)]
struct Flow {
    blocks: Vec<Block>,
    run: Vec<Inline>,
}

impl<'p> Reader<'p> {
    fn new(parser: &'p Parser) -> Self {
        Self {
            parser,
            slugger: Slugger::default(),
            checkbox: None,
            around: Vec::new(),
        }
    }

    // --- Blocks ---------------------------------------------------------

    /// The children of `node` read in block context, all but `skip`.
    fn blocks_of(&mut self, node: &Handle, depth: usize, skip: Option<&Handle>) -> Vec<Block> {
        let mut flow = Flow::default();
        if depth < MAX_DEPTH {
            for child in node.children.borrow().iter() {
                if skip.is_some_and(|s| Rc::ptr_eq(s, child)) {
                    continue;
                }
                self.block_node(child, &mut flow, depth + 1);
            }
        }
        self.flush(&mut flow);
        flow.blocks
    }

    /// The run of inline content as a paragraph, unless it shows nothing.
    fn flush(&mut self, flow: &mut Flow) {
        if flow.run.is_empty() {
            return;
        }
        let content = self.finish(mem::take(&mut flow.run));
        if !content.is_empty() {
            flow.blocks.push(Block::paragraph(content));
        }
    }

    /// `block`, after the run of inline content before it.
    fn push_block(&mut self, flow: &mut Flow, block: Block) {
        self.flush(flow);
        flow.blocks.push(block);
    }

    fn block_node(&mut self, node: &Handle, flow: &mut Flow, depth: usize) {
        let NodeData::Element { name, .. } = &node.data else {
            if let NodeData::Text { contents } = &node.data {
                let text = contents.borrow();
                // A line starts without whitespace, as between two tags.
                if !flow.run.is_empty() || !text.bytes().all(|b| is_html_space(b.into())) {
                    push_text(&mut flow.run, &text);
                }
            }
            return;
        };
        let name = &*name.local;
        if is_hidden(node) || is_dropped(name) {
            return;
        }
        if let Some(ext) = self.extension(name) {
            if is_standalone(node) {
                let mut custom = self.custom(node, ext);
                custom.children = self.blocks_of(node, depth, None);
                self.push_block(flow, Block::Custom(custom));
            } else {
                self.inline_node(node, &mut flow.run, depth);
            }
            return;
        }
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let content = self.inline_content(node, depth);
                let anchor = match attr(node, "id").filter(|id| !id.is_empty()) {
                    Some(id) => id,
                    None => {
                        let mut text = String::new();
                        inline_text(&content, &mut text);
                        self.slugger.slug(&text)
                    }
                };
                let level = name.as_bytes()[1] - b'0';
                self.push_block(
                    flow,
                    Block::Heading {
                        level,
                        content,
                        anchor: Some(anchor),
                        align: element_align(node),
                    },
                );
            }
            "blockquote" => {
                let children = self.blocks_of(node, depth, None);
                self.push_block(
                    flow,
                    Block::Blockquote {
                        children,
                        alert: None,
                    },
                );
            }
            "ul" | "ol" | "menu" | "dir" => {
                let list = self.list(node, name == "ol", depth);
                self.push_block(flow, list);
            }
            "pre" => self.push_block(flow, Block::CodeBlock(code_block(node))),
            "hr" => self.push_block(flow, Block::Rule),
            "table" => self.table(node, flow, depth),
            "details" => {
                let children = node.children.borrow();
                let summary = children.iter().find(|c| element_name(c) == Some("summary"));
                let summary_content = match summary {
                    Some(summary) => {
                        // A press on it opens the section, as in a browser,
                        // not the link around that.
                        let around = self.around.clone();
                        self.around.retain(|node| element_name(node) != Some("a"));
                        let content = self.inline_content(summary, depth);
                        self.around = around;
                        content
                    }
                    None => Vec::new(),
                };
                let children = self.blocks_of(node, depth, summary);
                self.push_block(
                    flow,
                    Block::Details {
                        open: attr(node, "open").is_some(),
                        summary: summary_content,
                        children,
                    },
                );
            }
            "dt" => {
                let content = self.inline_content(node, depth);
                if !content.is_empty() {
                    self.push_block(
                        flow,
                        Block::Paragraph {
                            content: vec![Inline::Strong { content }],
                            align: ColumnAlign::None,
                        },
                    );
                }
            }
            "math" if attr(node, "display").as_deref() == Some("block") => {
                match tex_annotation(node) {
                    Some(tex) => self.push_block(flow, Block::Math { tex }),
                    None => self.inline_node(node, &mut flow.run, depth),
                }
            }
            "div" if alert(node).is_some() => {
                // GitHub's alerts as its HTML writes them: the title is the
                // alert's kind, which the view shows its own way.
                let title = children(node)
                    .into_iter()
                    .find(|c| has_class(c, "markdown-alert-title"));
                let children = self.blocks_of(node, depth, title.as_ref());
                self.push_block(
                    flow,
                    Block::Blockquote {
                        children,
                        alert: alert(node),
                    },
                );
            }
            _ if is_block(name) || (depth < MAX_DEPTH && contains_block(node, depth)) => {
                // A container: its children are blocks among the others,
                // aligned as it says (`<p align="center">`, `<center>`), and
                // their content in it if it is a link or formatting.
                self.flush(flow);
                let start = flow.blocks.len();
                let around = self.around.len();
                if around < MAX_AROUND && is_formatting(node, name) {
                    self.around.push(node.clone());
                }
                if depth < MAX_DEPTH {
                    for child in node.children.borrow().iter() {
                        self.block_node(child, flow, depth + 1);
                    }
                }
                self.flush(flow);
                self.around.truncate(around);
                let align = match name {
                    "center" => ColumnAlign::Center,
                    _ => element_align(node),
                };
                Block::align_all(&mut flow.blocks[start..], align);
            }
            _ => self.inline_node(node, &mut flow.run, depth),
        }
    }

    fn list(&mut self, node: &Handle, ordered: bool, depth: usize) -> Block {
        let mut items = Vec::new();
        let mut loose = false;
        // Content outside `<li>` (invalid, but written) is an item of its own.
        let mut stray = Flow::default();
        for child in node.children.borrow().iter() {
            if element_name(child) == Some("li") {
                self.flush(&mut stray);
                if !stray.blocks.is_empty() {
                    items.push(ListItem::new(mem::take(&mut stray.blocks)));
                }
                loose |= child
                    .children
                    .borrow()
                    .iter()
                    .any(|c| element_name(c) == Some("p"));
                let checkbox = task_checkbox(child);
                let checked = checkbox.as_ref().map(|c| attr(c, "checked").is_some());
                let saved = mem::replace(&mut self.checkbox, checkbox);
                let children = self.blocks_of(child, depth + 1, None);
                self.checkbox = saved;
                items.push(ListItem { checked, children });
            } else if depth < MAX_DEPTH {
                // A list there belongs to the item before it: how Chrome's
                // indent command, Gmail and Google Docs write a nested list.
                let nested = matches!(element_name(child), Some("ul" | "ol" | "menu" | "dir"));
                if nested {
                    self.flush(&mut stray);
                }
                match items.last_mut() {
                    Some(item) if nested && stray.blocks.is_empty() => {
                        let mut list = Flow::default();
                        self.block_node(child, &mut list, depth + 1);
                        self.flush(&mut list);
                        item.children.append(&mut list.blocks);
                    }
                    _ => self.block_node(child, &mut stray, depth + 1),
                }
            }
        }
        self.flush(&mut stray);
        if !stray.blocks.is_empty() {
            items.push(ListItem::new(stray.blocks));
        }
        let start = attr(node, "start")
            .and_then(|s| s.trim().parse::<i64>().ok())
            .map_or(1, |s| s.clamp(0, u32::MAX as i64) as u32);
        Block::List {
            ordered,
            start,
            loose,
            items,
        }
    }

    fn table(&mut self, node: &Handle, flow: &mut Flow, depth: usize) {
        if depth >= MAX_DEPTH {
            return;
        }
        // The rows of a part of the table, each with how many follow it there:
        // a cell spans rows of its own part only.
        let part = |node: &Handle| {
            let rows: Vec<_> = children(node)
                .into_iter()
                .filter(|r| element_name(r) == Some("tr"))
                .collect();
            let count = rows.len();
            rows.into_iter()
                .enumerate()
                .map(move |(i, row)| (row, count - 1 - i))
        };
        let mut rows = Vec::new();
        let mut foot = Vec::new();
        let mut has_head = false;
        for child in children(node) {
            match element_name(&child) {
                Some("caption") => {
                    let content = self.inline_content(&child, depth);
                    if !content.is_empty() {
                        self.push_block(flow, Block::paragraph(content));
                    }
                }
                Some("thead") if !has_head => {
                    has_head = true;
                    // The head goes first wherever it is written.
                    rows.splice(0..0, part(&child));
                }
                Some("thead" | "tbody") => rows.extend(part(&child)),
                Some("tfoot") => foot.extend(part(&child)),
                Some("tr") => rows.push((child, 0)),
                _ => {}
            }
        }
        // Only header cells make a header: a `<thead>`'s first row, else a
        // first row of `<th>` alone. A table of `<td>` (as most emails
        // lay out theirs) has none.
        let head_row = has_head
            || rows.first().is_some_and(|(row, _)| {
                let header: Vec<bool> = children(row)
                    .iter()
                    .filter_map(|c| match element_name(c) {
                        Some("th") => Some(true),
                        Some("td") => Some(false),
                        _ => None,
                    })
                    .collect();
                !header.is_empty() && header.iter().all(|&th| th)
            });
        rows.extend(foot);
        let mut spanning = (Vec::new(), Vec::new());
        // Only the alignments of a header and of the first row below it are
        // used: the others' are not read.
        let mut rows = rows
            .into_iter()
            .enumerate()
            .map(|(i, (row, below))| self.row(&row, below, i < 2, &mut spanning, depth + 1));
        let (head, head_align) = match head_row {
            true => match rows.next() {
                Some(head) => head,
                None => return,
            },
            false => (Vec::new(), Vec::new()),
        };
        let mut first_align = None;
        let rows: Vec<_> = rows
            .map(|(row, align)| {
                first_align.get_or_insert(align);
                row
            })
            .collect();
        if head.is_empty() && rows.is_empty() {
            return;
        }
        // Columns by the cells' spans, not their count.
        let width = |row: &[TableCell]| row.iter().map(TableCell::span).sum::<usize>();
        let columns = rows
            .iter()
            .map(|r| width(r))
            .chain([width(&head)])
            .max()
            .unwrap_or(0);
        if columns == 0 {
            return;
        }
        // A column aligns as its header cell says, else as its first row's.
        let mut align: Vec<ColumnAlign> = (0..columns)
            .map(|i| head_align.get(i).copied().unwrap_or_default())
            .collect();
        if let Some(first) = first_align {
            for (a, b) in align.iter_mut().zip(first) {
                if *a == ColumnAlign::None {
                    *a = b;
                }
            }
        }
        let fill = |mut row: Vec<TableCell>| {
            fill_row(&mut row, columns);
            row
        };
        let table = Table {
            align,
            // No header stays none, not a row of empty cells.
            head: if head.is_empty() { head } else { fill(head) },
            rows: rows.into_iter().map(fill).collect(),
        };
        self.push_block(flow, Block::Table(table));
    }

    /// The cells of row `node`, and their alignments. Where a cell of the
    /// rows before it is still `spanning`, the row has an empty cell, so its
    /// own cells stay in their columns. `below` rows follow it in its part of
    /// the table. Only an `aligned` row's alignments are read.
    fn row(
        &mut self,
        node: &Handle,
        below: usize,
        aligned: bool,
        (spanning, before): &mut (Vec<Spanning>, Vec<Spanning>),
        depth: usize,
    ) -> (Vec<TableCell>, Vec<ColumnAlign>) {
        let mut cells = Vec::new();
        let mut align = Vec::new();
        let mut column = 0;
        // The columns this row's cells find taken in the next one.
        let mut taken: usize = spanning.iter().filter(|s| s.rows > 1).map(|s| s.span).sum();
        // Two buffers in turn: a row reads the last one's and fills its own.
        mem::swap(spanning, before);
        let mut above = before.drain(..).peekable();
        for cell in node.children.borrow().iter() {
            if !matches!(element_name(cell), Some("th" | "td")) {
                continue;
            }
            let span = number_attr(cell, &local_name!("colspan"))
                .unwrap_or(1)
                .clamp(1, MAX_COLSPAN);
            while let Some(s) = above.next_if(|s| s.column <= column) {
                let covered = (s.column + s.span).saturating_sub(column);
                if covered > 0 {
                    cells.push(TableCell {
                        colspan: (covered > 1).then_some(covered as u32),
                        ..Default::default()
                    });
                    if aligned {
                        align.extend(std::iter::repeat_n(ColumnAlign::None, covered));
                    }
                    column += covered;
                }
                if s.rows > 1 {
                    spanning.push(Spanning {
                        rows: s.rows - 1,
                        ..s
                    });
                }
            }
            // `rowspan="0"` is the rest of the part.
            let rows = match number_attr(cell, &local_name!("rowspan")) {
                Some(0) => below,
                Some(n) => (n - 1).min(below),
                None => 0,
            };
            // As many columns as a row is filled up with: a few cells could
            // ask for thousands in every row below.
            if rows > 0 && taken + span <= MAX_FILLED_CELLS {
                taken += span;
                spanning.push(Spanning { column, span, rows });
            }
            column += span;
            if aligned {
                // Each column it spans takes its alignment.
                align.extend(std::iter::repeat_n(element_align(cell), span));
            }
            let mut c = TableCell::new(self.inline_content(cell, depth));
            c.colspan = (span > 1).then_some(span as u32);
            cells.push(c);
        }
        spanning.extend(above.filter(|s| s.rows > 1).map(|s| Spanning {
            rows: s.rows - 1,
            ..s
        }));
        (cells, align)
    }

    // --- Inline content ---------------------------------------------------

    /// The content of `node` read in inline context, finished.
    fn inline_content(&mut self, node: &Handle, depth: usize) -> Vec<Inline> {
        let mut out = Vec::new();
        self.inline_children(node, &mut out, depth);
        self.finish(out)
    }

    fn inline_children(&mut self, node: &Handle, out: &mut Vec<Inline>, depth: usize) {
        if depth >= MAX_DEPTH {
            return;
        }
        for child in node.children.borrow().iter() {
            self.inline_node(child, out, depth + 1);
        }
    }

    /// The content of `node` read in inline context, unfinished.
    fn inline_vec(&mut self, node: &Handle, depth: usize) -> Vec<Inline> {
        let mut out = Vec::new();
        self.inline_children(node, &mut out, depth);
        out
    }

    fn inline_node(&mut self, node: &Handle, out: &mut Vec<Inline>, depth: usize) {
        let NodeData::Element { name, .. } = &node.data else {
            if let NodeData::Text { contents } = &node.data {
                push_text(out, &contents.borrow());
            }
            return;
        };
        let name = &*name.local;
        if is_hidden(node)
            || is_dropped(name)
            || self.checkbox.as_ref().is_some_and(|c| Rc::ptr_eq(c, node))
        {
            return;
        }
        if let Some(ext) = self.extension(name) {
            let mut custom = self.custom(node, ext);
            // What is around the block goes around the node, not in it.
            let around = mem::take(&mut self.around);
            custom.content = self.inline_content(node, depth);
            self.around = around;
            out.push(Inline::Custom(custom));
            return;
        }
        if let Some(inline) = formatted(node, || self.inline_vec(node, depth)) {
            out.push(inline);
            return;
        }
        let inline = match name {
            "br" => Inline::Break,
            "span" | "font" => match text_color(node) {
                Some(color) => Inline::TextStyle {
                    content: self.inline_vec(node, depth),
                    color: Some(color),
                },
                // Without a color it is only its content.
                None => {
                    self.inline_children(node, out, depth);
                    return;
                }
            },
            "code" | "tt" | "samp" => Inline::Code {
                code: collapsed(&text_content(node)),
            },
            "kbd" => Inline::Keyboard {
                text: collapsed(&text_content(node)).trim().to_owned(),
            },
            "img" => match attr(node, "src").filter(|s| !s.trim().is_empty()) {
                Some(src) => {
                    let (width, height) = image_size(node);
                    Inline::Image(Image {
                        src: src.trim().to_owned(),
                        alt: attr(node, "alt").unwrap_or_default(),
                        title: attr(node, "title"),
                        width,
                        height,
                    })
                }
                None => match attr(node, "alt") {
                    Some(alt) => Inline::text(alt),
                    None => return,
                },
            },
            "q" => {
                out.push(Inline::text("\u{201c}"));
                self.inline_children(node, out, depth);
                out.push(Inline::text("\u{201d}"));
                return;
            }
            "math" => match tex_annotation(node) {
                Some(tex) => Inline::Math { tex },
                None => Inline::text(text_content(node)),
            },
            "pre" => {
                // Code in a line: its lines as breaks.
                let code = code_block(node).code;
                for (i, line) in code.split('\n').enumerate() {
                    if i > 0 {
                        out.push(Inline::Break);
                    }
                    out.push(Inline::Code {
                        code: line.to_owned(),
                    });
                }
                return;
            }
            "hr" => Inline::Break,
            _ if is_block(name) => {
                // A block in inline context: its content on lines of its own.
                if !out.is_empty() && !matches!(out.last(), Some(Inline::Break)) {
                    out.push(Inline::Break);
                }
                self.inline_children(node, out, depth);
                if !matches!(out.last(), Some(Inline::Break) | None) {
                    out.push(Inline::Break);
                }
                return;
            }
            _ => {
                self.inline_children(node, out, depth);
                return;
            }
        };
        out.push(inline);
    }

    /// Inline content `inlines` as a block holds it: whitespace collapsed,
    /// line breaks at its ends dropped (a browser shows none), in the links
    /// and formatting around the block, the pattern extensions applied.
    fn finish(&self, inlines: Vec<Inline>) -> Vec<Inline> {
        let mut ws = Whitespace {
            pending: false,
            line_start: true,
        };
        let mut inlines = collapse(inlines, &mut ws);
        while matches!(inlines.last(), Some(Inline::Break)) {
            inlines.pop();
        }
        let leading = inlines
            .iter()
            .take_while(|i| matches!(i, Inline::Break))
            .count();
        inlines.drain(..leading);
        if !inlines.is_empty() {
            for node in self.around.iter().rev() {
                // A link holds no link: the block's own stay.
                if element_name(node) == Some("a") && super::document::has_links(&inlines) {
                    continue;
                }
                if let Some(inline) = formatted(node, || mem::take(&mut inlines)) {
                    inlines = vec![inline];
                }
            }
        }
        let inlines = apply_patterns(&self.parser.extensions, inlines);
        super::common::without_links_and_images(&self.parser.options, inlines)
    }

    // --- Extensions -------------------------------------------------------

    /// The index of the `tag` extension of elements `name`.
    fn extension(&self, name: &str) -> Option<usize> {
        self.parser.extensions.iter().position(|ext| {
            ext.tag
                .as_deref()
                .is_some_and(|tag| tag.eq_ignore_ascii_case(name))
        })
    }

    /// The custom node of element `node` of extension `ext`, without its
    /// content.
    fn custom(&self, node: &Handle, ext: usize) -> CustomNode {
        let mut custom = CustomNode::new(self.parser.extensions[ext].name.to_string());
        custom.attributes = attributes(node);
        custom.text = collapsed(&text_content(node)).trim().to_owned();
        custom
    }
}

// --- Whitespace -------------------------------------------------------------

/// Where collapsing whitespace is.
struct Whitespace {
    /// Whitespace was skipped: a space comes before the next content.
    pending: bool,
    /// At the start of a line: whitespace is dropped.
    line_start: bool,
}

/// `inlines` with whitespace collapsed as a browser collapses it (one
/// space between words, none at the start of a line or before a break),
/// adjacent texts merged and empty formatting dropped.
///
/// A skipped space is written before the content after it, so it lands
/// outside an element that ends with it (`<a>link </a>next`).
fn collapse(inlines: Vec<Inline>, ws: &mut Whitespace) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    let start_content = |out: &mut Vec<Inline>, ws: &mut Whitespace| {
        if mem::take(&mut ws.pending) {
            push_text(out, " ");
        }
        ws.line_start = false;
    };
    for inline in inlines {
        match inline {
            Inline::Text { text } => {
                let mut collapsed = String::with_capacity(text.len());
                for c in text.chars() {
                    if is_html_space(c) {
                        ws.pending |= !ws.line_start;
                    } else {
                        if mem::take(&mut ws.pending) {
                            collapsed.push(' ');
                        }
                        ws.line_start = false;
                        collapsed.push(c);
                    }
                }
                match out.last_mut() {
                    // `push_text`, but a text of its own is not copied.
                    Some(Inline::Text { text: last }) => last.push_str(&collapsed),
                    _ if collapsed.is_empty() => {}
                    // The buffer has room for the whitespace left out: a page
                    // with indented source would hold much more than it shows.
                    _ if collapsed.len() < text.len() => out.push(Inline::text(&*collapsed)),
                    _ => out.push(Inline::text(collapsed)),
                }
            }
            Inline::Break => {
                ws.pending = false;
                ws.line_start = true;
                out.push(Inline::Break);
            }
            Inline::Strong { content } => {
                wrap(&mut out, content, ws, |content| Inline::Strong { content })
            }
            Inline::Emphasis { content } => wrap(&mut out, content, ws, |content| {
                Inline::Emphasis { content }
            }),
            Inline::Strikethrough { content } => wrap(&mut out, content, ws, |content| {
                Inline::Strikethrough { content }
            }),
            Inline::Underline { content } => wrap(&mut out, content, ws, |content| {
                Inline::Underline { content }
            }),
            Inline::Highlight { content, color } => wrap(&mut out, content, ws, |content| {
                Inline::Highlight { content, color }
            }),
            Inline::TextStyle { content, color } => wrap(&mut out, content, ws, |content| {
                Inline::TextStyle { content, color }
            }),
            Inline::Superscript { content } => wrap(&mut out, content, ws, |content| {
                Inline::Superscript { content }
            }),
            Inline::Subscript { content } => wrap(&mut out, content, ws, |content| {
                Inline::Subscript { content }
            }),
            Inline::Small { content } => {
                wrap(&mut out, content, ws, |content| Inline::Small { content })
            }
            Inline::Link {
                url,
                title,
                content,
            } => {
                // A link is content even when empty (an anchor to jump to).
                start_content(&mut out, ws);
                let content = collapse(content, ws);
                out.push(Inline::Link {
                    url,
                    title,
                    content,
                });
            }
            Inline::Custom(mut node) => {
                start_content(&mut out, ws);
                // Its content is its own: no space carries in or out of it.
                let mut inner = Whitespace {
                    pending: false,
                    line_start: true,
                };
                node.content = collapse(mem::take(&mut node.content), &mut inner);
                out.push(Inline::Custom(node));
            }
            Inline::Code { code } if code.is_empty() => {}
            other => {
                start_content(&mut out, ws);
                out.push(other);
            }
        }
    }
    out
}

/// `content` collapsed and wrapped by `make` into `out`, unless it is
/// empty. A space skipped before it is written before the element, not
/// inside it (`a <b>bold</b>`: the space is not bold).
fn wrap(
    out: &mut Vec<Inline>,
    content: Vec<Inline>,
    ws: &mut Whitespace,
    make: impl FnOnce(Vec<Inline>) -> Inline,
) {
    let pending = ws.pending;
    let mut content = collapse(content, ws);
    if pending
        && let Some(Inline::Text { text }) = content.first_mut()
        && text.starts_with(' ')
    {
        text.remove(0);
        if text.is_empty() {
            content.remove(0);
        }
        push_text(out, " ");
    }
    if !content.is_empty() {
        out.push(make(content));
    }
}

/// `text` after `out`, merged into a text it ends with.
fn push_text(out: &mut Vec<Inline>, text: &str) {
    if text.is_empty() {
        return;
    }
    match out.last_mut() {
        Some(Inline::Text { text: last }) => last.push_str(text),
        _ => out.push(Inline::text(text)),
    }
}

/// ASCII whitespace, what HTML collapses (a no-break space is a letter).
fn is_html_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// `text` with each run of whitespace one space.
pub(super) fn collapsed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if is_html_space(c) {
            space = true;
        } else {
            if mem::take(&mut space) {
                out.push(' ');
            }
            out.push(c);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

// --- The tree ---------------------------------------------------------------

/// The children of `node`, as handles to keep or to take in any order.
fn children(node: &Handle) -> Vec<Handle> {
    node.children.borrow().clone()
}

fn element_name(node: &Handle) -> Option<&str> {
    match &node.data {
        NodeData::Element { name, .. } => Some(&name.local),
        _ => None,
    }
}

fn attr(node: &Handle, name: &str) -> Option<String> {
    let NodeData::Element { attrs, .. } = &node.data else {
        return None;
    };
    attrs
        .borrow()
        .iter()
        .find(|a| &*a.name.local == name)
        .map(|a| a.value.to_string())
}

/// The attribute `name` of an element as a number, where it is one.
fn number_attr(node: &Handle, name: &LocalName) -> Option<usize> {
    with_attr(node, name, |value| value.trim().parse().ok())
}

/// What `read` makes of `node`'s attribute `name`, without a copy of it.
fn with_attr<T>(
    node: &Handle,
    name: &LocalName,
    read: impl FnOnce(&str) -> Option<T>,
) -> Option<T> {
    let NodeData::Element { attrs, .. } = &node.data else {
        return None;
    };
    let attrs = attrs.borrow();
    read(&attrs.iter().find(|a| a.name.local == *name)?.value)
}

fn attributes(node: &Handle) -> BTreeMap<String, String> {
    let NodeData::Element { attrs, .. } = &node.data else {
        return BTreeMap::new();
    };
    attrs
        .borrow()
        .iter()
        .map(|a| (a.name.local.to_string(), a.value.to_string()))
        .collect()
}

fn has_class(node: &Handle, class: &str) -> bool {
    attr(node, "class").is_some_and(|c| c.split_ascii_whitespace().any(|c| c == class))
}

/// Whether `node` is hidden from readers (`hidden`, `aria-hidden`, an
/// inline `display: none`): KaTeX's HTML beside its MathML, icons.
fn is_hidden(node: &Handle) -> bool {
    let NodeData::Element { attrs, .. } = &node.data else {
        return false;
    };
    let mut styled = false;
    for a in attrs.borrow().iter() {
        match a.name.local {
            local_name!("hidden") => return true,
            local_name!("aria-hidden") if a.value.trim() == "true" => return true,
            local_name!("style") => styled = true,
            _ => {}
        }
    }
    styled && style(node, "display", display_none).unwrap_or(false)
}

/// An unknown display value must not undo an earlier `display: none`.
fn display_none(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "none" => Some(true),
        "block"
        | "inline"
        | "inline-block"
        | "contents"
        | "list-item"
        | "flow"
        | "flow-root"
        | "flex"
        | "inline-flex"
        | "grid"
        | "inline-grid"
        | "table"
        | "inline-table"
        | "table-row-group"
        | "table-header-group"
        | "table-footer-group"
        | "table-row"
        | "table-cell"
        | "table-column-group"
        | "table-column"
        | "table-caption"
        | "ruby"
        | "ruby-base"
        | "ruby-text"
        | "ruby-base-container"
        | "ruby-text-container"
        | "inherit"
        | "initial"
        | "unset"
        | "revert"
        | "revert-layer" => Some(false),
        _ => None,
    }
}

/// Where the colons of `text` are, the last one first. A style has one every
/// few words, too close together for `str::rmatch_indices` to pay off: this
/// takes eight bytes at a time, and leaves only a long stretch without one
/// (an image's `data:` URL) to `str::rfind`.
fn colons(text: &str) -> impl Iterator<Item = usize> {
    const EACH: u64 = u64::from_le_bytes([1; 8]);
    let mut end = text.len();
    // The high bit of each byte from `end` on that is a colon.
    let mut found = 0_u64;
    std::iter::from_fn(move || {
        let mut without = 0;
        while found == 0 {
            if without >= 16
                && let Some(before) = text.get(..end)
            {
                end = before.rfind(':')? + 1;
            }
            without += 1;
            let start = end.saturating_sub(8);
            let chunk = &text.as_bytes()[start..end];
            if chunk.is_empty() {
                return None;
            }
            end = start;
            let bytes = chunk.try_into().unwrap_or_else(|_| {
                let mut bytes = [0; 8];
                bytes[..chunk.len()].copy_from_slice(chunk);
                bytes
            });
            let other = u64::from_le_bytes(bytes) ^ (EACH * u64::from(b':'));
            found = !(((other & (EACH * 0x7f)) + EACH * 0x7f) | other) & (EACH * 0x80);
        }
        let bit = 63 - found.leading_zeros();
        found ^= 1 << bit;
        Some(end + bit as usize / 8)
    })
}

/// The last declaration the reader understands at the highest priority.
/// Pages often put a fallback first, e.g. an RGB color before a Display P3 one.
fn style<T>(node: &Handle, property: &str, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    with_attr(node, &local_name!("style"), |style| {
        let mut last = None;
        let ending = property.as_bytes()[property.len() - 1];
        // Only the colons are looked for: most follow another property,
        // and a declaration's ends matter only for the one asked for.
        let mut left = colons(style);
        let (mut passed, mut from) = (0, style.len());
        while let Some(mut colon) = left.next() {
            passed += 1;
            if passed == 4 {
                passed = 0;
                // No end among the last four, as in a list of URLs: on to the
                // declaration's first colon.
                if style.as_bytes()[colon..from].contains(&b';') {
                    from = colon;
                } else {
                    let start = style[..colon].rfind(';').map_or(0, |at| at + 1);
                    colon = start + style[start..=colon].find(':').unwrap_or_default();
                    left = colons(&style[..start]);
                    from = start.saturating_sub(1);
                }
            }
            // The letter before it tells most of the other properties.
            let letter = style.as_bytes()[..colon].last();
            if letter.is_some_and(|l| l.is_ascii_graphic() && !l.eq_ignore_ascii_case(&ending)) {
                continue;
            }
            let key = style[..colon].trim_end().as_bytes();
            let Some(start) = key.len().checked_sub(property.len()) else {
                break;
            };
            if !key[start..].eq_ignore_ascii_case(property.as_bytes()) {
                continue;
            }
            let before = style[..start].trim_end();
            if !before.is_empty() && !before.ends_with(';') {
                continue;
            }
            let value = &style[colon + 1..];
            let value = value.split_once(';').map_or(value, |(value, _)| value);
            if let Some((value, priority)) = value.rsplit_once('!')
                && priority.trim().eq_ignore_ascii_case("important")
            {
                if let Some(value) = parse(value.trim()) {
                    return Some(value);
                }
            } else if last.is_none() {
                last = parse(value.trim());
            }
        }
        last
    })
}

fn is_blank_text(node: &Handle) -> bool {
    match &node.data {
        NodeData::Text { contents } => contents.borrow().chars().all(is_html_space),
        NodeData::Comment { .. } => true,
        _ => false,
    }
}

/// Whether element `node` stands alone in its parent: only blocks (or
/// nothing) beside it, so it is a block itself rather than inline content.
fn is_standalone(node: &Handle) -> bool {
    let Some(parent) = node.parent.take() else {
        return true;
    };
    let parent = parent.upgrade();
    // `parent` is a `Cell<Option<Weak>>`: taken to read it, put back.
    node.parent.set(parent.as_ref().map(Rc::downgrade));
    let Some(parent) = parent else {
        return true;
    };
    let siblings = parent.children.borrow();
    let Some(at) = siblings.iter().position(|s| Rc::ptr_eq(s, node)) else {
        return true;
    };
    let is_block = |s: &Handle| element_name(s).is_some_and(|n| is_block(n) || n == "br");
    let before = siblings[..at].iter().rev().find(|s| !is_blank_text(s));
    let after = siblings[at + 1..].iter().find(|s| !is_blank_text(s));
    before.is_none_or(is_block) && after.is_none_or(is_block)
}

/// Whether a descendant of `node` is a block.
fn contains_block(node: &Handle, depth: usize) -> bool {
    depth < MAX_DEPTH
        && node
            .children
            .borrow()
            .iter()
            .any(|c| element_name(c).is_some_and(is_block) || contains_block(c, depth + 1))
}

/// The text of `node` and its descendants, `<br>` as a line break.
fn text_content(node: &Handle) -> String {
    fn walk(node: &Handle, out: &mut String, depth: usize) {
        if depth >= MAX_DEPTH {
            return;
        }
        for child in node.children.borrow().iter() {
            match &child.data {
                NodeData::Text { contents } => out.push_str(&contents.borrow()),
                NodeData::Element { .. } if is_hidden(child) => {}
                NodeData::Element { name, .. } if &*name.local == "br" => out.push('\n'),
                NodeData::Element { name, .. } if is_dropped(&name.local) => {}
                NodeData::Element { .. } => walk(child, out, depth + 1),
                _ => {}
            }
        }
    }
    let mut out = String::new();
    walk(node, &mut out, 0);
    out
}

/// `<pre>` `node` as a code block: its text as written, its language from
/// its code's class (`language-rust`, `lang-rust`) or its own.
fn code_block(node: &Handle) -> CodeBlock {
    let mut code = text_content(node);
    if code.ends_with('\n') {
        code.pop();
    }
    let language = children(node)
        .iter()
        .filter(|c| element_name(c) == Some("code"))
        .chain([node])
        .find_map(language)
        .or_else(|| attr(node, "lang").or_else(|| attr(node, "data-lang")))
        .filter(|l| !l.is_empty());
    CodeBlock::new(language, code)
}

fn language(node: &Handle) -> Option<String> {
    attr(node, "class")?
        .split_ascii_whitespace()
        .find_map(|class| {
            class
                .strip_prefix("language-")
                .or_else(|| class.strip_prefix("lang-"))
                .map(str::to_owned)
        })
}

/// The TeX of MathML `node`, from its annotation (as KaTeX, MathJax and
/// Pandoc write it) or a LaTeXML `<math class="ltx_Math">`'s `alttext`.
fn tex_annotation(node: &Handle) -> Option<String> {
    fn is_tex_encoding(encoding: &str) -> bool {
        let media = encoding.split(';').next().unwrap_or_default().trim();
        media.eq_ignore_ascii_case("application/x-tex")
            || media.eq_ignore_ascii_case("application/x-latex")
            || media.eq_ignore_ascii_case("text/x-tex")
            || media.eq_ignore_ascii_case("text/x-latex")
    }
    fn find(node: &Handle, depth: usize) -> Option<String> {
        if depth >= MAX_DEPTH {
            return None;
        }
        children(node).into_iter().find_map(|c| {
            if element_name(&c) == Some("annotation")
                && attr(&c, "encoding").is_some_and(|e| is_tex_encoding(&e))
            {
                let tex = text_content(&c).trim().to_owned();
                if !tex.is_empty() {
                    return Some(tex);
                }
            }
            find(&c, depth + 1)
        })
    }
    find(node, 0).or_else(|| {
        if !has_class(node, "ltx_Math") {
            return None;
        }
        let tex = attr(node, "alttext")?.trim().to_owned();
        (!tex.is_empty()).then_some(tex)
    })
}

/// The size `<img>` `node` asks for: its `width` and `height`
/// attributes, else those of its style (`32`, `32px`, `50%`).
fn image_size(node: &Handle) -> (Option<ImageLength>, Option<ImageLength>) {
    let length = |name: &str| {
        attr(node, name)
            .as_deref()
            .and_then(ImageLength::parse)
            .or_else(|| style(node, name, ImageLength::parse))
    };
    (length("width"), length("height"))
}

/// The link or formatting that element `node` puts around its `content`;
/// none for another element, whose content is not asked for.
fn formatted(node: &Handle, content: impl FnOnce() -> Vec<Inline>) -> Option<Inline> {
    Some(match element_name(node)? {
        "strong" | "b" => Inline::Strong { content: content() },
        "em" | "i" | "cite" | "dfn" | "var" => Inline::Emphasis { content: content() },
        "del" | "s" | "strike" => Inline::Strikethrough { content: content() },
        "u" | "ins" => Inline::Underline { content: content() },
        "mark" => Inline::Highlight {
            content: content(),
            color: mark_color(node),
        },
        "sup" => Inline::Superscript { content: content() },
        "small" => Inline::Small { content: content() },
        "sub" => Inline::Subscript { content: content() },
        "a" => Inline::Link {
            url: with_attr(node, &local_name!("href"), |h| {
                Some(h.trim()).filter(|h| !h.is_empty()).map(str::to_owned)
            })?,
            title: attr(node, "title"),
            content: content(),
        },
        _ => return None,
    })
}

/// Whether `node`, named `name`, is a link or formatting to put around the
/// content of the blocks in it ([`formatted`]). Not a `<b style="font-weight:normal">`, which Google Docs
/// puts around all that is copied from it.
fn is_formatting(node: &Handle, name: &str) -> bool {
    match name {
        "div" | "p" | "section" | "article" | "body" => false,
        "a" => with_attr(node, &local_name!("href"), |h| {
            (!h.trim().is_empty()).then_some(())
        })
        .is_some(),
        "strong" | "b" => {
            let normal = |value: &str| Some(value.eq_ignore_ascii_case("normal") || value == "400");
            style(node, "font-weight", normal) != Some(true)
        }
        "em" | "i" | "cite" | "dfn" | "var" | "del" | "s" | "strike" | "u" | "ins" | "mark"
        | "sup" | "small" | "sub" => true,
        _ => false,
    }
}

/// The background `<mark>` `node` asks for, as a CSS color: its `color`
/// attribute, else its style's `background-color`. The `color` attribute
/// names four colors as gpui-kit's renderer does (`blue` and `yellow` are
/// Tailwind's 500 and 400, not CSS's); the rest are CSS colors.
fn mark_color(node: &Handle) -> Option<String> {
    let css = |value: &str| {
        let value = value.trim();
        value
            .parse::<nsh_core::color::Hsla>()
            .is_ok()
            .then(|| value.to_owned())
    };
    let named = |value: &str| {
        let value = value.trim();
        match value.to_ascii_lowercase().as_str() {
            "black" => Some("#000000".to_owned()),
            "white" => Some("#ffffff".to_owned()),
            "blue" => Some("#3b82f6".to_owned()),
            "yellow" => Some("#facc15".to_owned()),
            _ => css(value),
        }
    };
    attr(node, "color")
        .as_deref()
        .and_then(named)
        .or_else(|| style(node, "background-color", css))
}

/// The color the text of `<span>` or `<font>` `node` asks for, as a CSS
/// color: its style's `color`, else a `<font>`'s `color` attribute, as a
/// browser ranks them. A color that would hide the text (fully
/// transparent) is not read: the text keeps the color it shows in.
fn text_color(node: &Handle) -> Option<String> {
    let css = |value: &str| {
        let value = value.trim();
        let color = value.parse::<nsh_core::color::Hsla>().ok()?;
        (color.a > 0.0).then(|| value.to_owned())
    };
    style(node, "color", css).or_else(|| {
        (element_name(node) == Some("font"))
            .then(|| attr(node, "color"))
            .flatten()
            .as_deref()
            .and_then(css)
    })
}

/// The alignment an element asks for (`align`, or `text-align` in its
/// style, the style first, as a browser ranks them): a table cell's, a
/// block's.
fn element_align(node: &Handle) -> ColumnAlign {
    let parse = |value: &str| {
        let value = value.trim();
        let is = |keyword: &str| value.eq_ignore_ascii_case(keyword);
        if is("left") || is("start") {
            Some(ColumnAlign::Left)
        } else if is("center") {
            Some(ColumnAlign::Center)
        } else if is("right") || is("end") {
            Some(ColumnAlign::Right)
        } else {
            None
        }
    };
    style(node, "text-align", parse)
        .or_else(|| with_attr(node, &local_name!("align"), parse))
        .unwrap_or_default()
}

/// The checkbox of task item `li`: an `<input type=checkbox>` before its
/// content, directly or in its first paragraph (as Markdown renderers
/// write it).
fn task_checkbox(li: &Handle) -> Option<Handle> {
    let first = |node: &Handle| children(node).into_iter().find(|c| !is_blank_text(c));
    let mut node = first(li)?;
    if element_name(&node) == Some("p") {
        node = first(&node)?;
    }
    (element_name(&node) == Some("input")
        && attr(&node, "type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox")))
    .then_some(node)
}

/// The alert of GitHub's HTML for it (`<div class="markdown-alert
/// markdown-alert-note">`).
fn alert(node: &Handle) -> Option<Alert> {
    attr(node, "class")?
        .split_ascii_whitespace()
        .find_map(|class| match class.strip_prefix("markdown-alert-")? {
            "note" => Some(Alert::Note),
            "tip" => Some(Alert::Tip),
            "important" => Some(Alert::Important),
            "warning" => Some(Alert::Warning),
            "caution" => Some(Alert::Caution),
            _ => None,
        })
}
