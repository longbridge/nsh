//! What reads the markup most texts do without: HTML (html5ever) and the
//! patterns of extensions (`regex`).
//!
//! The native runtimes call it directly. The web runtime keeps both out of
//! what every page downloads: they are a side module with a gate of its own
//! (`nsh_feature_markup`), which a `TextView` asks the page for with the first
//! text that needs it ([`read`]); until it has them it shows the words alone.
//! [`super::Parser`] and [`super::MarkdownStream`] answer at once, so an app
//! that calls them has the readers linked in ([`install`]).

use std::cell::Cell;

use html5ever::data::NAMED_ENTITIES;
use nsh_core::prelude::*;

use super::{
    MarkdownExtension, MarkdownOptions, Parser, common,
    document::{Block, ColumnAlign, Inline},
    html,
};

/// The readers, and nothing else here, reach html5ever's parser and `regex`.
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

nsh_core::pooled_thread_local! {
    /// Whether markup was met without its readers since [`read`] looked.
    static MISSED: Cell<bool> = const { Cell::new(false) };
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

/// [`html::blocks`]; the [`words`] without the readers.
pub(super) fn blocks(parser: &Parser, source: &str) -> Vec<Block> {
    readers().map_or_else(|| words(source), |readers| (readers.blocks)(parser, source))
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

/// What a view waits for its readers with, where they load later.
pub(super) struct Later {
    loaded: Signal<bool>,
    view: Owner,
    asked: Cell<bool>,
}

impl Later {
    /// None where the readers are linked in, so a view pays nothing for it.
    pub(super) fn new() -> Option<Self> {
        cfg!(target_arch = "wasm32").then(|| Self {
            loaded: signal(false),
            view: Owner::current(),
            asked: Cell::new(false),
        })
    }

    /// Asks the page for the readers, and has the caller run again once they
    /// are there. A page that cannot load them tries again when it is online
    /// or shown, so a view asks once, however often its text changes.
    fn wait(&self) {
        let loaded = self.loaded;
        loaded.get();
        if !self.asked.replace(true) {
            self.view.run(|| {
                spawn(async move {
                    nsh_core::runtime_data::load("feature:markup").await;
                    loaded.set(true);
                })
            });
        }
    }
}

/// What `read` makes of a text with `options`, and whether that is all of it.
///
/// A text with markup that waits for its readers is read with its HTML as
/// text, and `later` has the caller read it again.
pub(super) fn read<T>(
    options: MarkdownOptions,
    later: Option<&Later>,
    mut read: impl FnMut(MarkdownOptions) -> T,
) -> (T, bool) {
    let all = read(options);
    let Some(later) = later.filter(|_| MISSED.take()) else {
        return (all, true);
    };
    later.wait();
    let as_text = read(MarkdownOptions {
        html: false,
        ..options
    });
    MISSED.set(false);
    (as_text, false)
}

/// The words of `source`, for as long as HTML has no reader: a paragraph for
/// each block, without tags, comments and what a page never shows.
fn words(source: &str) -> Vec<Block> {
    let mut paragraphs = vec![String::new()];
    let mut rest = source;
    while let Some(at) = rest.find('<') {
        let (text, tag) = rest.split_at(at);
        let inside = &tag[1..];
        let closes = inside.starts_with('/');
        let name = inside[usize::from(closes)..]
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let paragraph = paragraphs.last_mut().expect("never empty");
        paragraph.push_str(text);
        if name.is_empty() && !closes && !inside.starts_with(['!', '?']) {
            paragraph.push('<');
            rest = inside;
            continue;
        }
        if html::is_block(&name) || matches!(&*name, "body" | "br" | "td" | "th" | "tr") {
            paragraphs.push(String::new());
        }
        let after = if let Some(comment) = inside.strip_prefix("!--") {
            comment.find("-->").map(|end| &comment[end + 3..])
        } else if !closes && html::is_dropped(&name) && !html::VOID.contains(&&*name) {
            // From its end tag on.
            let ends = |at: &usize| {
                let end = inside.as_bytes().get(at + 2..at + 2 + name.len());
                end.is_some_and(|end| end.eq_ignore_ascii_case(name.as_bytes()))
            };
            let mut tags = inside.match_indices("</").map(|(at, _)| at);
            tags.find(ends).map(|at| &inside[at..])
        } else {
            let mut quote = None;
            let end = inside.find(|c| {
                match quote {
                    Some(open) if c == open => quote = None,
                    None if matches!(c, '"' | '\'') => quote = Some(c),
                    _ => {}
                }
                c == '>' && quote.is_none()
            });
            end.map(|end| &inside[end + 1..])
        };
        rest = after.unwrap_or_default();
    }
    paragraphs.last_mut().expect("never empty").push_str(rest);
    let paragraphs = paragraphs.iter().map(|text| html::collapsed(text));
    paragraphs
        .map(|text| unescaped(text.trim_matches(' ')))
        .filter(|text| !text.is_empty())
        .map(|text| Block::paragraph(vec![Inline::text(text)]))
        .collect()
}

/// `text` with its character references as characters.
fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        // The longest name has 31 bytes.
        let end = rest.bytes().take(32).position(|b| b == b';');
        let characters = end.and_then(|end| match rest[..end].strip_prefix('#') {
            Some(number) => {
                let code = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16),
                    None => number.parse(),
                };
                Some((code.ok()?, 0))
            }
            None => NAMED_ENTITIES.get(&rest[..=end]).copied(),
        });
        match (end, characters) {
            (Some(end), Some((first, second))) => {
                let codes = [first, second].into_iter().filter(|code| *code != 0);
                out.extend(codes.map(|code| char::from_u32(code).unwrap_or('\u{fffd}')));
                rest = &rest[end + 1..];
            }
            _ => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_without_its_reader_shows_its_words() {
        for (source, expected) in [
            ("Press <kbd>Ctrl</kbd>\n  now", &["Press Ctrl now"][..]),
            (
                "<h1 title=\"a > b\">Title</h1><p>One<br>two</p>\n<ul><li>3</ul>",
                &["Title", "One", "two", "3"],
            ),
            (
                "<!DOCTYPE html><head><title>No</title></head><body><!-- <p>no --><STYLE>p > a {}</Style>Yes",
                &["Yes"],
            ),
            (
                "<table><tr><td>a<td>b</table><input value=c><svg><text>d</text></svg>e",
                &["a", "b", "e"],
            ),
            (
                "1 < 2 &amp;&amp; 3 &gt; 2 &#8212; &#x4E2D;&nbsp;&copy; &amp;lt; & &#xFFFFFF; 中&文; &no;",
                &["1 < 2 && 3 > 2 — 中\u{a0}© &lt; & \u{fffd} 中&文; &no;"],
            ),
            ("<p>a</p><p> </p><script>if (a </ b) {}", &["a"]),
            ("a <b", &["a"]),
            ("<", &["<"]),
            ("", &[]),
        ] {
            let read = words(source);
            let texts: Vec<_> = read.iter().map(|block| block.plain_text()).collect();
            assert_eq!(texts, expected, "{source}");
        }
    }
}
