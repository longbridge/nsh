//! Bounded thread-local LRU cache for complete, non-streaming Markdown
//! documents.
//!
//! Switching conversations or recycling virtualized list rows remounts
//! `TextView` with identical static Markdown. Sharing [`Parsed`] documents
//! (whose blocks are [`Rc`]-backed [`SharedBlock`]s) on the UI thread skips
//! re-parsing on remount without a mutex or atomic reference counting on the
//! streaming path.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
    mem::size_of,
};

use super::{
    document::{Block, CodeBlock, CustomNode, Footnote, Image, Inline, Table, TableCell},
    extension::{MarkdownExtension, MarkdownOptions},
    markdown::{Parsed, SharedBlock},
};

/// Maximum number of parsed documents retained by [`CACHE`].
const MAX_ENTRIES: usize = 256;

/// Maximum estimated retained heap memory across all cached entries (8 MiB).
///
/// Rich Markdown (lists, tables, inline code, links) expands well beyond its
/// source length once parsed into [`Block`] / [`Inline`] trees, so entries are
/// weighed by estimated retained memory rather than raw source bytes.
const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;

/// Maximum estimated retained memory of a single cached entry so one oversized
/// document cannot flush the rest of the cache.
const MAX_ENTRY_BYTES: usize = MAX_TOTAL_BYTES / 4;

/// Quick source-byte cap checked before hashing or cache lookup.
const MAX_SOURCE_BYTES: usize = 256 * 1024;

/// Conservative allocator metadata and alignment overhead per heap allocation.
const ALLOC_OVERHEAD: usize = 24;

/// Strong + weak reference counts stored inside an `RcInner`.
const RC_HEADER_BYTES: usize = 2 * size_of::<usize>();

nsh_core::pooled_thread_local! {
    static CACHE: RefCell<ParseCache> = const { RefCell::new(ParseCache::new()) };
}

struct CachedDocument {
    hash: u64,
    source: Box<str>,
    options: MarkdownOptions,
    extensions: Box<[MarkdownExtension]>,
    parsed: Parsed,
    used: u64,
    weight: usize,
}

impl CachedDocument {
    fn matches(
        &self,
        hash: u64,
        source: &str,
        options: MarkdownOptions,
        extensions: &[MarkdownExtension],
    ) -> bool {
        self.hash == hash
            && self.options == options
            && &*self.source == source
            && &*self.extensions == extensions
    }
}

#[cfg(test)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct CacheStats {
    pub(super) hits: u64,
    pub(super) misses: u64,
    pub(super) inserts: u64,
    pub(super) evictions: u64,
    pub(super) entries: usize,
    pub(super) total_bytes: usize,
}

struct ParseCache {
    entries: Vec<CachedDocument>,
    total_bytes: usize,
    tick: u64,
    #[cfg(test)]
    hits: u64,
    #[cfg(test)]
    misses: u64,
    #[cfg(test)]
    inserts: u64,
    #[cfg(test)]
    evictions: u64,
}

impl ParseCache {
    const fn new() -> Self {
        Self {
            entries: Vec::new(),
            total_bytes: 0,
            tick: 0,
            #[cfg(test)]
            hits: 0,
            #[cfg(test)]
            misses: 0,
            #[cfg(test)]
            inserts: 0,
            #[cfg(test)]
            evictions: 0,
        }
    }

