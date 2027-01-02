//! What laying out a `<text>` takes, besides its characters.
//!
//! usvg divides a text into chunks, one from each position that is set, and a
//! chunk into spans, one for each text node. It lays out the whole chunk again
//! for each of its spans, so that takes as long as the spans times the
//! characters, not as the characters alone.
//!
//! [`layout_bound`] is enough for almost all texts. [`layout`] goes through one
//! as `text/layout.rs` and `parser/text.rs` of usvg 0.51 do: compare them when
//! usvg is upgraded.

use resvg::usvg::roxmltree::{Document, Node, NodeId};

use super::{
    Error, SVG_NS, char_count,
    exact::{Selected, is_sheet},
    limits::style_text,
    matching::has_entities,
    references::{each_rule, is_read},
};

/// The most spans times characters that a document may lay out, in all texts at
/// every place they are drawn: about half a second, and one and a half where the
/// characters are in another font. Of thousands of drawings the most is 22 332.
pub(super) const MAX_LAYOUT: u64 = 4_000_000;

/// What a text of `spans` text nodes takes at most, wherever its chunks begin.
pub(super) fn layout_bound(spans: u64, chars: u64) -> u64 {
    spans.saturating_mul(chars)
}

/// At most what [`layout`] says of a `text` without a `<tref>` in a document that
/// hides none, or [`u64::MAX`] if that is not surely `enough`. It is for children
/// that are lines, each with a position, or those of the one element in it. It
/// does not go through what is in the lines: they have no more spans than nodes,
/// and no more characters than bytes.
pub(super) fn lines_bound(text: Node<'_, '_>, enough: u64) -> u64 {
    let doc = text.document();
    let mut styles = Styles::default();
    // An entity can have more characters than its name.
    let before = &doc.input_text()[..doc.root_element().range().start];
    if !Own::of(text, &mut styles).is_laid_out() || before.contains("<!DOCTYPE") {
        return u64::MAX;
    }
    let mut around = text;
    while let Some(only) = around.first_element_child()
        && only.next_sibling_element().is_none()
        && is_part(only)
        && Own::of(only, &mut styles).is_laid_out()
    {
        around = only;
    }
    if let Some(layout) = few_lines_bound(text, around, enough, &mut styles) {
        return layout;
    }
    let bytes = |node: Node<'_, '_>| node.range().len() as u64;
    let inner = |node: Node<'_, '_>| {
        let first = node.first_child();
        first.map_or(0, |first| (node.range().end - first.range().start) as u64)
    };
    // Not each line has to begin a chunk: as many nodes in one are little enough,
    // if all lines are as the first one.
    let few = around.first_element_child().map_or(0, |line| {
        let all = bytes(around) * inner(line) / bytes(line);
        let next = line.descendants().len() as u64;
        (enough / 8 * 7 / all.max(1)).saturating_sub(next)
    });
    let mut layout = 0;
    let mut start = text.id().get();
    let mut chars = 0;
    // What is between the lines is told by these: a text node may have more than
    // is in its range.
    let mut done = text.range().start;
    for line in around.children().filter(Node::is_element) {
        let range = line.range();
        chars += (range.start - done) as u64;
        done = range.end;
        let nodes = u64::from(line.id().get() - start);
        if nodes > few && is_line(line, &mut styles) {
            layout += layout_bound(nodes, chars);
            if layout > enough {
                return u64::MAX;
            }
            start = line.id().get();
            chars = 0;
        }
        chars += inner(line);
    }
    chars += (text.range().end - done) as u64;
    let end = text.id().get() + text.descendants().len() as u32;
    layout += layout_bound((end - start).into(), chars);
    if layout > enough { u64::MAX } else { layout }
}

/// [`lines_bound`] by a few of the lines, the children of `around`, with all that
/// is written between them. `None` if that is not surely `enough`.
fn few_lines_bound<'a, 'input: 'a>(
    text: Node<'a, 'input>,
    around: Node<'a, 'input>,
    enough: u64,
    styles: &mut Styles<'a>,
) -> Option<u64> {
    let doc = text.document();
    let nodes = text.descendants().len() as u32;
    let all = u64::from(nodes) * text.range().len() as u64;
    // So many parts take half of it if they are equal.
    let each = u64::from(nodes) / (2 * all / enough.max(1) + 1);
    // With fewer in each part, most lines would be looked at.
    let each = u32::try_from(each).ok().filter(|&each| each >= 16)?;
    let end = text.id().get() + nodes;
    let mut start = (text.id().get(), text.range().start);
    let mut layout = 0;
    let part = |start: (u32, usize), end: (u32, usize)| {
        layout_bound((end.0 - start.0).into(), (end.1 - start.1) as u64)
    };
    while start.0 + each < end {
        let mut line = doc.get_node(NodeId::from(start.0 + each))?;
        while line.parent()? != around {
            line = line.parent()?;
        }
        while line.id().get() <= start.0 || !line.is_element() || !is_line(line, styles) {
            line = line.next_sibling()?;
        }
        let next = (line.id().get(), line.range().start);
        layout += part(start, next);
        if layout > enough {
            return None;
        }
        start = next;
    }
    layout += part(start, (end, text.range().end));
    (layout <= enough).then_some(layout)
}

