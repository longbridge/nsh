//! Markdown (CommonMark with GFM's strikethrough, tables and task lists), read with
//! the `markdown` crate's syntax tree and written as prosemirror-markdown
//! writes: escaped text, marks opened and closed around runs, whitespace
//! moved outside delimiters, fences longer than the code's backtick runs.
//! Emphasis and bare URLs beside Chinese, Japanese and Korean text and
//! single tildes read as in `TextView` (`text_view::markdown::read_tree`).
//! Backticks and ASCII whitespace in a code block's language are written as
//! character references.
//! A character reference keeps the first space or tab on a paragraph
//! line from turning its indentation into block syntax.
//! A reference for the last space or tab keeps it from being trimmed
//! or turning a soft break into a hard break.
//! References keep blank lines and a final soft break inside the paragraph.
//! An empty paragraph is two more blank lines, between blocks and at the ends
//! of the document, a quote and a collapsible block.
//! A URL in a link label keeps the enclosing link's destination and title.
//! URLs in link text and image alt text keep their literal punctuation.
//! A reference link or image uses the first matching definition in the
//! document and is written with an inline destination and title.
//! Both escape literal character references so they survive a second read.
//! The writer encodes CR and LF in labels, destinations and titles as
//! character references and encloses destinations with spaces or other ASCII
//! controls in angle brackets.
//! The writer escapes plain URLs and email addresses so they stay unlinked.
//! When bold and italic start together, the longer run opens first.
//! When marked punctuation touches a word, a character reference for the
//! adjacent letter lets the delimiter open or close.
//! Headings use character references for leading and trailing spaces and tabs.
//! Multiline headings use setext underlines where possible. A hard break
//! at the end or in levels three to six reads back as a text newline, as
//! one at the end of a paragraph does.
//! Adjacent lists of the same type use alternating markers so they
//! read back as separate lists with their own starting numbers.
//! A list item's first block can start just below its marker.
//! An item of nothing but an unescaped `[ ]` or `[x]` is a task without text.
//!
//! Tables (the schema's types with table roles, `tables::table_role`)
//! read from GFM pipe tables, the first row as header cells, and from
//! HTML `<table>` blocks. A table GFM can express (a header row of header
//! cells, no merged cells, each cell one paragraph without a line feed
//! before its end) is written as a pipe table; any other is written as
//! its HTML, which reads back as it was.
//!
//! Collapsible details blocks (`details` with `detailsSummary`,
//! `detailsContent` and `open`, `rich_editor::details`) read from paired
//! `<details>` / `</details>` HTML blocks wrapping Markdown and from
//! single complete `<details>...</details>` HTML blocks, and write as
//! `<details>` (or `<details open>`) with a single-line `<summary>` HTML
//! element and a Markdown body. When the schema lacks full `Details`
//! support, they stay literal HTML text and are reported by
//! [`MarkdownFormat::losses`].

use std::{
    borrow::Cow,
    cell::{Cell, OnceCell},
    collections::{BTreeSet, HashMap},
    fmt::Write as _,
    ops::Range,
};

use markdown::{mdast, unist::Position};
use serde_json::Value;

use super::{DocFormat, DomParser, DomSerializer, FormatError, ParseOptions, block_image};
use crate::{
    mdast_parse::{html_end, is_punctuation, starts_character_reference},
    mdast_tree::{Mdast, plain_text, shift},
    rich_editor::{
        details,
        model::{Attrs, Fragment, Mark, Node, NodeType, Schema},
        tables::{TableMap, TableRole, colspan, rowspan, table_node_types, table_role},
    },
    text_view::markdown::read_tree,
};

/// The schema's names for what Markdown expresses. The defaults are the
/// starter schema's (`extensions::starter`); an app with other names maps
/// them here. A construct whose type the schema lacks reads as its text.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct MarkdownNames {
    /// Paragraphs (`paragraph`).
    pub paragraph: String,
    /// Headings (`heading`), their level in [`Self::heading_level`].
    pub heading: String,
    /// The heading level attribute (`level`).
    pub heading_level: String,
    /// Block quotes (`blockquote`).
    pub blockquote: String,
    /// Fenced and indented code (`codeBlock`).
    pub code_block: String,
    /// The code block's language attribute (`language`).
    pub code_language: String,
    /// Thematic breaks (`horizontalRule`).
    pub horizontal_rule: String,
    /// Hard line breaks (`hardBreak`).
    pub hard_break: String,
    /// Images (`image`, attributes `src`, `alt`, `title`).
    pub image: String,
    /// Bullet lists (`bulletList`).
    pub bullet_list: String,
    /// Ordered lists (`orderedList`).
    pub ordered_list: String,
    /// The ordered list's first number attribute (`start`).
    pub list_start: String,
    /// List items (`listItem`).
    pub list_item: String,
    /// Strong emphasis (`bold`).
    pub strong: String,
    /// Emphasis (`italic`).
    pub emphasis: String,
    /// Code spans (`code`).
    pub code: String,
    /// Links (`link`, attributes `href`, `title`).
    pub link: String,
    /// Strikethrough (`strike`).
    pub strike: String,
    /// GFM task lists (`taskList`).
    pub task_list: String,
    /// Their items (`taskItem`).
    pub task_item: String,
    /// A task item's checked attribute (`checked`).
    pub task_checked: String,
}

impl Default for MarkdownNames {
    fn default() -> Self {
        Self {
            paragraph: "paragraph".into(),
            heading: "heading".into(),
            heading_level: "level".into(),
            blockquote: "blockquote".into(),
            code_block: "codeBlock".into(),
            code_language: "language".into(),
            horizontal_rule: "horizontalRule".into(),
            hard_break: "hardBreak".into(),
            image: "image".into(),
            bullet_list: "bulletList".into(),
            ordered_list: "orderedList".into(),
            list_start: "start".into(),
            list_item: "listItem".into(),
            strong: "bold".into(),
            emphasis: "italic".into(),
            code: "code".into(),
            link: "link".into(),
            strike: "strike".into(),
            task_list: "taskList".into(),
            task_item: "taskItem".into(),
            task_checked: "checked".into(),
        }
    }
}

impl MarkdownNames {
    fn node_names(&self) -> [&str; 12] {
        [
            &self.paragraph,
            &self.heading,
            &self.blockquote,
            &self.code_block,
            &self.horizontal_rule,
            &self.hard_break,
            &self.image,
            &self.bullet_list,
            &self.ordered_list,
            &self.list_item,
            &self.task_list,
            &self.task_item,
        ]
    }

    fn mark_names(&self) -> [&str; 4] {
        [&self.strong, &self.emphasis, &self.code, &self.link]
    }
}

/// Documents as Markdown, mapped to the schema by [`MarkdownNames`].
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct MarkdownFormat {
    /// The schema's names for Markdown's constructs.
    pub names: MarkdownNames,
}

impl MarkdownFormat {
    /// A format with the schema's own names.
    pub fn new(names: MarkdownNames) -> Self {
        Self { names }
    }

    /// The node and mark types in `doc` that Markdown cannot express, by
    /// name, sorted: what writing `doc` loses besides attributes Markdown
    /// has no syntax for and whitespace it collapses.
    pub fn losses(&self, doc: &Node) -> Vec<String> {
        let mut lost = BTreeSet::new();
        let has_details = details_node_types(doc.ty().schema()).is_some();
        self.collect_losses(doc, has_details, &mut lost);
        lost.into_iter().collect()
    }

    fn collect_losses(&self, node: &Node, has_details: bool, lost: &mut BTreeSet<String>) {
        for i in 0..node.child_count() {
            let child = node.child(i);
            let name = child.ty().name();
            // Tables are written as GFM tables or as HTML.
            let in_table = table_role(child.ty()).is_some();
            // Details blocks are written as `<details>` HTML around Markdown.
            let in_details =
                has_details && matches!(name, DETAILS_TAG | details::SUMMARY | details::CONTENT);
            if !child.is_text()
                && !in_table
                && !in_details
                && !self.names.node_names().contains(&name)
            {
                lost.insert(name.to_string());
            }
            for mark in child.marks() {
                let m = mark.ty.name();
                if !self.names.mark_names().contains(&m) && m != self.names.strike {
                    lost.insert(m.to_string());
                }
            }
            self.collect_losses(child, has_details, lost);
        }
    }
}

impl MarkdownFormat {
    /// Writes blocks (or inline content, as one paragraph) as Markdown,
    /// without a trailing newline: what a copied slice puts on the
    /// clipboard.
    pub fn serialize_fragment(&self, fragment: &Fragment) -> String {
        let details = fragment
            .first_child()
            .map(|n| n.ty().schema())
            .and_then(details_node_types);
        Writer {
            names: &self.names,
            details,
        }
        .fragment(fragment)
    }

    /// Reads Markdown into the blocks of a document of `schema`.
    pub fn parse_fragment(&self, schema: &Schema, input: &str) -> Result<Fragment, FormatError> {
        Ok(self.parse(schema, input)?.content().clone())
    }
}

impl DocFormat for MarkdownFormat {
    type Error = FormatError;

    fn parse(&self, schema: &Schema, input: &str) -> Result<Node, FormatError> {
        let mut parts = read_mdast(input, PART)?;
        let details = details_node_types(schema);
        if details.is_some() && parts.len() > 1 {
            // A long `<details>` block is split as well: its tags pair
            // across parts.
            parts = vec![join(parts)];
        }
        let mut reader = Reader {
            schema,
            names: &self.names,
            definitions: link_definitions(&parts),
            details,
            empty_details_content: OnceCell::new(),
            depth: Cell::new(0),
            empty_paragraphs: true,
            empty_paragraph: OnceCell::new(),
        };
        reader.document(&parts).or_else(|_| {
            // The schema may have no room for one, as a document that is
            // a single paragraph.
            reader.empty_paragraphs = false;
            reader.document(&parts)
        })
    }

    fn serialize(&self, doc: &Node) -> Result<String, FormatError> {
        let writer = Writer {
            names: &self.names,
            details: details_node_types(doc.ty().schema()),
        };
        let mut out = writer.blocks(doc);
        if !out.is_empty() {
            out.push('\n');
        }
        Ok(out)
    }

    fn is_lossless_for(&self, schema: &Schema) -> bool {
        // Underlines, custom nodes and attributes beyond those mapped have
        // no Markdown syntax; a schema without any of them still loses
        // empty paragraphs at the ends of a list item, so no schema is
        // lossless.
        let _ = schema;
        false
    }
}

/// How much Markdown one `markdown-rs` parse reads at most, when the text
/// can be split there: a parse takes time that grows faster than its input
/// (#3949), so a long text is read in parts of about this size.
const PART: usize = 16 * 1024;

/// The mdast of `input`, as roots of consecutive parts of about `size` bytes.
///
/// A long text is split before lines that start a top-level block whatever
/// came before ([`part_ends`]), and each part is parsed alone. Link and
/// footnote definitions apply to the whole text, so a text whose parts
/// define any is parsed again as a whole.
fn read_mdast(input: &str, size: usize) -> Result<Vec<Mdast>, FormatError> {
    let parse = |text: &str| read_tree(text).map_err(FormatError::Markdown);
    let ends = part_ends(input, size);
    if ends.len() > 1 {
        let mut start = 0;
        let mut roots = Vec::with_capacity(ends.len());
        for end in ends {
            roots.push(parse(&input[start..end])?);
            start = end;
        }
        if !roots.iter().any(|root| definitions(root).next().is_some()) {
            return Ok(roots);
        }
    }
    Ok(vec![parse(input)?])
}

/// The blocks of all `parts` in one root, with their lines in the whole text.
fn join(parts: Vec<Mdast>) -> Mdast {
    let mut children = Vec::new();
    let mut position: Option<Position> = None;
    for mut part in parts {
        let lines = position.map_or(0, |before| before.end.line - 1);
        shift(&mut part, 0, lines);
        position = part.position().cloned();
        if let Some(blocks) = part.children_mut() {
            children.append(blocks);
        }
    }
    Mdast(mdast::Node::Root(mdast::Root { children, position }))
}

/// Link and footnote definitions in document order, including those in containers.
fn definitions(node: &mdast::Node) -> impl Iterator<Item = &mdast::Node> {
    let mut stack = vec![node];
    std::iter::from_fn(move || {
        while let Some(node) = stack.pop() {
            match node {
                mdast::Node::FootnoteDefinition(note) => stack.extend(note.children.iter().rev()),
                mdast::Node::Definition(_) => {}
                mdast::Node::Root(_)
                | mdast::Node::Blockquote(_)
                | mdast::Node::List(_)
                | mdast::Node::ListItem(_) => {
                    stack.extend(node.children().into_iter().flatten().rev());
                    continue;
                }
                _ => continue,
            }
            return Some(node);
        }
        None
    })
}

fn link_definitions(roots: &[Mdast]) -> HashMap<&str, &mdast::Definition> {
    let mut links = HashMap::new();
    // read_mdast returns multiple parts only when none has definitions.
    if let [root] = roots {
        for node in definitions(root) {
            if let mdast::Node::Definition(def) = node {
                // CommonMark uses the first definition of an identifier.
                links.entry(def.identifier.as_str()).or_insert(def);
            }
        }
    }
    links
}

/// The line `node` starts on.
fn first_line(node: &mdast::Node) -> usize {
    node.position().map_or(0, |position| position.start.line)
}

/// The last line of `node`'s content. The position of a list, an item and a
/// footnote ends after the blank lines that follow.
fn last_line(mut node: &mdast::Node) -> usize {
    while let mdast::Node::List(_) | mdast::Node::ListItem(_) | mdast::Node::FootnoteDefinition(_) =
        node
        && let Some(last) = node.children().and_then(|children| children.last())
    {
        node = last;
    }
    node.position().map_or(0, |position| position.end.line)
}

/// Where `text` can be split into parts of at least `size` bytes, the
/// last part's end included: before a line that follows a blank line,
/// starts at its first column and can only start a new top-level block.
///
/// A line at the first column after a blank line ends every open block
/// (quotes, items, indented code, paragraphs), except fenced code and the
/// HTML blocks a blank line does not end (comments, `<pre>`, ...), which
/// are followed here, and a list, which a next item continues: lines that
/// may be an item (`-`, `*`, `+`, a digit) are never split before.
fn part_ends(text: &str, size: usize) -> Vec<usize> {
    let mut ends = Vec::new();
    if text.len() <= size {
        ends.push(text.len());
        return ends;
    }
    // The fence of the code being read (character, length), or the text
    // ending the HTML block being read.
    let mut fence: Option<(u8, usize)> = None;
    let mut html: Option<&str> = None;
    let mut blank_before = false;
    let mut start = 0;
    let mut at = 0;
    while at < text.len() {
        let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
        let line = &text[at..end];
        let indent = line.bytes().take_while(|&b| b == b' ').count();
        let rest = &line[indent..];
        if let Some(close) = html {
            if line.to_ascii_lowercase().contains(close) {
                html = None;
            }
        } else if let Some((c, n)) = fence {
            let run = rest.bytes().take_while(|&b| b == c).count();
            if indent < 4 && run >= n && rest[run..].trim().is_empty() {
                fence = None;
            }
        } else {
            if blank_before
                && at - start >= size
                && indent == 0
                && rest
                    .bytes()
                    .next()
                    .is_some_and(|b| !matches!(b, b' ' | b'\t' | b'-' | b'*' | b'+' | b'0'..=b'9'))
            {
                ends.push(at);
                start = at;
            }
            if indent < 4 {
                // Fenced code or an HTML block a blank line does not end,
                // in any container: a split inside one is never made.
                let mut inner = rest;
                loop {
                    let t = inner.trim_start_matches([' ', '\t']);
                    if let Some(q) = t.strip_prefix('>') {
                        inner = q;
                    } else if let Some(m) = item_body(t) {
                        inner = m;
                    } else {
                        inner = t;
                        break;
                    }
                }
                let bytes = inner.as_bytes();
                match bytes.first() {
                    Some(&c @ (b'`' | b'~')) => {
                        let n = bytes.iter().take_while(|&&b| b == c).count();
                        if n >= 3 && (c == b'~' || !inner[n..].contains('`')) {
                            fence = Some((c, n));
                        }
                    }
                    Some(b'<') => {
                        let lower = inner.to_ascii_lowercase();
                        html = html_end(&lower).filter(|close| !lower[1..].contains(close));
                    }
                    _ => {}
                }
            }
        }
        blank_before = line.trim().is_empty();
        at = end + 1;
    }
    ends.push(text.len());
    ends
}

/// `line` after the marker of a list item it starts with, if any.
fn item_body(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    let marker = match bytes.get(digits)? {
        b'-' | b'*' | b'+' if digits == 0 => 1,
        b'.' | b')' if (1..=9).contains(&digits) => digits + 1,
        _ => return None,
    };
    matches!(bytes.get(marker), Some(b' ' | b'\t')).then(|| &line[marker + 1..])
}

/// Reads mdast into the schema's nodes.
struct Reader<'a> {
    schema: &'a Schema,
    names: &'a MarkdownNames,
    definitions: HashMap<&'a str, &'a mdast::Definition>,
    details: Option<DetailsTypes>,
    /// Default empty `detailsContent` filled by the schema, built once per
    /// parse when a `<details>` block is read.
    empty_details_content: OnceCell<Option<Node>>,
    /// How many `blocks` / `inlines` are being read around the current
    /// node ([`MAX_DEPTH`]).
    depth: Cell<usize>,
    /// Whether blank lines beyond the one between two blocks read as the
    /// empty paragraphs the writer leaves them for.
    empty_paragraphs: bool,
    /// The one they all are, built once per parse when there is one.
    empty_paragraph: OnceCell<Node>,
}

/// How deep blocks and inline content are read: deeper content is its text.
/// The tree is read recursively, so without a bound a paste of thousands of
/// nested quotes or lists ran the stack out (`TextView` bounds it the same
/// way).
const MAX_DEPTH: usize = 64;

/// Maximum nesting depth passed to `DomParser` for a single `<details>` HTML
/// block, matching `formats::html::MAX_DEPTH`. Deeper one-line nesting stays
/// literal text instead of hitting quadratic HTML parsing.
const MAX_HTML_DETAILS_DEPTH: usize = 256;