    fn get(
        &mut self,
        hash: u64,
        source: &str,
        options: MarkdownOptions,
        extensions: &[MarkdownExtension],
    ) -> Option<Parsed> {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|e| e.matches(hash, source, options, extensions))
        else {
            #[cfg(test)]
            {
                self.misses += 1;
            }
            return None;
        };
        self.tick = self.tick.wrapping_add(1);
        entry.used = self.tick;
        #[cfg(test)]
        {
            self.hits += 1;
        }
        Some(entry.parsed.clone())
    }

    fn insert(
        &mut self,
        hash: u64,
        source: &str,
        options: MarkdownOptions,
        extensions: &[MarkdownExtension],
        parsed: Parsed,
        weight: usize,
    ) {
        if weight > MAX_ENTRY_BYTES {
            return;
        }
        self.tick = self.tick.wrapping_add(1);
        let used = self.tick;
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|e| e.matches(hash, source, options, extensions))
        {
            self.total_bytes = self
                .total_bytes
                .saturating_sub(entry.weight)
                .saturating_add(weight);
            entry.used = used;
            entry.weight = weight;
            entry.parsed = parsed;
            while self.entries.len() > MAX_ENTRIES || self.total_bytes > MAX_TOTAL_BYTES {
                if !self.evict_lru() {
                    break;
                }
            }
            return;
        }
        self.entries.push(CachedDocument {
            hash,
            source: Box::from(source),
            options,
            extensions: extensions.to_vec().into_boxed_slice(),
            parsed,
            used,
            weight,
        });
        self.total_bytes = self.total_bytes.saturating_add(weight);
        #[cfg(test)]
        {
            self.inserts += 1;
        }
        while self.entries.len() > MAX_ENTRIES || self.total_bytes > MAX_TOTAL_BYTES {
            if !self.evict_lru() {
                break;
            }
        }
    }

    fn evict_lru(&mut self) -> bool {
        let Some((index, _)) = self
            .entries
            .iter()
            .enumerate()
            .min_by_key(|(_, entry)| entry.used)
        else {
            return false;
        };
        let entry = self.entries.swap_remove(index);
        self.total_bytes = self.total_bytes.saturating_sub(entry.weight);
        #[cfg(test)]
        {
            self.evictions += 1;
        }
        true
    }

    #[cfg(test)]
    fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
        self.tick = 0;
        self.hits = 0;
        self.misses = 0;
        self.inserts = 0;
        self.evictions = 0;
    }

    #[cfg(test)]
    fn stats(&self) -> CacheStats {
        CacheStats {
            hits: self.hits,
            misses: self.misses,
            inserts: self.inserts,
            evictions: self.evictions,
            entries: self.entries.len(),
            total_bytes: self.total_bytes,
        }
    }
}

fn hash_key(source: &str, options: MarkdownOptions, extensions: &[MarkdownExtension]) -> u64 {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    options.hash(&mut hasher);
    extensions.hash(&mut hasher);
    hasher.finish()
}

fn cacheable(source: &str, options: MarkdownOptions) -> bool {
    !options.streaming && !source.is_empty() && source.len() <= MAX_SOURCE_BYTES
}

fn alloc_bytes(bytes: usize) -> usize {
    if bytes == 0 {
        0
    } else {
        bytes.saturating_add(ALLOC_OVERHEAD)
    }
}

fn string_heap_bytes(s: &String) -> usize {
    alloc_bytes(s.capacity())
}

fn opt_string_heap_bytes(s: &Option<String>) -> usize {
    s.as_ref().map_or(0, string_heap_bytes)
}

fn vec_cap_bytes<T>(capacity: usize) -> usize {
    alloc_bytes(capacity.saturating_mul(size_of::<T>()))
}

fn json_value_heap_bytes(value: &nsh_core::JsonValue) -> usize {
    match value {
        nsh_core::JsonValue::Null
        | nsh_core::JsonValue::Bool(_)
        | nsh_core::JsonValue::Number(_) => 0,
        nsh_core::JsonValue::String(s) => string_heap_bytes(s),
        nsh_core::JsonValue::Array(items) => items.iter().fold(
            vec_cap_bytes::<nsh_core::JsonValue>(items.capacity()),
            |acc, item| acc.saturating_add(json_value_heap_bytes(item)),
        ),
        nsh_core::JsonValue::Object(map) => {
            let base = if map.is_empty() {
                0
            } else {
                alloc_bytes(
                    map.len()
                        .saturating_mul(size_of::<(String, nsh_core::JsonValue)>() + 16),
                )
            };
            map.iter().fold(base, |acc, (k, v)| {
                acc.saturating_add(string_heap_bytes(k))
                    .saturating_add(json_value_heap_bytes(v))
            })
        }
    }
}