/// Whether the first character of `line` surely begins a chunk. usvg may leave out
/// spaces before it: then what follows them has the position.
fn is_line<'a, 'input: 'a>(line: Node<'a, 'input>, styles: &mut Styles<'a>) -> bool {
    // Where the element ends that has a position.
    let mut placed = 0;
    for node in line.descendants() {
        let id = node.id().get();
        if node.is_text() {
            // Even a space is in the chunk before if it has no position.
            if id >= placed {
                return false;
            }
            if is_seen(node.text().unwrap_or_default()) {
                return true;
            }
        } else if node.is_element() {
            // What may be hidden is skipped with its position.
            let own = Own::of(node, styles);
            if !is_part(node) || !own.is_laid_out() {
                return false;
            }
            if id >= placed && own.is_placed && node.tag_name().name() == "tspan" {
                placed = id + node.descendants().len() as u32;
            }
        }
    }
    false
}

/// Whether usvg reads `node` as a part of the text around it.
fn is_part(node: Node<'_, '_>) -> bool {
    let name = node.tag_name();
    // It reads an element of another namespace as one it does not know.
    matches!(name.name().as_bytes(), b"tspan" | b"a")
        && matches!(name.namespace(), None | Some(SVG_NS))
}

/// Whether some of `text` surely is laid out. Spaces may be left out, and then
/// what follows them has the position.
fn is_seen(text: &str) -> bool {
    text.bytes()
        .any(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
}

/// The spans and characters of a text that did not end a chunk yet, and how much
/// more than the text takes [`layout`] may say.
pub(super) struct Rest {
    pub(super) spans: u64,
    pub(super) chars: u64,
    pub(super) enough: u64,
}

/// What laying out `text` takes: the spans times the characters of each chunk. A
/// chunk only begins where one surely does, so it is never too little. With
/// `rest`, all that the text has, it does not go through what surely takes little
/// enough. `chars` tells how many a `<tref>` has.
pub(super) fn layout<'a, 'input: 'a>(
    text: Node<'a, 'input>,
    may_hide: bool,
    rest: Option<Rest>,
    chars: impl FnMut(Node<'a, 'input>) -> Result<u64, Error>,
) -> Result<u64, Error> {
    let mut chunks = Chunks {
        styles: Styles::default(),
        chars,
        layout: 0,
        rest,
        chunk: Chunk::default(),
        before: None,
    };
    let own = Own::of(text, &mut chunks.styles);
    let has_size = own.has_size(!may_hide);
    let own = Around {
        is_shown: own.is_shown && has_size,
        has_size,
        is_read: !may_hide,
        is_placed: false,
    };
    match chunks.add(text, own) {
        Ok(()) => {
            chunks.join();
            chunks.layout = chunks.layout.saturating_add(chunks.chunk.layout());
            Ok(chunks.layout)
        }
        Err(Stop::Enough(layout)) => Ok(layout),
        Err(Stop::Error(error)) => Err(error),
    }
}

/// What the elements around a part of a text say of it.
#[derive(Clone, Copy, Default)]
struct Around {
    /// Whether a text node there surely is laid out.
    is_shown: bool,
    /// Whether an element there surely inherits a font size above 0.
    has_size: bool,
    /// Whether usvg reads the elements there.
    is_read: bool,
    /// Whether the innermost one begins a chunk.
    is_placed: bool,
}

/// Why [`Chunks::add`] does not go on.
enum Stop {
    /// This is at least what the text takes, and little enough.
    Enough(u64),
    Error(Error),
}

#[derive(Clone, Copy, Default)]
struct Chunk {
    spans: u64,
    chars: u64,
}

impl Chunk {
    fn layout(self) -> u64 {
        layout_bound(self.spans, self.chars)
    }
}

struct Chunks<'a, F> {
    styles: Styles<'a>,
    chars: F,
    /// What the chunks take that have ended.
    layout: u64,
    rest: Option<Rest>,
    chunk: Chunk,
    /// The chunk before, while it is not sure that `chunk` is another: usvg
    /// skips a character that is hidden, with the position that is set for it.
    before: Option<Chunk>,
}

impl<'a, 'input: 'a, F: FnMut(Node<'a, 'input>) -> Result<u64, Error>> Chunks<'a, F> {
    /// Adds what `text` holds.
    fn add(&mut self, text: Node<'a, 'input>, own: Around) -> Result<(), Stop> {
        // The innermost element around a node, and those around that.
        let mut within = (text.id(), own);
        let mut around = Vec::new();
        for node in text.descendants().skip(1) {
            let parent = node.parent().unwrap_or(text).id();
            while within.0 != parent
                && let Some(outer) = around.pop()
            {
                if within.1.is_placed {
                    self.join();
                }
                within = outer;
            }
            let own = within.1;
            if node.is_text() {
                self.add_piece(node.text().unwrap_or_default(), own.is_shown)?;
            } else if node.is_element() {
                let own = self.enter(node, own)?;
                if node.has_children() {
                    around.push(std::mem::replace(&mut within, (node.id(), own)));
                } else if own.is_placed {
                    self.join();
                }
            }
        }
        // What is left of `before` is joined at the end.
        Ok(())
    }