impl Reader<'_> {
    fn empty_details_content(&self) -> Option<&Node> {
        let types = self.details.as_ref()?;
        self.empty_details_content
            .get_or_init(|| {
                types
                    .content
                    .create_and_fill(None, Fragment::empty(), Vec::new())
            })
            .as_ref()
    }
    fn has_node(&self, name: &str) -> bool {
        self.schema.node_type(name).is_some()
    }

    fn node(&self, name: &str, attrs: Attrs, content: Vec<Node>) -> Result<Node, FormatError> {
        self.schema
            .node(name, Some(attrs), Fragment::from(content), Vec::new())
            .map_err(|e| FormatError::Schema(e.to_string()))
    }

    fn filled_node(
        &self,
        name: &str,
        attrs: Attrs,
        content: Vec<Node>,
    ) -> Result<Node, FormatError> {
        let ty = self
            .schema
            .node_type(name)
            .ok_or_else(|| FormatError::Schema(format!("unknown node type {name}")))?;
        let fragment = Fragment::from(content);
        let node = if ty.valid_content(&fragment) {
            ty.create(Some(attrs), fragment, Vec::new())
                .map_err(|e| FormatError::Schema(e.to_string()))?
        } else {
            ty.create_and_fill(Some(attrs), fragment, Vec::new())
                .ok_or_else(|| FormatError::Schema(format!("cannot fill {name}")))?
        };
        ty.check_attrs(node.attrs())
            .map_err(|e| FormatError::Schema(e.to_string()))?;
        Ok(node)
    }

    fn mark(&self, name: &str, attrs: Attrs) -> Option<Mark> {
        self.schema.mark_type(name)?;
        self.schema.mark(name, Some(attrs)).ok()
    }

    // Whether the schema's paragraphs have `textAlign`.
    fn aligns_paragraphs(&self) -> bool {
        self.schema
            .node_type(&self.names.paragraph)
            .is_some_and(|t| t.spec().attrs.iter().any(|(name, _)| name == TEXT_ALIGN))
    }

    fn paragraph(&self, inline: Vec<Node>) -> Result<Node, FormatError> {
        self.node(&self.names.paragraph, Attrs::new(), inline)
    }

    /// Adds the textblock `make` makes of `content` to `out`. Markdown's
    /// images are inline, but a schema's may be blocks, which no textblock
    /// holds: those split it ([`block_image::runs`]).
    fn textblocks(
        &self,
        content: Vec<Node>,
        make: impl Fn(Vec<Node>) -> Result<Node, FormatError>,
        out: &mut Vec<Node>,
    ) -> Result<(), FormatError> {
        // Almost always, and then nothing needs to be copied.
        if content.iter().all(Node::is_inline) {
            out.push(make(content)?);
            return Ok(());
        }
        for run in block_image::runs(&content, &self.names.hard_break) {
            if run[0].is_inline() {
                out.push(make(run)?);
            } else {
                out.extend(run);
            }
        }
        Ok(())
    }

    /// The document the text of `parts` is.
    fn document(&self, parts: &[Mdast]) -> Result<Node, FormatError> {
        let mut blocks = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            // After a line feed, a text ends on a line without content: on
            // it the next part starts.
            let mut end = part.position().map_or(1, |position| {
                position.end.line + usize::from(position.end.column > 1)
            });
            if i + 1 < parts.len() {
                end -= 1;
            }
            let nodes = part.children().map(Vec::as_slice).unwrap_or(&[]);
            blocks.append(&mut self.blocks_on(1..end, nodes)?);
        }
        if blocks.is_empty() {
            blocks.push(self.paragraph(Vec::new())?);
        }
        let doc = self.node(self.schema.top_node_type().name(), Attrs::new(), blocks)?;
        doc.check()
            .map_err(|e| FormatError::Schema(e.to_string()))?;
        Ok(doc)
    }

    /// Adds the empty paragraphs before a block on `line` which would be on
    /// line `due` without them. Each takes two lines: its own and the blank
    /// one between it and the next block.
    fn empty_paragraphs(
        &self,
        due: usize,
        line: usize,
        out: &mut Vec<Node>,
    ) -> Result<(), FormatError> {
        let count = line.saturating_sub(due) / 2;
        if count > 0 && self.empty_paragraphs {
            let empty = match self.empty_paragraph.get() {
                Some(empty) => empty,
                None => {
                    let empty = self.paragraph(Vec::new())?;
                    self.empty_paragraph.get_or_init(|| empty)
                }
            };
            out.resize(out.len() + count, empty.clone());
        }
        Ok(())
    }

    /// The blocks `nodes` are, with the empty paragraphs between them.
    fn blocks(&self, nodes: &[mdast::Node]) -> Result<Vec<Node>, FormatError> {
        let lines = match (nodes.first(), nodes.last()) {
            (Some(first), Some(last)) => first_line(first)..last_line(last) + 1,
            _ => 0..0,
        };
        self.blocks_on(lines, nodes)
    }

    /// The blocks of a container on `lines` of the text, with the empty
    /// paragraphs between them and at both ends.
    fn blocks_on(
        &self,
        lines: Range<usize>,
        nodes: &[mdast::Node],
    ) -> Result<Vec<Node>, FormatError> {
        let has_details_html = self.details.is_some()
            && nodes
                .iter()
                .any(|node| matches!(node, mdast::Node::Html(h) if mentions_details_tag(&h.value)));
        if !has_details_html {
            if self.depth.get() >= MAX_DEPTH {
                let text = plain_text(nodes);
                let inline = self.text(text.trim(), Vec::new());
                return Ok(vec![self.paragraph(inline)?]);
            }
            self.depth.set(self.depth.get() + 1);
            let mut out = Vec::with_capacity(nodes.len());
            let mut due = lines.start;
            let read = nodes.iter().try_for_each(|node| {
                self.empty_paragraphs(due, first_line(node), &mut out)?;
                due = last_line(node) + 2;
                self.block(node, &mut out)
            });
            self.depth.set(self.depth.get() - 1);
            read?;
            self.empty_paragraphs(due, lines.end + 1, &mut out)?;
            return Ok(out);
        }
        let has_tables = table_node_types(self.schema).is_some();
        let mut items = Vec::with_capacity(nodes.len());
        for (node_idx, node) in nodes.iter().enumerate() {
            if let mdast::Node::Html(h) = node {
                if has_tables && is_html_table(&h.value) {
                    items.push(BlockItem::Html {
                        node_idx,
                        range: 0..h.value.len(),
                        text: &h.value,
                    });
                } else {
                    for range in split_html_details(&h.value) {
                        items.push(BlockItem::Html {
                            node_idx,
                            range: range.clone(),
                            text: &h.value[range],
                        });
                    }
                }
            } else {
                items.push(BlockItem::Node(node));
            }
        }
        let pairs = pair_details(&items, has_tables);
        self.blocks_items(nodes, &items, &pairs, 0..items.len(), lines, has_tables)
    }

    fn blocks_items(
        &self,
        nodes: &[mdast::Node],
        items: &[BlockItem<'_>],
        pairs: &[Option<usize>],
        range: Range<usize>,
        lines: Range<usize>,
        has_tables: bool,
    ) -> Result<Vec<Node>, FormatError> {
        if self.depth.get() >= MAX_DEPTH {
            let mut text = String::new();
            for item in &items[range] {
                match item {
                    BlockItem::Node(node) => {
                        text.push_str(&plain_text(std::slice::from_ref(node)));
                    }
                    BlockItem::Html { text: html, .. } => text.push_str(html),
                }
            }
            let inline = self.text(text.trim(), Vec::new());
            return Ok(vec![self.paragraph(inline)?]);
        }
        self.depth.set(self.depth.get() + 1);
        let mut out = Vec::new();
        let due = |i: usize| {
            if i == range.start {
                lines.start
            } else {
                last_line(items[i - 1].node(nodes)) + 2
            }
        };
        let read = (|| {
            let mut i = range.start;
            while i < range.end {
                self.empty_paragraphs(due(i), first_line(items[i].node(nodes)), &mut out)?;
                match &items[i] {
                    BlockItem::Node(node) => {
                        self.block(node, &mut out)?;
                        i += 1;
                    }
                    BlockItem::Html {
                        node_idx,
                        range: span,
                        text,
                    } => {
                        if let Some(close) = pairs[i]
                            && self.details_block(
                                nodes, items, pairs, i, close, text, has_tables, &mut out,
                            )?
                        {
                            i = close + 1;
                            continue;
                        }
                        if (has_tables && is_html_table(text)) || is_complete_html_details(text) {
                            let parsed = DomParser::from_schema(self.schema)
                                .parse(text, &ParseOptions::default());
                            for k in 0..parsed.child_count() {
                                out.push(parsed.child(k).clone());
                            }
                            i += 1;
                        } else {
                            // Coalesce consecutive unmatched segments from the same
                            // HTML node so stray tags match `main` verbatim.
                            let mut end = span.end;
                            let mut j = i + 1;
                            while j < range.end {
                                let BlockItem::Html {
                                    node_idx: next_idx,
                                    range: next_span,
                                    text: next_text,
                                } = &items[j]
                                else {
                                    break;
                                };
                                if *next_idx != *node_idx
                                    || pairs[j].is_some()
                                    || (has_tables && is_html_table(next_text))
                                    || is_complete_html_details(next_text)
                                {
                                    break;
                                }
                                end = next_span.end;
                                j += 1;
                            }
                            let raw = match &nodes[*node_idx] {
                                mdast::Node::Html(h) => &h.value[span.start..end],
                                _ => text,
                            };
                            let inline = self.text(raw, Vec::new());
                            out.push(self.paragraph(inline)?);
                            i = j;
                        }
                    }
                }
            }
            self.empty_paragraphs(due(range.end), lines.end + 1, &mut out)
        })();
        self.depth.set(self.depth.get() - 1);
        read.map(|()| out)
    }

    /// Reads a paired multi-node `<details> ... </details>` block spanning
    /// `items[at..=close]`, returning `false` if the schema's `DomParser` did
    /// not produce a `details` node.
    #[allow(clippy::too_many_arguments)]
    fn details_block(
        &self,
        nodes: &[mdast::Node],
        items: &[BlockItem<'_>],
        pairs: &[Option<usize>],
        at: usize,
        close: usize,
        open_text: &str,
        has_tables: bool,
        out: &mut Vec<Node>,
    ) -> Result<bool, FormatError> {
        let Some(types) = &self.details else {
            return Ok(false);
        };
        let trimmed = open_text.trim_start();
        let Some(open_end) = open_tag_end(trimmed, DETAILS_TAG) else {
            return Ok(false);
        };
        let mut header_html = Cow::Borrowed(trimmed);
        let mut body_start = at + 1;
        let after_open = &trimmed[open_end..];
        if after_open.trim().is_empty()
            && at + 1 < close
            && let BlockItem::Html { text: sum_text, .. } = &items[at + 1]
            && pairs[at + 1].is_none()
            && open_tag_end(sum_text.trim_start(), SUMMARY_TAG).is_some()
            && !mentions_details_tag(sum_text)
        {
            header_html = Cow::Owned(format!("{trimmed}\n{sum_text}"));
            body_start = at + 2;
        }
        let parsed = DomParser::from_schema(self.schema).parse(
            &format!("{header_html}\n</details>"),
            &ParseOptions::default(),
        );
        let Some(first) = (parsed.child_count() > 0).then(|| parsed.child(0)) else {
            return Ok(false);
        };
        if *first.ty() != types.details || first.child_count() < 2 {
            return Ok(false);
        }
        let attrs = first.attrs().clone();
        let summary_node = first.child(0).clone();
        let mut content_blocks = Vec::new();
        let header_content = first.child(1);
        let is_default_empty = self
            .empty_details_content()
            .is_some_and(|empty| *header_content == *empty);
        if !is_default_empty {
            content_blocks.extend(header_content.content().iter().cloned());
        }
        // Blocks `DomParser` cannot place inside `details` land after it.
        content_blocks.extend(parsed.content().iter().skip(1).cloned());
        // A blank line is between the body and the tags around it.
        let lines = last_line(items[body_start - 1].node(nodes)) + 2
            ..first_line(items[close].node(nodes)).saturating_sub(1);
        content_blocks.extend(self.blocks_items(
            nodes,
            items,
            pairs,
            body_start..close,
            lines,
            has_tables,
        )?);
        let content_node = if content_blocks.is_empty() {
            self.empty_details_content().cloned().ok_or_else(|| {
                FormatError::Schema(format!("cannot fill {}", types.content.name()))
            })?
        } else {
            let fragment = Fragment::from(content_blocks);
            if types.content.valid_content(&fragment) {
                types
                    .content
                    .create(None, fragment, Vec::new())
                    .map_err(|e| FormatError::Schema(e.to_string()))?
            } else {
                types
                    .content
                    .create_and_fill(None, fragment, Vec::new())
                    .ok_or_else(|| {
                        FormatError::Schema(format!("cannot fill {}", types.content.name()))
                    })?
            }
        };
        let node = types
            .details
            .create(
                Some(attrs),
                Fragment::from(vec![summary_node, content_node]),
                Vec::new(),
            )
            .map_err(|e| FormatError::Schema(e.to_string()))?;
        out.push(node);
        Ok(true)
    }

    fn block(&self, node: &mdast::Node, out: &mut Vec<Node>) -> Result<(), FormatError> {
        let n = self.names;
        match node {
            mdast::Node::Paragraph(p) => {
                let inline = self.inlines(&p.children, &[]);
                self.textblocks(inline, |inline| self.paragraph(inline), out)?;
            }
            mdast::Node::Heading(h) => {
                let inline = self.inlines(&h.children, &[]);
                if self.has_node(&n.heading) {
                    let mut attrs = Attrs::new();
                    attrs.insert(n.heading_level.clone(), Value::from(h.depth));
                    self.textblocks(
                        inline,
                        |inline| self.node(&n.heading, attrs.clone(), inline),
                        out,
                    )?;
                } else {
                    self.textblocks(inline, |inline| self.paragraph(inline), out)?;
                }
            }
            mdast::Node::Blockquote(q) => {
                let inner = self.blocks_on(first_line(node)..last_line(node) + 1, &q.children)?;
                if let Some(quote) = self.schema.node_type(&n.blockquote) {
                    // A quote containing only a definition has no visible blocks.
                    if inner.is_empty() {
                        let empty = quote
                            .create_and_fill(None, Fragment::empty(), Vec::new())
                            .ok_or_else(|| {
                                FormatError::Schema(format!("cannot fill empty {}", n.blockquote))
                            })?;
                        out.push(empty);
                    } else {
                        out.push(self.node(&n.blockquote, Attrs::new(), inner)?);
                    }
                } else {
                    out.extend(inner);
                }
            }
            mdast::Node::Code(c) => {
                let text = self.text(&c.value, Vec::new());
                if self.has_node(&n.code_block) {
                    let mut attrs = Attrs::new();
                    if let Some(lang) = &c.lang {
                        attrs.insert(n.code_language.clone(), Value::from(lang.as_str()));
                    }
                    out.push(self.node(&n.code_block, attrs, text)?);
                } else {
                    out.push(self.paragraph(text)?);
                }
            }
            mdast::Node::ThematicBreak(_) => {
                if let Some(ty) = self.schema.node_type(&n.horizontal_rule) {
                    let rule = ty
                        .create(None, Fragment::empty(), Vec::new())
                        .and_then(|rule| ty.check_attrs(rule.attrs()).map(|()| rule))
                        .map_err(|e| FormatError::Schema(e.to_string()))?;
                    out.push(rule);
                }
            }
            mdast::Node::List(l) => {
                let (name, attrs) = if l.ordered {
                    let mut attrs = Attrs::new();
                    attrs.insert(n.list_start.clone(), Value::from(l.start.unwrap_or(1)));
                    (&n.ordered_list, attrs)
                } else {
                    (&n.bullet_list, Attrs::new())
                };
                let tasks =
                    !l.ordered && self.has_node(&n.task_list) && self.has_node(&n.task_item);
                if self.has_node(name) && self.has_node(&n.list_item) {
                    // GFM task items (`- [x]`) make a task list; a run of
                    // them inside a bullet list splits it there.
                    let mut run: Option<bool> = None;
                    let mut items = Vec::new();
                    for item in &l.children {
                        let (checked, empty) = match item {
                            mdast::Node::ListItem(i) if tasks => match i.checked {
                                None => (empty_task(i), true),
                                checked => (checked, false),
                            },
                            _ => (None, false),
                        };
                        if run.is_some_and(|task| task != checked.is_some()) {
                            let list = if run == Some(true) {
                                &n.task_list
                            } else {
                                name
                            };
                            out.push(self.node(list, attrs.clone(), std::mem::take(&mut items))?);
                        }
                        run = Some(checked.is_some());
                        let children = item.children().map(Vec::as_slice).unwrap_or(&[]);
                        let inner = if empty && checked.is_some() {
                            let mut inner = vec![self.paragraph(Vec::new())?];
                            inner.extend(self.blocks(&children[1..])?);
                            inner
                        } else {
                            self.blocks(children)?
                        };
                        // List and task items may start with a non-paragraph block or be
                        // empty while schemas like the starter require `paragraph block*`.
                        let (item_name, item_attrs) = match checked {
                            Some(done) => {
                                let mut a = Attrs::new();
                                a.insert(n.task_checked.clone(), Value::Bool(done));
                                (&n.task_item, a)
                            }
                            None => (&n.list_item, Attrs::new()),
                        };
                        items.push(self.filled_node(item_name, item_attrs, inner)?);
                    }
                    let list = if run == Some(true) {
                        &n.task_list
                    } else {
                        name
                    };
                    out.push(self.node(list, attrs, items)?);
                } else {
                    for item in &l.children {
                        out.extend(self.blocks(item.children().map(Vec::as_slice).unwrap_or(&[]))?);
                    }
                }
            }
            mdast::Node::Table(t) if table_node_types(self.schema).is_some() => {
                out.push(self.table(t)?);
            }
            mdast::Node::Html(h)
                if is_html_table(&h.value) && table_node_types(self.schema).is_some() =>
            {
                // A table written as HTML: read with the schema's rules.
                let parsed =
                    DomParser::from_schema(self.schema).parse(&h.value, &ParseOptions::default());
                for i in 0..parsed.child_count() {
                    out.push(parsed.child(i).clone());
                }
            }
            mdast::Node::Html(h)
                if self.details.is_some() && is_complete_html_details(&h.value) =>
            {
                // A complete `<details>` block with no blank lines inside.
                let parsed =
                    DomParser::from_schema(self.schema).parse(&h.value, &ParseOptions::default());
                for i in 0..parsed.child_count() {
                    out.push(parsed.child(i).clone());
                }
            }
            mdast::Node::Html(h) => {
                let text = self.text(&h.value, Vec::new());
                out.push(self.paragraph(text)?);
            }
            other => match other.children() {
                // Containers the schema does not know (tables, footnotes)
                // keep their blocks; what has no children keeps its text.
                Some(children) if children.iter().any(is_block) => {
                    out.extend(self.blocks(children)?);
                }
                _ => {
                    let inline = self.inlines(std::slice::from_ref(other), &[]);
                    if !inline.is_empty() {
                        self.textblocks(inline, |inline| self.paragraph(inline), out)?;
                    }
                }
            },
        }
        Ok(())
    }

    // A GFM table: its first row of header cells, each cell a paragraph,
    // rows short of the header's cells filled with empty ones.
    fn table(&self, table: &mdast::Table) -> Result<Node, FormatError> {
        let Some(types) = table_node_types(self.schema) else {
            return Err(FormatError::Schema("the schema has no tables".into()));
        };
        let width = table.align.len().max(1);
        let make = |e: crate::rich_editor::model::SchemaError| FormatError::Schema(e.to_string());
        let mut rows = Vec::new();
        // A wide header over many short rows asks for far more cells than it
        // has text: the empty ones of a column are one node, and a table too
        // large to map keeps its rows short.
        let filled = TableMap::fits(width, table.children.len());
        let mut blanks: Vec<Option<Node>> = vec![None; width];
        for (i, row) in table.children.iter().enumerate() {
            let ty = if i == 0 {
                &types.header_cell
            } else {
                &types.cell
            };
            let cells_in = row.children().map(Vec::as_slice).unwrap_or(&[]);
            let mut cells = Vec::new();
            let count = if filled { width } else { cells_in.len() };
            for (j, blank) in blanks.iter_mut().enumerate().take(count) {
                let missing = i > 0 && j >= cells_in.len();
                if let Some(cell) = blank.as_ref().filter(|_| missing) {
                    cells.push(cell.clone());
                    continue;
                }
                let inline = match cells_in.get(j) {
                    Some(cell) => {
                        self.inlines(cell.children().map(Vec::as_slice).unwrap_or(&[]), &[])
                    }
                    None => Vec::new(),
                };
                // A column's alignment (`:---:`) is its paragraphs'
                // `textAlign`, where the schema has it.
                let mut attrs = Attrs::new();
                if let Some(align) = table.align.get(j).and_then(|a| match a {
                    mdast::AlignKind::Left => Some("left"),
                    mdast::AlignKind::Center => Some("center"),
                    mdast::AlignKind::Right => Some("right"),
                    mdast::AlignKind::None => None,
                }) && self.aligns_paragraphs()
                {
                    attrs.insert(TEXT_ALIGN.into(), Value::from(align));
                }
                let mut blocks = Vec::new();
                self.textblocks(
                    inline,
                    |inline| self.node(&self.names.paragraph, attrs.clone(), inline),
                    &mut blocks,
                )?;
                let cell = ty
                    .create(None, Fragment::from(blocks), Vec::new())
                    .map_err(make)?;
                if missing {
                    *blank = Some(cell.clone());
                }
                cells.push(cell);
            }
            rows.push(
                types
                    .row
                    .create(None, Fragment::from(cells), Vec::new())
                    .map_err(make)?,
            );
        }
        types
            .table
            .create(None, Fragment::from(rows), Vec::new())
            .map_err(make)
    }

    fn text(&self, text: &str, marks: Vec<Mark>) -> Vec<Node> {
        if text.is_empty() {
            Vec::new()
        } else {
            vec![self.schema.text(text, marks)]
        }
    }

    fn inlines(&self, nodes: &[mdast::Node], marks: &[Mark]) -> Vec<Node> {
        if self.depth.get() >= MAX_DEPTH {
            return self.text(&plain_text(nodes), marks.to_vec());
        }
        self.depth.set(self.depth.get() + 1);
        let mut out = Vec::new();
        for node in nodes {
            self.inline(node, marks, &mut out);
        }
        self.depth.set(self.depth.get() - 1);
        out
    }

    fn with_mark(&self, marks: &[Mark], name: &str, attrs: Attrs) -> Vec<Mark> {
        match self.mark(name, attrs) {
            Some(mark) => mark.add_to_set(marks),
            None => marks.to_vec(),
        }
    }

    fn inline(&self, node: &mdast::Node, marks: &[Mark], out: &mut Vec<Node>) {
        let n = self.names;
        match node {
            mdast::Node::Text(t) if t.value.is_empty() => {}
            mdast::Node::Text(t) => out.push(self.schema.text(&t.value, marks.to_vec())),
            mdast::Node::Html(h) => out.extend(self.text(&h.value, marks.to_vec())),
            mdast::Node::InlineCode(c) => {
                let marks = self.with_mark(marks, &n.code, Attrs::new());
                out.extend(self.text(&c.value, marks));
            }
            mdast::Node::Strong(s) => {
                let marks = self.with_mark(marks, &n.strong, Attrs::new());
                out.extend(self.inlines(&s.children, &marks));
            }
            mdast::Node::Emphasis(e) => {
                let marks = self.with_mark(marks, &n.emphasis, Attrs::new());
                out.extend(self.inlines(&e.children, &marks));
            }
            mdast::Node::Delete(d) => {
                let marks = self.with_mark(marks, &n.strike, Attrs::new());
                out.extend(self.inlines(&d.children, &marks));
            }
            // GFM can nest an autolink inside a link label. Let its
            // children inherit the enclosing link's marks below.
            mdast::Node::Link(l) if !marks.iter().any(|m| m.ty.name() == n.link) => {
                let marks = self.link_marks(marks, &l.url, l.title.as_deref());
                out.extend(self.inlines(&l.children, &marks));
            }
            mdast::Node::LinkReference(l) => {
                if let Some(def) = self.definitions.get(l.identifier.as_str()) {
                    let marks = self.link_marks(marks, &def.url, def.title.as_deref());
                    out.extend(self.inlines(&l.children, &marks));
                } else {
                    out.extend(self.inlines(&l.children, marks));
                }
            }
            mdast::Node::Break(_) => {
                match self
                    .schema
                    .node(&n.hard_break, None, Fragment::empty(), marks.to_vec())
                {
                    Ok(node) if self.has_node(&n.hard_break) => out.push(node),
                    _ => out.extend(self.text("\n", marks.to_vec())),
                }
            }
            mdast::Node::Image(i) => {
                self.image(&i.alt, &i.url, i.title.as_deref(), marks, out);
            }
            mdast::Node::ImageReference(i) => {
                if let Some(def) = self.definitions.get(i.identifier.as_str()) {
                    self.image(&i.alt, &def.url, def.title.as_deref(), marks, out);
                } else {
                    out.extend(self.text(&i.alt, marks.to_vec()));
                }
            }
            other => match other.children() {
                Some(children) => out.extend(self.inlines(children, marks)),
                None => out.extend(self.text(&other.to_string(), marks.to_vec())),
            },
        }
    }

    fn link_marks(&self, marks: &[Mark], url: &str, title: Option<&str>) -> Vec<Mark> {
        let mut attrs = Attrs::new();
        attrs.insert("href".into(), Value::from(url));
        attrs.insert("title".into(), title.map_or(Value::Null, Value::from));
        self.with_mark(marks, &self.names.link, attrs)
    }

    fn image(
        &self,
        alt: &str,
        url: &str,
        title: Option<&str>,
        marks: &[Mark],
        out: &mut Vec<Node>,
    ) {
        let mut attrs = Attrs::new();
        attrs.insert("src".into(), Value::from(url));
        attrs.insert("alt".into(), Value::from(alt));
        attrs.insert("title".into(), title.map_or(Value::Null, Value::from));
        // A block takes no marks (a linked image's link).
        let inline = self
            .schema
            .node_type(&self.names.image)
            .is_some_and(|ty| ty.is_inline());
        let node_marks = if inline { marks.to_vec() } else { Vec::new() };
        match self.schema.node(
            &self.names.image,
            Some(attrs),
            Fragment::empty(),
            node_marks,
        ) {
            Ok(node) => out.push(node),
            Err(_) => out.extend(self.text(alt, marks.to_vec())),
        }
    }
}

/// Whether the task without text that `item` is is done, `None` when it is
/// none. Markdown wants text after `- [ ]` and else reads the brackets as
/// the item's text. The writer escapes brackets that are text, so those are
/// longer in the source.
fn empty_task(item: &mdast::ListItem) -> Option<bool> {
    let Some(mdast::Node::Paragraph(first)) = item.children.first() else {
        return None;
    };
    let [mdast::Node::Text(text)] = first.children.as_slice() else {
        return None;
    };
    let done = match text.value.as_str() {
        "[ ]" => false,
        "[x]" | "[X]" => true,
        _ => return None,
    };
    let (start, end) = (
        &first.position.as_ref()?.start,
        &text.position.as_ref()?.end,
    );
    (end.offset - start.offset == text.value.len()).then_some(done)
}

// The paragraph attribute a table column's alignment reads and writes.
const TEXT_ALIGN: &str = "textAlign";

const DETAILS_TAG: &str = "details";
const SUMMARY_TAG: &str = "summary";

struct DetailsTypes {
    details: NodeType,
    content: NodeType,
    summary: NodeType,
}

/// Returns the schema's `details`, `detailsSummary`, and `detailsContent`
/// types when `details` defines `open` and accepts `(detailsSummary, detailsContent)`.
fn details_node_types(schema: &Schema) -> Option<DetailsTypes> {
    let details = schema.node_type(DETAILS_TAG)?;
    let summary = schema.node_type(details::SUMMARY)?;
    let content = schema.node_type(details::CONTENT)?;
    let has_open = details
        .spec()
        .attrs
        .iter()
        .any(|(name, _)| name == details::OPEN);
    (has_open
        && details
            .content_match()
            .match_type(&summary)
            .and_then(|m| m.match_type(&content))
            .is_some_and(|m| m.valid_end()))
    .then_some(DetailsTypes {
        details,
        summary,
        content,
    })
}

fn has_tag_prefix(s: &str, name: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.first() == Some(&b'<')
        && s.get(1..1 + name.len())
            .is_some_and(|tag| tag.eq_ignore_ascii_case(name))
        && matches!(
            bytes.get(1 + name.len()),
            None | Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
        )
}

enum BlockItem<'a> {
    Node(&'a mdast::Node),
    Html {
        node_idx: usize,
        range: Range<usize>,
        text: &'a str,
    },
}

impl<'a> BlockItem<'a> {
    /// The one of `nodes` this is, or is a part of.
    fn node(&self, nodes: &'a [mdast::Node]) -> &'a mdast::Node {
        match self {
            Self::Node(node) => node,
            Self::Html { node_idx, .. } => &nodes[*node_idx],
        }
    }
}

enum OpenTagScan {
    NotTag,
    Closed(usize),
    /// Self-closing or malformed `<name...`; advance to this offset so no byte
    /// is rescanned.
    Skipped(usize),
}

fn scan_open_tag(s: &str, name: &str) -> OpenTagScan {
    if !has_tag_prefix(s, name) {
        return OpenTagScan::NotTag;
    }
    let bytes = s.as_bytes();
    let mut i = 1 + name.len();
    let mut quote: Option<u8> = None;
    let mut last_non_ws = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                    last_non_ws = Some(b);
                }
            }
            None => match b {
                b'"' | b'\'' => {
                    quote = Some(b);
                    last_non_ws = Some(b);
                }
                b'<' => return OpenTagScan::Skipped(i),
                b'>' => {
                    return if last_non_ws != Some(b'/') {
                        OpenTagScan::Closed(i + 1)
                    } else {
                        OpenTagScan::Skipped(i + 1)
                    };
                }
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' => {}
                _ => last_non_ws = Some(b),
            },
        }
        i += 1;
    }
    OpenTagScan::Skipped(bytes.len())
}

/// If `s` starts with an opening `<name ...>` tag (not self-closing), returns
/// the byte offset right after its closing `>`, respecting quoted attributes.
fn open_tag_end(s: &str, name: &str) -> Option<usize> {
    match scan_open_tag(s, name) {
        OpenTagScan::Closed(end) => Some(end),
        OpenTagScan::NotTag | OpenTagScan::Skipped(_) => None,
    }
}

/// If `s` starts with a closing `</name>` tag, returns the byte offset right
/// after its closing `>`.
fn close_tag_end(s: &str, name: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(..2) != Some(b"</")
        || !s
            .get(2..2 + name.len())
            .is_some_and(|tag| tag.eq_ignore_ascii_case(name))
    {
        return None;
    }
    let mut i = 2 + name.len();
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c') {
        i += 1;
    }
    (bytes.get(i) == Some(&b'>')).then_some(i + 1)
}

/// Whether `s` contains `<details` or `</details` (ASCII case-insensitive)
/// with a valid tag-name boundary.
fn mentions_details_tag(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while let Some(rel) = bytes[i..].iter().position(|&b| b == b'<') {
        i += rel;
        let rest = &bytes[i + 1..];
        let after = rest.strip_prefix(b"/").unwrap_or(rest);
        if after
            .get(..DETAILS_TAG.len())
            .is_some_and(|tag| tag.eq_ignore_ascii_case(DETAILS_TAG.as_bytes()))
            && matches!(
                after.get(DETAILS_TAG.len()),
                None | Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
            )
        {
            return true;
        }
        i += 1;
    }
    false
}