fn attrs_heap_bytes(attrs: &BTreeMap<String, String>) -> usize {
    if attrs.is_empty() {
        return 0;
    }
    let base = alloc_bytes(
        attrs
            .len()
            .saturating_mul(size_of::<(String, String)>() + 16),
    );
    attrs.iter().fold(base, |acc, (k, v)| {
        acc.saturating_add(string_heap_bytes(k))
            .saturating_add(string_heap_bytes(v))
    })
}

fn custom_node_heap_bytes(node: &CustomNode) -> usize {
    string_heap_bytes(&node.name)
        .saturating_add(attrs_heap_bytes(&node.attributes))
        .saturating_add(string_heap_bytes(&node.text))
        .saturating_add(json_value_heap_bytes(&node.data))
        .saturating_add(blocks_heap_bytes(&node.children))
        .saturating_add(inlines_heap_bytes(&node.content))
}

fn image_heap_bytes(image: &Image) -> usize {
    string_heap_bytes(&image.src)
        .saturating_add(string_heap_bytes(&image.alt))
        .saturating_add(opt_string_heap_bytes(&image.title))
}

fn inline_heap_bytes(inline: &Inline) -> usize {
    match inline {
        Inline::Text { text } | Inline::Keyboard { text } => string_heap_bytes(text),
        Inline::Code { code } => string_heap_bytes(code),
        Inline::Math { tex } => string_heap_bytes(tex),
        Inline::Strong { content }
        | Inline::Emphasis { content }
        | Inline::Strikethrough { content }
        | Inline::Underline { content }
        | Inline::SearchMatch { content, .. }
        | Inline::MarkedCode { content }
        | Inline::Superscript { content }
        | Inline::Small { content }
        | Inline::Subscript { content } => inlines_heap_bytes(content),
        Inline::Highlight { content, color } | Inline::TextStyle { content, color } => {
            inlines_heap_bytes(content).saturating_add(opt_string_heap_bytes(color))
        }
        Inline::Link {
            url,
            title,
            content,
        } => string_heap_bytes(url)
            .saturating_add(opt_string_heap_bytes(title))
            .saturating_add(inlines_heap_bytes(content)),
        Inline::Image(image) => image_heap_bytes(image),
        Inline::Break => 0,
        Inline::FootnoteReference { label, .. } => string_heap_bytes(label),
        Inline::Custom(node) => custom_node_heap_bytes(node),
    }
}

fn inlines_heap_bytes(inlines: &Vec<Inline>) -> usize {
    inlines.iter().fold(
        vec_cap_bytes::<Inline>(inlines.capacity()),
        |acc, inline| acc.saturating_add(inline_heap_bytes(inline)),
    )
}

fn code_block_heap_bytes(code: &CodeBlock) -> usize {
    opt_string_heap_bytes(&code.id)
        .saturating_add(opt_string_heap_bytes(&code.language))
        .saturating_add(opt_string_heap_bytes(&code.meta))
        .saturating_add(string_heap_bytes(&code.code))
        .saturating_add(inlines_heap_bytes(&code.content))
}

fn table_cells_heap_bytes(cells: &Vec<TableCell>) -> usize {
    cells
        .iter()
        .fold(vec_cap_bytes::<TableCell>(cells.capacity()), |acc, cell| {
            acc.saturating_add(inlines_heap_bytes(&cell.content))
        })
}

fn table_heap_bytes(table: &Table) -> usize {
    let base = vec_cap_bytes::<super::document::ColumnAlign>(table.align.capacity())
        .saturating_add(table_cells_heap_bytes(&table.head))
        .saturating_add(vec_cap_bytes::<Vec<TableCell>>(table.rows.capacity()));
    table.rows.iter().fold(base, |acc, row| {
        acc.saturating_add(table_cells_heap_bytes(row))
    })
}