    #[inline]
    fn add_piece(&mut self, text: &str, is_shown: bool) -> Result<(), Stop> {
        if !is_shown {
            self.join();
        }
        self.chunk.spans += 1;
        self.chunk.chars += char_count(text) as u64;
        if self.before.is_some() && is_seen(text) {
            self.end()?;
        }
        Ok(())
    }

    /// Begins `node`, and returns what it says of what it holds.
    #[inline]
    fn enter(&mut self, node: Node<'a, 'input>, around: Around) -> Result<Around, Stop> {
        let tag = node.tag_name().name();
        if around.is_read && is_part(node) {
            let own = Own::of(node, &mut self.styles);
            let has_size = own.has_size(around.has_size);
            let is_placed = own.is_placed && tag.len() > 1;
            if is_placed {
                self.join();
                self.before = Some(std::mem::take(&mut self.chunk));
            }
            return Ok(Around {
                is_shown: own.is_shown && has_size,
                has_size,
                is_read: true,
                is_placed,
            });
        }
        // What it has may not be in the rest.
        self.rest = None;
        if tag == "tref" {
            self.join();
            self.chunk.spans += 1;
            self.chunk.chars += (self.chars)(node).map_err(Stop::Error)?;
        }
        // usvg skips others, or it may: a `<textPath>` without a path.
        Ok(Around::default())
    }

    /// Ends the chunk before.
    fn end(&mut self) -> Result<(), Stop> {
        let Some(chunk) = self.before.take() else {
            return Ok(());
        };
        self.layout = self.layout.saturating_add(chunk.layout());
        if let Some(rest) = &mut self.rest {
            rest.spans = rest.spans.saturating_sub(chunk.spans);
            rest.chars = rest.chars.saturating_sub(chunk.chars);
            let most = self
                .layout
                .saturating_add(layout_bound(rest.spans, rest.chars));
            if most <= rest.enough {
                return Err(Stop::Enough(most));
            }
        }
        Ok(())
    }

    /// Goes on with the chunk before if it did not end.
    fn join(&mut self) {
        if let Some(before) = self.before.take() {
            self.chunk.spans += before.spans;
            self.chunk.chars += before.chars;
        }
    }
}

/// The `style` attributes that were read last: the parts of a text have the same
/// ones again and again.
#[derive(Default)]
struct Styles<'a>([Option<(&'a str, Own)>; 4]);

impl<'a> Styles<'a> {
    fn own(&mut self, style: &'a str) -> Own {
        let last = &mut self.0[style.len() % 4];
        if let Some((of, own)) = last
            && *of == style
        {
            return *own;
        }
        let own = Own::of_plain(style).unwrap_or_else(|| Own::of_style(style));
        *last = Some((style, own));
        own
    }
}

/// What a byte may be in of a plain declaration, for [`Own::of_plain`].
const PLAIN: [u8; 256] = {
    let mut kinds = [0; 256];
    let mut b = 0;
    while b < 128 {
        kinds[b] = match b as u8 {
            b'-' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => NAME,
            b',' | b'.' | b'#' => VALUE,
            b' ' | b'\t' | b'\n' | b'\r' => SPACE,
            _ => 0,
        };
        b += 1;
    }
    kinds
};
const NAME: u8 = 1;
const VALUE: u8 = 2;
const SPACE: u8 = 4;

/// What an element says of whether usvg lays out its text.
#[derive(Clone, Copy)]
struct Own {
    /// Whether its text surely is, with a font size above 0.
    is_shown: bool,
    /// Whether its font size surely is above 0, if it has one of its own.
    size: Option<bool>,
    /// Whether its font size may be that around it.
    is_same: bool,
    /// Whether its first character has a position.
    is_placed: bool,
}

impl Own {
    const NOTHING: Self = Self {
        is_shown: true,
        size: None,
        is_same: false,
        is_placed: false,
    };