/// `<details>` (`true`) and `</details>` (`false`) tags in `s`, in order,
/// ignoring tags inside quoted attribute values. Runs in `O(s.len())`.
fn details_tags(s: &str) -> Vec<bool> {
    let mut tags = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let Some(rel) = s[i..].find('<') else {
            break;
        };
        i += rel;
        let rest = &s[i..];
        match scan_open_tag(rest, DETAILS_TAG) {
            OpenTagScan::Closed(end) => {
                tags.push(true);
                i += end;
            }
            OpenTagScan::Skipped(adv) => {
                i += adv;
            }
            OpenTagScan::NotTag => {
                if let Some(end) = close_tag_end(rest, DETAILS_TAG) {
                    tags.push(false);
                    i += end;
                } else {
                    i += 1;
                }
            }
        }
    }
    tags
}

fn is_details_closing_tag(html: &str) -> bool {
    let trimmed = html.trim();
    close_tag_end(trimmed, DETAILS_TAG) == Some(trimmed.len())
}

fn details_html_depth(trimmed: &str, tags: &[bool]) -> Option<usize> {
    if tags.is_empty() || open_tag_end(trimmed, DETAILS_TAG).is_none() {
        return None;
    }
    let mut depth = 0isize;
    let mut max_depth = 0usize;
    for &is_open in tags {
        depth += if is_open { 1 } else { -1 };
        if depth < 0 {
            return None;
        }
        max_depth = max_depth.max(depth as usize);
    }
    (depth == 0).then_some(max_depth)
}

fn is_balanced_details_html(trimmed: &str, tags: &[bool]) -> bool {
    details_html_depth(trimmed, tags).is_some()
}

fn is_complete_html_details(html: &str) -> bool {
    let trimmed = html.trim_start();
    if open_tag_end(trimmed, DETAILS_TAG).is_none() {
        return false;
    }
    let tags = details_tags(trimmed);
    details_html_depth(trimmed, &tags).is_some_and(|depth| depth <= MAX_HTML_DETAILS_DEPTH)
}

fn trim_end_line_break(s: &str, start: usize, mut end: usize) -> usize {
    if end > start && s.as_bytes()[end - 1] == b'\n' {
        end -= 1;
    }
    if end > start && s.as_bytes()[end - 1] == b'\r' {
        end -= 1;
    }
    end
}

/// Splits a raw HTML node into line-aligned segments whenever a line (with at
/// most 3 leading spaces) is a standalone `</details>` closing tag or starts a
/// new `<details` tag after previous non-empty content.
fn split_html_details(value: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut seg_start: Option<usize> = None;
    let mut at = 0;
    while at < value.len() {
        let line_end = value[at..].find('\n').map_or(value.len(), |i| at + i);
        let raw_line = &value[at..line_end];
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let indent = line.bytes().take_while(|&b| b == b' ').count();
        let rest = &line[indent..];
        let is_close = indent <= 3 && is_details_closing_tag(rest);
        let is_open = indent <= 3 && has_tag_prefix(rest, DETAILS_TAG);
        if is_close {
            if let Some(start) = seg_start.take() {
                let end = trim_end_line_break(value, start, at);
                if end > start {
                    ranges.push(start..end);
                }
            }
            ranges.push(at..line_end);
        } else if is_open && let Some(start) = seg_start.take() {
            let end = trim_end_line_break(value, start, at);
            if end > start {
                ranges.push(start..end);
            }
            seg_start = Some(at);
        } else if seg_start.is_none() && !line.is_empty() {
            seg_start = Some(at);
        }
        at = if line_end < value.len() {
            line_end + 1
        } else {
            line_end
        };
    }
    if let Some(start) = seg_start {
        ranges.push(start..value.len());
    }
    if ranges.len() == 1 {
        ranges[0] = 0..value.len();
    }
    ranges
}

/// Pairs `<details>` and `</details>` HTML items in a single `O(N)` stack pass.
fn pair_details(items: &[BlockItem<'_>], has_tables: bool) -> Vec<Option<usize>> {
    let mut stack: Vec<usize> = Vec::new();
    let mut pairs = vec![None; items.len()];
    for (idx, item) in items.iter().enumerate() {
        let BlockItem::Html { text, .. } = item else {
            continue;
        };
        if has_tables && is_html_table(text) {
            continue;
        }
        if is_details_closing_tag(text) {
            if let Some(open_idx) = stack.pop()
                && open_idx != usize::MAX
            {
                pairs[open_idx] = Some(idx);
            }
            continue;
        }
        let trimmed = text.trim_start();
        if !mentions_details_tag(trimmed) {
            continue;
        }
        let tags = details_tags(trimmed);
        if tags.is_empty() || is_balanced_details_html(trimmed, &tags) {
            continue;
        }
        if open_tag_end(trimmed, DETAILS_TAG).is_some() && tags == [true] {
            stack.push(idx);
        } else {
            // Unpairable opener sentinel or non-standalone closer (e.g.
            // `</details> x`) keeps stack depth consistent in O(N) without
            // pairing malformed tags.
            for is_open in tags {
                if is_open {
                    stack.push(usize::MAX);
                } else {
                    stack.pop();
                }
            }
        }
    }
    pairs
}

/// A blank line would end the Markdown HTML block. Character references
/// keep line endings in preformatted text and attributes on a single line.
fn single_line_html(node: &Node) -> String {
    let mut html = DomSerializer::from_schema(node.ty().schema()).serialize_node(node);
    if html.contains('\n') {
        html = html.replace('\n', LINE_FEED_REFERENCE);
    }
    if html.contains('\r') {
        html = html.replace('\r', "&#13;");
    }
    html
}

// An HTML block holding a table.
fn is_html_table(html: &str) -> bool {
    html.trim_start()
        .get(..6)
        .is_some_and(|start| start.eq_ignore_ascii_case("<table"))
}

/// An image node as Markdown: `![alt](src "title")`.
fn image_text(node: &Node) -> String {
    let attr = |key: &str| {
        node.attrs()
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    format!(
        "![{}]({})",
        escape(attr("alt"), false, true, 0, false, 0),
        destination(attr("src"), attr("title"))
    )
}

fn is_block(node: &mdast::Node) -> bool {
    matches!(
        node,
        mdast::Node::Paragraph(_)
            | mdast::Node::Heading(_)
            | mdast::Node::Blockquote(_)
            | mdast::Node::Code(_)
            | mdast::Node::List(_)
            | mdast::Node::ThematicBreak(_)
            | mdast::Node::Table(_)
            | mdast::Node::TableRow(_)
            | mdast::Node::TableCell(_)
    )
}

/// Writes documents as Markdown.
struct Writer<'a> {
    names: &'a MarkdownNames,
    details: Option<DetailsTypes>,
}

impl Writer<'_> {
    /// A container's blocks, separated by blank lines.
    fn blocks(&self, node: &Node) -> String {
        self.fragment(node.content())
    }

    /// Blocks separated by blank lines, or inline content as one line.
    fn fragment(&self, fragment: &Fragment) -> String {
        if fragment.child_count() > 0 && fragment.child(0).is_inline() {
            return self.inline(fragment, None);
        }
        self.block_nodes(fragment.children())
    }

    fn block_nodes(&self, nodes: &[Node]) -> String {
        let single = nodes.len() == 1;
        let mut parts = Vec::with_capacity(if single { 0 } else { nodes.len() });
        // Blank lines can separate items of one loose list, those of empty
        // paragraphs as well. Only a change of marker separates lists of
        // the same type with no other text between them. A bullet list and a
        // task list are told apart by their items, but would lose the empty
        // paragraphs between them.
        let mut last: Option<(&Node, bool)> = None;
        for node in nodes {
            let other = last.is_some_and(|(before, other)| {
                let alike = before.ty() == node.ty()
                    || parts.last().is_some_and(String::is_empty)
                        && self.is_dashed(before)
                        && self.is_dashed(node);
                !other && alike
            });
            let part = self.block(node, other);
            if single {
                return part;
            }
            if !part.is_empty() {
                last = Some((node, other));
            } else if node.is_leaf() {
                // Markdown has no syntax for it. Its blank lines would read as
                // an empty paragraph.
                continue;
            }
            parts.push(part);
        }
        parts.join("\n\n")
    }

    /// Whether `node` is a list of bullets or tasks, whose items begin alike.
    fn is_dashed(&self, node: &Node) -> bool {
        let name = node.ty().name();
        name == self.names.bullet_list || name == self.names.task_list
    }

    fn block(&self, node: &Node, alternate_list_marker: bool) -> String {
        let n = self.names;
        let name = node.ty().name();
        if name == n.paragraph && node.is_textblock() {
            // First, as most blocks are one.
            self.inline(node.content(), None)
        } else if name == n.heading {
            let level = node
                .attrs()
                .get(&n.heading_level)
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 6);
            let mut title = self.inline(node.content(), Some(level));
            // ATX headings end at the first line break. Setext headings
            // can span lines and express the first two levels.
            let setext = level <= 2 && title.contains('\n');
            if !setext {
                // A final run of hashes after a space or tab closes an ATX
                // heading. Escaping the first hash keeps the whole run as text.
                let end = title.trim_end_matches([' ', '\t']);
                let before = end.trim_end_matches('#');
                if before.len() < end.len() && before.ends_with([' ', '\t']) {
                    title.insert(before.len(), '\\');
                }
            }
            // Both forms trim whitespace. Protect just the outermost
            // space or tab after the inline writer has closed the marks.
            for (space, reference) in [(' ', "&#32;"), ('\t', "&#9;")] {
                if title.starts_with(space) {
                    title.replace_range(..1, reference);
                }
                if title.ends_with(space) {
                    title.replace_range(title.len() - 1.., reference);
                }
            }
            if setext {
                title.push_str(if level == 1 { "\n===" } else { "\n---" });
                title
            } else {
                [&"######"[..level as usize], " ", &title].concat()
            }
        } else if name == n.blockquote {
            prefix_lines(&self.blocks(node), "> ", ">")
        } else if name == n.code_block {
            let text = node.text_content();
            let fence = "`".repeat(longest_run(&text, '`').max(2) + 1);
            let lang = node
                .attrs()
                .get(&n.code_language)
                .and_then(Value::as_str)
                .unwrap_or("");
            let lang = code_language(lang);
            [&*fence, &lang, "\n", &text, "\n", &fence].concat()
        } else if name == n.horizontal_rule {
            "---".into()
        } else if name == n.bullet_list || name == n.ordered_list || name == n.task_list {
            self.list(node, alternate_list_marker)
        } else if table_role(node.ty()) == Some(TableRole::Table) {
            self.table(node)
        } else if self.details.as_ref().is_some_and(|t| {
            *node.ty() == t.details
                && node.child_count() == 2
                && *node.child(0).ty() == t.summary
                && *node.child(1).ty() == t.content
        }) {
            self.details(node)
        } else if node.is_textblock() {
            self.inline(node.content(), None)
        } else if name == n.image {
            image_text(node)
        } else if node.is_leaf() {
            String::new()
        } else {
            self.blocks(node)
        }
    }

    fn details(&self, node: &Node) -> String {
        let open_tag = if details::is_open(node.attrs()) {
            "<details open>"
        } else {
            "<details>"
        };
        let summary = single_line_html(node.child(0));
        let body = self.blocks(node.child(1));
        if body.is_empty() {
            format!("{open_tag}\n{summary}\n\n</details>")
        } else {
            format!("{open_tag}\n{summary}\n\n{body}\n\n</details>")
        }
    }

    // A pipe table when GFM can express it, else the table's HTML (one
    // line, so it stays one HTML block).
    fn table(&self, table: &Node) -> String {
        match self.pipe_table(table) {
            Some(text) => text,
            None => single_line_html(table),
        }
    }

    fn pipe_table(&self, table: &Node) -> Option<String> {
        let mut lines = Vec::new();
        let mut width = None;
        // Each column's alignment: its first row's cell's paragraph's.
        let mut aligns = Vec::new();
        for i in 0..table.child_count() {
            let row = table.child(i);
            let mut cells = Vec::new();
            for j in 0..row.child_count() {
                let cell = row.child(j);
                let header = table_role(cell.ty()) == Some(TableRole::HeaderCell);
                if header != (i == 0) || colspan(cell) != 1 || rowspan(cell) != 1 {
                    return None;
                }
                let paragraph = cell.first_child()?;
                if cell.child_count() != 1
                    || paragraph.ty().name() != self.names.paragraph
                    || (0..paragraph.child_count()).any(|k| !paragraph.child(k).is_text())
                {
                    return None;
                }
                let mut text = self.inline(paragraph.content(), None);
                // Two single-byte searches avoid decoding every character in a long cell.
                if text.contains('\n') {
                    return None;
                }
                // A carriage return would end the row. A reference keeps it,
                // but not in a code span, which reads it as text.
                if text.contains('\r') {
                    if text.contains('`') {
                        return None;
                    }
                    text = text.replace('\r', "&#13;");
                }
                if i == 0 {
                    aligns.push(
                        match paragraph.attrs().get(TEXT_ALIGN).and_then(Value::as_str) {
                            Some("left") => ":---",
                            Some("center") => ":---:",
                            Some("right") => "---:",
                            _ => "---",
                        },
                    );
                }
                cells.push(escape_cell_pipes(text));
            }
            match width {
                None => width = Some(cells.len()),
                Some(w) if w != cells.len() => return None,
                _ => {}
            }
            lines.push(format!("| {} |", cells.join(" | ")));
            if i == 0 {
                lines.push(format!("| {} |", aligns.join(" | ")));
            }
        }
        (width? > 0).then(|| lines.join("\n"))
    }

    fn list(&self, node: &Node, alternate: bool) -> String {
        let ordered = node.ty().name() == self.names.ordered_list;
        let delimiter = if alternate { ')' } else { '.' };
        let bullet = if alternate { "+ " } else { "- " };
        let start = node
            .attrs()
            .get(&self.names.list_start)
            .and_then(Value::as_u64)
            .unwrap_or(1);
        // A list whose items are one block each is tight; otherwise loose,
        // so items' paragraphs read back as such either way.
        let tight = (0..node.child_count()).all(|i| node.child(i).child_count() <= 1);
        let mut items = Vec::with_capacity(node.child_count());
        for i in 0..node.child_count() {
            let child = node.child(i);
            let marker = if ordered {
                format!("{}{delimiter} ", start + i as u64)
            } else {
                bullet.to_string()
            };
            let indent = " ".repeat(marker.len());
            let marker = if child.ty().name() == self.names.task_item {
                let done = child
                    .attrs()
                    .get(&self.names.task_checked)
                    .and_then(Value::as_bool)
                    == Some(true);
                format!("{marker}[{}] ", if done { 'x' } else { ' ' })
            } else {
                marker
            };
            let mut item = String::new();
            let blocks = child.content().children();
            // The starter schema fills in a paragraph before a leading
            // block. A blank line after a bare marker ends the item, so
            // put the block on the very next line, indented as usual.
            // A task's checkbox needs text on its own line, which an image
            // is, so there it follows the checkbox.
            let body = if let [first, next, ..] = blocks
                && first.ty().name() == self.names.paragraph
                && first.child_count() == 0
                && next.ty().name() != self.names.paragraph
                && (child.ty().name() == self.names.list_item
                    || next.ty().name() == self.names.image)
            {
                if child.ty().name() == self.names.list_item {
                    item.push_str(marker.trim_end());
                }
                self.block_nodes(&blocks[1..])
            } else {
                self.blocks(child)
            };
            // Exact for an item of two paragraphs.
            item.reserve(marker.len() + body.len() + indent.len());
            for line in body.split('\n') {
                if item.is_empty() {
                    item.push_str(&marker);
                } else {
                    item.push('\n');
                    if !line.is_empty() {
                        item.push_str(&indent);
                    }
                }
                item.push_str(line);
            }
            items.push(item);
        }
        items.join(if tight { "\n" } else { "\n\n" })
    }

    /// A textblock's inline content with its marks. Separate from
    /// `inline_runs` so that an empty block costs only this test.
    #[inline]
    fn inline(&self, block: &Fragment, heading_level: Option<u64>) -> String {
        match block.last_child() {
            Some(last) => self.inline_runs(block, last, heading_level),
            None => String::new(),
        }
    }

    fn inline_runs(&self, block: &Fragment, last: &Node, heading_level: Option<u64>) -> String {
        let n = self.names;
        let mut out = String::new();
        let break_len = if heading_level.is_none()
            && let Some(text) = last.text()
            && matches!(text.as_bytes().last(), Some(b'\r' | b'\n'))
        {
            text.len() - trim_end_line_break(text, 0, text.len())
        } else {
            0
        };
        let break_extra = break_len * (LINE_FEED_REFERENCE.len() - 1);
        // A single run can reuse its escaped string. For several runs,
        // allow for the final references and paired bold or strike delimiters.
        // Only an unmarked last run grows by its references here.
        if break_len != 0 && block.child_count() > 1 && last.marks().is_empty() {
            let delimiters = 4 * (block.child_count() - 1);
            out.reserve(block.size() + break_extra + delimiters);
        }
        let mut open: Vec<Mark> = Vec::new();
        let mut marks = Vec::new();
        let mut line_start = true;
        let mut pending_break = None;
        let mut word_start = None;
        for i in 0..block.child_count() {
            let child = block.child(i);
            marks.clear();
            let mut code = false;
            let mut link = None;
            for mark in child.marks() {
                let name = mark.ty.name();
                if name == n.link {
                    link.get_or_insert(mark);
                }
                if name == n.code {
                    code = true;
                } else if n.mark_names().contains(&name) || name == n.strike {
                    marks.push(mark.clone());
                }
            }
            // Move a whitespace-only link with its label. Only keep emphasis
            // already open that can close after the link or continues past it.
            if link.is_some() && !code && marks.len() > 1 && self.space_label(child) {
                let next = block
                    .children()
                    .get(i + 1)
                    .filter(|node| touches_mark(node));
                marks.retain(|m| {
                    m.ty.name() == n.link
                        || (m.is_in_set(&open) && next.is_none_or(|node| m.is_in_set(node.marks())))
                });
            }
            // Marks already open stay open: they go first, so `*a **b***`
            // does not close and reopen the emphasis around `b`.
            let keep = open
                .iter()
                .take_while(|m| marks.iter().any(|x| x.eq(m)))
                .count();
            if keep != 0 {
                marks.retain(|m| !open[..keep].iter().any(|o| o.eq(m)));
                marks.splice(0..0, open[..keep].iter().cloned());
            }
            // Closing an enclosing link or strike can split a run of
            // nested emphasis even though the next node continues it.
            let reopen_emphasis = open
                .get(keep)
                .is_some_and(|m| m.ty.name() == n.link || m.ty.name() == n.strike)
                && self.has_nested_emphasis(&open[keep + 1..])
                && marks[keep..].iter().any(|m| {
                    (m.ty.name() == n.strong || m.ty.name() == n.emphasis)
                        && m.is_in_set(&open[keep..])
                });
            // A reference next to a word can stop a delimiter from
            // opening or closing. Count the closing and opening stars
            // together: switching from bold to italic writes three.
            let referenced = link.is_some() || heading_level.is_some();
            // Backticks already separate a code span from these marks.
            let single = || !code && self.single_delimiter(&open[keep..], &marks[keep..]);
            let text = child.text();
            let leading_break = keep < marks.len()
                && i > 0
                && text.is_some_and(|s| matches!(s.as_bytes().first(), Some(b'\r' | b'\n')))
                && (!referenced || (out.ends_with(char::is_alphanumeric) && single()));
            if let Some((br, true)) = pending_break
                && !single()
            {
                write_soft_break(&mut out, br, true);
                pending_break = None;
            }
            // Close the open marks this child does not continue, from the
            // innermost, with trailing whitespace moved after them.
            let mut before = out.len();
            if keep < open.len() {
                if self.close_marks(&mut out, &open[keep..], Some(child)) {
                    // The moved space already separates the closing marks.
                    before = out.len();
                }
                open.truncate(keep);
            }
            let between = out.len();
            // A soft break belongs between the marks that just closed
            // and any that open here. Continuing marks stay open across it.
            if let Some((br, referenced)) = pending_break.take() {
                line_start = write_soft_break(&mut out, br, referenced);
            }
            let mut label_mark = false;
            let mut content = if let Some(mut text) = text {
                if code {
                    code_span(text)
                } else {
                    let next = block.children().get(i + 1);
                    let final_break = break_len != 0 && next.is_none() && link.is_none();
                    // A break on its own follows spaces moved outside
                    // the previous run when we closed its marks.
                    if final_break
                        && i > 0
                        && (marks.is_empty() || leading_break)
                        && text.len() == break_len
                    {
                        escape_trailing_space(&mut out);
                        write_soft_break(&mut out, text, true);
                        break;
                    }
                    if leading_break {
                        let rest = text.trim_start_matches(['\r', '\n']);
                        let br = &text[..text.len() - rest.len()];
                        line_start = write_soft_break(&mut out, br, referenced);
                        text = rest;
                    }
                    let trailing_break =
                        !marks.is_empty() && matches!(text.as_bytes().last(), Some(b'\r' | b'\n'));
                    // A whitespace-only link can move outside a mark
                    // even when its text node has that mark. A break on
                    // its own has no text to close before the link.
                    if trailing_break
                        && let Some(next) = next
                        && (marks.iter().any(|m| !m.is_in_set(next.marks()))
                            || (next.marks().iter().any(|m| m.ty.name() == n.link)
                                && self.space_label(next)
                                && !text.trim().is_empty()))
                        && (!referenced
                            || (next
                                .text()
                                .is_some_and(|s| s.starts_with(char::is_alphanumeric))
                                && !text.trim().is_empty()))
                    {
                        let body = text.trim_end_matches(['\r', '\n']);
                        pending_break = Some((&text[body.len()..], referenced));
                        text = body;
                    }
                    // Markdown trims line endings at the edges of a block.
                    let single_line = link.is_some()
                        || heading_level.is_some_and(|level| heading_needs_references(text, level))
                        || (i == 0
                            && !marks.is_empty()
                            && matches!(
                                text.as_bytes(),
                                [b'\r' | b'\n', ..] | [b' ' | b'\t', b'\r' | b'\n', ..]
                            ))
                        || (i + 1 == block.child_count() && trailing_break);
                    // Keep indentation outside opening marks unless the space
                    // is the whole line. Then its reference has to stay inside
                    // so the delimiter does not touch a literal break.
                    let (text, line_start) = if line_start
                        && heading_level.is_none()
                        && let Some(reference) = text.chars().next().and_then(space_reference)
                        && (single_line || !text[1..].starts_with(['\r', '\n']))
                        && (block.child_count() > 1
                            || !text.trim_start_matches([' ', '\t']).is_empty())
                    {
                        out.push_str(reference);
                        (&text[1..], false)
                    } else {
                        (text, line_start)
                    };
                    // A bare URL can swallow a delimiter or a character
                    // reference where the link label changes marks.
                    let label_next = link.and_then(|link| {
                        next.filter(|node| {
                            link.is_in_set(node.marks()) && !text.ends_with(char::is_whitespace)
                        })
                    });
                    let label_break = link.is_some()
                        && (trailing_break
                            || text.contains(['\r', '\n'])
                            || label_next.is_some_and(|node| {
                                (i > 0 && line_start && marks.len() > 1)
                                    || node.text().is_some_and(|s| s.starts_with(['\r', '\n']))
                            }));
                    // A bare www. can become a link once the leading spaces
                    // move outside the opening delimiter. In a label they
                    // can rejoin the URL when the Markdown is read back.
                    let start = if (keep < marks.len() || label_break)
                        && text.starts_with(char::is_whitespace)
                    {
                        text.len()
                            - text
                                .trim_start_matches(|c| {
                                    self.edge_space(c, &marks[keep..])
                                        || (label_break && unicode_space(c))
                                })
                                .len()
                    } else {
                        0
                    };
                    label_mark = label_next.is_some_and(touches_mark);
                    if final_break && marks.is_empty() {
                        // A literal final break would end the paragraph.
                        // Reserve its references before escaping the text.
                        let (body, br) = text.split_at(text.len() - break_len);
                        let (body, space) = match body.chars().next_back().and_then(space_reference)
                        {
                            Some(space) => (&body[..body.len() - 1], space),
                            None => (body, ""),
                        };
                        let extra = break_len * LINE_FEED_REFERENCE.len() + space.len();
                        let mut content = escape(body, line_start, false, 0, false, extra);
                        content.push_str(space);
                        write_soft_break(&mut content, br, true);
                        // Earlier marks and escapes can exceed the estimate.
                        // The last run needs no room for further growth.
                        if i > 0 {
                            out.reserve_exact(content.len());
                        }
                        content
                    } else {
                        let extra = if next.is_none() { break_extra } else { 0 };
                        escape(text, line_start, single_line, start, label_break, extra)
                    }
                }
            } else if child.ty().name() == n.hard_break {
                // A hard break needs a following line in the same block.
                if i + 1 == block.child_count() || heading_level.is_some_and(|level| level > 2) {
                    LINE_FEED_REFERENCE.to_string()
                } else {
                    "\\\n".to_string()
                }
            } else if child.ty().name() == n.image {
                image_text(child)
            } else {
                String::new()
            };
            // A soft break can start the next run after trailing spaces
            // have moved outside the previous run's closing marks.
            if i > 0 && heading_level.is_none() && content.starts_with(['\r', '\n']) {
                escape_trailing_space(&mut out);
            }
            let text = if keep < marks.len() {
                // Keep an internal space inside the reopened run. Only
                // the first character has to touch the delimiter.
                if reopen_emphasis && content.starts_with([' ', '\t']) {
                    let space = if content.starts_with(' ') {
                        "&#32;"
                    } else {
                        "&#9;"
                    };
                    content.replace_range(..1, space);
                }
                // Leading whitespace stays outside the delimiters, which
                // must touch the text to open. When nothing follows the
                // whitespace (or the node has no Markdown form), skip
                // opening marks so they do not close empty.
                let trimmed = content.trim_start_matches(|c| self.edge_space(c, &marks[keep..]));
                out.push_str(&content[..content.len() - trimmed.len()]);
                if !trimmed.is_empty() {
                    self.nest_emphasis(&mut marks, keep, &block.children()[i + 1..], &out);
                    if keep == 0
                        && marks.len() > 1
                        && marks[0].ty.name() == n.link
                        && out.ends_with(['\r', '\n'])
                        && let Some(next) = block.children().get(i + 1)
                        && let Some(end) = self.mark_outside_link(trimmed, &marks, next)
                    {
                        marks[..=end].rotate_right(1);
                    }
                    for mark in &marks[keep..] {
                        // A `!` before a link's `[` would make it an image.
                        // `escape` sees one text node at a time, so such a
                        // `!` is still bare here.
                        if mark.ty.name() == n.link && out.ends_with('!') {
                            out.insert(out.len() - 1, '\\');
                        }
                        out.push_str(self.open(mark));
                    }
                    // The marks already start with the open ones we kept.
                    std::mem::swap(&mut open, &mut marks);
                }
                trimmed
            } else {
                &content
            };
            // A single plain run can become the output. Otherwise let it
            // grow as we append, without retaining spare escape capacity.
            if out.is_empty() && block.child_count() == 1 && content.capacity() == content.len() {
                out = content;
            } else {
                let text = if before > 0
                    && before < out.len()
                    && !text.is_empty()
                    // Only skip an outside space. A link's closing bracket
                    // can sit between trailing whitespace and the delimiter.
                    && (before != between || !out.as_bytes()[before - 1].is_ascii_whitespace())
                    && (between != out.len() || !text.as_bytes()[0].is_ascii_whitespace())
                {
                    protect_mark_boundary(&mut out, before..between, text, &mut word_start)
                } else {
                    word_start = None;
                    text
                };
                let start = out.len();
                out.push_str(text);
                if label_mark {
                    escape_label_url(&mut out, start);
                }
            }
            line_start = matches!(out.as_bytes().last(), Some(b'\r' | b'\n'));
        }
        let trailing_space = if open.is_empty() {
            matches!(out.as_bytes().last(), Some(b' ' | b'\t'))
                && !out.trim_end_matches([' ', '\t']).is_empty()
        } else {
            self.close_marks(&mut out, &open, None)
        };
        // Keep the reference outside the marks. Leave blank paragraphs alone.
        if trailing_space && heading_level.is_none() {
            escape_trailing_space(&mut out);
        }
        out
    }

    // Unicode spaces prevent emphasis and strike delimiters from opening
    // or closing. They are ordinary text in link labels and paragraphs.
    fn edge_space(&self, c: char, marks: &[Mark]) -> bool {
        matches!(c, ' ' | '\t')
            || (unicode_space(c) && marks.iter().any(|m| m.ty.name() != self.names.link))
    }

    fn space_label(&self, node: &Node) -> bool {
        node.text()
            .is_some_and(|s| !s.is_ascii() && s.chars().all(|c| self.edge_space(c, node.marks())))
    }

    /// Close the innermost mark first, inserting the delimiters before any
    /// trailing spaces. Return whether nonblank text ends in those spaces.
    fn close_marks(&self, out: &mut String, marks: &[Mark], next: Option<&Node>) -> bool {
        let mut at = out.len();
        if matches!(out.as_bytes().last(), Some(b' ' | b'\t')) {
            at = out.trim_end_matches([' ', '\t']).len();
        }
        // Other spaces stay in a link's label, which its brackets protect,
        // unless a following word needs a space after the outer delimiter
        // for it to close.
        if out[..at].ends_with(unicode_space)
            && marks.last().is_some_and(|m| {
                let not_link = |m: &Mark| m.ty.name() != self.names.link;
                not_link(m) || (next.is_some_and(touches_mark) && marks.iter().any(not_link))
            })
        {
            at = out[..at]
                .trim_end_matches(|c| matches!(c, ' ' | '\t') || unicode_space(c))
                .len();
        }
        // A delimiter cannot close against a soft break. Keep the first
        // space after the break inside the mark as a reference.
        if at < out.len()
            && matches!(out.as_bytes()[..at].last(), Some(b'\r' | b'\n'))
            && let Some(c) = out[at..].chars().next().filter(|&c| unicode_space(c))
        {
            let reference = format!("&#{};", u32::from(c));
            out.replace_range(at..at + c.len_utf8(), &reference);
            at += reference.len();
        }
        let trailing_space = at != 0 && at < out.len();
        for mark in marks.iter().rev() {
            let close = self.close(mark);
            if at == out.len() {
                out.push_str(&close);
            } else {
                out.insert_str(at, &close);
            }
            at += close.len();
        }
        trailing_space
    }

    // Stars and tildes next to each other already separate the reference
    // from the word. A link's brackets also protect its label.
    fn single_delimiter(&self, closing: &[Mark], opening: &[Mark]) -> bool {
        let n = self.names;
        match (closing, opening) {
            ([m], []) | ([], [m]) => m.ty.name() != n.link,
            ([a, b], []) | ([], [a, b]) | ([a], [b]) => [a, b]
                .iter()
                .all(|m| m.ty.name() == n.strong || m.ty.name() == n.emphasis),
            _ => false,
        }
    }

    fn has_nested_emphasis(&self, marks: &[Mark]) -> bool {
        marks.len() >= 2
            && marks.iter().any(|m| m.ty.name() == self.names.strong)
            && marks.iter().any(|m| m.ty.name() == self.names.emphasis)
    }

    // A mark moved past a break can start with a longer link. A delimiter
    // between punctuation and a word can only open. In the opposite order
    // it can only close. Use the link's brackets to separate the runs.
    fn mark_outside_link(&self, text: &str, marks: &[Mark], next: &Node) -> Option<usize> {
        let after = next.text()?.chars().next()?;
        if after.is_whitespace()
            || text.ends_with(char::is_whitespace)
            || text.ends_with(char::is_alphanumeric) == after.is_alphanumeric()
            || !marks[0].is_in_set(next.marks())
        {
            return None;
        }
        if next.marks().iter().any(|m| !m.is_in_set(marks)) {
            // Tildes or backticks already separate the stars.
            if marks
                .iter()
                .chain(next.marks())
                .any(|m| m.ty.name() == self.names.strike || m.ty.name() == self.names.code)
            {
                return None;
            }
        } else if !after.is_alphanumeric() {
            return None;
        }
        marks.iter().rposition(|m| !m.is_in_set(next.marks()))
    }

    /// When strong and emphasis start together, open the longer run
    /// first. Closing both and reopening strong would write `*****`.
    fn nest_emphasis(&self, marks: &mut [Mark], keep: usize, rest: &[Node], before: &str) {
        if !self.has_nested_emphasis(&marks[keep..]) {
            return;
        }
        // Keep the asterisks together inside links and strikethrough.
        // Their brackets or tildes separate the runs when they end.
        // After a word, `~~***` cannot open strikethrough.
        let mut start = keep;
        for name in [&self.names.link, &self.names.strike] {
            let Some(i) = marks[start..].iter().position(|m| m.ty.name() == name) else {
                continue;
            };
            if name == &self.names.strike && start == 0 && before.ends_with(char::is_alphanumeric) {
                marks[i..].rotate_left(1);
            } else {
                marks[start..=start + i].rotate_right(1);
                start += 1;
            }
        }
        let (outer, pair) = marks.split_at_mut(start);
        let [first, second, ..] = pair else {
            return;
        };
        for node in rest {
            let next = node.marks();
            if !outer.iter().all(|m| m.is_in_set(next)) || !second.is_in_set(next) {
                break;
            }
            if !first.is_in_set(next) {
                // A new link already separates the closing and opening
                // stars. Wrapping it could put a closing star in a word.
                if !next
                    .iter()
                    .any(|m| m.ty.name() == self.names.link && !m.is_in_set(outer))
                {
                    pair.swap(0, 1);
                }
                break;
            }
        }
    }

    fn open(&self, mark: &Mark) -> &'static str {
        let n = self.names;
        let name = mark.ty.name();
        if name == n.strong {
            "**"
        } else if name == n.emphasis {
            "*"
        } else if name == n.strike {
            "~~"
        } else if name == n.link {
            "["
        } else {
            ""
        }
    }

    fn close(&self, mark: &Mark) -> Cow<'static, str> {
        if mark.ty.name() == self.names.link {
            let attr = |k: &str| mark.attrs.get(k).and_then(Value::as_str).unwrap_or("");
            Cow::Owned(format!("]({})", destination(attr("href"), attr("title"))))
        } else {
            Cow::Borrowed(self.open(mark))
        }
    }
}