fn block_heap_bytes(block: &Block) -> usize {
    match block {
        Block::Paragraph { content, .. } => inlines_heap_bytes(content),
        Block::Heading {
            content, anchor, ..
        } => inlines_heap_bytes(content).saturating_add(opt_string_heap_bytes(anchor)),
        Block::Blockquote { children, .. } => blocks_heap_bytes(children),
        Block::List { items, .. } => items.iter().fold(
            vec_cap_bytes::<super::document::ListItem>(items.capacity()),
            |acc, item| acc.saturating_add(blocks_heap_bytes(&item.children)),
        ),
        Block::CodeBlock(code) => code_block_heap_bytes(code),
        Block::Math { tex } => string_heap_bytes(tex),
        Block::Table(table) => table_heap_bytes(table),
        Block::Rule => 0,
        Block::Details {
            summary, children, ..
        } => inlines_heap_bytes(summary).saturating_add(blocks_heap_bytes(children)),
        Block::Custom(node) => custom_node_heap_bytes(node),
    }
}

fn blocks_heap_bytes(blocks: &Vec<Block>) -> usize {
    blocks
        .iter()
        .fold(vec_cap_bytes::<Block>(blocks.capacity()), |acc, block| {
            acc.saturating_add(block_heap_bytes(block))
        })
}

fn footnote_heap_bytes(footnote: &Footnote) -> usize {
    string_heap_bytes(&footnote.label).saturating_add(blocks_heap_bytes(&footnote.children))
}

fn parsed_heap_bytes(parsed: &Parsed) -> usize {
    let block_rc_shell = alloc_bytes(RC_HEADER_BYTES.saturating_add(size_of::<Block>()));
    let blocks_bytes = parsed.blocks.iter().fold(
        vec_cap_bytes::<SharedBlock>(parsed.blocks.capacity()),
        |acc, block: &SharedBlock| {
            acc.saturating_add(block_rc_shell)
                .saturating_add(block_heap_bytes(block))
        },
    );
    parsed.footnotes.iter().fold(
        blocks_bytes.saturating_add(vec_cap_bytes::<Footnote>(parsed.footnotes.capacity())),
        |acc, footnote| acc.saturating_add(footnote_heap_bytes(footnote)),
    )
}

fn extensions_heap_bytes(extensions: &[MarkdownExtension]) -> usize {
    let base = alloc_bytes(
        extensions
            .len()
            .saturating_mul(size_of::<MarkdownExtension>()),
    );
    extensions.iter().fold(base, |acc, ext| {
        acc.saturating_add(alloc_bytes(ext.name.len()))
            .saturating_add(ext.pattern.as_ref().map_or(0, |s| alloc_bytes(s.len())))
            .saturating_add(ext.language.as_ref().map_or(0, |s| alloc_bytes(s.len())))
            .saturating_add(ext.tag.as_ref().map_or(0, |s| alloc_bytes(s.len())))
            .saturating_add(ext.container.as_ref().map_or(0, |s| alloc_bytes(s.len())))
    })
}

/// Estimates total heap memory retained by caching `(source, extensions, parsed)`.
fn entry_weight(source: &str, extensions: &[MarkdownExtension], parsed: &Parsed) -> usize {
    size_of::<CachedDocument>()
        .saturating_add(alloc_bytes(source.len()))
        .saturating_add(extensions_heap_bytes(extensions))
        .saturating_add(parsed_heap_bytes(parsed))
}

/// Looks up a previously parsed complete Markdown document in [`CACHE`].
pub(super) fn get(
    source: &str,
    options: MarkdownOptions,
    extensions: &[MarkdownExtension],
) -> Option<Parsed> {
    if !cacheable(source, options) {
        return None;
    }
    CACHE
        .try_with(|cell| {
            let mut cache = cell.try_borrow_mut().ok()?;
            if cache.entries.is_empty() {
                #[cfg(test)]
                {
                    cache.misses += 1;
                }
                return None;
            }
            let hash = hash_key(source, options, extensions);
            cache.get(hash, source, options, extensions)
        })
        .ok()
        .flatten()
}