    fn of<'a>(node: Node<'a, '_>, styles: &mut Styles<'a>) -> Self {
        let mut own = Self::NOTHING;
        // usvg reads the first one of a name, whatever its value.
        let (mut has_x, mut has_y, mut has_style) = (false, false, false);
        for attribute in node.attributes() {
            // As bytes, a name is found by its length: most say nothing here.
            let has = match attribute.name().as_bytes() {
                b"x" => &mut has_x,
                b"y" => &mut has_y,
                b"style" => {
                    let mut style = styles.own(attribute.value());
                    let is_first = !std::mem::replace(&mut has_style, true);
                    // Another one may hide the text for all that is known here.
                    if !(is_first && attribute.namespace().is_none()) && style.size == Some(true) {
                        style.size = None;
                    }
                    own.is_shown &= style.is_shown;
                    own.add_size(style.size);
                    own.is_same |= style.is_same;
                    continue;
                }
                b"requiredExtensions" | b"requiredFeatures" | b"systemLanguage" => {
                    own.is_shown = false;
                    continue;
                }
                // No attribute, only a property.
                b"font" => continue,
                _ => {
                    if is_read(&attribute) {
                        own.declare(attribute.name(), attribute.value());
                    }
                    continue;
                }
            };
            if is_read(&attribute) && !std::mem::replace(has, true) {
                own.is_placed = own.is_placed || is_list(attribute.value());
            }
        }
        own
    }

    fn of_style(style: &str) -> Self {
        let mut own = Self::NOTHING;
        for declaration in simplecss::DeclarationTokenizer::from(style) {
            own.declare(declaration.name, declaration.value);
        }
        own
    }

    /// [`Self::of_style`] for one without anything but plain declarations, which
    /// takes much less.
    fn of_plain(style: &str) -> Option<Self> {
        // It stops at a `%` that is not of a number.
        let is_percent = |value: &str| {
            value.strip_suffix('%').is_some_and(|number| {
                number.starts_with(|c: char| c.is_ascii_digit())
                    && number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                    && number.parse::<f64>().is_ok()
            })
        };
        let mut own = Self::NOTHING;
        let style = style.trim_ascii();
        let style = style.strip_suffix(';').unwrap_or(style);
        let bytes = style.as_bytes();
        let mut at = 0;
        let skip = |mut at: usize, kinds: u8| {
            while let Some(&b) = bytes.get(at)
                && PLAIN[usize::from(b)] & kinds != 0
            {
                at += 1;
            }
            at
        };
        while at < bytes.len() {
            let start = skip(at, SPACE);
            at = skip(start, NAME);
            let name = &style[start..at];
            // It stops at one such as `--a`, or at none.
            let begins = name.strip_prefix('-').unwrap_or(name);
            let begins = begins.starts_with(|c: char| c.is_ascii_alphabetic());
            if !begins || bytes.get(at) != Some(&b':') {
                return None;
            }
            let start = skip(at + 1, SPACE);
            at = skip(start, NAME | SPACE | VALUE);
            let has_percent = bytes.get(at) == Some(&b'%');
            at += usize::from(has_percent);
            let value = style[start..at].trim_ascii_end();
            if value.is_empty() || has_percent && !is_percent(value) {
                return None;
            }
            match bytes.get(at) {
                None => {}
                // There is one after it: the last `;` is gone.
                Some(b';') if at + 1 < bytes.len() => at += 1,
                _ => return None,
            }
            if matches!(name.as_bytes()[0], b'd' | b'f' | b't') {
                own.declare(name, value);
            }
        }
        Some(own)
    }

    /// Whether text is laid out with it as without it.
    fn hides_nothing(&self) -> bool {
        self.is_shown && self.size != Some(false) && !self.is_same
    }

    /// Any that may be 0 may be the one that usvg takes.
    fn add_size(&mut self, size: Option<bool>) {
        if self.size != Some(false) && size.is_some() {
            self.size = size;
        }
    }

    fn declare(&mut self, name: &str, value: &str) {
        match name.as_bytes() {
            b"display" => self.is_shown &= !value.contains("none") && value != "inherit",
            // One that cannot be inverted hides it.
            b"transform" => self.is_shown &= value == "none",
            b"font-size" if matches!(value, "1em" | "100%" | "medium") => self.is_same = true,
            b"font-size" => {
                self.add_size(Some(is_size(value)));
            }
            // It may be one that usvg cannot read, so it does not set a size.
            b"font" if !is_font(value) => self.size = Some(false),
            _ => {}
        }
    }

    /// Whether its text surely is laid out if that around it is.
    fn is_laid_out(&self) -> bool {
        self.is_shown && self.has_size(true)
    }

    /// Whether the font size surely is above 0 where `around` says so of the one
    /// it would inherit.
    fn has_size(&self, around: bool) -> bool {
        self.size.unwrap_or(around) && (around || !self.is_same)
    }
}

/// Whether svgtypes surely reads a length at the start of `value`.
fn is_list(value: &str) -> bool {
    let bytes = value.strip_prefix('-').unwrap_or(value).as_bytes();
    let digits = |bytes: &[u8]| {
        let digits = bytes.iter().take_while(|byte| byte.is_ascii_digit());
        digits.count()
    };
    let mut end = digits(bytes);
    // More are not surely finite.
    if !(1..100).contains(&end) {
        return false;
    }
    if bytes.get(end) == Some(&b'.') {
        end += 1 + digits(&bytes[end + 1..]);
    }
    // An exponent may be one that it cannot read.
    !matches!(bytes.get(end), Some(b'e' | b'E'))
}

/// Whether a `font` has no size that may be 0 or depends on another.
fn is_font(value: &str) -> bool {
    let is_name = |word: &str| {
        word.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '\'' | '"'))
            && !["small", "large", "inherit", "("]
                .iter()
                .any(|of| word.contains(of))
    };
    let mut words = value.split([' ', '\t', '\n', '\r', '/', ',']);
    words.all(|word| word.is_empty() || is_size(word) || is_name(word))
}