/// CommonMark 0.31 counts Unicode symbols such as 😀 as punctuation.
/// A delimiter cannot open between a word and punctuation, or close between
/// punctuation and a word. Write the adjacent word character as a reference
/// so the delimiter sees punctuation on both sides. Count closing and
/// opening stars together, but stop at a link bracket or a moved space.
fn protect_mark_boundary<'a>(
    out: &mut String,
    closing: Range<usize>,
    mut text: &'a str,
    word_start: &mut Option<usize>,
) -> &'a str {
    let (before, marks) = out.split_at(closing.start);
    let (closed, opened) = marks.split_at(closing.len());
    let previous = word_start.take();
    // Numeric references for control characters decode to replacement characters.
    let word = |c: char| !c.is_whitespace() && !c.is_control() && !is_punctuation(c);
    let punctuation = |marker, inside| {
        // markdown-rs also lets stars open or close beside other markers.
        !(marker == '*' && matches!(inside, '*' | '_' | '~')) && is_punctuation(inside)
    };
    if let Some(marker @ ('*' | '~')) = opened.chars().next()
        && closed.chars().all(|c| c == marker)
        && let Some(left) = before.chars().next_back()
        && word(left)
    {
        let start = previous.unwrap_or(before.len() - left.len_utf8());
        let rest = opened.trim_start_matches(marker);
        let inside = if rest.is_empty() { text } else { rest };
        let c = inside.chars().next().unwrap();
        if punctuation(marker, c) {
            if previous.is_none() && rest.is_empty() {
                // Only the delimiter follows the letter. Emit both in place.
                let count = marks.len();
                out.truncate(start);
                let _ = write!(out, "&#{};", u32::from(left));
                out.extend(std::iter::repeat_n(marker, count));
                return text;
            }
            let mut escaped = String::new();
            for c in before[start..].chars() {
                if matches!(c, '*' | '~') {
                    escaped.push(c);
                } else {
                    let _ = write!(escaped, "&#{};", u32::from(c));
                }
            }
            out.replace_range(start..before.len(), &escaped);
        } else if rest.is_empty() && text.len() == c.len_utf8() && word(c) {
            // In A**B*,C***, encoding B makes it punctuation beside the
            // opening ** too. Remember the whole chain for one replacement.
            *word_start = Some(start);
        }
    } else if let Some(marker @ ('*' | '~')) = closed.chars().next_back()
        && opened.chars().all(|c| c == marker)
        && let Some(right) = text.chars().next()
        && let Some(left) = before
            .chars()
            .chain(closed.trim_end_matches(marker).chars())
            .next_back()
        && punctuation(marker, left)
        && word(right)
    {
        let _ = write!(out, "&#{};", u32::from(right));
        text = &text[right.len_utf8()..];
    }
    text
}

/// A bare URL in the label can swallow the next delimiter or its reference.
/// Check the emitted prefix too. In particular, a preceding reference can
/// already prevent a leading `www.` from starting an autolink.
fn escape_label_url(out: &mut String, start: usize) {
    let last = out[start..].rsplit([' ', '\t']).next().unwrap();
    let at = out.len() - last.len();
    for (i, c) in last.char_indices() {
        let pos = at + i;
        if matches!(c, ':' | '.') && autolink_separator(&out[..pos], c, &out[pos + 1..]) {
            out.insert(pos, '\\');
            break;
        }
    }
}

fn prefix_lines(text: &str, prefix: &str, empty: &str) -> String {
    let lines = text.bytes().filter(|&b| b == b'\n').count() + 1;
    let mut out = String::with_capacity(text.len() + lines * prefix.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(if line.is_empty() { empty } else { prefix });
        out.push_str(line);
    }
    out
}

fn longest_run(text: &str, c: char) -> usize {
    let (mut best, mut run) = (0, 0);
    for ch in text.chars() {
        run = if ch == c { run + 1 } else { 0 };
        best = best.max(run);
    }
    best
}

/// Setext headings can span lines, but a blank line ends the heading
/// and whitespace at a line boundary can be lost or become a hard break.
fn heading_needs_references(text: &str, level: u64) -> bool {
    if !text.contains(['\r', '\n']) {
        return false;
    }
    level > 2
        || text.contains('\r')
        || text
            .split('\n')
            .any(|line| line.is_empty() || line.trim_ascii().len() != line.len())
}

