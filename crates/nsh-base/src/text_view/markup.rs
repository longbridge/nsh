//! What reads the markup most texts do without: HTML (html5ever) and the
//! patterns of extensions (`regex`).
//!
//! The native runtimes call it directly. The web runtime keeps both out of
//! what every page downloads: they are a side module with a gate of its own
//! (`nsh_feature_markup`), which a `TextView` asks the page for with the first
//! text that needs it ([`read`]). [`super::Parser`] and
//! [`super::MarkdownStream`] answer at once, so an app that calls them has the
//! readers linked in ([`install`]).

use nsh_core::prelude::*;

use super::{
    MarkdownExtension, MarkdownOptions, Parser, common,
    document::{Block, ColumnAlign, Inline},
    html,
};

/// The readers, and nothing else here, reach html5ever and `regex`.
struct Readers {
    blocks: fn(&Parser, &str) -> Vec<Block>,
    opening_align: fn(&Parser, &str) -> ColumnAlign,
    inlines: fn(&Parser, &str) -> Vec<Inline>,
    patterns: fn(&[MarkdownExtension], Vec<Inline>) -> Vec<Inline>,
}

const READERS: Readers = Readers {
    blocks: html::blocks,
    opening_align: html::opening_align,
    inlines: html::inlines,
    patterns: common::apply_patterns,
};

#[cfg(target_arch = "wasm32")]
static INSTALLED: std::sync::OnceLock<Readers> = std::sync::OnceLock::new();

#[cfg(target_arch = "wasm32")]
thread_local! {
    /// Whether markup was met without its readers since [`read`] looked.
    static MISSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Puts the readers in reach: the gate's work, and what an app's own call of
/// a parser does first.
pub(crate) fn install() {
    // `black_box`: the optimizer would call the only functions ever stored
    // here directly, and the linker could not drop them.
    #[cfg(target_arch = "wasm32")]
    let _ = INSTALLED.set(std::hint::black_box(READERS));
}

fn readers() -> Option<&'static Readers> {
    #[cfg(target_arch = "wasm32")]
    {
        let readers = INSTALLED.get();
        if readers.is_none() {
            MISSED.set(true);
        }
        readers
    }
    #[cfg(not(target_arch = "wasm32"))]
    Some(&READERS)
}

/// [`html::blocks`]; none without the readers.
pub(super) fn blocks(parser: &Parser, source: &str) -> Vec<Block> {
    readers().map_or_else(Vec::new, |readers| (readers.blocks)(parser, source))
}

/// [`html::opening_align`]; none without the readers.
pub(super) fn opening_align(parser: &Parser, open: &str) -> ColumnAlign {
    readers().map_or(ColumnAlign::None, |readers| {
        (readers.opening_align)(parser, open)
    })
}

/// [`html::inlines`]; none without the readers.
pub(super) fn inlines(parser: &Parser, source: &str) -> Vec<Inline> {
    readers().map_or_else(Vec::new, |readers| (readers.inlines)(parser, source))
}

/// [`common::apply_patterns`]; `inlines` as they are without the readers.
pub(super) fn apply_patterns(
    extensions: &[MarkdownExtension],
    inlines: Vec<Inline>,
) -> Vec<Inline> {
    if extensions.iter().all(|ext| ext.pattern.is_none()) {
        return inlines;
    }
    match readers() {
        Some(readers) => (readers.patterns)(extensions, inlines),
        None => inlines,
    }
}

/// What a view hears of readers that load later: none where they are linked
/// in, so it pays nothing for it.
pub(super) fn loaded() -> Option<Signal<bool>> {
    cfg!(target_arch = "wasm32").then(|| signal(false))
}

/// What `read` makes of a text with `options`, and whether that is all of it.
///
/// A text with markup that waits for its readers is read with its HTML as
/// text. The page then loads them and sets `loaded`, which the caller is
/// subscribed to, so it reads the text again.
pub(super) fn read<T>(
    options: MarkdownOptions,
    loaded: Option<Signal<bool>>,
    mut read: impl FnMut(MarkdownOptions) -> T,
) -> (T, bool) {
    let all = read(options);
    #[cfg(target_arch = "wasm32")]
    if MISSED.take()
        && let Some(loaded) = loaded
    {
        if !loaded.get() {
            spawn(async move {
                nsh_core::runtime_data::load("feature:markup").await;
                loaded.set(true);
            });
        }
        let as_text = read(MarkdownOptions {
            html: false,
            ..options
        });
        MISSED.set(false);
        return (as_text, false);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = loaded;
    (all, true)
}