/// Whether `value` is a length above 0 that does not depend on another. Others
/// can become 0 where they are nested.
fn is_size(value: &str) -> bool {
    let units = ["px", "pt", "pc", "mm", "cm", "in"];
    let number = units.iter().find_map(|unit| value.strip_suffix(unit));
    let number = number.unwrap_or(value);
    number.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && number
            .parse::<f64>()
            .is_ok_and(|n| (0.01..1e6).contains(&n))
}

/// Whether a stylesheet, or an element that may be around a `<text>`, may hide
/// text for all that [`layout`] can tell. `has_styles` says that there may be a
/// `<style>`.
/// `style` is the only one, if that is known.
pub(super) fn may_hide(doc: &Document<'_>, has_styles: bool, style: Option<Node<'_, '_>>) -> bool {
    let mut sheet = simplecss::StyleSheet::new();
    let mut sheets = Vec::new();
    let mut styles = Styles::default();
    // Most say nothing of the font.
    let has_font = |node: Node<'_, '_>| {
        node.attributes().any(|attribute| {
            let name = attribute.name();
            name.starts_with("font") || name == "style" && attribute.value().contains("font")
        })
    };
    let mut nodes = doc.descendants();
    // Lines of a terminal are many elements, and only a stylesheet has their font.
    if let Some(style) = style
        && !has_entities(doc)
        && let text = doc.input_text()
        && !may_have_font(&text[..style.range().start])
        && !may_have_font(&text[style.range().end..])
    {
        nodes = style.descendants();
    }
    while let Some(node) = nodes.next() {
        if !node.is_element() {
            continue;
        }
        match node.tag_name().name().as_bytes() {
            // `layout` looks at what is in a text itself.
            b"text" if !has_styles => {
                if let Some(last) = node.descendants().len().checked_sub(2) {
                    nodes.nth(last);
                }
            }
            b"text" => {}
            b"style" if is_sheet(node) => sheets.push(style_text(node)),
            // One that is not shown hides all of a text.
            tag if has_font(node) && Own::of(node, &mut styles).size == Some(false) => {
                // `layout` looks at the parts of a text, but usvg also inherits from
                // one that is in no text.
                let is_part = matches!(tag, b"tspan" | b"tref" | b"textPath");
                let mut around = node.ancestors();
                if !is_part || !around.any(|node| node.tag_name().name() == "text") {
                    return true;
                }
            }
            _ => {}
        }
    }
    // simplecss takes longer, and few hide any.
    if sheets.iter().all(|sheet| hides_nothing(sheet)) {
        return false;
    }
    for style in &sheets {
        sheet.parse_more(style);
    }
    let mut hiding = Vec::new();
    for rule in &sheet.rules {
        let mut own = Own::NOTHING;
        for declaration in &rule.declarations {
            own.declare(declaration.name, declaration.value);
        }
        if !own.hides_nothing() {
            hiding.push((&rule.selector, own.size != Some(false)));
        }
    }
    if hiding.is_empty() {
        return false;
    }
    // One that is not shown hides all of a text, but any may give it a size.
    let mut text_end = 0;
    doc.descendants().filter(Node::is_element).any(|node| {
        let id = node.id().get();
        if node.tag_name().name() == "text" {
            text_end = text_end.max(id + node.descendants().len() as u32);
        }
        let in_text = id < text_end;
        hiding
            .iter()
            .any(|(selector, has_size)| (in_text || !has_size) && selector.matches(&Selected(node)))
    })
}

/// Whether the rules of `sheet` surely hide no text, if they are plain.
fn hides_nothing(sheet: &str) -> bool {
    each_rule(sheet, |_, declarations| {
        Own::of_plain(&sheet[declarations]).is_some_and(|own| own.hides_nothing())
    })
}