/// A backtick fence cannot have a backtick in its info string. Markdown
/// splits off the language before decoding escapes and references, so
/// keep whitespace in that token and protect literal escapes too.
fn code_language(lang: &str) -> Cow<'_, str> {
    if !lang.bytes().any(|b| b == b'`' || b.is_ascii_whitespace()) {
        return Cow::Borrowed(lang);
    }
    let mut out = String::with_capacity(lang.len() + 4);
    for c in lang.chars() {
        if matches!(c, '`' | '\\' | '&') || c.is_ascii_whitespace() {
            let _ = write!(out, "&#{};", u32::from(c));
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// A code span whose fence is longer than the backtick runs inside.
fn code_span(text: &str) -> String {
    let fence = "`".repeat(longest_run(text, '`') + 1);
    // Keep backticks apart from the fence. CommonMark also strips one space
    // from each end when both are present, unless the span is all spaces.
    let pad = if text.starts_with('`')
        || text.ends_with('`')
        || (text.starts_with(' ') && text.ends_with(' ') && text.bytes().any(|b| b != b' '))
    {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

const LINE_FEED_REFERENCE: &str = "&#10;";

fn unicode_space(c: char) -> bool {
    c >= '\u{a0}' && c.is_whitespace()
}

fn touches_mark(node: &Node) -> bool {
    node.text()
        .is_none_or(|s| !s.starts_with(char::is_whitespace))
}

/// A reference protects whitespace at either end of a paragraph line.
fn space_reference(c: char) -> Option<&'static str> {
    match c {
        ' ' => Some("&#32;"),
        '\t' => Some("&#9;"),
        _ => None,
    }
}

/// Only the last space or tab needs a reference. The rest are then
/// ordinary text, even before a soft break.
fn escape_trailing_space(out: &mut String) {
    if let Some(reference) = out.chars().next_back().and_then(space_reference) {
        out.pop();
        out.push_str(reference);
    }
}

/// Keep the break on one line in headings and link labels. A blank
/// line would end the paragraph, so write it as references there too.
fn write_soft_break(out: &mut String, br: &str, single_line: bool) -> bool {
    if single_line || out.ends_with(['\r', '\n']) || !matches!(br, "\n" | "\r" | "\r\n") {
        for c in br.chars() {
            out.push_str(line_ending_reference(c).unwrap());
        }
        false
    } else {
        escape_trailing_space(out);
        out.push_str(br);
        true
    }
}

/// Literal line endings can split a label or title into blocks and are
/// forbidden in destinations.
fn line_ending_reference(c: char) -> Option<&'static str> {
    match c {
        '\r' => Some("&#13;"),
        '\n' => Some(LINE_FEED_REFERENCE),
        _ => None,
    }
}

/// A link or image destination and its optional quoted title.
fn destination(url: &str, title: &str) -> String {
    fn push_escaped(out: &mut String, value: &str, delimiters: &[char]) {
        for (i, c) in value.char_indices() {
            if let Some(reference) = line_ending_reference(c) {
                out.push_str(reference);
                continue;
            }
            if c == '\\'
                || delimiters.contains(&c)
                || (c == '&' && starts_character_reference(&value[i + 1..]))
            {
                out.push('\\');
            }
            out.push(c);
        }
    }

    let mut out = String::with_capacity(url.len() + title.len() + 5);
    let wrap = url.is_empty()
        || url.bytes().any(|b| match b {
            b'\r' | b'\n' => false,
            b' ' | b'(' | b')' | b'<' | b'>' => true,
            _ => b.is_ascii_control(),
        });
    if wrap {
        out.push('<');
    }
    push_escaped(&mut out, url, &['<', '>']);
    if wrap {
        out.push('>');
    }
    if !title.is_empty() {
        out.push_str(" \"");
        push_escaped(&mut out, title, &['"']);
        out.push('"');
    }
    out
}

/// GFM recognizes bare URLs and email addresses even after the user
/// removes a link. Escape a separator so the address stays plain text.
fn autolink_separator(before: &str, separator: char, rest: &str) -> bool {
    match separator {
        ':' if rest.starts_with("//") => {
            let scheme = before
                .rsplit(|c: char| !c.is_ascii_alphabetic())
                .next()
                .unwrap();
            (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                && rest[2..]
                    .chars()
                    .find(|&c| !matches!(c, '.' | '-'))
                    .is_some_and(|c| !c.is_whitespace() && !c.is_ascii_punctuation())
        }
        // A closing mark after `www.` is enough for GFM to link `www`.
        '.' => before
            .as_bytes()
            .split_last_chunk::<3>()
            .is_some_and(|(prefix, www)| {
                www.eq_ignore_ascii_case(b"www")
                    && matches!(
                        prefix.last(),
                        None | Some(
                            b' ' | b'\t' | b'\r' | b'\n' | b'(' | b'*' | b'_' | b'[' | b']' | b'~'
                        )
                    )
            }),
        '@' => {
            // An underscore is already escaped, so it splits the email token.
            let prefix = before.trim_end_matches(|c: char| {
                c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
            });
            if prefix.len() == before.len() || prefix.ends_with('/') {
                return false;
            }
            // GFM needs a dot in the domain and a letter at its end.
            let mut dot = false;
            let mut letter = false;
            let mut domain = rest.chars().peekable();
            while let Some(c) = domain.next() {
                match c {
                    '.' if domain.peek().is_some_and(char::is_ascii_alphanumeric) => dot = true,
                    '/' if prefix
                        .as_bytes()
                        .last_chunk::<5>()
                        .is_some_and(|s| s.eq_ignore_ascii_case(b"xmpp:")) => {}
                    '-' | 'a'..='z' | 'A'..='Z' | '0'..='9' => {}
                    _ => break,
                }
                letter = c.is_ascii_alphabetic();
            }
            dot && letter
        }
        _ => false,
    }
}

/// Escapes text so it reads back as the same text: the characters that
/// open inline syntax everywhere, and what starts a block at a line's
/// start (`#`, `>`, list markers, setext underlines).
/// `start` skips leading whitespace when testing for bare addresses.
/// A label's break can have moved to the other side of a delimiter.
fn escape(
    text: &str,
    mut line_start: bool,
    in_label: bool,
    start: usize,
    label_break: bool,
    extra: usize,
) -> String {
    let inline_special = |c| matches!(c, '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '~' | '|');
    let mut out = String::with_capacity(text.len() + extra);
    // GFM reads escapes inside a bare URL literally. Break the autolink
    // even in a label when it could swallow a backslash or a character reference.
    let escape_autolinks = !in_label
        || label_break
        || text
            .chars()
            .any(|c| inline_special(c) || matches!(c, '\r' | '\n' | '&'));
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let rest = chars.as_str();
        if line_start {
            // The writer handles the initial indentation before opening
            // marks. A soft break can start another line within this node.
            if !out.is_empty()
                && let Some(reference) = space_reference(c)
            {
                out.push_str(reference);
                line_start = false;
                continue;
            }
            match c {
                '#' | '>' | '-' | '+' | '=' => out.push('\\'),
                d if d.is_ascii_digit() => {
                    let end = rest.bytes().take_while(u8::is_ascii_digit).count();
                    if let Some(&marker @ (b'.' | b')')) = rest.as_bytes().get(end) {
                        out.push(d);
                        out.push_str(&rest[..end]);
                        out.push('\\');
                        out.push(char::from(marker));
                        chars = rest[end + 1..].chars();
                        line_start = false;
                        continue;
                    }
                }
                _ => {}
            }
        }
        match c {
            '\r' | '\n' if !in_label => {
                // Another break at line start would end the paragraph.
                // Keep line_start set for the rest of the run. CRLF is one break.
                if line_start && (c != '\n' || !out.ends_with('\r')) {
                    out.push_str(line_ending_reference(c).unwrap());
                    continue;
                }
                // Do not leave the opening delimiter against a soft break.
                if out.len() == start
                    && let Some(c) = out.chars().next_back().filter(|&c| unicode_space(c))
                {
                    out.pop();
                    let _ = write!(out, "&#{};", u32::from(c));
                } else {
                    escape_trailing_space(&mut out);
                }
            }
            c if inline_special(c) => out.push('\\'),
            '&' if rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '#') => {
                out.push('\\')
            }
            '!' if rest.starts_with('[') => out.push('\\'),
            ':' | '.' | '@' if escape_autolinks && autolink_separator(&out[start..], c, rest) => {
                out.push('\\')
            }
            _ => {}
        }
        if in_label && let Some(reference) = line_ending_reference(c) {
            out.push_str(reference);
        } else {
            out.push(c);
        }
        line_start = !in_label && matches!(c, '\r' | '\n');
    }
    out
}

/// `text` with each pipe the inline writer left bare escaped (in code
/// spans), so a GFM table cell ends only at its own pipes: pipes already
/// escaped (after an odd run of backslashes) stay as they are.
fn escape_cell_pipes(text: String) -> String {
    if !text.contains('|') {
        return text;
    }
    let mut escaped = false;
    let mut is_bare = |c: u8| {
        let bare = c == b'|' && !escaped;
        escaped = c == b'\\' && !escaped;
        bare
    };
    // Pipes in plain text are escaped already: keep that text.
    let Some(first) = text.bytes().position(&mut is_bare) else {
        return text;
    };
    let (before, rest) = text.as_bytes().split_at(first);
    let pipes = rest.iter().filter(|&&c| c == b'|').count();
    let mut out = Vec::with_capacity(text.len() + pipes);
    out.extend_from_slice(before);
    out.extend_from_slice(b"\\|");
    for &c in &rest[1..] {
        if is_bare(c) {
            out.push(b'\\');
        }
        out.push(c);
    }
    String::from_utf8(out).expect("a backslash before a pipe keeps UTF-8 valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_editor::extensions::starter;

    fn round_trip(md: &str) -> (Node, String) {
        round_trip_in(starter::schema(), md)
    }

    /// [`round_trip`] with images in the text.
    fn round_trip_inline(md: &str) -> (Node, String) {
        round_trip_in(starter::inline_image_schema(), md)
    }

    fn round_trip_in(schema: Schema, md: &str) -> (Node, String) {
        let f = MarkdownFormat::default();
        let doc = f.parse(&schema, md).unwrap();
        let out = f.serialize(&doc).unwrap();
        let again = f.parse(&schema, &out).unwrap();
        assert!(doc.eq(&again), "not stable: {md:?} -> {out:?}");
        (doc, out)
    }

    /// Deeply nested Markdown (pasted or set by the app) is read with a
    /// bounded depth: deeper content is kept as text, and the tree is
    /// dropped without recursion, so no input runs the stack out on a
    /// thread of a common size.
    #[test]
    fn deeply_nested_markdown_is_read_without_running_the_stack_out() {
        let deep = |depth: usize| {
            // Each list item opens with its text: the starter schema's list
            // items start with a paragraph.
            let list: String = (0..depth / 10)
                .map(|i| format!("{}- deep\n", "  ".repeat(i)))
                .collect();
            [format!("{}deep\n", "> ".repeat(depth)), list]
        };
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let schema = starter::schema();
                let f = MarkdownFormat::default();
                for md in deep(5_000) {
                    let doc = f.parse(&schema, &md).unwrap();
                    assert!(doc.text_content().contains("deep"), "{md:.20}");
                    f.serialize(&doc).unwrap();
                }
                // Shallow nesting is read as before.
                let doc = f.parse(&schema, "> > > quoted\n").unwrap();
                assert_eq!(doc.child(0).child(0).child(0).ty().name(), "blockquote");
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn blocks_round_trip() {
        let md =
            "# One\n\n### Three\n\n> quote\n>\n> more\n\n```rust\nfn x() {}\n```\n\n---\n\nend\n";
        let (doc, out) = round_trip(md);
        assert_eq!(out, md);
        assert_eq!(doc.child(0).ty().name(), "heading");
        assert_eq!(doc.child(1).attrs().get("level"), Some(&Value::from(3)));
        assert_eq!(
            doc.child(3).attrs().get("language"),
            Some(&Value::from("rust"))
        );
        assert_eq!(doc.child(4).ty().name(), "horizontalRule");
    }

    #[test]
    fn backticks_in_code_languages_keep_the_following_blocks_outside() {
        for lang in ["foo`bar", "`first", "last`", "a``b", "`"] {
            let md = format!("~~~{lang}\nhello\n~~~\n\n# After\n\nBody\n");
            let (doc, _) = round_trip(&md);
            assert_eq!(
                doc.child(0).attrs().get("language"),
                Some(&Value::from(lang))
            );
            assert_eq!(doc.child(1).ty().name(), "heading");
            assert_eq!(doc.child(2).ty().name(), "paragraph");
        }
    }

    #[test]
    fn code_language_references_keep_the_fence_longer_than_the_code() {
        let md = "````a&#96;b\n```\n~~~\n````\n\nAfter\n";
        assert_eq!(round_trip(md).1, md);
    }

    #[test]
    fn backticks_in_code_languages_preserve_literal_escapes() {
        let (doc, _) = round_trip("~~~a&#92;`&amp;copy;&#32;b\nx\n~~~\n");
        assert_eq!(
            doc.child(0).attrs().get("language"),
            Some(&Value::from("a\\`&copy; b"))
        );
    }

    #[test]
    fn whitespace_in_code_languages_stays_in_one_token() {
        for (encoded, lang) in [
            ("Objective&#32;C", "Objective C"),
            ("&#9;one&#9;two&#32;", "\tone\ttwo "),
            ("&#32;", " "),
            ("a&#12;b", "a\x0cb"),
            ("a&#92;*&#32;&#38;copy;", "a\\* &copy;"),
        ] {
            let md = format!("```{encoded}\nhello\n```\n");
            let (doc, out) = round_trip(&md);
            assert_eq!(
                doc.child(0).attrs().get("language"),
                Some(&Value::from(lang))
            );
            assert_eq!(out, md);
        }
    }

    #[test]
    fn line_endings_in_code_languages_stay_out_of_the_code() {
        for (encoded, lang) in [
            ("a&#10;b", "a\nb"),
            ("a&#13;b", "a\rb"),
            ("a&#13;&#10;b", "a\r\nb"),
        ] {
            let md = format!("~~~{encoded}\nhello\n~~~\n\n# After\n");
            let (doc, _) = round_trip(&md);
            assert_eq!(
                doc.child(0).attrs().get("language"),
                Some(&Value::from(lang))
            );
            assert_eq!(doc.child(0).text_content(), "hello");
            assert_eq!(doc.child(1).ty().name(), "heading");
        }
    }

    #[test]
    fn multiline_headings_keep_their_level_and_content() {
        for md in [
            "First\nsecond\nthird\n===\n",
            "Release notes\nSecond line ###\n---\n\nBody\n",
            "> First\n> second\n> ---\n",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out, md);
        }
        round_trip("Release notes\n[Guide](/doc) ###\n---\n\nBody\n");
        round_trip("> First\n> **second**\n> ---\n");
    }

    #[test]
    fn multiline_headings_preserve_line_endings_that_would_split_or_trim_text() {
        for md in [
            "First\rsecond\n---",
            "# First&#10;&#10;second",
            "## First&#10; second",
            "## &#10;First&#10;",
            "First&#13;&#10;&#13;&#10;second\n---",
            "### First&#10;second",
            r"### https\://example.org&#10;second",
        ] {
            round_trip(md);
        }
    }

    #[test]
    fn multiline_headings_keep_hard_breaks() {
        for md in ["One\\\ntwo\n===\n", "One  \ntwo\n---\n"] {
            let (doc, _) = round_trip(md);
            assert_eq!(doc.child(0).child(1).ty().name(), "hardBreak");
        }
    }

    #[test]
    fn heading_breaks_without_markdown_syntax_read_as_newlines() {
        let schema = starter::schema();
        let doc = DomParser::from_schema(&schema).parse(
            "<h3>One<br>two</h3><h2>End<br></h2>",
            &ParseOptions::default(),
        );
        let md = MarkdownFormat::default().serialize(&doc).unwrap();
        assert_eq!(md, "### One&#10;two\n\n## End&#10;\n");
        let (back, out) = round_trip(&md);
        assert_eq!(back.child(0).text_content(), "One\ntwo");
        assert_eq!(back.child(1).text_content(), "End\n");
        assert_eq!(out, md);
    }

    #[test]
    fn headings_keep_leading_and_trailing_whitespace() {
        for md in [
            "# &#32;# Plan\n",
            "## Plan&#9;\n",
            "### &#9;  Plan  &#32;\n",
            "#### &#32;**Plan**&#9;\n",
            "##### &#9;[Plan](/plan)&#32;\n",
            "###### &#32;\n",
        ] {
            assert_eq!(round_trip(md).1, md);
        }
    }

    #[test]
    fn multiline_headings_keep_leading_and_trailing_whitespace() {
        for md in [
            "&#32;First\\\nsecond&#9;\n===\n",
            "### &#32;First&#10;second&#9;\n",
        ] {
            assert_eq!(round_trip(md).1, md);
        }
        let (_, out) = round_trip("> &#9;**First**\n> second&#32;\n> ---\n");
        assert_eq!(out, "> ## &#9;**First**&#10;second&#32;\n");
    }

    #[test]
    fn headings_keep_literal_trailing_hashes() {
        for (md, expected) in [
            ("# Version \\#\n", "# Version \\#\n"),
            ("Version ##\n==========\n", "# Version \\##\n"),
            ("## **Version** &#35;\n", "## **Version** \\#\n"),
            ("# Version\t\\###\n", "# Version\t\\###\n"),
            ("# C#\n", "# C#\n"),
            ("# \\##\n", "# \\##\n"),
            ("# Version # tag\n", "# Version # tag\n"),
            ("# Version ###\n", "# Version\n"),
            ("Paragraph #\n", "Paragraph #\n"),
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn heading_hashes_before_trailing_whitespace_are_escaped() {
        let (_, out) = round_trip("# Version &#35;&#32;&#9;\n");
        assert_eq!(out, "# Version \\# &#9;\n");
    }

    #[test]
    fn lists_round_trip() {
        let (doc, out) = round_trip("- a\n- b\n  - nested\n\n3. three\n4. four\n");
        assert_eq!(out, "- a\n\n- b\n\n  - nested\n\n3. three\n4. four\n");
        assert_eq!(doc.child(0).ty().name(), "bulletList");
        assert_eq!(doc.child(1).attrs().get("start"), Some(&Value::from(3)));
    }

    #[test]
    fn list_items_keep_their_first_block() {
        for (md, kind) in [
            ("- # Heading\n- next\n", "heading"),
            ("- > quote\n- next\n", "blockquote"),
            ("- ```rs\n  let x = 1;\n  ```\n- next\n", "codeBlock"),
            ("- - nested\n- next\n", "bulletList"),
            ("- 3. nested\n- next\n", "orderedList"),
            ("- ***\n- next\n", "horizontalRule"),
        ] {
            let (doc, _) = round_trip(md);
            let list = doc.child(0);
            assert_eq!(list.child_count(), 2);
            assert_eq!(list.child(0).child(1).ty().name(), kind);
        }
    }

    #[test]
    fn ordered_list_items_indent_the_first_block_to_the_marker_width() {
        let md = "9. > quote\n10. # Heading\n\n    More\n\n11. next\n";
        let (doc, out) = round_trip(md);
        assert_eq!(doc.child(0).attrs().get("start"), Some(&Value::from(9)));
        assert_eq!(
            out,
            "9.\n   > quote\n\n10.\n    # Heading\n\n    More\n\n11. next\n"
        );
    }

    #[test]
    fn nested_list_items_keep_their_first_block() {
        let md = "-\n  -\n    # Heading\n\n  - next\n\n- last\n";
        assert_eq!(round_trip(md).1, md);
    }

    #[test]
    fn adjacent_ordered_lists_keep_their_starts() {
        let md = "1. one\n\n5) five\n6) six\n\n1. restart\n";
        let (doc, out) = round_trip(md);
        assert_eq!(doc.child_count(), 3);
        assert_eq!(doc.child(1).attrs().get("start"), Some(&Value::from(5)));
        assert_eq!(out, md);
    }

    #[test]
    fn adjacent_bullet_and_task_lists_stay_separate() {
        for md in [
            "- a\n\n+ b\n+ c\n\n- d\n",
            "- [x] done\n\n+ [ ] next\n\n- [x] last\n",
        ] {
            let (doc, out) = round_trip(md);
            assert_eq!(doc.child_count(), 3);
            assert_eq!(out, md);
        }
    }

    #[test]
    fn adjacent_list_markers_are_local_to_each_container() {
        let md = "- outer\n\n+ next\n\n  - nested\n\n  + another\n\nAfter\n\n- last\n";
        assert_eq!(round_trip(md).1, md);
    }

    #[test]
    fn task_lists_round_trip() {
        let (doc, out) = round_trip("- a\n\n- [x] done\n- [ ] todo\n");
        assert_eq!(doc.child(0).ty().name(), "bulletList");
        let tasks = doc.child(1);
        assert_eq!(tasks.ty().name(), "taskList");
        assert_eq!(
            tasks.child(0).attrs().get("checked"),
            Some(&Value::Bool(true))
        );
        assert_eq!(
            tasks.child(1).attrs().get("checked"),
            Some(&Value::Bool(false))
        );
        assert!(out.ends_with("- [x] done\n- [ ] todo\n"), "{out:?}");
    }

    #[test]
    fn tasks_without_text_stay_tasks() {
        let checked = |list: &Node| -> Vec<bool> {
            (0..list.child_count())
                .map(|i| list.child(i).attrs().get("checked") == Some(&Value::Bool(true)))
                .collect()
        };
        let md = "- [x] done\n- [ ] \n- [x] \n- [ ] todo\n";
        let (doc, out) = round_trip(md);
        assert_eq!(out, md);
        assert_eq!(doc.child_count(), 1);
        assert_eq!(doc.child(0).ty().name(), "taskList");
        assert_eq!(checked(doc.child(0)), [true, false, true, false]);
        assert_eq!(doc.text_content(), "donetodo");

        // With blocks under it, and without the space at the line's end.
        let (doc, _) = round_trip("- [ ]\n  - nested\n- [ ] \n\n  text\n");
        let tasks = doc.child(0);
        assert_eq!(tasks.ty().name(), "taskList");
        for (i, kind) in ["bulletList", "paragraph"].into_iter().enumerate() {
            assert_eq!(tasks.child(i).child_count(), 2);
            assert_eq!(tasks.child(i).child(0).child_count(), 0);
            assert_eq!(tasks.child(i).child(1).ty().name(), kind);
        }

        // Brackets that are the text of a bullet are no task.
        let (doc, out) = round_trip("- \\[ \\]\n- \\[x\\]\n");
        assert_eq!(out, "- \\[ \\]\n- \\[x\\]\n");
        assert_eq!(doc.child(0).ty().name(), "bulletList");
        assert_eq!(round_trip("- \\[ ]\n").1, "- \\[ \\]\n");
        assert_eq!(round_trip("- [x] [ ]\n").1, "- [x] \\[ \\]\n");
    }

    #[test]
    fn parses_non_paragraph_first_list_and_task_items() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();

        // Bullet item starting with a fenced code block.
        let doc = f.parse(&schema, "- ```rs\n  let x = 1;\n  ```\n").unwrap();
        let item = doc.child(0).child(0);
        assert_eq!(doc.child(0).ty().name(), "bulletList");
        assert_eq!(item.ty().name(), "listItem");
        assert_eq!(item.child_count(), 2);
        assert_eq!(item.child(0).ty().name(), "paragraph");
        assert_eq!(item.child(0).text_content(), "");
        assert_eq!(item.child(1).ty().name(), "codeBlock");
        assert_eq!(
            item.child(1).attrs().get("language"),
            Some(&Value::from("rs"))
        );
        assert_eq!(item.child(1).text_content(), "let x = 1;");

        // Unindented fenced code directly after a bullet marker also parses.
        let unindented = f.parse(&schema, "- ```rs\nlet x = 1;\n```\n").unwrap();
        let unindented_item = unindented.child(0).child(0);
        assert_eq!(unindented.child(0).ty().name(), "bulletList");
        assert_eq!(unindented_item.child(0).ty().name(), "paragraph");
        assert_eq!(unindented_item.child(1).ty().name(), "codeBlock");

        // Bullet item starting with a blockquote.
        let doc = f.parse(&schema, "- > quoted\n").unwrap();
        let item = doc.child(0).child(0);
        assert_eq!(item.child_count(), 2);
        assert_eq!(item.child(0).ty().name(), "paragraph");
        assert_eq!(item.child(0).text_content(), "");
        assert_eq!(item.child(1).ty().name(), "blockquote");
        assert_eq!(item.child(1).text_content(), "quoted");

        // Bullet item starting with a nested list: inner paragraph-first item keeps 1 child.
        let doc = f.parse(&schema, "- - nested\n").unwrap();
        let outer_item = doc.child(0).child(0);
        assert_eq!(outer_item.child_count(), 2);
        assert_eq!(outer_item.child(0).ty().name(), "paragraph");
        assert_eq!(outer_item.child(0).text_content(), "");
        let nested_list = outer_item.child(1);
        assert_eq!(nested_list.ty().name(), "bulletList");
        let inner_item = nested_list.child(0);
        assert_eq!(inner_item.child_count(), 1);
        assert_eq!(inner_item.child(0).ty().name(), "paragraph");
        assert_eq!(inner_item.child(0).text_content(), "nested");

        // Bullet item starting with a heading.
        let doc = f.parse(&schema, "- # heading\n").unwrap();
        let item = doc.child(0).child(0);
        assert_eq!(item.child_count(), 2);
        assert_eq!(item.child(0).ty().name(), "paragraph");
        assert_eq!(item.child(1).ty().name(), "heading");
        assert_eq!(item.child(1).attrs().get("level"), Some(&Value::from(1)));
        assert_eq!(item.child(1).text_content(), "heading");

        // Bullet and ordered items starting with a thematic break.
        let doc = f.parse(&schema, "- ***\n").unwrap();
        let item = doc.child(0).child(0);
        assert_eq!(doc.child(0).ty().name(), "bulletList");
        assert_eq!(item.child_count(), 2);
        assert_eq!(item.child(0).ty().name(), "paragraph");
        assert_eq!(item.child(1).ty().name(), "horizontalRule");

        let doc = f.parse(&schema, "1. ---\n").unwrap();
        let item = doc.child(0).child(0);
        assert_eq!(doc.child(0).ty().name(), "orderedList");
        assert_eq!(item.child_count(), 2);
        assert_eq!(item.child(0).ty().name(), "paragraph");
        assert_eq!(item.child(1).ty().name(), "horizontalRule");

        // Ordered items starting with a blockquote and heading.
        let doc = f.parse(&schema, "3. > quoted\n4. # heading\n").unwrap();
        let ordered = doc.child(0);
        assert_eq!(ordered.ty().name(), "orderedList");
        assert_eq!(ordered.attrs().get("start"), Some(&Value::from(3)));
        assert_eq!(ordered.child_count(), 2);
        assert_eq!(ordered.child(0).child(0).ty().name(), "paragraph");
        assert_eq!(ordered.child(0).child(1).ty().name(), "blockquote");
        assert_eq!(ordered.child(1).child(0).ty().name(), "paragraph");
        assert_eq!(ordered.child(1).child(1).ty().name(), "heading");

        // Empty list items (bare marker, ordered marker, definition-only item).
        for md in ["-\n", "1.\n", "- [def]: /url\n"] {
            let doc = f.parse(&schema, md).unwrap();
            let item = doc.child(0).child(0);
            assert_eq!(item.ty().name(), "listItem", "{md:?}");
            assert_eq!(item.child_count(), 1, "{md:?}");
            assert_eq!(item.child(0).ty().name(), "paragraph", "{md:?}");
            assert_eq!(item.child(0).text_content(), "", "{md:?}");
        }

        // Normal paragraph-first lists and GFM task items do not gain extra paragraphs.
        let doc = f.parse(&schema, "- first\n- second\n").unwrap();
        assert_eq!(doc.child(0).child(0).child_count(), 1);
        assert_eq!(doc.child(0).child(1).child_count(), 1);

        let doc = f.parse(&schema, "- [x] > quoted\n").unwrap();
        let task = doc.child(0).child(0);
        assert_eq!(doc.child(0).ty().name(), "taskList");
        assert_eq!(task.ty().name(), "taskItem");
        assert_eq!(task.attrs().get("checked"), Some(&Value::Bool(true)));
        assert_eq!(task.child_count(), 1);
        assert_eq!(task.child(0).ty().name(), "paragraph");
        assert_eq!(task.child(0).text_content(), "> quoted");

        let doc = f.parse(&schema, "- [ ] ```\ncode\n```\n").unwrap();
        let task = doc.child(0).child(0);
        assert_eq!(doc.child(0).ty().name(), "taskList");
        assert_eq!(task.attrs().get("checked"), Some(&Value::Bool(false)));
        assert_eq!(task.child(0).ty().name(), "paragraph");

        // Non-paragraph-first and empty mdast task items preserve `checked` and fill a paragraph.
        let task_mdast = mdast::Node::List(mdast::List {
            ordered: false,
            start: None,
            spread: false,
            position: None,
            children: vec![
                mdast::Node::ListItem(mdast::ListItem {
                    spread: false,
                    checked: Some(true),
                    position: None,
                    children: vec![mdast::Node::Blockquote(mdast::Blockquote {
                        position: None,
                        children: vec![mdast::Node::Paragraph(mdast::Paragraph {
                            position: None,
                            children: vec![mdast::Node::Text(mdast::Text {
                                value: "quoted".into(),
                                position: None,
                            })],
                        })],
                    })],
                }),
                mdast::Node::ListItem(mdast::ListItem {
                    spread: false,
                    checked: Some(false),
                    position: None,
                    children: vec![mdast::Node::Code(mdast::Code {
                        value: "let x = 1;".into(),
                        lang: Some("rs".into()),
                        meta: None,
                        position: None,
                    })],
                }),
                mdast::Node::ListItem(mdast::ListItem {
                    spread: false,
                    checked: Some(true),
                    position: None,
                    children: Vec::new(),
                }),
            ],
        });
        let reader = Reader {
            schema: &schema,
            names: &f.names,
            definitions: HashMap::new(),
            details: None,
            empty_details_content: OnceCell::new(),
            depth: Cell::new(0),
            empty_paragraphs: true,
            empty_paragraph: OnceCell::new(),
        };
        let blocks = reader.blocks(&[task_mdast]).unwrap();
        let doc = schema
            .node("doc", None, Fragment::from(blocks), Vec::new())
            .unwrap();
        doc.check().unwrap();
        let tasks = doc.child(0);
        assert_eq!(tasks.ty().name(), "taskList");
        assert_eq!(tasks.child_count(), 3);

        let checked_quote = tasks.child(0);
        assert_eq!(checked_quote.ty().name(), "taskItem");
        assert_eq!(
            checked_quote.attrs().get("checked"),
            Some(&Value::Bool(true))
        );
        assert_eq!(checked_quote.child_count(), 2);
        assert_eq!(checked_quote.child(0).ty().name(), "paragraph");
        assert_eq!(checked_quote.child(0).text_content(), "");
        assert_eq!(checked_quote.child(1).ty().name(), "blockquote");
        assert_eq!(checked_quote.child(1).text_content(), "quoted");

        let unchecked_code = tasks.child(1);
        assert_eq!(
            unchecked_code.attrs().get("checked"),
            Some(&Value::Bool(false))
        );
        assert_eq!(unchecked_code.child_count(), 2);
        assert_eq!(unchecked_code.child(0).ty().name(), "paragraph");
        assert_eq!(unchecked_code.child(1).ty().name(), "codeBlock");
        assert_eq!(unchecked_code.child(1).text_content(), "let x = 1;");

        let empty_task = tasks.child(2);
        assert_eq!(empty_task.attrs().get("checked"), Some(&Value::Bool(true)));
        assert_eq!(empty_task.child_count(), 1);
        assert_eq!(empty_task.child(0).ty().name(), "paragraph");
        assert_eq!(empty_task.child(0).text_content(), "");
    }

    #[test]
    fn list_items_respect_custom_schema_content_expressions() {
        let f = MarkdownFormat::default();

        // A schema allowing `block+` directly in `listItem` does not prepend an empty paragraph.
        let mut spec = starter::schema_spec();
        spec.nodes
            .iter_mut()
            .find(|(name, _)| name == "listItem")
            .unwrap()
            .1
            .content = Some("block+".into());
        let block_list_schema = Schema::new(spec).unwrap();

        let doc = f.parse(&block_list_schema, "- > quoted\n").unwrap();
        let item = doc.child(0).child(0);
        assert_eq!(item.child_count(), 1);
        assert_eq!(item.child(0).ty().name(), "blockquote");
        assert_eq!(item.child(0).text_content(), "quoted");

        let doc = f
            .parse(&block_list_schema, "- ```rs\n  let x = 1;\n  ```\n")
            .unwrap();
        let item = doc.child(0).child(0);
        assert_eq!(item.child_count(), 1);
        assert_eq!(item.child(0).ty().name(), "codeBlock");
        assert_eq!(item.child(0).text_content(), "let x = 1;");

        let doc = f.parse(&block_list_schema, "-\n").unwrap();
        let item = doc.child(0).child(0);
        assert_eq!(item.child_count(), 1);
        assert_eq!(item.child(0).ty().name(), "paragraph");

        // A schema restricting `listItem` to `paragraph+` still rejects unfillable non-paragraphs.
        let mut strict_spec = starter::schema_spec();
        strict_spec
            .nodes
            .iter_mut()
            .find(|(name, _)| name == "listItem")
            .unwrap()
            .1
            .content = Some("paragraph+".into());
        let strict_schema = Schema::new(strict_spec).unwrap();

        assert!(matches!(
            f.parse(&strict_schema, "- > quoted\n"),
            Err(FormatError::Schema(_))
        ));
        assert!(f.parse(&strict_schema, "- plain\n").is_ok());
    }

    #[test]
    fn marks_round_trip() {
        let md = "**bold** and *it **both*** ``co`de`` ~~gone~~ [link](https://x.y \"T\")\n";
        let (doc, out) = round_trip(md);
        assert_eq!(out, md);
        let para = doc.child(0);
        assert!(para.child(0).marks().iter().any(|m| m.ty.name() == "bold"));
    }

    #[test]
    fn punctuation_at_mark_boundaries_keeps_its_formatting() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();
        let plain = |text: &str| schema.text(text, Vec::new());
        for name in ["bold", "italic", "strike"] {
            let mark = schema.mark(name, None).unwrap();
            let marked = |text: &str| schema.text(text, vec![mark.clone()]);
            for runs in [
                vec![marked("计划。"), plain("明天")],
                vec![plain("Plan"), marked(",next")],
                vec![plain("点击"), marked("“保存”"), plain("继续")],
                vec![plain("open"), marked("(file)"), plain("now")],
                vec![plain("x"), marked("★"), plain("y")],
                vec![plain("a"), marked("*"), plain("b")],
            ] {
                let fragment = Fragment::from(runs);
                let md = f.serialize_fragment(&fragment);
                let doc = f.parse(&schema, &md).unwrap();
                assert_eq!(doc.child(0).content(), &fragment, "{md:?}");
                assert_eq!(f.serialize(&doc).unwrap(), format!("{md}\n"));
            }
        }
    }

    #[test]
    fn punctuation_only_needs_references_where_delimiters_cannot_open_or_close() {
        for md in [
            "## **计划。**&#26126;天",
            "[pla&#110;*,next*](/doc)",
            "> ~~end!~~&#78;ext",
            "- ***Plan.***&#50;",
            "&#65;**&#66;*,C***",
            "**A.***&#66;*",
            "*😀***&#120; y**",
            "**a[b\u{c}](/u)**&#110;ext",
            "计划**明天**。",
            "a**word**b",
            "a **(word)** b",
            "a,**(word)**.b",
            "a`(word)`b",
            "a[(word)](/u)b",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out, format!("{md}\n"));
        }
    }

    #[test]
    fn addresses_in_labels_leave_marked_punctuation_outside_the_url() {
        for md in [
            r"[https\://example.co&#109;**!**&#112;lan](/url)",
            r"[www\.example.or&#103;~~(x)~~/next](/url)",
            r"[www\.example.or&#103;**&#65;*,B***](/url)",
            "[me@example.org**~~(x)~~**next](/url)",
            r"[abc\@a.org&#13;***next***](/url)",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out, format!("{md}\n"));
        }
        // The break moves out of the inner marks and already separates www.
        let f = MarkdownFormat::default();
        let doc = f
            .parse(
                &starter::schema(),
                r"[~~***!&#13;&#10;***&#119;ww.a.org~~***\_***](/u)",
            )
            .unwrap();
        let out = f.serialize(&doc).unwrap();
        assert_eq!(out, "[~~***!***&#13;&#10;www.a.org~~***\\_***](/u)\n");
        assert_eq!(round_trip(&out).1, out);
    }

    #[test]
    fn nested_emphasis_keeps_the_longer_mark_open() {
        for (md, expected) in [
            ("**_重要_：请保存**", "***重要*：请保存**"),
            ("__*Note* to self__", "***Note* to self**"),
            ("*__Note__: save*", "***Note**: save*"),
            ("**_both_**", "***both***"),
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out.trim_end(), expected);
        }
    }

    #[test]
    fn nested_emphasis_spans_inline_nodes() {
        for md in [
            "[**_Note_: save**](/guide)",
            "**_one [two](/guide) three_: save**",
            "**_one ~~two~~ three_!**",
            "**_one\\\ntwo_!**",
        ] {
            round_trip(md);
        }
    }

    #[test]
    fn nested_emphasis_respects_link_and_strike_boundaries() {
        for md in [
            "**_[first](/a) last_: save**",
            "pre**_[Note](/a)\tanother_!**",
            "pre[***Note***](/a)**next**",
            "[***Note***](/a)[**ok**](/b)tail",
            "~~***Note!***~~***next***",
            "pre*__~~Note~~ another__!*",
            "~~***Note***~~[**ok**](/b)tail",
        ] {
            round_trip(md);
        }
    }

    #[test]
    fn nested_emphasis_is_independent_of_schema_order() {
        let mut spec = starter::schema_spec();
        spec.marks.reverse();
        let schema = Schema::new(spec).unwrap();
        let f = MarkdownFormat::default();
        let doc = f.parse(&schema, "*__Note__: save*").unwrap();
        let out = f.serialize(&doc).unwrap();
        assert!(doc.eq(&f.parse(&schema, &out).unwrap()), "{out:?}");
    }

    #[test]
    fn marks_beside_cjk_punctuation_and_urls_are_read() {
        for (md, mark, marked) in [
            ("**注意：**请看", "bold", &["注意："][..]),
            ("这是*「重点」*吗", "italic", &["「重点」"]),
            ("~~删除：~~了", "strike", &["删除："]),
            // Around a URL.
            (
                "见 **https://a.dev/文档**, ok",
                "bold",
                &["https://a.dev/文档"],
            ),
            (
                "见 *https://a.dev/文档*, ok",
                "italic",
                &["https://a.dev/文档"],
            ),
            (
                "见 ~~https://a.dev/文档~~, ok",
                "strike",
                &["https://a.dev/文档"],
            ),
            (
                "[**https://a.dev/文档**](https://a.dev/文档)",
                "bold",
                &["https://a.dev/文档"],
            ),
            // After a URL in code or a link.
            ("`https://a.dev`**重点**", "bold", &["重点"]),
            ("`https://a.dev`**「重点」**", "bold", &["「重点」"]),
            (
                "[https://a.dev](https://a.dev)**「重点」**",
                "bold",
                &["「重点」"],
            ),
            (
                "[**https://a.dev**](https://a.dev)**，请看**",
                "bold",
                &["https://a.dev", "，请看"],
            ),
            // After a URL inside a destination or a title.
            (
                "[跳转](/go?to=https://a.dev)**「重点」**",
                "bold",
                &["「重点」"],
            ),
            (
                "[**跳转**](/go?to=https://a.dev)*「重点」*",
                "italic",
                &["「重点」"],
            ),
            (
                "![图](/img?src=https://a.dev/b.png)**「重点」**",
                "bold",
                &["「重点」"],
            ),
            (
                "[跳转](/go \"见 https://a.dev\")**「重点」**",
                "bold",
                &["「重点」"],
            ),
            // After code over two lines.
            ("`a\nb`**注意：**请看`c`", "bold", &["注意："]),
            (
                "`a\nb` 和 `https://a.dev`**「重点」**",
                "bold",
                &["「重点」"],
            ),
        ] {
            let (doc, _) = round_trip_inline(md);
            let texts: Vec<_> = doc
                .child(0)
                .content()
                .children()
                .iter()
                .filter(|n| n.marks().iter().any(|m| m.ty.name() == mark))
                .map(|n| n.text().unwrap())
                .collect();
            assert_eq!(texts, marked, "{md}");
        }
    }

    #[test]
    fn a_url_ends_with_its_table_cell() {
        let row = "| https://a.dev | **「重点」** |";
        for md in [
            format!("{row}\n| --- | --- |\n"),
            format!("| a | b |\n| --- | --- |\n{row}\n"),
        ] {
            let schema = crate::rich_editor::tables::test_util::schema();
            let (doc, _) = round_trip_in(schema, &md);
            let rows = doc.child(0);
            let cell = rows.child(rows.child_count() - 1).child(1);
            let text = cell.child(0).child(0);
            assert_eq!(text.text(), Some("「重点」"), "{md}");
            assert!(text.marks().iter().any(|m| m.ty.name() == "bold"), "{md}");
        }
    }

    #[test]
    fn single_tildes_are_text() {
        let (doc, _) = round_trip("1~3天或5~7天");
        let text = doc.child(0).child(0);
        assert_eq!(text.text(), Some("1~3天或5~7天"));
        assert!(text.marks().is_empty());
    }

    #[test]
    fn bare_urls_end_where_cjk_text_starts() {
        let (doc, _) = round_trip("见 https://example.com。下一句");
        let paragraph = doc.child(0).content();
        let texts: Vec<_> = paragraph.children().iter().map(Node::text).collect();
        assert_eq!(texts, ["见 ", "https://example.com", "。下一句"].map(Some));
    }

    #[test]
    fn cjk_text_is_read_the_same_after_every_line_ending() {
        for br in ["\n", "\r", "\r\n"] {
            let (doc, _) = round_trip(&format!("**注意：**请看{br}www.a.dev很好"));
            let paragraph = doc.child(0).content();
            let texts: Vec<_> = paragraph.children().iter().map(Node::text).collect();
            let between = format!("请看{br}");
            assert_eq!(
                texts,
                ["注意：", between.as_str(), "www.a.dev", "很好"].map(Some)
            );
        }
    }

    #[test]
    fn code_spans_preserve_surrounding_spaces() {
        for md in [
            "`  a  `\n",
            "`   a  `\n",
            "`  \t  `\n",
            "`\ta\t`\n",
            "` a`\n",
            "`a `\n",
            "`   `\n",
            "`` `a` ``\n",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out, md);
        }
    }

    #[test]
    fn urls_in_link_labels_keep_the_explicit_destination_and_title() {
        for md in [
            r#"[https://example.org](/guide "Guide")"#,
            r#"[See https://example.org here](/guide "Guide")"#,
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn urls_in_reference_link_labels_keep_the_definition() {
        let (_, out) =
            round_trip("[**www.example.org**][doc] and www.example.org\n\n[doc]: /guide \"Guide\"");
        assert_eq!(
            out.trim_end(),
            r#"[**www.example.org**](/guide "Guide") and [www.example.org](http://www.example.org)"#
        );
    }

    #[test]
    fn urls_in_link_text_do_not_accumulate_backslashes() {
        for md in [
            "https://example.org/file_name",
            r#"[https://example.org/a*b](/guide "Guide")"#,
            "[www.example.org/a~b][doc]\n\n[doc]: /guide",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(round_trip(&out).1, out);
        }
    }

    #[test]
    fn urls_in_image_alt_text_do_not_accumulate_backslashes() {
        for md in [
            "![https://example.org/file_name](/map.png)",
            r#"![http://example.org/a\b](/map.png "Map")"#,
            "![www.example.org/a|b][map]\n\n[map]: /map.png",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(round_trip(&out).1, out);
        }
    }

    #[test]
    fn link_destinations_preserve_backslashes() {
        for md in [r"[folder](C:\\docs\\)", r"[guide](guides\\#intro)"] {
            let (_, out) = round_trip(md);
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn image_destinations_preserve_backslashes() {
        for md in [
            r#"![plan](<C:\\My Docs\\> "Plan")"#,
            r"![chart](plots\\#1.png)",
            r"![arrow](<a\\\>b>)",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn destinations_preserve_tabs() {
        for md in [
            "[doc](<docs\tv2>)",
            "![map](<maps\t1.png> \"Map\")",
            "[start](<\tstart>)",
            "![end](<end\t>)",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn reference_image_preserves_decoded_tab() {
        let (_, out) = round_trip("![map][id]\n\n[id]: maps&#9;1.png");
        assert_eq!(out, "![map](<maps\t1.png>)\n");
    }

    #[test]
    fn destinations_preserve_ascii_controls() {
        for c in ('\0'..='\x1f').chain(['\x7f']) {
            if matches!(c, '\r' | '\n') {
                continue;
            }
            let md = format!("[doc](<a{c}b>)![map](<c{c}d.png>)");
            let (_, out) = round_trip_inline(&md);
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn destinations_preserve_line_endings() {
        for md in [
            "[doc](a&#13;b)",
            "![map](a&#10;b.png \"Map\")",
            r"[both](<a b&#13;&#10;c\&#10;>)",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn destinations_preserve_literal_character_references() {
        for md in [
            r"[doc](docs/\&copy;.html)",
            r"![map](<My Maps/\&#35;1.png>)",
            r"[path](dir\\\&#x2F;file)",
            r"[math](/\&CounterClockwiseContourIntegral;\&#X00003B;)",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn titles_preserve_line_endings() {
        for md in [
            r#"[doc](/a "first&#10;&#10;last")"#,
            r#"![map](/map.png "a&#13;&#10;&#13;&#10;b")"#,
            r#"[doc](/a "a&#13;  &#13;b")"#,
            r#"![map](/map.png "a&#10;# heading")"#,
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn reference_image_title_preserves_blank_lines_and_literal_references() {
        let (_, out) = round_trip("![map][id]\n\n[id]: /map.png \"a&#10;&#10;&amp;#10;\"");
        assert_eq!(out.trim_end(), r#"![map](/map.png "a&#10;&#10;\&#10;")"#);
    }

    #[test]
    fn link_text_and_image_alt_preserve_blank_lines() {
        for md in [
            r#"[first&#10;&#10;last](/doc "Guide")"#,
            r#"![first&#13;&#10;&#13;&#10;last](/map.png "Map")"#,
            r"[a&#13;  &#13;b](/doc)",
            r"![a&#10;&#10;\&#10;](/map.png)",
            r"[**a&#10;&#10;b**](/doc)",
            r"[![a&#10;&#10;b](/map.png)](/doc)",
            r"[https\://example.org&#10;&#10;guide](/doc)",
            r"[https\://example.org\&#10;\&#10;guide](/doc)",
            r"![www\.example.org&#13;&#10;&#13;&#10;map](/map.png)",
        ] {
            let (_, out) = round_trip_inline(md);
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn reference_labels_preserve_blank_lines() {
        let (_, out) = round_trip_inline(
            "[a&#10;&#10;b][doc] ![c&#10;&#10;d][map]\n\n[doc]: /doc\n[map]: /map.png",
        );
        assert_eq!(out, "[a&#10;&#10;b](/doc) ![c&#10;&#10;d](/map.png)\n");
    }

    #[test]
    fn titles_preserve_literal_character_references() {
        let (_, out) = round_trip(r#"![plan](/plan.png "A &amp;amp; \"B\"")"#);
        assert_eq!(out.trim_end(), r#"![plan](/plan.png "A \&amp; \"B\"")"#);
    }

    #[test]
    fn destinations_leave_other_ampersands_unescaped() {
        let (_, out) = round_trip("[search](/?q=a&amp;sort=asc&page=2)");
        assert_eq!(out.trim_end(), "[search](/?q=a&sort=asc&page=2)");

        let md = "[doc](/&unknown;/&copy/&#xZZ;/&#12345678;)";
        let (_, out) = round_trip(md);
        assert_eq!(out.trim_end(), md);
    }

    #[test]
    fn reference_links_and_images_match_their_inline_forms() {
        let references = r#"See [**guide**][Doc], [doc][], [DOC], and ![preview][img].

> Quoted text.
>
> [doc]: /guide "Manual"

[doc]: /ignored
[IMG]: /preview.png "Preview"
"#;
        let inline = r#"See [**guide**](/guide "Manual"), [doc](/guide "Manual"), [DOC](/guide "Manual"), and ![preview](/preview.png "Preview").

> Quoted text."#;
        let (actual, _) = round_trip(references);
        let (expected, _) = round_trip(inline);
        assert!(actual.eq(&expected));
    }

    #[test]
    fn a_definition_alone_in_a_quote_still_resolves() {
        let (doc, _) = round_trip("[guide]\n\n> [guide]: /guide\n");
        let (expected, _) = round_trip("[guide](/guide)\n\n>\n");
        assert!(doc.eq(&expected));
    }

    #[test]
    fn references_keep_their_text_when_the_schema_has_no_link_or_image() {
        let format = MarkdownFormat::new(MarkdownNames {
            link: "missingLink".into(),
            image: "missingImage".into(),
            ..Default::default()
        });
        let schema = starter::schema();
        let doc = format
            .parse(&schema, "[label][id] ![alt][id] [unknown]\n\n[id]: /target")
            .unwrap();
        assert_eq!(doc.text_content(), "label alt [unknown]");
    }

    #[test]
    fn hard_breaks_round_trip() {
        let (doc, out) = round_trip("one\\\ntwo\n");
        assert_eq!(out, "one\\\ntwo\n");
        assert_eq!(doc.child(0).child(1).ty().name(), "hardBreak");

        let md = "one\ntwo\n\n[three\\\nfour](/doc)\n";
        let (doc, out) = round_trip(md);
        assert_eq!(out, md);
        assert_eq!(doc.child(1).child(1).ty().name(), "hardBreak");
    }

    #[test]
    fn hard_breaks_at_the_end_of_a_paragraph_leave_no_backslash() {
        let schema = starter::schema();
        let bold = schema.mark("bold", None).unwrap();
        let one = |marks| schema.text("one", marks);
        let br = |marks| {
            schema
                .node("hardBreak", None, Fragment::empty(), marks)
                .unwrap()
        };
        let f = MarkdownFormat::default();
        for (children, md) in [
            (vec![one(vec![]), br(vec![])], "one&#10;\n"),
            // Only the last one has no line after it.
            (vec![one(vec![]), br(vec![]), br(vec![])], "one\\\n&#10;\n"),
            (
                vec![one(vec![bold.clone()]), br(vec![bold])],
                "**one&#10;**\n",
            ),
        ] {
            let para = schema
                .node("paragraph", None, Fragment::from(children), vec![])
                .unwrap();
            let doc = schema
                .node("doc", None, Fragment::from(vec![para]), vec![])
                .unwrap();
            assert_eq!(f.serialize(&doc).unwrap(), md);
            let back = f.parse(&schema, md).unwrap();
            assert_eq!(back.child_count(), 1);
            assert_eq!(back.text_content(), doc.text_content(), "{md:?}");
        }
    }

    #[test]
    fn paragraph_indentation_does_not_start_a_block() {
        for md in [
            "&#32;# Title",
            "&#32; - item",
            "&#32;  1. item",
            "&#32;> quote",
            "&#32;---",
            "&#32;   plain text",
            "&#9;code",
        ] {
            let (doc, out) = round_trip(md);
            assert_eq!(doc.child(0).ty().name(), "paragraph");
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn paragraph_indentation_survives_breaks_and_containers() {
        for md in [
            "first\n&#32;# second",
            "first\\\n&#32;- second",
            "first\\\n&#9;second",
            "> &#32;# Title",
            "- &#32;   **bold**",
            "3. &#9;[label](/doc)",
            "&#32;   ![map](/map.png)",
        ] {
            round_trip(md);
        }
    }

    #[test]
    fn paragraph_indentation_in_copied_inline_content() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();
        let text = "  # Plan";
        let fragment = Fragment::from(vec![schema.text(text, Vec::new())]);
        let md = f.serialize_fragment(&fragment);
        let blocks = f.parse_fragment(&schema, &md).unwrap();
        assert_eq!(blocks.child(0).ty().name(), "paragraph");
        assert_eq!(blocks.child(0).text_content(), text);
    }

    #[test]
    fn paragraph_indentation_leaves_code_literal() {
        for md in ["`first\n    second`\n", "```rs\n    code\n```\n"] {
            assert_eq!(round_trip(md).1, md);
        }
    }

    #[test]
    fn paragraph_trailing_whitespace_round_trips() {
        for md in [
            "\u{a0}&#32;\n",
            "\u{3000}&#9;\n",
            "text&#32;\n",
            "text &#32;\n",
            "text\t&#9;\n",
            "&#32;text&#32;\n",
            "**bold**&#32;\n",
            "first\\\n&#32; &#9;\n",
            "> quote&#9;\n",
            "- item &#32;\n",
        ] {
            assert_eq!(round_trip(md).1, md);
        }
    }

    #[test]
    fn paragraph_trailing_whitespace_keeps_soft_breaks() {
        for md in [
            "first &#32;\nsecond",
            "first&#9;\nsecond",
            "first &#32;\rsecond",
            "first &#32;\r\nsecond",
            "**first &#32;\nsecond**",
            "&#32;**&#32;\nsecond**",
            "a ~~&#12288;\nb~~",
            "a **b\n&#160;** c",
            "> first &#32;\n> second",
            "- first &#32;\n  second",
        ] {
            round_trip(md);
        }
    }

    #[test]
    fn a_tab_that_indents_a_line_is_not_its_text() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();
        for md in ["- a\n\tb", "> a\n>\tb"] {
            let doc = f.parse(&schema, md).unwrap();
            assert_eq!(doc.text_content(), "a\nb", "{md:?}");
        }
    }

    #[test]
    fn paragraph_trailing_whitespace_in_copied_inline_content() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();
        let bold = schema.mark("bold", None).unwrap();
        let fragment = Fragment::from(vec![
            schema.text("first  ", vec![bold]),
            schema.text("\nsecond\t", Vec::new()),
        ]);
        let md = f.serialize_fragment(&fragment);
        assert_eq!(md, "**first** &#32;\nsecond&#9;");
        let blocks = f.parse_fragment(&schema, &md).unwrap();
        assert_eq!(blocks.child(0).text_content(), "first  \nsecond\t");
    }

    #[test]
    fn paragraph_trailing_whitespace_leaves_hard_breaks_and_code_alone() {
        for md in [
            "first  \\\nsecond\n",
            "`first  \nsecond`\n",
            "```rs\nfirst  \nsecond\t\n```\n",
        ] {
            assert_eq!(round_trip(md).1, md);
        }
    }

    #[test]
    fn whitespace_moves_outside_marks() {
        let schema = starter::schema();
        let bold = schema.mark("bold", None).unwrap();
        let para = schema
            .node(
                "paragraph",
                None,
                Fragment::from(vec![
                    schema.text("a", Vec::new()),
                    schema.text(" b ", vec![bold]),
                    schema.text("c", Vec::new()),
                ]),
                Vec::new(),
            )
            .unwrap();
        let doc = schema
            .node("doc", None, Fragment::from(vec![para]), Vec::new())
            .unwrap();
        assert_eq!(
            MarkdownFormat::default().serialize(&doc).unwrap(),
            "a **b** c\n"
        );
    }

    #[test]
    fn soft_breaks_move_outside_opening_and_closing_marks() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();
        for (name, delim) in [("bold", "**"), ("italic", "*"), ("strike", "~~")] {
            let mark = schema.mark(name, None).unwrap();
            for br in ["\n", "\r", "\r\n"] {
                let first = Fragment::from(vec![
                    schema.text(&format!("Plan{br}"), vec![mark.clone()]),
                    schema.text("Next", Vec::new()),
                ]);
                let last = Fragment::from(vec![
                    schema.text("Plan", Vec::new()),
                    schema.text(&format!("{br}Next"), vec![mark.clone()]),
                ]);
                for (fragment, expected, marked) in [
                    (first, format!("{delim}Plan{delim}{br}Next"), 0),
                    (last, format!("Plan{br}{delim}Next{delim}"), 1),
                ] {
                    let md = f.serialize_fragment(&fragment);
                    assert_eq!(md, expected);
                    let (doc, stable) = round_trip(&md);
                    assert_eq!(doc.text_content(), format!("Plan{br}Next"));
                    assert_eq!(doc.child(0).child(marked).marks()[0].ty.name(), name);
                    assert_eq!(stable, format!("{md}\n"));
                }
            }
        }
    }

    #[test]
    fn paragraphs_keep_a_final_soft_break() {
        for md in [
            "Plan&#10;",
            "ok&#32;&#10;",
            "ok&#9;&#13;&#10;",
            "&#32;&#10;",
            "&#32;&#32;&#13;",
            "&#9;&#13;&#10;",
            "first\nsecond&#13;",
            "first\r\nsecond&#13;&#10;",
            "**Plan**&#10;",
            "- &#13;b&#13;",
            "> quote&#10;",
            "first&#10;\n\nsecond",
        ] {
            assert_eq!(round_trip(md).1, format!("{md}\n"));
        }
    }

    #[test]
    fn consecutive_soft_breaks_stay_in_one_paragraph() {
        for md in [
            "**Plan\n&#10;Next**",
            "*one\r&#13;two*",
            "~~one\r\n&#13;&#10;two~~",
            "one\n&#13;&#10;two",
            "> **one\n> &#10;&#10;two**",
            "- *one\n  &#10;two*",
            "&#10;&#10;first",
            "last\n&#10;",
            "first\\\n&#10;second",
            "**first\r\nsecond**",
            "**first**\n\n**second**",
        ] {
            assert_eq!(round_trip(md).1, format!("{md}\n"));
        }
    }

    #[test]
    fn soft_breaks_keep_continuing_marks_and_line_escapes() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();
        let bold = schema.mark("bold", None).unwrap();
        let italic = schema.mark("italic", None).unwrap();
        let plain = |text| schema.text(text, Vec::new());
        let strong = |text| schema.text(text, vec![bold.clone()]);
        let both = |text| schema.text(text, vec![bold.clone(), italic.clone()]);
        for (runs, expected) in [
            (vec![both("A\n"), strong("B")], "***A*\nB**"),
            (vec![strong("A"), both("\nB")], "**A\n*B***"),
            (vec![strong("A\n"), plain("\nB")], "**A**\n&#10;B"),
            (vec![strong("A"), plain("B\r\n")], "**A**B&#13;&#10;"),
            (vec![strong("A "), plain("\n")], "**A**&#32;&#10;"),
            (vec![plain("A"), strong("\n\t\n"), plain("B")], "A\n&#9;\nB"),
            (
                vec![plain("A"), strong("\nB\u{a0}\n"), plain("C")],
                "A\n**B**\u{a0}\nC",
            ),
            (vec![strong("A\r"), plain("# B")], "**A**\r\\# B"),
            (vec![strong("A\r\u{a0}\r"), plain("B")], "**A\r&#160;**\rB"),
            (
                vec![plain("A\r"), strong(" \r\u{a0}\rB")],
                "A\r**&#32;\r\u{a0}\rB**",
            ),
            (
                vec![strong("A\r"), plain("www.example.org")],
                "**A**\rwww\\.example.org",
            ),
            (
                vec![plain("A"), strong("\rwww.example.org")],
                "A\r**www\\.example.org**",
            ),
            (vec![strong("A\\\n"), plain("B")], "**A\\\\**\nB"),
        ] {
            let md = f.serialize_fragment(&Fragment::from(runs));
            assert_eq!(md, expected);
            assert_eq!(round_trip(&md).1, format!("{md}\n"));
        }
    }

    #[test]
    fn soft_breaks_in_headings_and_link_labels_keep_their_references() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();
        for (input, expected) in [
            ("## **Plan&#10;**&#78;ext", "## **Plan**&#10;Next"),
            ("[Pla&#110;**&#10;Next**](/u)", "[Plan&#10;**Next**](/u)"),
            ("[**Plan&#10;**&#78;ext](/u)", "[**Plan**&#10;Next](/u)"),
            ("## **Plan&#10;**_Next_", "## **Plan**&#10;*Next*"),
            ("[_Plan_**&#10;Next**](/u)", "[*Plan*&#10;**Next**](/u)"),
            ("## **Plan&#10;**`Next`", "## **Plan&#10;**`Next`"),
            ("**甲\n[&#160;](/u)**&#20057;", "**甲**\n[\u{a0}](/u)乙"),
            ("## **~~Plan&#10;~~**Next", "## **~~Plan&#10;~~**Next"),
            ("**&#10;Plan&#10;**", "**&#10;Plan&#10;**"),
        ] {
            let doc = f.parse(&schema, input).unwrap();
            let out = f.serialize(&doc).unwrap();
            assert_eq!(out, format!("{expected}\n"));
            let (again, stable) = round_trip(&out);
            assert_eq!(again.text_content(), doc.text_content());
            assert_eq!(stable, out);
        }
    }

    #[test]
    fn soft_breaks_keep_addresses_in_link_labels() {
        for (md, text) in [
            ("## [**www\\.a.org&#10;**](/u)a\n", "www.a.org\na"),
            ("> [*https\\://a.org&#13;*](/u)a\n", "https://a.org\ra"),
            ("[**www\\.a.org**&#10;a](/u)\n", "www.a.org\na"),
            ("[\u{a0}www\\.a.org&#10;**A**](/u)\n", "\u{a0}www.a.org\nA"),
            ("A\r[**www\\.a**.org](/u)\n", "A\rwww.a.org"),
            ("A\n[**Plan**Next](/u)\n", "A\nPlanNext"),
            ("A\n**[Plan](/u)**[*.org*](/u)\n", "A\nPlan.org"),
            ("A\n[**Plan**~~.org~~](/u)\n", "A\nPlan.org"),
        ] {
            let (doc, out) = round_trip(md);
            assert_eq!(doc.text_content(), text);
            assert_eq!(out, md);
        }
    }

    #[test]
    fn unicode_spaces_move_outside_emphasis_and_strikethrough() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();
        for (input, expected) in [
            ("pla&#110;**&#160;A**", "plan\u{a0}**A**"),
            ("**&#160;www.example.org**", "\u{a0}**www\\.example.org**"),
            ("[**&#160;**](/u)", "[\u{a0}](/u)"),
            ("~~A[&#12288;](/u)~~&#20057;", "~~A~~[\u{3000}](/u)乙"),
            ("**A[B&#160;](/u)**&#20057;", "**A[B](/u)**\u{a0}乙"),
            ("## *计划&#12288;*", "## *计划*\u{3000}"),
            (
                "&#30002;~~&#12288;旧&#8239;~~&#20057;",
                "甲\u{3000}~~旧~~\u{202f}乙",
            ),
            (
                "**one *&#8195;two&#160;* three**",
                "**one \u{2003}*two*\u{a0} three**",
            ),
            ("***&#160;***", "\u{a0}"),
        ] {
            let doc = f.parse(&schema, input).unwrap();
            let out = f.serialize(&doc).unwrap();
            assert_eq!(out, format!("{expected}\n"));
            let (again, stable) = round_trip(&out);
            assert_eq!(again.text_content(), doc.text_content());
            assert_eq!(stable, out);
        }
    }

    #[test]
    fn unicode_spaces_in_text_links_and_code_stay_literal() {
        for md in [
            "a\u{a0}**one\u{202f}two**\u{3000}b\n",
            "[\u{a0}Plan\u{3000}](/guide)\n",
            "**A [\u{a0}](/guide)**\n",
            "~~A [\u{3000}B\u{202f}](/guide)~~ C\n",
            "**A [\u{a0}](/guide)B**\n",
            "`\u{202f}code\u{a0}`\n",
        ] {
            assert_eq!(round_trip(md).1, md);
        }
    }

    #[test]
    fn whitespace_only_and_empty_nodes_do_not_open_empty_marks() {
        let schema = starter::schema();
        let bold = schema.mark("bold", None).unwrap();
        let italic = schema.mark("italic", None).unwrap();
        let strike = schema.mark("strike", None).unwrap();
        let code = schema.mark("code", None).unwrap();
        let underline = schema.mark("underline", None).unwrap();
        let mut link_attrs = Attrs::new();
        link_attrs.insert("href".into(), Value::from("https://example.com"));
        let link = schema.mark("link", Some(link_attrs)).unwrap();

        let serialize_para = |schema: &Schema, children: Vec<Node>| {
            let para = schema
                .node("paragraph", None, Fragment::from(children), Vec::new())
                .unwrap();
            let doc = schema
                .node("doc", None, Fragment::from(vec![para]), Vec::new())
                .unwrap();
            MarkdownFormat::default().serialize(&doc).unwrap()
        };

        // 1. Standalone whitespace-only marked text nodes emit only whitespace.
        assert_eq!(
            serialize_para(&schema, vec![schema.text("   ", vec![bold.clone()])]),
            "   \n"
        );
        assert_eq!(
            serialize_para(&schema, vec![schema.text("\t", vec![italic.clone()])]),
            "\t\n"
        );
        assert_eq!(
            serialize_para(&schema, vec![schema.text("  ", vec![strike])]),
            "  \n"
        );
        assert_eq!(
            serialize_para(&schema, vec![schema.text("   ", vec![link.clone()])]),
            "   \n"
        );
        assert_eq!(
            serialize_para(
                &schema,
                vec![schema.text("  ", vec![bold.clone(), italic.clone()])]
            ),
            "  \n"
        );
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("foo", vec![italic.clone()]),
                    schema.text(" ", vec![bold.clone()]),
                ]
            ),
            "*foo*&#32;\n"
        );

        // 2. Whitespace-only marked text before another marked node opens cleanly on text.
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("   ", vec![bold.clone()]),
                    schema.text("hi", vec![bold.clone()]),
                ]
            ),
            "&#32;  **hi**\n"
        );
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("  ", vec![bold.clone()]),
                    schema.text(" hi", vec![bold.clone(), italic.clone()]),
                ]
            ),
            "&#32;  ***hi***\n"
        );
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("   ", vec![bold.clone(), underline.clone()]),
                    schema.text(" hi", vec![bold.clone()]),
                ]
            ),
            "&#32;   **hi**\n"
        );
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("   ", vec![bold.clone()]),
                    schema.text("hi", vec![italic.clone()]),
                ]
            ),
            "&#32;  *hi*\n"
        );

        // 3. An already-open mark keeps spanning a whitespace-only node (and moves
        // trailing whitespace outside when it closes).
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("foo", vec![bold.clone()]),
                    schema.text(" ", vec![bold.clone(), underline.clone()]),
                    schema.text("bar", vec![bold.clone()]),
                ]
            ),
            "**foo bar**\n"
        );
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("foo", vec![bold.clone()]),
                    schema.text(" ", vec![bold.clone(), underline.clone()]),
                    schema.text("bar", Vec::new()),
                ]
            ),
            "**foo** bar\n"
        );

        // 4. Nested marks opening on a whitespace-only node inside an already-open mark
        // are skipped while keeping the outer mark intact.
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("foo", vec![bold.clone()]),
                    schema.text(" ", vec![bold.clone(), italic.clone()]),
                    schema.text("bar", vec![bold.clone()]),
                ]
            ),
            "**foo bar**\n"
        );
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("foo", vec![bold.clone()]),
                    schema.text(" ", vec![bold.clone(), italic.clone(), underline]),
                    schema.text(" bar", vec![bold.clone(), italic.clone()]),
                ]
            ),
            "**foo  *bar***\n"
        );
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("foo", vec![bold.clone()]),
                    schema.text(" ", vec![bold.clone(), italic.clone()]),
                    schema.text("bar", vec![italic]),
                ]
            ),
            "**foo** *bar*\n"
        );
        assert_eq!(
            serialize_para(
                &schema,
                vec![
                    schema.text("foo", vec![bold.clone()]),
                    schema.text(" ", vec![bold.clone(), link.clone()]),
                    schema.text("bar", vec![bold.clone()]),
                ]
            ),
            "**foo bar**\n"
        );

        // 5. Non-empty Markdown forms (whitespace code spans, images, hard breaks) still
        // open their enclosing marks.
        assert_eq!(
            serialize_para(&schema, vec![schema.text(" ", vec![bold.clone(), code])]),
            "**` `**\n"
        );
        let mut img_attrs = Attrs::new();
        img_attrs.insert("src".into(), Value::from("https://example.com/a.png"));
        img_attrs.insert("alt".into(), Value::from("alt"));
        let img = schema
            .node("image", Some(img_attrs), Fragment::empty(), vec![link])
            .unwrap();
        assert_eq!(
            serialize_para(&schema, vec![img]),
            "[![alt](https://example.com/a.png)](https://example.com)\n"
        );
        let br = schema
            .node("hardBreak", None, Fragment::empty(), vec![bold])
            .unwrap();
        assert_eq!(serialize_para(&schema, vec![br]), "**&#10;**\n");

        // 6. Unrendered custom inline nodes do not emit empty mark delimiters.
        let mut spec = starter::schema_spec();
        spec.nodes.push((
            "mention".into(),
            crate::rich_editor::model::NodeSpec {
                inline: true,
                group: Some("inline".into()),
                ..Default::default()
            },
        ));
        let custom = Schema::new(spec).unwrap();
        let custom_bold = custom.mark("bold", None).unwrap();
        let mention = custom
            .node("mention", None, Fragment::empty(), vec![custom_bold])
            .unwrap();
        assert_eq!(serialize_para(&custom, vec![mention.clone()]), "");
        assert_eq!(
            serialize_para(
                &custom,
                vec![
                    custom.text("a", Vec::new()),
                    mention,
                    custom.text("b", Vec::new()),
                ]
            ),
            "ab\n"
        );
    }

    #[test]
    fn text_is_escaped() {
        let schema = starter::schema();
        let tricky = "# not *a* _heading_ [x](y) `z` <b> &amp; 1. \\ ~~s~~ ![i]";
        let para = schema
            .node(
                "paragraph",
                None,
                Fragment::from(vec![schema.text(tricky, Vec::new())]),
                Vec::new(),
            )
            .unwrap();
        let doc = schema
            .node("doc", None, Fragment::from(vec![para]), Vec::new())
            .unwrap();
        let f = MarkdownFormat::default();
        let out = f.serialize(&doc).unwrap();
        let again = f.parse(&schema, &out).unwrap();
        assert_eq!(again.text_content(), tricky, "{out}");
        for start in ["- item", "+ item", "> q", "12. x", "=", "3) y"] {
            let p = schema
                .node(
                    "paragraph",
                    None,
                    Fragment::from(vec![schema.text(start, Vec::new())]),
                    Vec::new(),
                )
                .unwrap();
            let doc = schema
                .node("doc", None, Fragment::from(vec![p]), Vec::new())
                .unwrap();
            let back = f.parse(&schema, &f.serialize(&doc).unwrap()).unwrap();
            assert!(doc.eq(&back), "{start:?}");
        }
    }

    #[test]
    fn unlinked_urls_and_email_stay_text() {
        for md in [
            r"https\://example.org",
            r"See (HTTP\://localhost:8080/a) and WWW\.example.org",
            r"**www\.**",
            r"Email **first.last+tag\@example.org** or visit www\.example.org.",
            r"Contact dev\@host.1alpha or xmpp:user\@host/path.example",
            r"See /user\_name\@domain.example",
            r"联系 user\@example.org，或看 https\://example.org/a",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out.trim_end(), md);
        }
    }

    #[test]
    fn autolink_escapes_leave_links_code_and_ordinary_punctuation_alone() {
        for md in [
            "[https://example.org](https://example.org)",
            "[www.example.org](http://www.example.org)",
            "[user@example.org](mailto:user@example.org)",
            "`https://example.org www.example.org user@example.org`",
            "![www.example.org](https://images.example.org/p.png)",
            "Ask @alice.smith at 12:30 about v1.2, name@1.0 and name@localhost.",
            r"Use a scheme (http://) or a local name like abc\_@example.org.",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out.trim_end(), md);
        }
    }

    /// A `!` ending the text before a link would make it an image.
    #[test]
    fn an_exclamation_mark_before_a_link_stays_text() {
        // Plain, inside a mark the link shares, and after a backslash.
        for md in [
            "Wow\\![docs](/d)\n",
            "**Wow\\![docs](/d)**\n",
            "a\\\\\\![docs](/d)\n",
        ] {
            let (_, out) = round_trip(md);
            assert_eq!(out, md);
        }
    }

    #[test]
    fn losses_are_reported() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();
        assert!(!f.is_lossless_for(&schema));
        let underline = schema.mark("underline", None).unwrap();
        let para = schema
            .node(
                "paragraph",
                None,
                Fragment::from(vec![schema.text("u", vec![underline])]),
                Vec::new(),
            )
            .unwrap();
        let doc = schema
            .node("doc", None, Fragment::from(vec![para]), Vec::new())
            .unwrap();
        assert_eq!(f.losses(&doc), vec!["underline".to_string()]);
        assert_eq!(f.serialize(&doc).unwrap(), "u\n");
        let plain = f.parse(&schema, "plain").unwrap();
        assert!(f.losses(&plain).is_empty());
    }

    #[test]
    fn gfm_tables_round_trip() {
        use crate::rich_editor::tables::test_util::schema;
        let schema = schema();
        let f = MarkdownFormat::default();
        let md = "| a | **b** |\n| --- | --- |\n| c \\| d |  |\n| `a\\|b\\|c` | e |\n";
        let doc = f.parse(&schema, md).unwrap();
        let table = doc.child(0);
        assert_eq!(table.ty().name(), "table");
        assert_eq!(table.child(0).child(0).ty().name(), "tableHeader");
        assert_eq!(table.child(1).child(0).ty().name(), "tableCell");
        assert_eq!(table.child(1).child(0).text_content(), "c | d");
        assert_eq!(table.child(2).child(0).text_content(), "a|b|c");
        let out = f.serialize(&doc).unwrap();
        assert_eq!(out, md);
        assert!(f.losses(&doc).is_empty());
        // Rows short of cells are filled.
        let doc = f.parse(&schema, "| a | b |\n| - | - |\n| c |\n").unwrap();
        assert_eq!(doc.child(0).child(1).child_count(), 2);
    }

    #[test]
    fn cell_pipes_are_escaped_once() {
        for (text, escaped) in [
            ("ab", "ab"),
            ("a\\|b", "a\\|b"),
            ("|", "\\|"),
            ("\u{4e2d}|\u{6587}||", "\u{4e2d}\\|\u{6587}\\|\\|"),
            // A backslash that is escaped itself leaves the pipe bare.
            ("a\\\\|b\\|c|", "a\\\\\\|b\\|c\\|"),
        ] {
            assert_eq!(escape_cell_pipes(text.to_string()), escaped);
        }
    }

    #[test]
    fn a_carriage_return_in_a_cell_does_not_split_the_table() {
        use crate::rich_editor::tables::test_util::{schema, table, td, tr};
        let f = MarkdownFormat::default();
        let schema = schema();
        let code = schema.mark("code", None).unwrap();
        for (text, marks, start) in [
            ("a\rb\n", vec![], "| a&#13;b&#10; | H |\n"),
            ("a\rb", vec![], "| a&#13;b | H |\n"),
            // A code span reads a reference as text, so the table is HTML.
            ("a\rb", vec![code], "<table"),
        ] {
            let row = |children: Vec<Node>, last: &str| {
                let cell = |children: Vec<Node>| {
                    let para = schema.node("paragraph", None, Fragment::from(children), vec![]);
                    let para = Fragment::from(vec![para.unwrap()]);
                    schema.node("tableHeader", None, para, vec![]).unwrap()
                };
                tr(vec![cell(children), cell(vec![schema.text(last, vec![])])])
            };
            let source = schema
                .node(
                    "doc",
                    None,
                    Fragment::from(vec![table(vec![
                        row(vec![schema.text(text, marks.clone())], "H"),
                        tr(vec![td("c"), td("d")]),
                    ])]),
                    vec![],
                )
                .unwrap();
            let md = f.serialize(&source).unwrap();
            assert!(md.starts_with(start), "{md:?}");
            let back = f.parse(&schema, &md).unwrap();
            assert_eq!(back.child_count(), 1, "{md:?}");
            let table = back.child(0);
            assert_eq!(table.ty().name(), "table");
            assert_eq!(table.child_count(), 2);
            assert_eq!(table.child(0).child(1).text_content(), "H");
            assert_eq!(table.child(1).child(0).text_content(), "c");
            if marks.is_empty() {
                assert_eq!(table.child(0).child(0).text_content(), text);
            }
        }
    }

    #[test]
    fn gfm_column_alignment_is_its_paragraphs_text_align() {
        let schema = crate::rich_editor::tables::test_util::schema();
        let schema = &schema;
        let f = MarkdownFormat::default();
        let md = "| a | b | c |\n| :--- | :---: | --- |\n| 1 | 2 | 3 |\n";
        let doc = f.parse(schema, md).unwrap();
        let align = |row: usize, col: usize| {
            doc.child(0)
                .child(row)
                .child(col)
                .child(0)
                .attrs()
                .get("textAlign")
                .cloned()
        };
        assert_eq!(align(1, 0), Some(Value::from("left")));
        assert_eq!(align(0, 1), Some(Value::from("center")));
        assert_eq!(align(1, 2), Some(Value::Null));
        assert_eq!(f.serialize(&doc).unwrap(), md);
    }

    #[test]
    fn a_table_past_the_slot_cap_keeps_its_rows_short() {
        let table = |cols: usize, rows: usize| {
            let text = format!(
                "|{}\n|{}\n{}",
                "h|".repeat(cols),
                "-|".repeat(cols),
                "|a|\n".repeat(rows)
            );
            MarkdownFormat::default()
                .parse(&crate::rich_editor::tables::test_util::schema(), &text)
                .unwrap()
                .child(0)
                .clone()
        };
        let small = table(3, 2);
        assert_eq!(small.child(2).child_count(), 3);
        let large = table(1100, 1000);
        assert_eq!(
            (large.child_count(), large.child(1).child_count()),
            (1001, 1)
        );
    }

    #[test]
    fn markdown_keeps_line_breaks_in_a_table_code_block() {
        let schema = crate::rich_editor::tables::test_util::schema();
        let md = "<table><tr><td><pre><code>one&#10;&#10;  two</code></pre></td></tr></table>";
        let (doc, out) = round_trip_in(schema, md);
        assert_eq!(doc.text_content(), "one\n\n  two");
        assert_eq!(out.lines().count(), 1);
    }

    #[test]
    fn other_tables_are_written_as_html() {
        use crate::rich_editor::tables::test_util::{doc, table, td, tds, tr};
        let schema = crate::rich_editor::tables::test_util::schema();
        let f = MarkdownFormat::default();
        // Merged cells and no header row: GFM cannot hold them.
        let d = doc(vec![table(vec![
            tr(vec![tds("a", 2, 1)]),
            tr(vec![td("c"), td("d")]),
        ])]);
        let out = f.serialize(&d).unwrap();
        assert!(out.starts_with("<table"), "{out}");
        let back = f.parse(&schema, &out).unwrap();
        assert!(back.eq(&d), "{out}");
        // Without tables in the schema, a pipe table keeps its text.
        let plain = f
            .parse(&starter::schema(), "| a | b |\n| - | - |\n| c | d |\n")
            .unwrap();
        assert!(plain.text_content().contains('c'));
    }

    #[test]
    fn empty_paragraphs_round_trip() {
        for md in [
            "One\n\n\n\nTwo\n",
            "\n\n\n\nOne\n\n\n",
            "\n\n\n",
            "# One\n\n\n\n```\ntwo\n```\n\n\n\n\n\n---\n",
            "- one\n\n\n\n  two\n\n\n\nThree\n",
            "> one\n>\n>\n>\n> two\n>\n>\n\nThree\n",
            ">\n>\n> one\n",
        ] {
            assert_eq!(round_trip(md).1, md);
        }
        let (doc, _) = round_trip("\n\nOne\n\n\n\n\n\nTwo\n\n\n");
        let texts: Vec<_> = doc.content().iter().map(Node::text_content).collect();
        assert_eq!(texts, ["", "One", "", "", "Two", ""]);
        // Two blank lines separate blocks as one does.
        let (doc, out) = round_trip("\nOne\n\n\nTwo\n\n");
        assert_eq!(doc.child_count(), 2);
        assert_eq!(out, "One\n\nTwo\n");
    }

    /// Blank lines alone would join them to one list.
    #[test]
    fn lists_with_empty_paragraphs_between_them_stay_separate() {
        for md in [
            "- a\n\n\n\n+ b\n\n\n\n\n\n- c\n",
            "1. a\n\n\n\n1) b\n\n- c\n",
            "- a\n\nText\n\n\n\n- b\n",
            "- a\n\n\n\n+ [x] b\n\n\n\n- c\n",
            "- [x] a\n\n\n\n+ b\n\n- [ ] c\n",
        ] {
            let (doc, out) = round_trip(md);
            let lists = doc
                .content()
                .iter()
                .filter(|n| n.ty().name() != "paragraph");
            assert_eq!(lists.count(), md.matches(['a', 'b', 'c']).count());
            assert_eq!(out, md);
        }
    }

    #[test]
    fn a_schema_without_room_for_empty_paragraphs_reads_as_before() {
        let mut spec = starter::schema_spec();
        let (_, doc) = spec.nodes.iter_mut().find(|(n, _)| n == "doc").unwrap();
        doc.content = Some("heading paragraph".into());
        let schema = Schema::new(spec).unwrap();
        let doc = MarkdownFormat::default()
            .parse(&schema, "\n\n# One\n\n\n\nTwo\n\n\n")
            .unwrap();
        assert_eq!(doc.child_count(), 2);
    }

    /// Its place reads as no empty paragraph.
    #[test]
    fn a_leaf_without_syntax_leaves_no_blank_lines() {
        let mut spec = starter::schema_spec();
        let card = crate::rich_editor::model::NodeSpec {
            group: Some("block".into()),
            ..Default::default()
        };
        spec.nodes.push(("card".into(), card));
        let schema = Schema::new(spec).unwrap();
        let f = MarkdownFormat::default();
        let text = f.parse(&schema, "One\n\nTwo\n").unwrap();
        let card = schema.node("card", None, Fragment::empty(), Vec::new());
        let blocks = vec![text.child(0).clone(), card.unwrap(), text.child(1).clone()];
        let doc = schema.node("doc", None, Fragment::from(blocks), Vec::new());
        assert_eq!(f.serialize(&doc.unwrap()).unwrap(), "One\n\nTwo\n");
    }

    #[test]
    fn empty_input_is_one_paragraph() {
        let schema = starter::schema();
        let doc = MarkdownFormat::default().parse(&schema, "").unwrap();
        assert_eq!(doc.child_count(), 1);
    }

    fn details_schema() -> Schema {
        let mut spec = starter::schema_spec();
        spec.nodes.extend([
            (DETAILS_TAG.into(), details::details()),
            (details::SUMMARY.into(), details::summary()),
            (details::CONTENT.into(), details::content()),
        ]);
        Schema::new(spec).unwrap()
    }

    fn details_with_tables_schema() -> Schema {
        use crate::rich_editor::extensions::{ExtensionManager, kit};
        ExtensionManager::with_core(vec![
            kit::starter_kit(),
            kit::table_kit(),
            kit::details_kit(),
        ])
        .unwrap()
        .schema()
        .clone()
    }

    #[test]
    fn details_keep_empty_paragraphs() {
        let md = "One\n\n\n\n<details>\n<summary>S</summary>\n\n\n\nA\n\n\n\n> B\n\n\n\n</details>\n\n\n\nTwo\n";
        let (doc, out) = round_trip_in(details_schema(), md);
        assert_eq!(out, md);
        assert_eq!(doc.child_count(), 5);
        assert_eq!(doc.child(2).child(1).child_count(), 5);
    }

    #[test]
    fn details_round_trip_open_and_closed() {
        let schema = details_schema();
        let f = MarkdownFormat::default();

        for (input, open, expected) in [
            (
                "<details>\n<summary>运行日志</summary>\n\n- Build succeeded\n- Tests passed\n\n</details>\n",
                false,
                "<details>\n<summary>运行日志</summary>\n\n- Build succeeded\n- Tests passed\n\n</details>\n",
            ),
            (
                "<details open>\n<summary>Logs</summary>\n\nBody\n\n</details>\n",
                true,
                "<details open>\n<summary>Logs</summary>\n\nBody\n\n</details>\n",
            ),
            (
                "<details open=\"false\">\n<summary>Attr</summary>\n\nBody\n\n</details>\n",
                true,
                "<details open>\n<summary>Attr</summary>\n\nBody\n\n</details>\n",
            ),
            (
                "<details>\n\n<summary>Spaced</summary>\n\nBody\n\n</details>\n",
                false,
                "<details>\n<summary>Spaced</summary>\n\nBody\n\n</details>\n",
            ),
            (
                "<details>\n<summary>Empty</summary>\n\n</details>\n",
                false,
                "<details>\n<summary>Empty</summary>\n\n</details>\n",
            ),
        ] {
            let doc = f.parse(&schema, input).unwrap();
            let node = doc.child(0);
            assert_eq!(node.ty().name(), DETAILS_TAG, "{input:?}");
            assert_eq!(node.attrs().get(details::OPEN), Some(&Value::Bool(open)));
            assert!(f.losses(&doc).is_empty(), "{input:?}");
            let out = f.serialize(&doc).unwrap();
            assert_eq!(out, expected, "{input:?}");
            let again = f.parse(&schema, &out).unwrap();
            assert!(doc.eq(&again), "not stable: {input:?} -> {out:?}");
        }

        // Omitted `open` in JSON defaults to `true`.
        let doc = schema
            .node_from_json(&serde_json::json!({
                "type": "doc",
                "content": [{
                    "type": "details",
                    "content": [
                        { "type": "detailsSummary", "content": [{ "type": "text", "text": "Default" }] },
                        { "type": "detailsContent", "content": [{ "type": "paragraph" }] }
                    ]
                }]
            }))
            .unwrap();
        assert_eq!(
            f.serialize(&doc).unwrap(),
            "<details open>\n<summary>Default</summary>\n\n</details>\n"
        );
    }

    #[test]
    fn details_summary_keeps_inline_marks_and_escapes() {
        let schema = details_schema();
        let f = MarkdownFormat::default();
        let md = "<details>\n<summary><strong>Log</strong> <em>#1</em> <code>ok</code> &lt;b&gt;&amp;&lt;/b&gt;</summary>\n\nBody\n\n</details>\n";
        let (doc, out) = round_trip_in(schema.clone(), md);
        assert_eq!(out, md);
        assert_eq!(doc.child(0).child(0).text_content(), "Log #1 ok <b>&</b>");

        // Literal newlines in a summary stay on one HTML line.
        let summary = schema
            .node(
                details::SUMMARY,
                None,
                Fragment::from(vec![schema.text("a\nb\rc", Vec::new())]),
                Vec::new(),
            )
            .unwrap();
        let content = schema
            .node(
                details::CONTENT,
                None,
                Fragment::from(vec![
                    schema
                        .node("paragraph", None, Fragment::empty(), Vec::new())
                        .unwrap(),
                ]),
                Vec::new(),
            )
            .unwrap();
        let fold = schema
            .node(
                DETAILS_TAG,
                None,
                Fragment::from(vec![summary, content]),
                Vec::new(),
            )
            .unwrap();
        let doc = schema
            .node("doc", None, Fragment::from(vec![fold]), Vec::new())
            .unwrap();
        let out = f.serialize(&doc).unwrap();
        assert_eq!(
            out,
            "<details open>\n<summary>a&#10;b&#13;c</summary>\n\n</details>\n"
        );
        let back = f.parse(&schema, &out).unwrap();
        // HTML collapses decoded CR/LF inside `<summary>` to spaces, while the
        // character references keep the serialized summary on one line.
        assert_eq!(back.child(0).child(0).text_content(), "a b c");
    }

    #[test]
    fn details_body_holds_blocks_fences_and_nested_details() {
        let schema = details_with_tables_schema();
        let md = "\
<details>
<summary>Outer</summary>

## Heading

- one
- two

> quote

| a | b |
| --- | --- |
| 1 | 2 |

```html
</details>
```

<details open>
<summary>Inner</summary>

Nested text

</details>

</details>
";
        let (doc, out) = round_trip_in(schema, md);
        assert_eq!(out, md);
        let outer = doc.child(0);
        assert_eq!(outer.ty().name(), DETAILS_TAG);
        assert_eq!(outer.attrs().get(details::OPEN), Some(&Value::Bool(false)));
        let content = outer.child(1);
        assert_eq!(content.child(0).ty().name(), "heading");
        assert_eq!(content.child(1).ty().name(), "bulletList");
        assert_eq!(content.child(2).ty().name(), "blockquote");
        assert_eq!(content.child(3).ty().name(), "table");
        assert_eq!(content.child(4).ty().name(), "codeBlock");
        assert_eq!(content.child(4).text_content(), "</details>");
        assert_eq!(content.child(5).ty().name(), DETAILS_TAG);
        assert_eq!(
            content.child(5).attrs().get(details::OPEN),
            Some(&Value::Bool(true))
        );
    }

    #[test]
    fn details_single_html_block_and_missing_summary() {
        let schema = details_schema();
        let f = MarkdownFormat::default();

        // Single HTML block (no blank lines inside).
        let single = "<details open><summary>One</summary><div><p>Body</p></div></details>\n";
        let doc = f.parse(&schema, single).unwrap();
        assert_eq!(doc.child(0).ty().name(), DETAILS_TAG);
        assert_eq!(doc.child(0).child(0).text_content(), "One");
        assert_eq!(doc.child(0).child(1).text_content(), "Body");

        // Header HTML content after `</summary>` stays before Markdown body.
        let mixed = "<details>\n<summary>Mix</summary>\n<p>First</p>\n\nSecond\n\n</details>\n";
        let doc = f.parse(&schema, mixed).unwrap();
        let content = doc.child(0).child(1);
        assert_eq!(content.child_count(), 2);
        assert_eq!(content.child(0).text_content(), "First");
        assert_eq!(content.child(1).text_content(), "Second");

        // Outer `<details>` without a summary does not steal the nested summary.
        let nested = "<details>\n\n<details>\n<summary>Inner</summary>\n\nBody\n\n</details>\n\n</details>\n";
        let doc = f.parse(&schema, nested).unwrap();
        let outer = doc.child(0);
        assert_eq!(outer.child(0).text_content(), "");
        let inner = outer.child(1).child(0);
        assert_eq!(inner.ty().name(), DETAILS_TAG);
        assert_eq!(inner.child(0).text_content(), "Inner");
        assert_eq!(inner.child(1).text_content(), "Body");
    }

    #[test]
    fn details_fallbacks_and_schema_gating() {
        let schema = details_schema();
        let starter = starter::schema();
        let f = MarkdownFormat::default();

        for literal in [
            "<details>\n<summary>Unclosed</summary>\n\nBody\n",
            "<details>\n<summary>Unclosed</summary>\n",
            "</details>\n",
            "<detailsx>\n<summary>No</summary>\n\nBody\n\n</detailsx>\n",
            "<div>\nHello\n</div>\n",
        ] {
            let doc = f.parse(&schema, literal).unwrap();
            assert_eq!(doc.child(0).ty().name(), "paragraph", "{literal:?}");
            assert!(
                doc.text_content().contains(literal.lines().next().unwrap()),
                "{literal:?}"
            );
        }

        // Without `Details` in the schema, `<details>` stays literal text.
        let paired = "<details>\n<summary>T</summary>\n\nBody\n\n</details>\n";
        let plain = f.parse(&starter, paired).unwrap();
        assert_eq!(plain.child(0).ty().name(), "paragraph");
        assert!(plain.text_content().contains("<details>"));

        // A schema with `details` but without `detailsSummary`/`detailsContent`
        // keeps reporting `details` as a loss.
        let mut partial_spec = starter::schema_spec();
        partial_spec.nodes.push((
            DETAILS_TAG.into(),
            crate::rich_editor::model::NodeSpec {
                content: Some("block+".into()),
                group: Some("block".into()),
                ..Default::default()
            },
        ));
        let partial = Schema::new(partial_spec).unwrap();
        let fold = partial
            .node(
                DETAILS_TAG,
                None,
                Fragment::from(vec![
                    partial
                        .node("paragraph", None, Fragment::empty(), Vec::new())
                        .unwrap(),
                ]),
                Vec::new(),
            )
            .unwrap();
        let doc = partial
            .node("doc", None, Fragment::from(vec![fold]), Vec::new())
            .unwrap();
        assert_eq!(f.losses(&doc), vec![DETAILS_TAG.to_string()]);
    }

    #[test]
    fn details_neighboring_and_trailing_lines() {
        let schema = details_schema();
        let f = MarkdownFormat::default();

        // Adjacent multi-paragraph `<details>` blocks with no blank line between.
        let spaced = "<details>\n<summary>A</summary>\n\nBody A\n\n</details>\n<details open>\n<summary>B</summary>\n\nBody B\n\n</details>\n";
        let doc = f.parse(&schema, spaced).unwrap();
        assert_eq!(doc.child_count(), 2);
        assert_eq!(doc.child(0).ty().name(), DETAILS_TAG);
        assert_eq!(doc.child(0).child(0).text_content(), "A");
        assert_eq!(doc.child(0).child(1).text_content(), "Body A");
        assert_eq!(
            doc.child(0).attrs().get(details::OPEN),
            Some(&Value::Bool(false))
        );
        assert_eq!(doc.child(1).ty().name(), DETAILS_TAG);
        assert_eq!(doc.child(1).child(0).text_content(), "B");
        assert_eq!(doc.child(1).child(1).text_content(), "Body B");
        assert_eq!(
            doc.child(1).attrs().get(details::OPEN),
            Some(&Value::Bool(true))
        );

        // Adjacent compact single-block `<details>` blocks with no blank line between.
        let compact = "<details><summary>A</summary><div><p>Body A</p></div></details>\n<details open><summary>B</summary><div><p>Body B</p></div></details>\n";
        let doc = f.parse(&schema, compact).unwrap();
        assert_eq!(doc.child_count(), 2);
        assert_eq!(doc.child(0).ty().name(), DETAILS_TAG);
        assert_eq!(doc.child(0).child(0).text_content(), "A");
        assert_eq!(doc.child(0).child(1).text_content(), "Body A");
        assert_eq!(doc.child(1).ty().name(), DETAILS_TAG);
        assert_eq!(doc.child(1).child(0).text_content(), "B");
        assert_eq!(doc.child(1).child(1).text_content(), "Body B");

        // Text immediately after a closing `</details>` becomes its own paragraph.
        let trailing = "<details>\n<summary>S</summary>\n\nBody\n\n</details>\nTrailing text\n";
        let doc = f.parse(&schema, trailing).unwrap();
        assert_eq!(doc.child_count(), 2);
        assert_eq!(doc.child(0).ty().name(), DETAILS_TAG);
        assert_eq!(doc.child(0).child(0).text_content(), "S");
        assert_eq!(doc.child(0).child(1).text_content(), "Body");
        assert_eq!(doc.child(1).ty().name(), "paragraph");
        assert_eq!(doc.child(1).text_content(), "Trailing text");

        // A stray unmatched `</details>` with trailing text stays a single paragraph.
        let stray = "</details>\nTrailing text\n";
        let doc = f.parse(&schema, stray).unwrap();
        assert_eq!(doc.child_count(), 1);
        assert_eq!(doc.child(0).ty().name(), "paragraph");
        assert_eq!(doc.child(0).text_content(), "</details>\nTrailing text");
    }

    #[test]
    fn details_blocks_the_parser_places_after_the_fold_are_preserved() {
        // `DomParser` puts what does not fit into the fold behind it.
        for (header, kept) in [
            ("<details>\n<p>one</p>", vec!["one", "body"]),
            ("<details><h3>one</h3>", vec!["one", "body"]),
            (
                "<details>\n<summary><a href=\"https://example.com\">A</a><div>B</div></summary>\ntext",
                // The line break after a block is a space, as in ProseMirror.
                vec!["B", " text", "body"],
            ),
        ] {
            let source = format!("{header}\n\nbody\n\n</details>\n");
            let (doc, out) = round_trip_in(details_schema(), &source);
            assert_eq!(doc.child_count(), 1, "{source}");
            let content = doc.child(0).child(1);
            let texts: Vec<_> = content.content().iter().map(|n| n.text_content()).collect();
            assert_eq!(texts, kept, "{source}");
            let again = MarkdownFormat::default()
                .parse(&details_schema(), &out)
                .unwrap();
            assert_eq!(
                again.child(0).child(1).text_content(),
                content.text_content(),
                "{out}"
            );
        }
        let img = "<details>\n<img src=\"https://example.com/a.png\" alt=\"Logo\">\n\nbody\n\n</details>\n";
        let (doc, _) = round_trip_in(details_schema(), img);
        assert_eq!(doc.child(0).child(1).child(0).ty().name(), "image");
    }

    #[test]
    fn details_summary_block_content_is_preserved() {
        let schema = details_schema();
        let f = MarkdownFormat::default();

        // Heading inside `<summary>` moves into `detailsContent` instead of being dropped.
        let heading = "<details>\n<summary><h3>Head</h3></summary>\n\nbody\n\n</details>\n";
        let (doc, out) = round_trip_in(schema.clone(), heading);
        let content = doc.child(0).child(1);
        assert_eq!(content.child_count(), 2);
        assert_eq!(content.child(0).ty().name(), "heading");
        assert_eq!(content.child(0).attrs().get("level"), Some(&Value::from(3)));
        assert_eq!(content.child(0).text_content(), "Head");
        assert_eq!(content.child(1).ty().name(), "paragraph");
        assert_eq!(content.child(1).text_content(), "body");
        assert!(out.contains("### Head"));
        assert!(out.contains("body"));

        // Image inside `<summary>` moves into `detailsContent`.
        let img = "<details>\n<summary><img src=\"https://example.com/a.png\" alt=\"Logo\"></summary>\n\nbody\n\n</details>\n";
        let doc = f.parse(&schema, img).unwrap();
        let content = doc.child(0).child(1);
        assert_eq!(content.child_count(), 2);
        assert_eq!(content.child(0).ty().name(), "image");
        assert_eq!(
            content.child(0).attrs().get("src"),
            Some(&Value::from("https://example.com/a.png"))
        );
        assert_eq!(
            content.child(0).attrs().get("alt"),
            Some(&Value::from("Logo"))
        );
        assert_eq!(content.child(1).text_content(), "body");

        // Paragraph inside `<summary>` moves into `detailsContent`.
        let para = "<details>\n<summary><p>Intro</p></summary>\n\nbody\n\n</details>\n";
        let doc = f.parse(&schema, para).unwrap();
        let content = doc.child(0).child(1);
        assert_eq!(content.child_count(), 2);
        assert_eq!(content.child(0).ty().name(), "paragraph");
        assert_eq!(content.child(0).text_content(), "Intro");
        assert_eq!(content.child(1).text_content(), "body");

        // List inside `<summary>` moves into `detailsContent`.
        let list = "<details>\n<summary><ul><li>Item</li></ul></summary>\n\nbody\n\n</details>\n";
        let doc = f.parse(&schema, list).unwrap();
        let content = doc.child(0).child(1);
        assert_eq!(content.child_count(), 2);
        assert_eq!(content.child(0).ty().name(), "bulletList");
        assert_eq!(content.child(0).text_content(), "Item");
        assert_eq!(content.child(1).text_content(), "body");

        // Nested inline mark wrapping a heading inside `<summary>`.
        let strong_h2 = "<details>\n<summary><strong><h2>BoldHead</h2></strong></summary>\n\nbody\n\n</details>\n";
        let doc = f.parse(&schema, strong_h2).unwrap();
        let content = doc.child(0).child(1);
        assert_eq!(content.child_count(), 2);
        assert_eq!(content.child(0).ty().name(), "heading");
        assert_eq!(content.child(0).attrs().get("level"), Some(&Value::from(2)));
        assert_eq!(content.child(0).text_content(), "BoldHead");
        assert!(
            content
                .child(0)
                .child(0)
                .marks()
                .iter()
                .any(|m| m.ty.name() == "bold")
        );
        assert_eq!(content.child(1).text_content(), "body");

        // Mixed text and heading inside `<summary>` keeps all parts.
        let mixed = "<details>\n<summary>Text <h3>Head</h3> tail</summary>\n\nbody\n\n</details>\n";
        let doc = f.parse(&schema, mixed).unwrap();
        let summary = doc.child(0).child(0);
        let content = doc.child(0).child(1);
        assert_eq!(summary.text_content().trim(), "Text");
        assert_eq!(content.child_count(), 3);
        assert_eq!(content.child(0).ty().name(), "heading");
        assert_eq!(content.child(0).attrs().get("level"), Some(&Value::from(3)));
        assert_eq!(content.child(0).text_content(), "Head");
        assert_eq!(content.child(1).ty().name(), "paragraph");
        assert_eq!(content.child(1).text_content().trim(), "tail");
        assert_eq!(content.child(2).ty().name(), "paragraph");
        assert_eq!(content.child(2).text_content(), "body");

        // No `<summary>` tag does not prepend a spurious empty paragraph before the body.
        let no_summary = "<details>\nSome text\n\nbody\n\n</details>\n";
        let doc = f.parse(&schema, no_summary).unwrap();
        assert_eq!(doc.child(0).child(0).text_content(), "Some text");
        let content = doc.child(0).child(1);
        assert_eq!(content.child_count(), 1);
        assert_eq!(content.child(0).ty().name(), "paragraph");
        assert_eq!(content.child(0).text_content(), "body");

        // Heading inside `<summary>` with an empty Markdown body keeps only the heading.
        let heading_only = "<details>\n<summary><h3>Head</h3></summary>\n\n</details>\n";
        let doc = f.parse(&schema, heading_only).unwrap();
        let content = doc.child(0).child(1);
        assert_eq!(content.child_count(), 1);
        assert_eq!(content.child(0).ty().name(), "heading");
        assert_eq!(content.child(0).attrs().get("level"), Some(&Value::from(3)));
        assert_eq!(content.child(0).text_content(), "Head");
    }

    #[test]
    fn details_malformed_and_non_standalone_closers_stay_linear() {
        let with_details = details_schema();
        let starter = starter::schema();
        let f = MarkdownFormat::default();

        // 256 KB single line of unclosed `<details ` sequences.
        let line = format!("{}'>", "<details ".repeat(28_000));
        assert!(line.len() > 250_000);
        assert_eq!(part_ends(&line, PART), vec![line.len()]);
        for schema in [&with_details, &starter] {
            let doc = f.parse(schema, &line).unwrap();
            assert_eq!(doc.child_count(), 1);
            assert_eq!(doc.child(0).ty().name(), "paragraph");
        }

        // 4,000 `<details>` followed by 4,000 `</details> x` stay unpaired literal text.
        let mut many = String::new();
        for _ in 0..4_000 {
            many.push_str("<details>\n\n");
        }
        for _ in 0..4_000 {
            many.push_str("</details> x\n\n");
        }
        let doc = f.parse(&with_details, &many).unwrap();
        assert_eq!(doc.child_count(), 8_000);
        assert_eq!(doc.child(0).ty().name(), "paragraph");
        assert_eq!(doc.child(7_999).ty().name(), "paragraph");

        // 16,000 nested `<details>` on one line stay literal text instead of hitting DomParser.
        let deep_line = format!(
            "{}{}",
            "<details>".repeat(16_000),
            "</details>".repeat(16_000)
        );
        let doc = f.parse(&with_details, &deep_line).unwrap();
        assert_eq!(doc.child_count(), 1);
        assert_eq!(doc.child(0).ty().name(), "paragraph");
        assert_eq!(doc.child(0).text_content(), deep_line);
    }

    #[test]
    fn deeply_nested_details_is_read_without_running_the_stack_out() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let schema = details_schema();
                let f = MarkdownFormat::default();
                let depth = 150;
                let with_blanks = format!(
                    "{}deep\n\n{}",
                    "<details>\n<summary>S</summary>\n\n".repeat(depth),
                    "</details>\n\n".repeat(depth)
                );
                let doc = f.parse(&schema, &with_blanks).unwrap();
                assert!(doc.text_content().contains("deep"));
                f.serialize(&doc).unwrap();

                let compact = format!(
                    "{}<p>deep</p>{}",
                    "<details><summary>S</summary>".repeat(depth),
                    "</details>".repeat(depth)
                );
                let doc = f.parse(&schema, &compact).unwrap();
                assert!(doc.text_content().contains("deep"));
                f.serialize(&doc).unwrap();
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[cfg(test)]
mod part_tests {
    use super::*;
    use crate::rich_editor::extensions::starter;