/// Inserts a completed [`Parsed`] document into [`CACHE`] when eligible.
pub(super) fn insert(
    source: &str,
    options: MarkdownOptions,
    extensions: &[MarkdownExtension],
    parsed: Parsed,
) {
    if !cacheable(source, options) {
        return;
    }
    let weight = entry_weight(source, extensions, &parsed);
    if weight > MAX_ENTRY_BYTES {
        return;
    }
    let hash = hash_key(source, options, extensions);
    let _ = CACHE.try_with(|cell| {
        if let Ok(mut cache) = cell.try_borrow_mut() {
            cache.insert(hash, source, options, extensions, parsed, weight);
        }
    });
}

#[cfg(test)]
pub(super) fn clear() {
    let _ = CACHE.try_with(|cell| {
        if let Ok(mut cache) = cell.try_borrow_mut() {
            cache.clear();
        }
    });
}

#[cfg(test)]
pub(super) fn stats() -> CacheStats {
    CACHE
        .try_with(|cell| {
            cell.try_borrow()
                .map(|cache| cache.stats())
                .unwrap_or_default()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use nsh_core::prelude::*;
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;

    use super::*;
    use crate::text_view::{Parser, TextView, text_view};

    fn markup_heavy_reply(id: usize, repeat: usize) -> String {
        let mut out = format!("# Reply {id}\n\n");
        for i in 0..repeat {
            out.push_str(&format!(
                concat!(
                    "Section {id}-{i} with **bold**, *italic*, `inline_{i}`, and [link {i}](https://example.com/{id}/{i}).\n\n",
                    "- Item **{i}a** with `code_{i}` and [ref](https://example.com/a/{i})\n",
                    "- Item *{i}b* with ~~old~~ and `val_{i}`\n",
                    "- [x] Task {i}c done\n\n",
                    "| Key | Value | Notes |\n",
                    "| --- | --- | --- |\n",
                    "| `k_{i}_1` | **v1** | [doc](https://example.com/t/{i}/1) |\n",
                    "| `k_{i}_2` | *v2* | `fn_{i}()` |\n\n",
                    "```rust\n",
                    "fn sample_{id}_{i}(x: i32) -> i32 {{ x + {i} }}\n",
                    "```\n\n",
                ),
                id = id,
                i = i,
            ));
        }
        out
    }

    #[test]
    fn static_parse_cache_shares_blocks_and_isolates_options_and_extensions() {
        let mut cache = ParseCache::new();
        let md = "# Title\n\nBody with $x^2$ and @alice.";
        let opts = MarkdownOptions::default();
        let exts: Vec<MarkdownExtension> = Vec::new();
        let parsed: Parsed = Parser::new().options(opts).markdown(md).into();
        let hash = hash_key(md, opts, &exts);
        let weight = entry_weight(md, &exts, &parsed);
        cache.insert(hash, md, opts, &exts, parsed.clone(), weight);

        let hit = cache
            .get(hash, md, opts, &exts)
            .expect("expected cached document");
        assert_eq!(hit.blocks.len(), parsed.blocks.len());
        for (a, b) in hit.blocks.iter().zip(parsed.blocks.iter()) {
            assert!(SharedBlock::ptr_eq(a, b));
        }

        let no_math = MarkdownOptions {
            math: false,
            ..opts
        };
        assert!(
            cache
                .get(hash_key(md, no_math, &exts), md, no_math, &exts)
                .is_none()
        );

        let with_ext = vec![MarkdownExtension::pattern("mention", r"@(\w+)")];
        assert!(
            cache
                .get(hash_key(md, opts, &with_ext), md, opts, &with_ext)
                .is_none()
        );

        // Full source comparison prevents collisions with the same hash value.
        let other = "# Different\n\nOther body.";
        assert!(cache.get(hash, other, opts, &exts).is_none());
    }

    #[test]
    fn streaming_and_oversized_documents_bypass_cache() {
        let streaming = MarkdownOptions {
            streaming: true,
            ..Default::default()
        };
        assert!(!cacheable("hello", streaming));
        let oversized_source = "a".repeat(MAX_SOURCE_BYTES + 1);
        assert!(!cacheable(&oversized_source, MarkdownOptions::default()));

        let mut cache = ParseCache::new();
        let opts = MarkdownOptions::default();
        let parsed = Parsed::default();
        let hash = hash_key("too-heavy", opts, &[]);
        cache.insert(hash, "too-heavy", opts, &[], parsed, MAX_ENTRY_BYTES + 1);
        assert_eq!(cache.entries.len(), 0);
        assert_eq!(cache.total_bytes, 0);
    }

    #[test]
    fn lru_evicts_least_recently_used_by_entry_and_byte_caps() {
        let mut cache = ParseCache::new();
        let opts = MarkdownOptions::default();
        let empty_parsed = Parsed::default();

        // Fill to MAX_ENTRIES, touch doc-0 so doc-1 becomes LRU, then insert one more.
        for i in 0..MAX_ENTRIES {
            let src = format!("doc-{i}");
            let h = hash_key(&src, opts, &[]);
            let w = entry_weight(&src, &[], &empty_parsed);
            cache.insert(h, &src, opts, &[], empty_parsed.clone(), w);
        }
        let h0 = hash_key("doc-0", opts, &[]);
        assert!(cache.get(h0, "doc-0", opts, &[]).is_some());

        let extra = "doc-extra";
        let w_extra = entry_weight(extra, &[], &empty_parsed);
        cache.insert(
            hash_key(extra, opts, &[]),
            extra,
            opts,
            &[],
            empty_parsed.clone(),
            w_extra,
        );
        assert_eq!(cache.entries.len(), MAX_ENTRIES);
        assert!(cache.get(h0, "doc-0", opts, &[]).is_some());
        assert!(
            cache
                .get(hash_key("doc-1", opts, &[]), "doc-1", opts, &[])
                .is_none()
        );

        cache.clear();
        // Insert 5 entries each weighed near MAX_ENTRY_BYTES (2 MiB) and
        // verify the 8 MiB byte cap evicts older entries.
        let big_weight = MAX_ENTRY_BYTES - 16;
        for i in 0..5 {
            let src = format!("heavy-{i}");
            let h = hash_key(&src, opts, &[]);
            cache.insert(h, &src, opts, &[], empty_parsed.clone(), big_weight);
        }
        assert!(cache.total_bytes <= MAX_TOTAL_BYTES);
        assert!(cache.entries.len() <= 4);
    }

    #[test]
    fn markup_heavy_entry_weight_accounts_for_parsed_ast_memory() {
        let mut cache = ParseCache::new();
        let opts = MarkdownOptions::default();
        let sample = markup_heavy_reply(0, 10);
        assert!(
            sample.len() >= 3_500 && sample.len() <= 5_500,
            "len={}",
            sample.len()
        );

        let parsed: Parsed = Parser::new().options(opts).markdown(&sample).into();
        let weight = entry_weight(&sample, &[], &parsed);
        // Markup-heavy Markdown expands far beyond its raw source bytes once
        // parsed into Block/Inline trees.
        assert!(
            weight > sample.len() * 8,
            "expected parsed AST weight ({weight}) >> source bytes ({})",
            sample.len()
        );

        for i in 0..250 {
            let doc = markup_heavy_reply(i, 10);
            let parsed: Parsed = Parser::new().options(opts).markdown(&doc).into();
            let w = entry_weight(&doc, &[], &parsed);
            cache.insert(hash_key(&doc, opts, &[]), &doc, opts, &[], parsed, w);
        }
        assert!(cache.total_bytes <= MAX_TOTAL_BYTES);
        // Must cap far below 225 entries when each ~4 KiB markup-heavy entry
        // retains ~100+ KiB of AST heap memory.
        assert!(
            cache.entries.len() < 80,
            "expected AST weight cap to keep markup-heavy entries bounded, got {} entries ({} bytes)",
            cache.entries.len(),
            cache.total_bytes
        );
    }

    #[test]
    fn remount_hits_parse_cache_and_unmount_defers_insertion() {
        #[component]
        fn SwitchDocs() -> impl IntoElement {
            clear();
            let active = signal(0u8);
            let step = signal(0usize);
            let status = signal(String::new());
            let doc_a = SharedString::from(
                "# Session Alpha\n\nFirst paragraph with **bold** and `inline`.\n\n- Item A1\n- Item A2",
            );
            let doc_b = SharedString::from(
                "# Session Beta\n\nSecond paragraph with [link](https://example.com).\n\n1. First\n2. Second",
            );
            let doc_a_api = doc_a.clone();

            view().flex_col().w(px(400.0)).h(px(400.0)).children([
                view()
                    .test_id("switch")
                    .on_press(move || active.set((active.get() + 1) % 2))
                    .child(text("switch"))
                    .into_element(),
                view()
                    .test_id("probe")
                    .on_press(move || {
                        let n = step.get() + 1;
                        step.set(n);
                        let s = stats();
                        status.set(format!(
                            "probe{n}:e={},i={},h={}",
                            s.entries, s.inserts, s.hits
                        ));
                    })
                    .child(text("probe"))
                    .into_element(),
                view()
                    .test_id("parse_api")
                    .on_press(move || {
                        let parsed = TextView::parse(doc_a_api.to_string(), None, None);
                        let s = stats();
                        status.set(format!(
                            "api:ok={},i={},h={}",
                            !parsed.blocks.is_empty(),
                            s.inserts,
                            s.hits
                        ));
                    })
                    .child(text("parse_api"))
                    .into_element(),
                text(move || status.get()).into_element(),
                dynamic(move || {
                    let md = if active.get() == 0 {
                        doc_a.clone()
                    } else {
                        doc_b.clone()
                    };
                    vec![text_view().markdown(Some(md)).into_element()]
                })
                .into_element(),
            ])
        }

        let mut app =
            Headless::start(EngineConfig::new(nsh_testing::windowed_root::<SwitchDocs>())).unwrap();
        app.wait_for("text:Session Alpha").unwrap();

        // While mounted on first view, nothing is written to the cache yet.
        app.press("id:probe").unwrap();
        app.wait_for("text:probe1:e=0,i=0,h=0").unwrap();

        // Switching away unmounts Session Alpha and caches its parsed blocks.
        app.press("id:switch").unwrap();
        app.wait_for("text:Session Beta").unwrap();
        app.press("id:probe").unwrap();
        app.wait_for("text:probe2:e=1,i=1,h=0").unwrap();

        // Remounting Session Alpha hits the parse cache and unmounts Session Beta into the cache.
        app.press("id:switch").unwrap();
        app.wait_for("text:Session Alpha").unwrap();
        app.press("id:probe").unwrap();
        app.wait_for("text:probe3:e=2,i=2,h=1").unwrap();

        // TextView::parse on the engine thread reuses the cached document without inserting.
        app.press("id:parse_api").unwrap();
        app.wait_for("text:api:ok=true,i=2,h=2").unwrap();
    }

    #[test]
    fn live_editing_non_streaming_text_does_not_flush_cached_replies() {
        #[component]
        fn LiveEditorPreview() -> impl IntoElement {
            clear();
            let opts = MarkdownOptions::default();
            let mut replies = Vec::with_capacity(30);
            for i in 0..30 {
                let md = format!(
                    "# Cached Reply {i}\n\nSummary for conversation {i} with **bold** and `code_{i}`.\n\n- Point 1\n- Point 2"
                );
                let parsed: Parsed = Parser::new().options(opts).markdown(&md).into();
                insert(&md, opts, &[], parsed);
                replies.push(md);
            }
            let baseline = stats();
            assert_eq!(baseline.entries, 30);
            assert_eq!(baseline.evictions, 0);

            let edits = signal(0usize);
            let status = signal(String::new());
            let base = SharedString::from(markup_heavy_reply(999, 50));
            assert!(base.len() >= 18_000, "base len={}", base.len());

            view().flex_col().w(px(400.0)).h(px(400.0)).children([
                view()
                    .test_id("edit")
                    .on_press(move || edits.set(edits.get() + 1))
                    .child(text("edit"))
                    .into_element(),
                view()
                    .test_id("verify")
                    .on_press(move || {
                        let after = stats();
                        let all_present = replies.iter().all(|r| get(r, opts, &[]).is_some());
                        status.set(format!(
                            "verified:e={},i={},ev={},all={}",
                            after.entries, after.inserts, after.evictions, all_present
                        ));
                    })
                    .child(text("verify"))
                    .into_element(),
                text(move || status.get()).into_element(),
                text_view()
                    .markdown(move || {
                        Some(SharedString::from(format!(
                            "Edit marker {}\n\n{base}",
                            edits.get()
                        )))
                    })
                    .into_element(),
            ])
        }

        let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
            LiveEditorPreview,
        >()))
        .unwrap();
        app.wait_for("text:Edit marker 0").unwrap();

        for step in 1..=60 {
            app.press("id:edit").unwrap();
            if step == 60 {
                app.wait_for("text:Edit marker 60").unwrap();
            }
        }

        // 60 live edits must not have written to or evicted any of the 30 cached replies.
        app.press("id:verify").unwrap();
        app.wait_for("text:verified:e=30,i=30,ev=0,all=true")
            .unwrap();
    }

    #[test]
    fn growing_non_streaming_text_skips_cache_lookup() {
        #[component]
        fn GrowingPreview() -> impl IntoElement {
            clear();
            let opts = MarkdownOptions::default();
            // Pre-populate the cache so cache::get would hash and scan if called.
            let cached_doc = "# Cached Doc\n\nReady for instant reuse.";
            let parsed: Parsed = Parser::new().options(opts).markdown(cached_doc).into();
            insert(cached_doc, opts, &[], parsed);

            let content = signal(SharedString::from("Initial paragraph."));
            let step = signal(0usize);
            let status = signal(String::new());
            let cached_doc = SharedString::from(cached_doc);

            view().flex_col().w(px(400.0)).h(px(400.0)).children([
                view()
                    .test_id("append")
                    .on_press(move || {
                        let next = format!("{} More text.", content.get());
                        content.set(SharedString::from(next));
                    })
                    .child(text("append"))
                    .into_element(),
                view()
                    .test_id("clear_text")
                    .on_press(move || content.set(SharedString::from("")))
                    .child(text("clear_text"))
                    .into_element(),
                view()
                    .test_id("load_cached")
                    .on_press(move || content.set(cached_doc.clone()))
                    .child(text("load_cached"))
                    .into_element(),
                view()
                    .test_id("probe")
                    .on_press(move || {
                        let n = step.get() + 1;
                        step.set(n);
                        let s = stats();
                        status.set(format!("probe{n}:m={},h={}", s.misses, s.hits));
                    })
                    .child(text("probe"))
                    .into_element(),
                text(move || status.get()).into_element(),
                text_view()
                    .markdown(move || Some(content.get()))
                    .into_element(),
            ])
        }

        let mut app = Headless::start(EngineConfig::new(nsh_testing::windowed_root::<
            GrowingPreview,
        >()))
        .unwrap();
        app.wait_for("text:Initial paragraph.").unwrap();
        app.press("id:probe").unwrap();
        app.wait_for("text:probe1:m=1,h=0").unwrap();

        // Appending chunks without `streaming: true` must skip cache lookups.
        for _ in 0..5 {
            app.press("id:append").unwrap();
        }
        app.wait_for(
            "text:Initial paragraph. More text. More text. More text. More text. More text.",
        )
        .unwrap();
        app.press("id:probe").unwrap();
        app.wait_for("text:probe2:m=1,h=0").unwrap();

        // Transitioning from empty text to a cached document must still hit the cache.
        app.press("id:clear_text").unwrap();
        app.press("id:load_cached").unwrap();
        app.wait_for("text:Cached Doc").unwrap();
        app.press("id:probe").unwrap();
        app.wait_for("text:probe3:m=1,h=1").unwrap();
    }
}