/// Whether `text` has the word `font`, or may have it with a number for a
/// character. It looks at many bytes at once.
fn may_have_font(text: &str) -> bool {
    const EACH: usize = 128;
    let bytes = text.as_bytes();
    let has_font = |bytes: &[u8]| {
        bytes.windows(4).any(|word| word == b"font") || bytes.windows(2).any(|pair| pair == b"&#")
    };
    let mut at = 0;
    while let Some(chunk) = bytes
        .get(at..)
        .and_then(<[u8]>::first_chunk::<{ EACH + 3 }>)
    {
        // The word by its first and last letter: few others have these.
        let mut found = 0;
        for at in 0..EACH {
            let is_font = (chunk[at] == b'f') & (chunk[at + 1] == b'o') & (chunk[at + 3] == b't');
            let is_number = (chunk[at] == b'&') & (chunk[at + 1] == b'#');
            found |= u8::from(is_font | is_number);
        }
        if found != 0 && has_font(chunk) {
            return true;
        }
        at += EACH;
    }
    has_font(&bytes[at..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg::xml;

    #[test]
    fn svg_spans_find_fonts() {
        for before in 0..140 {
            for (word, expected) in [("font", true), ("&#x66;", true), ("fon foot f&t", false)] {
                let text = format!("{}{word}", " ".repeat(before));
                assert_eq!(may_have_font(&text), expected, "{before} {word}");
                let text = format!("{text}{}", " ".repeat(140));
                assert_eq!(may_have_font(&text), expected, "{before} {word}");
            }
        }
        // One that is not in the stylesheet hides a text.
        let style = "<style>tspan{font:9px a}</style>";
        for (attribute, expected) in [
            ("", false),
            (r#" font-size="0""#, true),
            (r#" style="f&#x6f;nt:0 a""#, true),
            (r#" style="&fo;nt:0 a""#, true),
        ] {
            let doc = format!(
                r#"<!DOCTYPE svg [<!ENTITY fo "fo">]><svg xmlns="http://www.w3.org/2000/svg">{style}<g{attribute}><text>a</text></g></svg>"#
            );
            let doc = if attribute.contains("&fo;") {
                doc
            } else {
                doc.replace("<!ENTITY fo \"fo\">", "")
            };
            let doc = xml(&doc).unwrap();
            let style = doc.root_element().first_element_child();
            assert_eq!(may_hide(&doc, true, style), expected, "{attribute}");
            assert_eq!(may_hide(&doc, true, None), expected, "{attribute}");
        }
    }

    #[test]
    fn svg_spans_know_sheets_that_hide_nothing() {
        for (sheet, expected) in [
            ("", true),
            (
                ".a{fill:#f00}\n.b {\n\tfont: 14px Menlo,\n monospace;\n padding: 0 9px;\n}",
                true,
            ),
            ("@media{.a{display:none}}.b{color:red}", true),
            (".a{fill:red}.b{display:none}", false),
            (".a{font-size:0}", false),
            (".a{font-size:1em}", false),
            (".a{font:0 a}", false),
            (".a{transform:scale(0)}", false),
            // These are not plain.
            (".a{/**/display:none}", false),
            (".a{fill:url(#b)}", false),
            (".a{fill:red", false),
        ] {
            assert_eq!(hides_nothing(sheet), expected, "{sheet}");
        }
    }

    #[test]
    fn svg_spans_know_where_a_line_begins() {
        for (line, expected) in [
            (r#"<tspan x="9">a</tspan>"#, true),
            (r#"<tspan x="9"><tspan>a</tspan></tspan>"#, true),
            (r#"<tspan><tspan x="9">a</tspan></tspan>"#, true),
            (
                r#"<tspan x="9"><tspan> </tspan><tspan>a</tspan></tspan>"#,
                true,
            ),
            (r#"<tspan x="9"> <!-- --><a>a</a></tspan>"#, true),
            ("<tspan>a</tspan>", false),
            (r#"<a x="9">a</a>"#, false),
            (r#"<tspan x="9"> </tspan>"#, false),
            // A space without one is in the chunk before.
            (r#"<tspan> <tspan x="9">a</tspan></tspan>"#, false),
            (
                r#"<tspan><tspan x="9"> </tspan> <tspan x="9">a</tspan></tspan>"#,
                false,
            ),
            (
                r#"<tspan><tspan x="9"> </tspan><tspan x="9">a</tspan></tspan>"#,
                true,
            ),
            // The position is for a space, or for what is hidden.
            (r#"<tspan><tspan x="9"> </tspan>a</tspan>"#, false),
            (
                r#"<tspan x="9"><tspan display="none"> </tspan>a</tspan>"#,
                false,
            ),
            (r#"<tspan x="9"><tref/>a</tspan>"#, false),
        ] {
            let doc =
                format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><text>{line}</text></svg>"#);
            let doc = xml(&doc).unwrap();
            let mut nodes = doc.descendants();
            let text = nodes.find(|node| node.tag_name().name() == "text").unwrap();
            let node = text.first_child().unwrap();
            assert_eq!(is_line(node, &mut Styles::default()), expected, "{line}");
        }
    }

    #[test]
    fn svg_spans_are_bounded_by_a_few_lines() {
        let line = r#"<tspan x="9" y="9"><tspan>ab</tspan><tspan> </tspan></tspan>"#;
        let bound = |body: &str, enough| {
            let doc = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
            let doc = xml(&doc).unwrap();
            let text = doc.root_element().first_element_child().unwrap();
            let around = if body.contains("<a>") {
                text.first_element_child().unwrap()
            } else {
                text
            };
            let all = layout(text, false, None, |_| Ok(0)).unwrap();
            let few = few_lines_bound(text, around, enough, &mut Styles::default());
            assert!(few.is_none_or(|few| few >= all && few <= enough), "{few:?}");
            few.is_some()
        };
        let lines = line.repeat(200);
        assert!(bound(&format!("<text>{lines}</text>"), 3_000_000));
        assert!(bound(
            &format!("<text> <a>\n{lines}</a> </text>"),
            3_000_000
        ));
        // Spaces that no position is for are laid out with the line before.
        let parts = "<a>.</a>".repeat(300);
        let spaces = " ".repeat(20_000);
        let inner = r#"<tspan x="9">b</tspan>"#;
        let body = format!(
            r#"<text xml:space="preserve"><tspan x="9">{parts}</tspan><tspan>{spaces}{inner}</tspan></text>"#
        );
        assert!(!bound(&body, 3_000_000));
        // Too little is enough, or it is one line.
        assert!(!bound(&format!("<text>{lines}</text>"), 30_000));
        assert!(!bound(
            &format!("<text><a>{lines}</a></text>").replace(r#"x="9" y="9""#, ""),
            3_000_000
        ));
        // A line of more nodes than are looked for at once.
        let long = format!(r#"<tspan x="9">{}</tspan>"#, "<tspan>a</tspan>".repeat(300));
        assert!(bound(
            &format!("<text>{lines}{long}{lines}</text>"),
            9_000_000
        ));
        assert!(!bound(&format!("<text>{long}{long}</text>"), 3_000));
    }

    /// The chunks of `<text{attributes}>{body}</text>`, as spans times
    /// characters, after `before`. A `<tref>` has 5 characters.
    fn measured(before: &str, attributes: &str, body: &str) -> u64 {
        let doc = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:o="urn:o" xmlns:s="http://www.w3.org/2000/svg" width="10" height="10">{before}<text{attributes}>{body}</text></svg>"#
        );
        let doc = xml(&doc).unwrap();
        let mut nodes = doc.descendants();
        let text = nodes.find(|node| node.tag_name().name() == "text").unwrap();
        let hides = may_hide(&doc, true, None);
        let layout = layout(text, hides, None, |_| Ok(5)).unwrap();
        if !hides && !body.contains("tref") {
            // With so little, it looks at each line.
            for enough in 0..60 {
                assert!(lines_bound(text, enough) >= layout, "{body}");
            }
        }
        layout
    }

    #[test]
    fn svg_spans_are_counted_by_chunk() {
        for (body, expected) in [
            ("abc", 3),
            ("ab<tspan>c</tspan>d", 3 * 4),
            ("ab<!-- -->c<a>d</a>", 3 * 4),
            ("ab<tref/>", 2 * 7),
            // A position begins a chunk, in a `<tspan>` in another too.
            (r#"ab<tspan x="1">c</tspan>d"#, 2 + 2 * 2),
            (r#"ab<tspan y="-1.5 2">c</tspan>d"#, 2 + 2 * 2),
            (r#"ab<a><tspan x="1px"><a>c</a></tspan></a>d"#, 2 + 2 * 2),
            (r#"ab<tspan x="1"> <a> c</a></tspan>d"#, 2 + 3 * 4),
            (
                r#"ab<tspan x="1"><tspan x="2">c</tspan>d</tspan>"#,
                2 + 2 * 2,
            ),
            (
                r#"ab<tspan x="1" style="font: 9px a; fill: red">c</tspan>d"#,
                2 + 2 * 2,
            ),
            // The position of a space that is left out is that of what follows
            // in the element, but not after it.
            (r#"ab<tspan x="1"> </tspan>d"#, 3 * 4),
            (r#"ab<tspan x="1"/>d"#, 2 * 3),
            // No position, or none that usvg reads.
            (r#"ab<tspan dx="1">c</tspan>d"#, 3 * 4),
            (r#"ab<tspan x="">c</tspan>d"#, 3 * 4),
            (r#"ab<tspan x="none">c</tspan>d"#, 3 * 4),
            (r#"ab<tspan x="1e">c</tspan>d"#, 3 * 4),
            (r#"ab<tspan o:x="1">c</tspan>d"#, 3 * 4),
            (r#"ab<tspan x="" s:x="1">c</tspan>d"#, 3 * 4),
            (r#"ab<tspan x="" y="1">c</tspan>d"#, 2 + 2 * 2),
            (r#"ab<o:tspan x="1">c</o:tspan>d"#, 3 * 4),
            (r#"ab<g><tspan x="1">c</tspan></g>d"#, 3 * 4),
            (r#"ab<textPath><tspan x="1">c</tspan></textPath>d"#, 3 * 4),
        ] {
            assert_eq!(measured("", "", body), expected, "{body}");
        }
    }

    #[test]
    fn svg_lines_are_counted_without_their_parts() {
        let enough = 30_000;
        let bound = |before: &str, body: &str| {
            let doc = format!(r#"{before}<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
            let doc = xml(&doc).unwrap();
            let text = doc.root_element().first_element_child().unwrap();
            lines_bound(text, enough)
        };
        let line = r#"<tspan x="1">a <a>b</a></tspan>"#;
        let lines = line.repeat(100);
        assert!(bound("", &format!("<text>{lines}</text>")) <= enough);
        assert!(bound("", &format!("<text><a><tspan>{lines}</tspan></a></text>")) <= enough);
        let each = format!("<a>{line}</a>").repeat(100);
        assert!(bound("", &format!("<text>{each}</text>")) <= enough);
        // What follows a space has the position if that is left out.
        let spaces = lines.replace(">a ", "> ");
        assert!(bound("", &format!("<text>{spaces}</text>")) <= enough);
        // What may not begin a chunk is in the one before.
        for body in [
            lines.replace(r#"x="1""#, r#"dx="1""#),
            lines.replace(r#"x="1""#, r#"x="1" display="none""#),
            lines.replace("tspan", "a"),
        ] {
            assert_eq!(
                bound("", &format!("<text>{body}</text>")),
                u64::MAX,
                "{body}"
            );
        }
        let long = format!("<text>a<![CDATA[{}]]>b</text>", "a".repeat(20_000));
        assert_eq!(bound("", &long), u64::MAX);
        let doctype = r#"<!DOCTYPE svg [<!ENTITY a "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa">]>"#;
        assert_eq!(bound(doctype, &format!("<text>{lines}</text>")), u64::MAX);
    }

    #[test]
    fn svg_plain_styles_are_read_as_others() {
        // That of a line in an export is one.
        let line = "font-size:10px;line-height:125%;font-family:sans-serif;-inkscape-font-specification:Sans;fill:#c53edf;stroke:none";
        assert!(Own::of_plain(line).is_some_and(|own| own.size == Some(true)));
        let parts = [
            "fill:red",
            "font-size:0",
            "font-size: 9px",
            "font-size :9px",
            "display:none ",
            "font:9px a, b",
            "font:0",
            "-x-font-size:0",
            "",
            " ",
            ":",
            "a",
            "a:",
            ":0",
            "a:b:c",
            "a b:c",
            "1:2",
            "--a:b",
            "-:b",
            "display:none;",
            "font-size:9px 1",
            "x:#fff",
            "x:50%",
            "x:1.5",
            "font-size:1e3",
            "FONT-SIZE:0",
            "-1:2",
            "x:red%",
            "x:5%%",
            "x:5% 3",
            "x:a#b",
            "x:#",
            "x:,",
            "x:.",
            "x:a.b",
            "x:1px%",
            "x:red5%",
            "x:1.%",
            "x:1 2",
            "x:-",
            "x:-5%",
            "x:1.5.2",
            "x:00",
            "x:1e",
            "x:#fg",
        ];
        for a in parts {
            for b in parts {
                for style in [
                    format!("{a};{b};font-size:9px"),
                    format!("{a} ;; {b}"),
                    format!("{a} {b};display:none"),
                ] {
                    let Some(plain) = Own::of_plain(&style) else {
                        continue;
                    };
                    let own = Own::of_style(&style);
                    assert_eq!(
                        (plain.is_shown, plain.size),
                        (own.is_shown, own.size),
                        "{style}"
                    );
                }
            }
        }
    }

    #[test]
    fn svg_spans_that_are_hidden_begin_no_chunk() {
        for hides in [
            r#"display="none""#,
            r#"style="display: none""#,
            r#"transform="scale(0)""#,
            r#"systemLanguage="xx""#,
            r#"font-size="0""#,
            r#"font-size="-1px""#,
            r#"font-size="1e-50""#,
            r#"font-size="0.1em""#,
            r#"style="font-size: 9px; font: 0 a""#,
        ] {
            let body = format!(r#"ab<tspan x="1" {hides}>c</tspan>d"#);
            assert_eq!(measured("", "", &body), 3 * 4, "{hides}");
        }
        // A size that usvg does not read is none.
        for size in [
            r#"o:font-size="9""#,
            r#"o:style="font-size:9px""#,
            r#"style="fill:red" o:style="font-size:9px""#,
        ] {
            let body = format!(r#"ab<tspan x="1" {size}>c</tspan>d"#);
            assert_eq!(measured("", r#" font-size="0""#, &body), 3 * 4, "{size}");
        }
        let body = r#"ab<tspan x="1">c</tspan>d"#;
        for (before, attributes) in [
            ("", r#" font-size="0""#),
            (r#"<g font-size="50%"/>"#, ""),
            ("<style>tspan{display:none}</style>", ""),
            (
                r#"<style>.a{fill:red}.b,.c{font:0px a}</style><g class="c"/>"#,
                "",
            ),
            ("<style>.a{display:none}</style>", r#" class="a""#),
            ("<style>svg{font-size:0}</style>", ""),
            (r#"<tspan font-size="0"/>"#, ""),
        ] {
            assert_eq!(
                measured(before, attributes, body),
                3 * 4,
                "{before}{attributes}"
            );
        }
        for (before, attributes) in [
            ("", r#" font-size="12""#),
            (r#"<g font-size="5mm" display="none"/>"#, ""),
            ("<style>.a{fill:red}tspan{font:14px a, 'b c'}</style>", ""),
            ("<style>.a{display:none}g{transform:none}</style>", ""),
            (
                "<style>svg{font-size:medium}g{display:none}</style><g/>",
                "",
            ),
            (
                r#"<g font-size="100%" class="a"/><style>.b{font-size:0}</style>"#,
                r#" style="font-size:1em""#,
            ),
        ] {
            assert_eq!(
                measured(before, attributes, body),
                2 + 2 * 2,
                "{before}{attributes}"
            );
        }
    }
}