    fn whole(md: &str) -> Node {
        whole_in(&starter::schema(), md)
    }

    fn whole_in(schema: &Schema, md: &str) -> Node {
        let root = markdown::to_mdast(md, &markdown::ParseOptions::gfm()).unwrap();
        document(schema, &[Mdast(root)])
    }

    fn document(schema: &Schema, parts: &[Mdast]) -> Node {
        let reader = Reader {
            schema,
            names: &MarkdownNames::default(),
            definitions: link_definitions(parts),
            details: details_node_types(schema),
            empty_details_content: OnceCell::new(),
            depth: Cell::new(0),
            empty_paragraphs: true,
            empty_paragraph: OnceCell::new(),
        };
        reader.document(parts).unwrap()
    }

    fn sections(n: usize) -> String {
        let mut s = String::from("# Long\n\n");
        for i in 0..n {
            s += &format!(
                "## Section {i}\n\nalpha **bold** and `code` text.\n\n- a\n- b\n\n- loose\n\n\
                 ```rust\nlet x = {i};\n\nlet y = 2;\n```\n\n> quote {i}\n\nlazy\n\n\
                 <!-- note\n\nstill a comment -->\n\n\n\n1. one\n\n2. two\n\n    indented\n\n\n\n\
                 | a | b |\n| - | - |\n| 1 | 2 |\n\n~~~\n```\n\nx\n~~~\n\n"
            );
        }
        s
    }

    /// A long text read in parts reads as it does whole.
    #[test]
    fn parts_read_as_the_whole() {
        let md = sections(400);
        let ends = part_ends(&md, PART);
        assert!(ends.len() > 4, "{} parts", ends.len());
        let schema = starter::schema();
        let doc = MarkdownFormat::default().parse(&schema, &md).unwrap();
        assert!(doc.eq(&whole(&md)));
        // Every split, even a small one, keeps the blocks.
        for size in [1, 64, 300] {
            let parts = read_mdast(&md, size).unwrap();
            assert!(document(&schema, &parts).eq(&doc), "size {size}");
            assert!(document(&schema, &[join(parts)]).eq(&doc), "size {size}");
        }
    }

    /// Definitions apply to the whole text: a text defining any is read
    /// whole.
    #[test]
    fn definitions_read_the_whole_text() {
        let mut md = String::from("See [docs][d] and a note[^n].\n\n");
        md += &"filler paragraph text here.\n\n".repeat(2000);
        md += "[d]: https://nsh.dev\n\n[^n]: The note.\n";
        let schema = starter::schema();
        let doc = MarkdownFormat::default().parse(&schema, &md).unwrap();
        assert!(doc.eq(&whole(&md)));
        let markdown = MarkdownFormat::default().serialize(&doc).unwrap();
        assert!(markdown.starts_with("See [docs](https://nsh.dev)"));
    }

    fn details_schema() -> Schema {
        let mut spec = starter::schema_spec();
        spec.nodes.extend([
            (DETAILS_TAG.into(), details::details()),
            (details::SUMMARY.into(), details::summary()),
            (details::CONTENT.into(), details::content()),
        ]);
        Schema::new(spec).unwrap()
    }

    /// A long `<details>` block still splits into multiple `part_ends` parts
    /// (keeping `markdown-rs` near-linear) and pairs back into a single
    /// `details` node across part boundaries.
    #[test]
    fn details_crossing_chunk_boundary_pairs_across_parts() {
        let prefix = "before paragraph.\n\n".repeat(100);
        let mut fold = String::from("<details>\n<summary>Large</summary>\n\n");
        fold += &"alpha **bold** text.\n\n".repeat(4_500);
        fold += "```html\n</details>\n```\n\n";
        fold += "<details open>\n<summary>Inner</summary>\n\ninside\n\n</details>\n\n";
        fold += "</details>\n\n";
        let suffix = "after paragraph.\n\n".repeat(900);
        let md = format!("{prefix}{fold}{suffix}");
        assert!(fold.len() > 64 * 1024);

        let ends = part_ends(&md, PART);
        assert!(ends.len() > 4, "expected multiple parts, got {ends:?}");

        let schema = details_schema();
        let expected = whole_in(&schema, &md);
        let doc = MarkdownFormat::default().parse(&schema, &md).unwrap();
        assert!(doc.eq(&expected));
        assert_eq!(doc.child(100).ty().name(), DETAILS_TAG);
        assert_eq!(doc.child(100).child(0).text_content(), "Large");
    }

    /// An unclosed `<details>` at the top of a large document still chunks.
    #[test]
    fn unclosed_details_still_chunks_long_documents() {
        let mut md = String::from("<details>\n<summary>Open</summary>\n\n");
        md += &"paragraph filler text.\n\n".repeat(3000);
        assert!(md.len() > 64 * 1024);
        let ends = part_ends(&md, PART);
        assert!(ends.len() > 1, "expected chunking, got {ends:?}");
        let schema = details_schema();
        let doc = MarkdownFormat::default().parse(&schema, &md).unwrap();
        assert_eq!(doc.child(0).ty().name(), "paragraph");
    }

    /// Reading grows about linearly with the text (#3949).
    #[test]
    #[ignore = "timing: cargo test --release -- --ignored --nocapture"]
    fn reading_time() {
        let schema = starter::schema();
        let f = MarkdownFormat::default();
        for n in [1000usize, 4000] {
            let md = sections(n);
            let t = std::time::Instant::now();
            let doc = f.parse(&schema, &md).unwrap();
            let parted = t.elapsed();
            let t = std::time::Instant::now();
            let _ = whole(&md);
            eprintln!(
                "{} bytes, {} blocks: parts {parted:?}, whole {:?}",
                md.len(),
                doc.child_count(),
                t.elapsed()
            );
        }
    }
}
